//! 眼睑弧度权重塑形：把上/下睑弧度做成真正的「弧线弯曲」，而不是整片眼睑平移。
//!
//! 之前只把脸皮上已有的 `face_lid_upper_*` / `face_lid_lower_*` 权重整体放大，结果
//! 睑骨一平移，从内眼角到外眼角整片眼睑皮肤一起上下走，看起来像「改眼裂高度」而不是
//! 「改眼睑弧度」；女基座下睑权重又很弱，弧心还会落在脸颊上。
//!
//! 这里从**脸皮网格的睑裂开口边界环**直接量出真实眼球开口：
//! 1. 脸皮 section 中只出现一次的无向边就是开口边界；取左右眼各自那条
//!    x/y 方向宽度 15–40mm、高度 6–28mm 的闭合环；
//! 2. 环的包围盒中心 = 眼球开口中心，上/下边界 = 上/下睑缘中心，半宽/半高 = 睑裂尺寸；
//! 3. 横向用中间高、两端趋零的窗 `(1 - (u/half_u)^2)^2`，纵向用中心高斯窗，只让睑缘
//!    **中段**挂上眼睑骨权重，内/外眼角留在 `face_eye` 与周围皮肤上。
//!
//! 这样再平移睑骨时：中段拱起/压低、两端固定，睑缘弧线才真正变弯；上下睑各自独立。
//! 只处理脸皮 / 眼窝 / 睫毛 section，不碰头发、衣服、身体或眼球。

use std::collections::HashMap;

use glam::Vec3;
use nh_mesh::{SkeletalMesh, SkinWeights};
use nh_skeleton::Skeleton;

/// 权重塑形回执。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LidWeightReport {
    /// 实际被重写眼睑权重的顶点数。
    pub adjusted: usize,
    /// 参与判定的面部候选顶点数。
    pub candidates: usize,
}

impl LidWeightReport {
    pub fn summary(&self) -> String {
        format!(
            "眼睑弧度权重塑形：{}/{} 顶点",
            self.adjusted, self.candidates
        )
    }
}

fn is_lid_name(name: &str) -> bool {
    matches!(
        name,
        "face_lid_upper_l" | "face_lid_upper_r" | "face_lid_lower_l" | "face_lid_lower_r"
    )
}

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

fn eligible_material(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    is_face_skin_material(name)
        || lower.contains("lash")
        || (lower.contains("eyesocket") && !lower.contains("lash"))
}

#[derive(Clone, Copy)]
struct LidArc {
    center_v: f32,
    half_u: f32,
    sigma_v: f32,
}

impl LidArc {
    fn mask(self, u: f32, v: f32) -> f32 {
        let du = u / self.half_u.max(1e-4);
        if du.abs() >= 1.0 {
            return 0.0;
        }
        let lateral = (1.0 - du * du).powi(2);
        let dv = (v - self.center_v) / self.sigma_v.max(1e-4);
        lateral * (-0.5 * dv * dv).exp()
    }
}

#[derive(Clone, Copy)]
struct EyeSide {
    eye_bone: u16,
    eye_center: Vec3,
    outward: Vec3,
    upper: u16,
    lower: u16,
    upper_arc: LidArc,
    lower_arc: LidArc,
}

/// 从脸皮睑裂开口边界环量出一侧眼睛的弧心/弧宽；失败返回 None 走骨位回退。
fn eye_opening_loop(
    mesh: &SkeletalMesh,
    face_section_indices: &[u32],
    eye_bone: Vec3,
    center_x: Vec3,
) -> Option<(Vec3, f32, f32, f32)> {
    let vertices = &mesh.lod0().vertices;
    if face_section_indices.is_empty() {
        return None;
    }
    let mut edge_count: HashMap<(u32, u32), u32> = HashMap::new();
    for tri in face_section_indices.chunks_exact(3) {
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
    if adjacency.is_empty() {
        return None;
    }
    let mut visited: HashMap<u32, bool> = HashMap::with_capacity(adjacency.len());
    let mut best: Option<(f32, Vec3, f32, f32)> = None;
    for &start in adjacency.keys() {
        if visited.get(&start).copied().unwrap_or(false) {
            continue;
        }
        let mut stack = vec![start];
        visited.insert(start, true);
        let mut positions: Vec<Vec3> = Vec::new();
        while let Some(vertex) = stack.pop() {
            let Some(position) = vertices.get(vertex as usize).map(|v| v.position) else {
                continue;
            };
            positions.push(position);
            if let Some(neighbors) = adjacency.get(&vertex) {
                for &next in neighbors {
                    if !visited.get(&next).copied().unwrap_or(false) {
                        visited.insert(next, true);
                        stack.push(next);
                    }
                }
            }
        }
        if positions.len() < 8 || positions.len() > 160 {
            continue;
        }
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for position in &positions {
            lo = lo.min(*position);
            hi = hi.max(*position);
        }
        let width = hi.x - lo.x;
        let height = hi.y - lo.y;
        if !(0.015..=0.042).contains(&width) || !(0.006..=0.030).contains(&height) {
            continue;
        }
        let center = (lo + hi) * 0.5;
        // 只按 x/y 靠得近选（女基座 face_eye 骨 z 偏前，不能比 z）。
        let distance = (center.x - eye_bone.x).powi(2) + (center.y - eye_bone.y).powi(2);
        if (center.x - eye_bone.x).abs() > 0.035 || (center.y - eye_bone.y).abs() > 0.035 {
            continue;
        }
        let _ = center_x;
        if best.is_none_or(|(current, ..)| distance < current) {
            best = Some((distance, center, width, height));
        }
    }
    let (_, center, width, height) = best?;
    Some((center, width * 0.5, height * 0.5, height))
}

/// 按睑裂边界环重新塑形 `mesh` 中脸皮 / 眼窝 / 睫毛顶点的上下睑骨权重。
pub fn strengthen_lid_weights(mesh: &mut SkeletalMesh, skeleton: &Skeleton) -> LidWeightReport {
    let (Some(eye_l), Some(eye_r)) = (skeleton.find("face_eye_l"), skeleton.find("face_eye_r"))
    else {
        return LidWeightReport::default();
    };
    let bone_l = skeleton.rest_global_of(eye_l).translation;
    let bone_r = skeleton.rest_global_of(eye_r).translation;
    let right = (bone_l - bone_r).try_normalize().unwrap_or(Vec3::X);
    let up = (Vec3::Y - right * Vec3::Y.dot(right))
        .try_normalize()
        .unwrap_or(Vec3::Y);
    let midpoint = (bone_l + bone_r) * 0.5;

    let vertex_count = mesh.lod0().vertices.len();
    let mut eligible = vec![false; vertex_count];
    let mut skin = vec![false; vertex_count];
    let mut face_section_indices: Vec<u32> = Vec::new();
    for section in &mesh.lod0().sections {
        let Some(material) = mesh.materials.get(section.material as usize) else {
            continue;
        };
        if !eligible_material(&material.name) {
            continue;
        }
        if is_face_skin_material(&material.name) {
            face_section_indices.extend_from_slice(&section.indices);
        }
        let is_skin = !material.name.to_ascii_lowercase().contains("lash");
        for &index in &section.indices {
            if let Some(cell) = eligible.get_mut(index as usize) {
                *cell = true;
            }
            if is_skin {
                if let Some(cell) = skin.get_mut(index as usize) {
                    *cell = true;
                }
            }
        }
    }

    let mut side_list: Vec<EyeSide> = Vec::with_capacity(2);
    for (upper_name, lower_name, eye_bone, bone_pos, approx_side) in [
        (
            "face_lid_upper_l",
            "face_lid_lower_l",
            eye_l,
            bone_l,
            1.0f32,
        ),
        (
            "face_lid_upper_r",
            "face_lid_lower_r",
            eye_r,
            bone_r,
            -1.0f32,
        ),
    ] {
        let (Some(upper), Some(lower)) = (skeleton.find(upper_name), skeleton.find(lower_name))
        else {
            return LidWeightReport::default();
        };
        let loop_data = eye_opening_loop(mesh, &face_section_indices, bone_pos, midpoint);
        let (eye_center, half_u, half_h, outward) = match loop_data {
            Some((center, half_u, half_h, _height)) => {
                let side_dir = if (center - midpoint).dot(right) >= 0.0 {
                    right
                } else {
                    -right
                };
                (center, half_u, half_h, side_dir)
            }
            None => (bone_pos, 0.013, 0.007, right * approx_side),
        };
        let sigma_v = (half_h * 0.56).clamp(0.003, 0.005);
        side_list.push(EyeSide {
            eye_bone,
            eye_center,
            outward,
            upper,
            lower,
            upper_arc: LidArc {
                center_v: half_h * 0.94,
                half_u: half_u * 0.97,
                sigma_v,
            },
            lower_arc: LidArc {
                center_v: -half_h * 0.94,
                half_u: half_u * 0.97,
                sigma_v,
            },
        });
    }
    let Ok(sides) = <[EyeSide; 2]>::try_from(side_list) else {
        return LidWeightReport::default();
    };

    // 用弧形窗重写候选顶点权重：中段跟睑骨、两端留在脸皮/face_eye 上。
    let mut report = LidWeightReport::default();
    let bones = skeleton.bones();
    let lod = mesh.lod0_mut();
    for (vi, weight) in lod.weights.iter_mut().enumerate() {
        if !eligible.get(vi).copied().unwrap_or(false) {
            continue;
        }
        report.candidates += 1;
        let Some(position) = lod.vertices.get(vi).map(|v| v.position) else {
            continue;
        };
        let side_index = sides
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                let da = (position - a.eye_center).dot(right).abs();
                let db = (position - b.eye_center).dot(right).abs();
                da.total_cmp(&db)
            })
            .map(|(index, _)| index)
            .unwrap_or(0);
        let side = sides[side_index];
        let delta = position - side.eye_center;
        let u = delta.dot(side.outward);
        let v = delta.dot(up);
        let mut upper = 0.94 * side.upper_arc.mask(u, v);
        let mut lower = 0.94 * side.lower_arc.mask(u, v);
        let total = upper + lower;
        if total > 0.94 {
            let scale = 0.94 / total;
            upper *= scale;
            lower *= scale;
        }
        let total_lid = upper + lower;
        let had_lid = weight.iter().any(|influence| {
            influence.weight > 1e-4
                && bones
                    .get(influence.bone as usize)
                    .is_some_and(|bone| is_lid_name(&bone.name))
        });
        if total_lid < 1e-4 && !had_lid {
            continue;
        }
        let mut others: Vec<(u16, f32)> = Vec::new();
        let mut other_sum = 0.0f32;
        for influence in weight.iter() {
            if influence.weight <= 1e-5 {
                continue;
            }
            let Some(bone) = bones.get(influence.bone as usize) else {
                continue;
            };
            if is_lid_name(&bone.name)
                || influence.bone == sides[0].upper
                || influence.bone == sides[0].lower
                || influence.bone == sides[1].upper
                || influence.bone == sides[1].lower
            {
                continue;
            }
            others.push((influence.bone, influence.weight));
            other_sum += influence.weight;
        }
        let remainder = 1.0 - total_lid;
        let mut next: Vec<(u16, f32)> = Vec::with_capacity(others.len() + 2);
        if other_sum > 1e-6 {
            for (bone, w) in others {
                let scaled = w / other_sum * remainder;
                if scaled > 1e-5 {
                    next.push((bone, scaled));
                }
            }
        } else if remainder > 1e-5 {
            // 纯睫毛等没有其它面骨可承接：剩余权重挂到同一侧 face_eye 上，眼角才固定。
            next.push((side.eye_bone, remainder));
        }
        if upper > 1e-4 {
            next.push((side.upper, upper));
        }
        if lower > 1e-4 {
            next.push((side.lower, lower));
        }
        *weight = SkinWeights::from_pairs(&next);
        report.adjusted += 1;
    }
    report
}
