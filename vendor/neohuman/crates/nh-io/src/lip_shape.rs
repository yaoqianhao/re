//! 导出侧的唇形细化顶点位移（唇峰 / 上唇弧度 / 下唇弧度 / 唇前突）。
//!
//! 与 `nh-face::lip_shape` 同一套几何口径：从脸皮 primitive 的 POSITION/indices
//! 重新检出嘴裂开口边界环，按中心/半宽/上下内缘构造唇区权重与偶对称剖面，
//! 把位移直接写进脸皮 POSITION。放在 `apply_face_shape` 之后执行。

use std::collections::{HashMap, HashSet};

use glam::Vec3;
use nh_core::Result;

use crate::glb::GlbFile;

const LIP_CUPID_SCALE: f32 = 0.009;
const LIP_ARC_SCALE: f32 = 0.007;
const LIP_POUT_SCALE: f32 = 0.010;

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

#[derive(Clone, Copy)]
struct LipRegion {
    center: Vec3,
    half_w: f32,
    top_v: f32,
    bottom_v: f32,
    h_up: f32,
    h_low: f32,
}

fn lip_region_weights(region: &LipRegion, position: Vec3) -> (f32, f32, f32, f32) {
    let delta = position - region.center;
    let u = delta.x;
    let v = delta.y;
    let depth = delta.z;
    if depth < -0.035 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let x = u.abs() / region.half_w.max(1e-4);
    let lateral = (1.0 - (x / 1.02).powi(2)).clamp(0.0, 1.0).powf(0.75);
    let lateral_pout = (1.0 - (x / 1.10).powi(2)).clamp(0.0, 1.0).powf(0.80);
    let upper = if v >= region.top_v - 0.0008 {
        (1.0 - (v - region.top_v) / region.h_up)
            .clamp(0.0, 1.0)
            .powf(0.55)
    } else {
        0.0
    };
    let lower = if v <= region.bottom_v + 0.0008 {
        (1.0 - (region.bottom_v - v) / region.h_low)
            .clamp(0.0, 1.0)
            .powf(0.55)
    } else {
        0.0
    };
    (upper, lower, lateral, lateral_pout)
}

fn lip_offset(
    region: &LipRegion,
    position: Vec3,
    cupid: f32,
    uarc: f32,
    larc: f32,
    pout: f32,
) -> Vec3 {
    let (upper, lower, lateral, lateral_pout) = lip_region_weights(region, position);
    if upper <= 0.0 && lower <= 0.0 {
        return Vec3::ZERO;
    }
    let u = position.x - region.center.x;
    let x = (u.abs() / region.half_w.max(1e-4)).clamp(0.0, 1.6);
    let peak = (-0.5 * ((x - 0.37) / 0.20).powi(2)).exp();
    let dip = (-0.5 * (x / 0.17).powi(2)).exp();
    let cupid_profile = peak - 0.45 * dip;
    let bell = (1.0 - (x / 1.0).min(1.0).powi(2))
        .clamp(0.0, 1.0)
        .powf(1.10);
    let mut dy = 0.0f32;
    dy += cupid * LIP_CUPID_SCALE * upper * lateral * cupid_profile;
    dy += uarc * LIP_ARC_SCALE * upper * lateral * bell;
    dy -= larc * LIP_ARC_SCALE * lower * lateral * bell;
    let dz = pout * LIP_POUT_SCALE * (upper + lower).clamp(0.0, 1.0) * lateral_pout;
    Vec3::new(0.0, dy, dz)
}

fn detect_lip_region(
    file: &mut GlbFile,
    face_pos_accs: &[usize],
    face_idx_accs: &[(usize, usize)],
) -> Option<LipRegion> {
    let mut lo_all = Vec3::splat(f32::INFINITY);
    let mut hi_all = Vec3::splat(f32::NEG_INFINITY);
    for &index in face_pos_accs {
        let (comps, data) = file.accessor_f32(index).ok()?;
        if comps != 3 {
            continue;
        }
        for chunk in data.chunks_exact(3) {
            let p = Vec3::new(chunk[0], chunk[1], chunk[2]);
            lo_all = lo_all.min(p);
            hi_all = hi_all.max(p);
        }
    }
    let mid_x = (lo_all.x + hi_all.x) * 0.5;
    let mid_y = (lo_all.y + hi_all.y) * 0.5;
    let mut best: Option<(f32, LipRegion)> = None;
    let mut visited_indices: HashSet<(usize, usize)> = HashSet::new();
    for &(pos_acc, idx_acc) in face_idx_accs {
        if !visited_indices.insert((pos_acc, idx_acc)) {
            continue;
        }
        let (comps, pos) = file.accessor_f32(pos_acc).ok()?;
        if comps != 3 {
            continue;
        }
        let (idx_comps, indices) = file.accessor_u32(idx_acc).ok()?;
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
            // 男基座嘴裂环是 136 点：上限须覆盖它，否则唇形程序化位移在男基座上整段失效。
            if points.len() < 12 || points.len() > 256 {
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
            let center_x = (lo.x + hi.x) * 0.5;
            let center_y = (lo.y + hi.y) * 0.5;
            if !(0.030..=0.075).contains(&width)
                || !(0.002..=0.035).contains(&height)
                || (center_x - mid_x).abs() > 0.012
                || center_y > mid_y
            {
                continue;
            }
            if best.as_ref().is_none_or(|(current, _)| width > *current) {
                let half_w = (width * 0.5).clamp(0.016, 0.040);
                let h_up = (half_w * 2.0 * 0.17).clamp(0.0065, 0.0105);
                let h_low = (half_w * 2.0 * 0.21).clamp(0.0080, 0.0125);
                best = Some((
                    width,
                    LipRegion {
                        center: Vec3::new(center_x, center_y, (lo.z + hi.z) * 0.5),
                        half_w,
                        top_v: hi.y - center_y,
                        bottom_v: lo.y - center_y,
                        h_up,
                        h_low,
                    },
                ));
            }
        }
    }
    best.map(|(_, region)| region)
}

/// 对 `file` 的脸皮 POSITION 施加唇峰/上唇弧/下唇弧/唇前突位移；返回改动的顶点数。
pub fn apply_lip_shape(
    file: &mut GlbFile,
    cupid_bow: f32,
    upper_arc: f32,
    lower_arc: f32,
    pout: f32,
) -> Result<usize> {
    let cupid = (cupid_bow - 1.0).clamp(-0.21, 0.21);
    let uarc = (upper_arc - 1.0).clamp(-0.21, 0.21);
    let larc = (lower_arc - 1.0).clamp(-0.21, 0.21);
    let pout = (pout - 1.0).clamp(-0.21, 0.21);
    if cupid.abs() < 1e-5 && uarc.abs() < 1e-5 && larc.abs() < 1e-5 && pout.abs() < 1e-5 {
        return Ok(0);
    }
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
    let mut face_pos_accs: Vec<usize> = Vec::new();
    let mut face_idx_accs: Vec<(usize, usize)> = Vec::new();
    let mut prim_pos: Vec<usize> = Vec::new();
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
            if !is_face_skin_material(&name) {
                continue;
            }
            let pos_acc = pos_acc as usize;
            prim_pos.push(pos_acc);
            face_pos_accs.push(pos_acc);
            if let Some(index_acc) = json_prim["indices"].as_u64() {
                face_idx_accs.push((pos_acc, index_acc as usize));
            }
        }
    }
    if face_pos_accs.is_empty() {
        return Ok(0);
    }
    let Some(region) = detect_lip_region(file, &face_pos_accs, &face_idx_accs) else {
        return Ok(0);
    };
    let mut processed: HashSet<usize> = HashSet::new();
    let mut changed = 0usize;
    for pos_acc in prim_pos {
        if !processed.insert(pos_acc) {
            continue;
        }
        let (comps, mut data) = file.accessor_f32(pos_acc)?;
        if comps != 3 {
            continue;
        }
        let mut touched = false;
        for chunk in data.chunks_exact_mut(3) {
            let position = Vec3::new(chunk[0], chunk[1], chunk[2]);
            let offset = lip_offset(&region, position, cupid, uarc, larc, pout);
            if offset.length_squared() > 1e-14 {
                chunk[0] += offset.x;
                chunk[1] += offset.y;
                chunk[2] += offset.z;
                touched = true;
                changed += 1;
            }
        }
        if touched {
            file.write_accessor_f32(pos_acc, &data)?;
        }
    }
    Ok(changed)
}
