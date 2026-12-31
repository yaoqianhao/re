//! 嘴唇权重重塑：让唇部页九根形状轴在男女基座上都按解剖分区生效。
//!
//! 之前女基座 `flat_Tifa Face` 的唇部权重是从捐赠侧最近点迁移来的：下唇只有
//! 10–11 个顶点、总权重 2–3，上唇左右也不对称；男基座上唇同样很弱。结果上唇厚、
//! 下唇厚、唇峰、上下唇弧度在男女基座上一边动一边不动甚至反向。
//!
//! 这里从脸皮网格的**嘴部开口边界环**量出嘴中心与嘴宽，按解剖学重新分配六根
//! `face_lip_*` 骨的权重：
//! - 上/下唇中段（`face_lip_upper_l/r`、`face_lip_lower_l/r`）：嘴线处权重最高，
//!   向外缘（唇红外缘）平滑衰减；左右以中线 6mm 过渡带平滑分给左右骨；
//! - 嘴角（`face_lip_corner_l/r`）：在左右嘴角外侧各自一个椭圆 Gaussian 窗；
//! - 不属于唇部区域的皮肤不挂任何唇骨权重，旧权重里的串位一并清掉；
//!   非脸皮图元落在嘴部窗口外却挂着唇骨权重（旧包串位到身体/脖子）也一并剥离。
//!
//! 只重分脸皮 section 的权重，不重分牙齿、口腔、眼球、睫毛或头发的权重。

use std::collections::HashMap;

use glam::Vec3;
use nh_mesh::{SkeletalMesh, SkinWeights};
use nh_skeleton::{Bone, Skeleton};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LipReshapeReport {
    pub adjusted: usize,
    pub candidates: usize,
}

impl LipReshapeReport {
    pub fn summary(&self) -> String {
        format!("嘴唇权重重塑：{}/{} 顶点", self.adjusted, self.candidates)
    }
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

fn is_lip_name(name: &str) -> bool {
    matches!(
        name,
        "face_lip_upper_l"
            | "face_lip_upper_r"
            | "face_lip_lower_l"
            | "face_lip_lower_r"
            | "face_lip_corner_l"
            | "face_lip_corner_r"
    )
}

/// 去掉顶点上的六根唇骨权重，其余骨骼权重按原比例归一。
fn strip_lip_weights(
    weight: &mut SkinWeights,
    lip_bones: &[u16; 6],
    bones_all: &[Bone],
    jaw_fallback: Option<u16>,
) {
    let mut others: Vec<(u16, f32)> = Vec::new();
    let mut other_sum = 0.0f32;
    for influence in weight.iter() {
        if influence.weight <= 1e-5 {
            continue;
        }
        let Some(bone) = bones_all.get(influence.bone as usize) else {
            continue;
        };
        if is_lip_name(&bone.name) || lip_bones.contains(&influence.bone) {
            continue;
        }
        others.push((influence.bone, influence.weight));
        other_sum += influence.weight;
    }
    let mut next: Vec<(u16, f32)> = Vec::with_capacity(others.len() + 1);
    if other_sum > 1e-6 {
        for (bone, w) in others {
            let scaled = w / other_sum;
            if scaled > 1e-5 {
                next.push((bone, scaled));
            }
        }
    } else if let Some(jaw) = jaw_fallback {
        next.push((jaw, 1.0));
    }
    *weight = SkinWeights::from_pairs(&next);
}

/// 返回嘴部开口边界环的 `(中心 x, 上唇内缘 y, 下唇内缘 y, 半宽, 中心 z)`。
pub(crate) fn mouth_opening_loop(
    mesh: &SkeletalMesh,
    face_indices: &[u32],
    midline_x: f32,
    eye_y: f32,
) -> Option<(f32, f32, f32, f32, f32)> {
    let vertices = &mesh.lod0().vertices;
    let mut edge_count: HashMap<(u32, u32), u32> = HashMap::new();
    for tri in face_indices.chunks_exact(3) {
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
    let mut visited: HashMap<u32, bool> = HashMap::with_capacity(adjacency.len());
    let mut best: Option<(f32, f32, f32, f32, f32, f32)> = None;
    for &start in adjacency.keys() {
        if visited.get(&start).copied().unwrap_or(false) {
            continue;
        }
        let mut stack = vec![start];
        visited.insert(start, true);
        let mut positions: Vec<Vec3> = Vec::new();
        while let Some(vertex) = stack.pop() {
            if let Some(position) = vertices.get(vertex as usize).map(|v| v.position) {
                positions.push(position);
            }
            if let Some(neighbors) = adjacency.get(&vertex) {
                for &next in neighbors {
                    if !visited.get(&next).copied().unwrap_or(false) {
                        visited.insert(next, true);
                        stack.push(next);
                    }
                }
            }
        }
        // 男基座嘴裂环实测 136 点（女基座 34 点）：原 96 点上限会把男基座整段拒掉，
        // 退化到用唇角骨定中心；而男基座六根唇骨本身就偏在下方，权重于是整块落到
        // 下巴。放到 256 点同时兼容男女基座。
        if positions.len() < 12 || positions.len() > 256 {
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
        let center_x = (lo.x + hi.x) * 0.5;
        let center_y = (lo.y + hi.y) * 0.5;
        if !(0.030..=0.075).contains(&width)
            || !(0.002..=0.035).contains(&height)
            || (center_x - midline_x).abs() > 0.012
            || center_y > eye_y - 0.025
        {
            continue;
        }
        // 优先选宽度最大的环（嘴裂比鼻孔/唇珠等小环大得多）。
        if best.is_none_or(|(current_width, ..)| width > current_width) {
            best = Some((
                width,
                center_x,
                hi.y,
                lo.y,
                width * 0.5,
                (lo.z + hi.z) * 0.5,
            ));
        }
        let _ = center_y;
    }
    best.map(|(_, cx, top_y, bottom_y, half_w, cz)| (cx, top_y, bottom_y, half_w, cz))
}

/// 重塑 `mesh` 中脸皮顶点的六根唇骨权重。
pub fn reshape_lip_weights(mesh: &mut SkeletalMesh, skeleton: &Skeleton) -> LipReshapeReport {
    let bone_names = [
        "face_lip_upper_l",
        "face_lip_upper_r",
        "face_lip_lower_l",
        "face_lip_lower_r",
        "face_lip_corner_l",
        "face_lip_corner_r",
    ];
    let mut bones = [0u16; 6];
    for (slot, name) in bone_names.iter().enumerate() {
        let Some(index) = skeleton.find(name) else {
            return LipReshapeReport::default();
        };
        bones[slot] = index;
    }
    let [upper_l, upper_r, lower_l, lower_r, corner_l, corner_r] = bones;
    // 左右骨在网格 X 轴上的实际位置（女基座 Tifa 与男基座左右方向相反，不能写死符号）。
    let upper_l_x = skeleton.rest_global_of(upper_l).translation.x;
    let upper_r_x = skeleton.rest_global_of(upper_r).translation.x;
    let left_is_negative_x = upper_l_x <= upper_r_x;

    let eye_l = skeleton.find("face_eye_l");
    let eye_r = skeleton.find("face_eye_r");
    let (midline_x, eye_y) = match (eye_l, eye_r) {
        (Some(l), Some(r)) => {
            let l = skeleton.rest_global_of(l).translation;
            let r = skeleton.rest_global_of(r).translation;
            ((l.x + r.x) * 0.5, (l.y + r.y) * 0.5)
        }
        _ => (0.0, f32::INFINITY),
    };

    let vertex_count = mesh.lod0().vertices.len();
    let mut face_skin = vec![false; vertex_count];
    let mut face_indices: Vec<u32> = Vec::new();
    for section in &mesh.lod0().sections {
        let Some(material) = mesh.materials.get(section.material as usize) else {
            continue;
        };
        if !is_face_skin_material(&material.name) {
            continue;
        }
        face_indices.extend_from_slice(&section.indices);
        for &index in &section.indices {
            if let Some(cell) = face_skin.get_mut(index as usize) {
                *cell = true;
            }
        }
    }
    if face_indices.is_empty() {
        return LipReshapeReport::default();
    }
    let loop_data = mouth_opening_loop(mesh, &face_indices, midline_x, eye_y);
    let (center_x, center_y, top_v, bottom_v, half_w, center_z) = match loop_data {
        Some((cx, top_y, bottom_y, half_w, cz)) => {
            let cy = (top_y + bottom_y) * 0.5;
            (cx, cy, top_y - cy, bottom_y - cy, half_w, cz)
        }
        None => {
            // 回退：用左右嘴角骨中点作为嘴中心，宽度按 46mm 标准嘴宽。
            let l = skeleton.rest_global_of(corner_l).translation;
            let r = skeleton.rest_global_of(corner_r).translation;
            (
                (l.x + r.x) * 0.5,
                (l.y + r.y) * 0.5,
                0.001,
                -0.001,
                0.023,
                l.z,
            )
        }
    };
    let half_w = half_w.clamp(0.016, 0.040);
    let h_up = (half_w * 2.0 * 0.17).clamp(0.0065, 0.0105);
    let h_low = (half_w * 2.0 * 0.21).clamp(0.0080, 0.0125);

    let jaw_fallback = skeleton.find("face_jaw");
    let bones_all = skeleton.bones();
    let mut report = LipReshapeReport::default();
    let lod = mesh.lod0_mut();
    for (vi, weight) in lod.weights.iter_mut().enumerate() {
        let is_face = face_skin.get(vi).copied().unwrap_or(false);
        let had_lip = weight.iter().any(|influence| {
            influence.weight > 1e-4
                && bones_all
                    .get(influence.bone as usize)
                    .is_some_and(|bone| is_lip_name(&bone.name))
        });
        if !is_face {
            // 旧打包把唇骨权重串位到身体/脖子等非脸皮图元（男基座 lambert14 有 88 个
            // 顶点落在嘴部窗口外、y≈1.49..1.60）；不清理的话拖唇形轴会连胸颈一起动。
            // 嘴部窗口内的口腔/牙齿图元保留原权重（跟随嘴唇是既有行为）。
            if !had_lip {
                continue;
            }
            let Some(position) = lod.vertices.get(vi).map(|v| v.position) else {
                continue;
            };
            // 用比脸皮更宽的嘴部窗口：口腔深处/牙齿等近邻图元的原权重保留不动，
            // 只剥离明显不在嘴部（身体/脖子）的串位权重。
            let u = position.x - center_x;
            let v = position.y - center_y;
            let near_mouth = position.z >= center_z - 0.080
                && u.abs() <= half_w * 2.5
                && v >= bottom_v - 0.020
                && v <= top_v + 0.020;
            if near_mouth {
                continue;
            }
            strip_lip_weights(weight, &bones, bones_all, jaw_fallback);
            report.adjusted += 1;
            continue;
        }
        let Some(position) = lod.vertices.get(vi).map(|v| v.position) else {
            continue;
        };
        let u = position.x - center_x;
        let v = position.y - center_y;
        // 只看嘴部前方的脸皮，避免后脑/下颌背面同 x/y 的顶点被误加权。
        if position.z < center_z - 0.030
            || u.abs() > half_w * 1.35
            || v < bottom_v - h_low * 1.45
            || v > top_v + h_up * 1.45
        {
            // 仍清掉可能串位到这里的旧唇骨权重，交给其它面骨承接
            if !had_lip {
                continue;
            }
        }
        report.candidates += 1;
        let lateral_width = half_w * 1.02;
        let lateral = if u.abs() < lateral_width {
            (1.0 - (u / lateral_width).powi(2))
                .clamp(0.0, 1.0)
                .powf(1.2)
        } else {
            0.0
        };
        // 睑裂一样，嘴裂边界环的上/下缘才是上/下唇皮肤的内缘：男基座微张嘴时
        // 二者相距十几毫米，不能拿环中心当唇线（否则唇骨只挂到空洞里的零个顶点）。
        let vertical_up = if v >= top_v - 0.0008 {
            (1.0 - (v - top_v) / h_up).clamp(0.0, 1.0).powf(0.55)
        } else {
            0.0
        };
        let vertical_low = if v <= bottom_v + 0.0008 {
            (1.0 - (bottom_v - v) / h_low).clamp(0.0, 1.0).powf(0.55)
        } else {
            0.0
        };
        let upper_mask = lateral * vertical_up;
        let lower_mask = lateral * vertical_low;
        // 中线左右平滑过渡（±3mm）；再按骨骼实际所在 X 方向分配给 `_l` / `_r`。
        let t = ((0.003 - u) / 0.006).clamp(0.0, 1.0);
        let negative_x_share = t * t * (3.0 - 2.0 * t);
        let positive_x_share = 1.0 - negative_x_share;
        let bone_l_share = if left_is_negative_x {
            negative_x_share
        } else {
            positive_x_share
        };
        let bone_r_share = 1.0 - bone_l_share;

        // 嘴角椭圆窗
        let corner_du = (u.abs() - half_w * 0.96) / (half_w * 0.24);
        let corner_dv = v / (h_low * 0.62);
        let corner_mask = (-0.5 * (corner_du * corner_du + corner_dv * corner_dv)).exp();
        let corner_w = 0.92 * corner_mask;
        let u_is_left_side = if left_is_negative_x { u < 0.0 } else { u > 0.0 };
        let up_total = 0.92 * upper_mask;
        let low_total = 0.92 * lower_mask;
        let mut upper_l_w = up_total * bone_l_share;
        let mut upper_r_w = up_total * bone_r_share;
        let mut lower_l_w = low_total * bone_l_share;
        let mut lower_r_w = low_total * bone_r_share;
        let mut corner_l_w = if u_is_left_side { corner_w } else { 0.0 };
        let mut corner_r_w = if u_is_left_side { 0.0 } else { corner_w };
        let raw_total = upper_l_w + upper_r_w + lower_l_w + lower_r_w + corner_l_w + corner_r_w;
        if raw_total > 0.94 && raw_total > 1e-6 {
            let scale = 0.94 / raw_total;
            upper_l_w *= scale;
            upper_r_w *= scale;
            lower_l_w *= scale;
            lower_r_w *= scale;
            corner_l_w *= scale;
            corner_r_w *= scale;
        }
        let total_lip = (raw_total).min(0.94);
        if total_lip < 1e-4 && !had_lip {
            continue;
        }
        let mut others: Vec<(u16, f32)> = Vec::new();
        let mut other_sum = 0.0f32;
        for influence in weight.iter() {
            if influence.weight <= 1e-5 {
                continue;
            }
            let Some(bone) = bones_all.get(influence.bone as usize) else {
                continue;
            };
            if is_lip_name(&bone.name) || bones.contains(&influence.bone) {
                continue;
            }
            others.push((influence.bone, influence.weight));
            other_sum += influence.weight;
        }
        let remainder = 1.0 - total_lip;
        let mut next: Vec<(u16, f32)> = Vec::with_capacity(others.len() + 6);
        if other_sum > 1e-6 {
            for (bone, w) in others {
                let scaled = w / other_sum * remainder;
                if scaled > 1e-5 {
                    next.push((bone, scaled));
                }
            }
        } else if remainder > 1e-5 {
            if let Some(jaw) = jaw_fallback {
                next.push((jaw, remainder));
            }
        }
        for (bone, w) in [
            (upper_l, upper_l_w),
            (upper_r, upper_r_w),
            (lower_l, lower_l_w),
            (lower_r, lower_r_w),
            (corner_l, corner_l_w),
            (corner_r, corner_r_w),
        ] {
            if w > 1e-4 {
                next.push((bone, w));
            }
        }
        *weight = SkinWeights::from_pairs(&next);
        report.adjusted += 1;
    }
    report
}
