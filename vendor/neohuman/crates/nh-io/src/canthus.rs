//! 导出侧的程序化眼部顶点位移：
//! - 内外眼角高低（`apply_canthus_shape`）；
//! - 女基座默认眼眶贴合（`apply_eye_fit`，略收小眼眶、不缩眼球）。
//!
//! 与 `nh-face::canthus` 保持同一套几何口径：从脸皮 primitive 的 POSITION/indices
//! 重新检出睑裂开口边界环，再对脸皮、眼窝、睫毛的 POSITION 施加局部位移。
//! 放在 `apply_face_shape` 之后执行，因此其它捏脸参数（眼眶/眼球位置等）已经烘进
//! 顶点，位移直接作用在最终产物坐标上。

use std::collections::{HashMap, HashSet};

use glam::Vec3;
use nh_core::Result;

use crate::glb::GlbFile;

/// 与 `nh_face::canthus::CANTHUS_SCALE` 相同：参数相对 1.0 每变化 1.0 的最大位移（米）。
const CANTHUS_SCALE: f32 = 0.020;
/// 与 `nh_face::canthus::EYE_FIT_WIDTH/HEIGHT` 相同的女基座默认眼眶收缩比例。
const EYE_FIT_WIDTH: f32 = 0.92;
const EYE_FIT_HEIGHT: f32 = 0.94;

fn is_face_skin_material(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let skin = lower.contains("face") || lower.contains("skin") || lower == "lambert12";
    let part = [
        "lash", "brow", "eye", "teeth", "mouth", "tear", "tongue", "hair",
    ]
    .iter()
    .any(|keyword| lower.contains(keyword));
    skin && !part
}

fn is_eyelid_material(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    is_face_skin_material(name)
        || lower.contains("lash")
        || (lower.contains("eyesocket") && !lower.contains("lash"))
}

#[derive(Clone, Copy)]
pub(crate) struct Side {
    pub(crate) center: Vec3,
    pub(crate) outward: Vec3,
    pub(crate) half_w: f32,
    pub(crate) half_h: f32,
}

#[derive(Clone)]
pub(crate) struct EyePrim {
    pub(crate) pos_acc: usize,
    pub(crate) face_skin: bool,
    pub(crate) index_acc: Option<usize>,
}

fn canthus_weights(side: &Side, position: Vec3) -> (f32, f32) {
    let delta = position - side.center;
    let u = delta.x * side.outward.x;
    let v = delta.y;
    let sigma_u = (side.half_w * 0.30).max(0.003);
    let sigma_v = (side.half_h * 0.80).max(0.003);
    let vertical = (-0.5 * (v / sigma_v).powi(2)).exp();
    let inner = (-0.5 * ((u + side.half_w * 0.93) / sigma_u).powi(2)).exp() * vertical;
    let outer = (-0.5 * ((u - side.half_w * 0.93) / sigma_u).powi(2)).exp() * vertical;
    (inner, outer)
}

fn fit_offset(sides: &[Side], position: Vec3) -> Vec3 {
    let mut offset = Vec3::ZERO;
    for side in sides {
        let u = (position.x - side.center.x) * side.outward.x;
        let v = position.y - side.center.y;
        let r = ((u / side.half_w.max(1e-4)).powi(2) + (v / side.half_h.max(1e-4)).powi(2)).sqrt();
        if r >= 1.9 {
            continue;
        }
        let t = ((r - 1.0) / 0.9).clamp(0.0, 1.0);
        let falloff = 1.0 - t * t * (3.0 - 2.0 * t);
        offset.x += side.outward.x * (-(1.0 - EYE_FIT_WIDTH) * u * falloff);
        offset.y += -(1.0 - EYE_FIT_HEIGHT) * v * falloff;
    }
    offset
}

pub(crate) fn gather_eye_prims(file: &mut GlbFile) -> Vec<EyePrim> {
    let material_names: Vec<String> = file
        .json
        .get("materials")
        .and_then(|v| v.as_array())
        .map(|array| {
            array
                .iter()
                .map(|m| {
                    m.get("name")
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    let mut prims = Vec::new();
    let mesh_count = file
        .json
        .get("meshes")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    for mesh in 0..mesh_count {
        let prim_count = file.json["meshes"][mesh]
            .get("primitives")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        for prim in 0..prim_count {
            let json_prim = &file.json["meshes"][mesh]["primitives"][prim];
            let Some(pos_acc) = json_prim["attributes"]["POSITION"].as_u64() else {
                continue;
            };
            let material = json_prim["material"].as_u64().unwrap_or(0) as usize;
            let name = material_names.get(material).cloned().unwrap_or_default();
            if !is_eyelid_material(&name) {
                continue;
            }
            prims.push(EyePrim {
                pos_acc: pos_acc as usize,
                face_skin: is_face_skin_material(&name),
                index_acc: json_prim["indices"].as_u64().map(|v| v as usize),
            });
        }
    }
    prims
}

/// 从脸皮 boundary loop 检出左右眼开口，返回外眼角朝外的 `Side` 列表。
pub(crate) fn detect_eye_sides(file: &mut GlbFile, prims: &[EyePrim]) -> Result<Vec<Side>> {
    let mut face_min = Vec3::splat(f32::INFINITY);
    let mut face_max = Vec3::splat(f32::NEG_INFINITY);
    let mut face_prims: Vec<(usize, Option<usize>)> = Vec::new();
    for prim in prims {
        if !prim.face_skin {
            continue;
        }
        let (comps, data) = file.accessor_f32(prim.pos_acc)?;
        if comps != 3 {
            continue;
        }
        for chunk in data.chunks_exact(3) {
            let p = Vec3::new(chunk[0], chunk[1], chunk[2]);
            face_min = face_min.min(p);
            face_max = face_max.max(p);
        }
        face_prims.push((prim.pos_acc, prim.index_acc));
    }
    if face_prims.is_empty() {
        return Ok(Vec::new());
    }
    let face_mid_x = (face_min.x + face_max.x) * 0.5;
    let face_mid_y = (face_min.y + face_max.y) * 0.5;
    let mut loops: Vec<(Vec3, f32, f32)> = Vec::new();
    for (pos_acc, index_acc) in face_prims {
        let Some(index_acc) = index_acc else {
            continue;
        };
        let (comps, pos) = file.accessor_f32(pos_acc)?;
        if comps != 3 {
            continue;
        }
        let (idx_comps, indices) = file.accessor_u32(index_acc)?;
        if idx_comps != 1 {
            continue;
        }
        let mut edge_count: HashMap<(u32, u32), u32> = HashMap::new();
        for tri in indices.chunks_exact(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]];
            if a == b || b == c || c == a {
                continue;
            }
            for (p, q) in [(a, b), (b, c), (c, a)] {
                let key = (p.min(q), p.max(q));
                *edge_count.entry(key).or_insert(0) += 1;
            }
        }
        let mut adjacency: HashMap<u32, Vec<u32>> = HashMap::new();
        for (&(a, b), &count) in &edge_count {
            if count == 1 {
                adjacency.entry(a).or_default().push(b);
                adjacency.entry(b).or_default().push(a);
            }
        }
        let mut visited: HashSet<u32> = HashSet::new();
        for &start in adjacency.keys() {
            if visited.contains(&start) {
                continue;
            }
            let mut stack = vec![start];
            visited.insert(start);
            let mut points: Vec<Vec3> = Vec::new();
            while let Some(vertex) = stack.pop() {
                if let Some(chunk) = pos.get(vertex as usize * 3..vertex as usize * 3 + 3) {
                    points.push(Vec3::new(chunk[0], chunk[1], chunk[2]));
                }
                if let Some(neighbors) = adjacency.get(&vertex) {
                    for &next in neighbors {
                        if visited.insert(next) {
                            stack.push(next);
                        }
                    }
                }
            }
            if points.len() < 8 || points.len() > 640 {
                continue;
            }
            let mut lo = Vec3::splat(f32::INFINITY);
            let mut hi = Vec3::splat(f32::NEG_INFINITY);
            for point in &points {
                lo = lo.min(*point);
                hi = hi.max(*point);
            }
            let width = hi.x - lo.x;
            let height = hi.y - lo.y;
            let center = (lo + hi) * 0.5;
            if !(0.012..=0.045).contains(&width)
                || !(0.006..=0.030).contains(&height)
                || center.y <= face_mid_y
            {
                continue;
            }
            loops.push((center, width * 0.5, height * 0.5));
        }
    }
    let mut negative: Option<(Vec3, f32, f32)> = None;
    let mut positive: Option<(Vec3, f32, f32)> = None;
    for loop_data in loops {
        if loop_data.0.x < face_mid_x {
            if negative.is_none_or(|(_, w, _)| loop_data.1 > w) {
                negative = Some(loop_data);
            }
        } else if positive.is_none_or(|(_, w, _)| loop_data.1 > w) {
            positive = Some(loop_data);
        }
    }
    let mut sides: Vec<Side> = Vec::new();
    if let Some((center, half_w, half_h)) = negative {
        sides.push(Side {
            center,
            outward: -Vec3::X,
            half_w,
            half_h,
        });
    }
    if let Some((center, half_w, half_h)) = positive {
        sides.push(Side {
            center,
            outward: Vec3::X,
            half_w,
            half_h,
        });
    }
    Ok(sides)
}

pub(crate) fn apply_offsets(
    file: &mut GlbFile,
    prims: &[EyePrim],
    sides: &[Side],
    face_skin_only: bool,
    mut offset_of: impl FnMut(Vec3, &[Side]) -> Vec3,
) -> Result<usize> {
    let mut processed: HashSet<usize> = HashSet::new();
    let mut changed = 0usize;
    for prim in prims {
        if face_skin_only && !prim.face_skin {
            continue;
        }
        if !processed.insert(prim.pos_acc) {
            continue;
        }
        let (comps, mut data) = file.accessor_f32(prim.pos_acc)?;
        if comps != 3 {
            continue;
        }
        let mut touched = false;
        for chunk in data.chunks_exact_mut(3) {
            let position = Vec3::new(chunk[0], chunk[1], chunk[2]);
            let offset = offset_of(position, sides);
            if offset.length_squared() > 1e-14 {
                chunk[0] += offset.x;
                chunk[1] += offset.y;
                chunk[2] += offset.z;
                touched = true;
                changed += 1;
            }
        }
        if touched {
            file.write_accessor_f32(prim.pos_acc, &data)?;
        }
    }
    Ok(changed)
}

/// 对 `file` 里脸皮 / 眼窝 / 睫毛的 POSITION 施加内外眼角位移；返回改动的顶点数。
pub fn apply_canthus_shape(
    file: &mut GlbFile,
    inner_param: f32,
    outer_param: f32,
) -> Result<usize> {
    let inner_delta = (inner_param - 1.0).clamp(-0.155, 0.155);
    let outer_delta = (outer_param - 1.0).clamp(-0.155, 0.155);
    if inner_delta.abs() < 1e-5 && outer_delta.abs() < 1e-5 {
        return Ok(0);
    }
    let prims = gather_eye_prims(file);
    if prims.is_empty() {
        return Ok(0);
    }
    let sides = detect_eye_sides(file, &prims)?;
    if sides.is_empty() {
        return Ok(0);
    }
    apply_offsets(file, &prims, &sides, false, |position, sides| {
        let mut dy = 0.0f32;
        for side in sides {
            let (inner, outer) = canthus_weights(side, position);
            dy += inner_delta * CANTHUS_SCALE * inner + outer_delta * CANTHUS_SCALE * outer;
        }
        Vec3::Y * dy
    })
}

/// 女基座默认眼眶贴合：把眼眶周围脸皮 / 眼窝 / 睫毛朝各自眼中心收一点；
/// 返回改动的顶点数。与预览 `CanthusPose::fit_offset` 同一套剖面。
pub fn apply_eye_fit(file: &mut GlbFile) -> Result<usize> {
    let prims = gather_eye_prims(file);
    if prims.is_empty() {
        return Ok(0);
    }
    let sides = detect_eye_sides(file, &prims)?;
    if sides.is_empty() {
        return Ok(0);
    }
    apply_offsets(file, &prims, &sides, false, |position, sides| {
        fit_offset(sides, position)
    })
}

/// 眼裂开口实测/调整报告（[`expand_eye_opening`] 用）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EyeOpeningReport {
    pub changed: usize,
    pub width_before: f32,
    pub height_before: f32,
    pub width_after: f32,
    pub height_after: f32,
    pub scale_x: f32,
    pub scale_y: f32,
}

/// 把眼裂开口放大到至少 `target_width × target_height`（米），只放大不缩小。
///
/// 女性基座（Tifa）原始睑裂约 23.5 × 9.9 mm，却配 37 mm 直径的大眼球；如果资产
/// 里再被 `apply_eye_fit` 收过一轮（21.7 × 9.3 mm），虹膜几乎铺满开口，眼睛会变
/// 成两条黑缝。这里按与 `fit_offset` 同一套径向剖面把眼眶周围脸皮 / 眼窝 / 睫毛
/// 朝外推，让 `2·half_w × 2·half_h` 达到目标值；已达到或超过目标时不做任何改动，
/// 因此重复调用是幂等的。
pub fn expand_eye_opening(
    file: &mut GlbFile,
    target_width: f32,
    target_height: f32,
) -> Result<EyeOpeningReport> {
    let prims = gather_eye_prims(file);
    if prims.is_empty() {
        return Ok(EyeOpeningReport::default());
    }
    let sides = detect_eye_sides(file, &prims)?;
    if sides.is_empty() {
        return Ok(EyeOpeningReport::default());
    }
    let count = sides.len() as f32;
    let avg_hw = sides.iter().map(|s| s.half_w).sum::<f32>() / count;
    let avg_hh = sides.iter().map(|s| s.half_h).sum::<f32>() / count;
    if avg_hw <= 1e-4 || avg_hh <= 1e-4 {
        return Ok(EyeOpeningReport::default());
    }
    let kx = (target_width * 0.5 / avg_hw).clamp(1.0, 1.6);
    let ky = (target_height * 0.5 / avg_hh).clamp(1.0, 2.0);
    let mut report = EyeOpeningReport {
        changed: 0,
        width_before: avg_hw * 2.0,
        height_before: avg_hh * 2.0,
        width_after: avg_hw * 2.0 * kx,
        height_after: avg_hh * 2.0 * ky,
        scale_x: kx,
        scale_y: ky,
    };
    if kx <= 1.005 && ky <= 1.005 {
        report.width_after = report.width_before;
        report.height_after = report.height_before;
        report.scale_x = 1.0;
        report.scale_y = 1.0;
        return Ok(report);
    }
    report.changed = apply_offsets(file, &prims, &sides, false, |position, sides| {
        let mut offset = Vec3::ZERO;
        for side in sides {
            let u = (position.x - side.center.x) * side.outward.x;
            let v = position.y - side.center.y;
            let r =
                ((u / side.half_w.max(1e-4)).powi(2) + (v / side.half_h.max(1e-4)).powi(2)).sqrt();
            if r >= 1.9 {
                continue;
            }
            let t = ((r - 1.0) / 0.9).clamp(0.0, 1.0);
            let falloff = 1.0 - t * t * (3.0 - 2.0 * t);
            offset.x += side.outward.x * ((kx - 1.0) * u * falloff);
            offset.y += (ky - 1.0) * v * falloff;
        }
        offset
    })?;
    Ok(report)
}
