//! 内外眼角高低（程序化顶点整形）。
//!
//! 单眼只有 `face_eye` / `face_lid_upper` / `face_lid_lower` 三根骨，而睑缘中段弧度
//! 已经占用了上下睑两根骨的平移自由度；再让上下睑骨绕 Y 旋转只能做出「内眼角上、
//! 外眼角下」的整眼倾斜（旧实现），无法单独抬/压内眼角或外眼角。这里改为在蒙皮后
//! 对顶点直接施加局部竖直位移：
//!
//! - 从脸皮网格的睑裂开口边界环实测出每侧眼睛的开口中心、半宽、半高；
//! - 内眼角窗 = 以 `u = -0.93 * half_w, v = 0` 为中心的横向 Gaussian × 纵向 Gaussian；
//!   外眼角窗同理在 `u = +0.93 * half_w`；
//! - 窗口集中在眼角，中心距离 → 0，所以拖内眼角时外眼角与睑缘中段纹丝不动，反之亦然；
//! - 只作用于脸皮 / 眼窝 / 睫毛的顶点（`allowed`），不碰眼球、牙齿或头发。
//!
//! 预览把静止眼角框用当前 `skin_matrices` 变换到姿态空间后直接加到蒙皮后的顶点；
//! 导出在 `apply_face_shape` 之后对 GLB 的 `POSITION` 做同一套几何位移（见 nh-io）。

use std::collections::HashMap;

use glam::{Mat4, Vec3};
use nh_mesh::SkeletalMesh;
use nh_skeleton::Skeleton;

/// 参数相对 1.0 每变化 1.0 对应的眼角最大竖直位移（米）。
/// 范围 0.85..1.15 → ±3mm。
pub const CANTHUS_SCALE: f32 = 0.020;

/// 女基座默认眼眶（眼睑/眼窝皮肤）相对眼球的收缩比例：
/// 原资产眼眶开口略大于眼球，在内/外眼角处露出多余眼白，默认收窄一点让开口贴合
/// 眼球；只作用于脸皮/眼窝/睫毛，不缩小眼球本身。
pub const EYE_FIT_WIDTH: f32 = 0.92;
pub const EYE_FIT_HEIGHT: f32 = 0.94;

#[derive(Clone, Copy, Debug)]
pub struct CanthusSide {
    pub eye_bone: u16,
    pub center: Vec3,
    pub outward: Vec3,
    pub up: Vec3,
    /// 脸前向（rest = +Z，随眼骨姿态旋转；用于把导入的睫毛网格沿脸前向贴合）。
    pub forward: Vec3,
    pub half_w: f32,
    pub half_h: f32,
}

#[derive(Clone, Debug)]
pub struct CanthusRig {
    pub sides: [CanthusSide; 2],
    /// 允许参与程序化眼角位移的原始顶点下标（脸皮 / 眼窝 / 睫毛）。
    pub allowed: Vec<bool>,
    /// 允许参与眼皮类型位移的顶点（只含脸皮；睫毛/眼窝件另有分层，参与会被拉穿）。
    pub eyelid_allowed: Vec<bool>,
}

/// 某个空间点在两侧眼角窗上的 `(inner, outer)` 权重。
pub fn canthus_weights(side: &CanthusSide, position: Vec3) -> (f32, f32) {
    let delta = position - side.center;
    let u = delta.dot(side.outward);
    let v = delta.dot(side.up);
    let sigma_u = (side.half_w * 0.30).max(0.003);
    let sigma_v = (side.half_h * 0.80).max(0.003);
    let vertical = (-0.5 * (v / sigma_v).powi(2)).exp();
    let inner_u = -side.half_w * 0.93;
    let outer_u = side.half_w * 0.93;
    let inner = (-0.5 * ((u - inner_u) / sigma_u).powi(2)).exp() * vertical;
    let outer = (-0.5 * ((u - outer_u) / sigma_u).powi(2)).exp() * vertical;
    (inner, outer)
}

/// 已经用当前蒙皮矩阵变换到姿态空间的一组眼角框。
#[derive(Clone, Copy, Debug)]
pub struct CanthusPose {
    pub sides: [CanthusSide; 2],
}

impl CanthusPose {
    /// 默认眼眶贴合位移：把眼眶周围的脸皮/眼窝/睫毛朝各自眼中心收一点。
    ///
    /// 径向权重在眼圈内为 1（开口边界完整收缩），到 1.9 倍半宽/半高处平滑衰减为 0，
    /// 不会把眉弓/鼻梁/脸颊一起拉变形；`allowed` 已排除眼球，所以眼球大小保持不变，
    /// 只是眼眶开口变小、盖住原本露在眼球外的部分。
    pub fn fit_offset(&self, position: Vec3) -> Vec3 {
        let mut offset = Vec3::ZERO;
        for side in &self.sides {
            let delta = position - side.center;
            let u = delta.dot(side.outward);
            let v = delta.dot(side.up);
            let r =
                ((u / side.half_w.max(1e-4)).powi(2) + (v / side.half_h.max(1e-4)).powi(2)).sqrt();
            if r >= 1.9 {
                continue;
            }
            let t = ((r - 1.0) / 0.9).clamp(0.0, 1.0);
            let falloff = 1.0 - t * t * (3.0 - 2.0 * t);
            offset += side.outward * (-(1.0 - EYE_FIT_WIDTH) * u * falloff);
            offset += side.up * (-(1.0 - EYE_FIT_HEIGHT) * v * falloff);
        }
        offset
    }

    /// 该位置因 `canthus_inner / canthus_outer` 应获得的位移。
    pub fn offset(&self, position: Vec3, inner_param: f32, outer_param: f32) -> Vec3 {
        let inner_delta = (inner_param - 1.0).clamp(-0.155, 0.155);
        let outer_delta = (outer_param - 1.0).clamp(-0.155, 0.155);
        if inner_delta.abs() < 1e-5 && outer_delta.abs() < 1e-5 {
            return Vec3::ZERO;
        }
        let mut offset = Vec3::ZERO;
        for side in &self.sides {
            let (inner, outer) = canthus_weights(side, position);
            let dy = inner_delta * CANTHUS_SCALE * inner + outer_delta * CANTHUS_SCALE * outer;
            offset += side.up * dy;
        }
        offset
    }
}

impl CanthusRig {
    /// 用当前蒙皮矩阵把静止眼角框变换到世界/姿态空间。
    pub fn pose(&self, skin_matrices: &[Mat4]) -> CanthusPose {
        let mut sides = self.sides;
        for side in &mut sides {
            let matrix = skin_matrices
                .get(side.eye_bone as usize)
                .copied()
                .unwrap_or(Mat4::IDENTITY);
            side.center = matrix.transform_point3(side.center);
            side.outward = matrix
                .transform_vector3(side.outward)
                .try_normalize()
                .unwrap_or(Vec3::X);
            side.up = matrix
                .transform_vector3(side.up)
                .try_normalize()
                .unwrap_or(Vec3::Y);
            side.forward = matrix
                .transform_vector3(side.forward)
                .try_normalize()
                .unwrap_or(Vec3::Z);
        }
        CanthusPose { sides }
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

fn is_eyelid_material(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    is_face_skin_material(name)
        || lower.contains("lash")
        || (lower.contains("eyesocket") && !lower.contains("lash"))
}

fn eye_opening_loop(
    vertices: &[nh_mesh::Vertex],
    face_indices: &[u32],
    eye_bone: Vec3,
) -> Option<(Vec3, f32, f32)> {
    if face_indices.is_empty() {
        return None;
    }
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
        // 细化脸皮（男基座脸部两轮细分后）睑裂边界环会到 4 倍左右，上限放宽。
        if positions.len() < 8 || positions.len() > 640 {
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
        if (center.x - eye_bone.x).abs() > 0.035 || (center.y - eye_bone.y).abs() > 0.035 {
            continue;
        }
        let distance = (center.x - eye_bone.x).powi(2) + (center.y - eye_bone.y).powi(2);
        if best.is_none_or(|(current, ..)| distance < current) {
            best = Some((distance, center, width, height));
        }
    }
    best.map(|(_, center, width, height)| (center, width * 0.5, height * 0.5))
}

/// 载入时构建一次：量出左右眼开口边界并缓存允许参与眼角位移的顶点表。
pub fn build_canthus_rig(mesh: &SkeletalMesh, skeleton: &Skeleton) -> Option<CanthusRig> {
    let eye_l = skeleton.find("face_eye_l")?;
    let eye_r = skeleton.find("face_eye_r")?;
    let bone_l = skeleton.rest_global_of(eye_l).translation;
    let bone_r = skeleton.rest_global_of(eye_r).translation;
    let right = (bone_l - bone_r).try_normalize().unwrap_or(Vec3::X);
    let up = (Vec3::Y - right * Vec3::Y.dot(right))
        .try_normalize()
        .unwrap_or(Vec3::Y);
    let midpoint = (bone_l + bone_r) * 0.5;

    let lod = mesh.lod0();
    let mut allowed = vec![false; lod.vertices.len()];
    let mut eyelid_allowed = vec![false; lod.vertices.len()];
    let mut face_indices: Vec<u32> = Vec::new();
    for section in &lod.sections {
        let Some(material) = mesh.materials.get(section.material as usize) else {
            continue;
        };
        if is_face_skin_material(&material.name) {
            face_indices.extend_from_slice(&section.indices);
            for &index in &section.indices {
                if let Some(cell) = eyelid_allowed.get_mut(index as usize) {
                    *cell = true;
                }
            }
        }
        if !is_eyelid_material(&material.name) {
            continue;
        }
        for &index in &section.indices {
            if let Some(cell) = allowed.get_mut(index as usize) {
                *cell = true;
            }
        }
    }

    let mut sides: Vec<CanthusSide> = Vec::with_capacity(2);
    for (eye_bone_index, eye_bone) in [(eye_l, bone_l), (eye_r, bone_r)] {
        let (center, half_w, half_h, outward) =
            match eye_opening_loop(&lod.vertices, &face_indices, eye_bone) {
                Some((center, half_w, half_h)) => {
                    let outward = if (center - midpoint).dot(right) >= 0.0 {
                        right
                    } else {
                        -right
                    };
                    (center, half_w, half_h, outward)
                }
                None => (
                    eye_bone,
                    0.014,
                    0.007,
                    if (eye_bone - midpoint).dot(right) >= 0.0 {
                        right
                    } else {
                        -right
                    },
                ),
            };
        sides.push(CanthusSide {
            eye_bone: eye_bone_index,
            center,
            outward,
            up,
            forward: Vec3::Z,
            half_w,
            half_h,
        });
    }
    let sides = <[CanthusSide; 2]>::try_from(sides).ok()?;
    Some(CanthusRig {
        sides,
        allowed,
        eyelid_allowed,
    })
}
