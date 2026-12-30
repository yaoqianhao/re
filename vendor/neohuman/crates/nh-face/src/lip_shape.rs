//! 唇部细化轴的程序化顶点整形：唇峰 / 上唇弧度 / 下唇弧度 / 唇前突。
//!
//! 这四根轴早前挂在 `face_lip_upper/lower_l/r` 的旋转/缩放上，问题有两个：
//! - 旋转轴依赖骨架左右手性，男女基座的 `_l/_r` 实际 X 方向相反，同一角度在两侧
//!   基座上会朝相反方向动（表现为一边拱起、一边塌下）；
//! - 男基座唇峰权重窗极窄，幅度只有 0.4mm，几乎看不出变化。
//!
//! 这里改为在蒙皮后（预览）/ 导出前（GLB POSITION）做局部顶点位移：
//! - 从脸皮网格的嘴裂开口边界环实测嘴中心、半宽、上/下唇内缘与厚度窗；
//! - 唇峰：上唇外缘做「中间微凹、两侧峰起」的 M 形剖面；
//! - 上/下唇弧度：各自在唇中段做中心拱起 / 中段下坠的 bell 剖面；
//! - 唇前突：上/下唇整体沿脸前向（+Z）推出；
//! 所有剖面关于中线偶对称，男女基座走同一套几何公式，幅度与方向必然一致。

use glam::{Mat4, Vec3};
use nh_mesh::SkeletalMesh;
use nh_skeleton::Skeleton;

use crate::lip_weights::mouth_opening_loop;

/// 唇峰参数相对 1.0 每变化 1.0 的峰值竖直位移（米）。范围 0.8..1.2 → ±1.8mm。
pub const LIP_CUPID_SCALE: f32 = 0.009;
/// 上/下唇弧度每变化 1.0 的中心竖直位移（米）。±0.2 → ±1.4mm。
pub const LIP_ARC_SCALE: f32 = 0.007;
/// 唇前突每变化 1.0 的向前位移（米）。±0.2 → ±2.0mm。
pub const LIP_POUT_SCALE: f32 = 0.010;

#[derive(Clone, Debug)]
pub struct LipRig {
    /// 随头部运动变换嘴部局部框的骨骼（`face_jaw` 或 `face_eye_l`）。
    pub bone: u16,
    pub center: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub forward: Vec3,
    pub half_w: f32,
    pub top_v: f32,
    pub bottom_v: f32,
    pub h_up: f32,
    pub h_low: f32,
    /// 允许参与唇形程序化位移的原始顶点下标（脸皮）。
    pub allowed: Vec<bool>,
}

#[derive(Clone, Copy, Debug)]
pub struct LipPose {
    pub center: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub forward: Vec3,
    pub half_w: f32,
    pub top_v: f32,
    pub bottom_v: f32,
    pub h_up: f32,
    pub h_low: f32,
}

impl LipRig {
    /// 用当前蒙皮矩阵把静止嘴部框变换到世界/姿态空间。
    pub fn pose(&self, skin_matrices: &[Mat4]) -> LipPose {
        let matrix = skin_matrices
            .get(self.bone as usize)
            .copied()
            .unwrap_or(Mat4::IDENTITY);
        let center = matrix.transform_point3(self.center);
        let right = matrix
            .transform_vector3(self.right)
            .try_normalize()
            .unwrap_or(Vec3::X);
        let up = matrix
            .transform_vector3(self.up)
            .try_normalize()
            .unwrap_or(Vec3::Y);
        let forward = matrix
            .transform_vector3(self.forward)
            .try_normalize()
            .unwrap_or(Vec3::Z);
        LipPose {
            center,
            right,
            up,
            forward,
            half_w: self.half_w,
            top_v: self.top_v,
            bottom_v: self.bottom_v,
            h_up: self.h_up,
            h_low: self.h_low,
        }
    }
}

/// 唇部区域权重：`(upper, lower, lateral_bell, lateral_pout)`。
fn lip_region_weights(
    center: Vec3,
    right: Vec3,
    up: Vec3,
    forward: Vec3,
    half_w: f32,
    top_v: f32,
    bottom_v: f32,
    h_up: f32,
    h_low: f32,
    position: Vec3,
) -> (f32, f32, f32, f32) {
    let delta = position - center;
    let u = delta.dot(right);
    let v = delta.dot(up);
    let depth = delta.dot(forward);
    if depth < -0.035 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let x = u.abs() / half_w.max(1e-4);
    let lateral = (1.0 - (x / 1.02).powi(2)).clamp(0.0, 1.0).powf(0.75);
    let lateral_pout = (1.0 - (x / 1.10).powi(2)).clamp(0.0, 1.0).powf(0.80);
    let upper = if v >= top_v - 0.0008 {
        (1.0 - (v - top_v) / h_up).clamp(0.0, 1.0).powf(0.55)
    } else {
        0.0
    };
    let lower = if v <= bottom_v + 0.0008 {
        (1.0 - (bottom_v - v) / h_low).clamp(0.0, 1.0).powf(0.55)
    } else {
        0.0
    };
    (upper, lower, lateral, lateral_pout)
}

impl LipPose {
    /// 该位置因四根唇形细化轴应获得的位移（姿态空间）。
    pub fn offset(
        &self,
        position: Vec3,
        cupid_bow: f32,
        upper_arc: f32,
        lower_arc: f32,
        pout: f32,
    ) -> Vec3 {
        let cupid_d = (cupid_bow - 1.0).clamp(-0.21, 0.21);
        let uarc_d = (upper_arc - 1.0).clamp(-0.21, 0.21);
        let larc_d = (lower_arc - 1.0).clamp(-0.21, 0.21);
        let pout_d = (pout - 1.0).clamp(-0.21, 0.21);
        if cupid_d.abs() < 1e-5 && uarc_d.abs() < 1e-5 && larc_d.abs() < 1e-5 && pout_d.abs() < 1e-5
        {
            return Vec3::ZERO;
        }
        let (upper, lower, lateral, lateral_pout) = lip_region_weights(
            self.center,
            self.right,
            self.up,
            self.forward,
            self.half_w,
            self.top_v,
            self.bottom_v,
            self.h_up,
            self.h_low,
            position,
        );
        if upper <= 0.0 && lower <= 0.0 {
            return Vec3::ZERO;
        }
        let delta = position - self.center;
        let u = delta.dot(self.right);
        let x = (u.abs() / self.half_w.max(1e-4)).clamp(0.0, 1.6);
        // 唇峰：两侧峰起 + 中心微凹的 M 形剖面（峰位约在 |u| = 0.37 * half_w）。
        let peak = (-0.5 * ((x - 0.37) / 0.20).powi(2)).exp();
        let dip = (-0.5 * (x / 0.17).powi(2)).exp();
        let cupid_profile = peak - 0.45 * dip;
        // 弧度：中心 1、嘴角 0 的 bell 剖面。
        let bell = (1.0 - (x / 1.0).min(1.0).powi(2))
            .clamp(0.0, 1.0)
            .powf(1.10);
        let mut dy = 0.0f32;
        dy += cupid_d * LIP_CUPID_SCALE * upper * lateral * cupid_profile;
        dy += uarc_d * LIP_ARC_SCALE * upper * lateral * bell;
        dy -= larc_d * LIP_ARC_SCALE * lower * lateral * bell;
        let dz = pout_d * LIP_POUT_SCALE * (upper + lower).clamp(0.0, 1.0) * lateral_pout;
        self.up * dy + self.forward * dz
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

/// 载入时构建一次：量出嘴裂开口边界与允许参与唇形位移的脸皮顶点。
pub fn build_lip_rig(mesh: &SkeletalMesh, skeleton: &Skeleton) -> Option<LipRig> {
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
    let bone = skeleton
        .find("face_jaw")
        .or(skeleton.find("face_eye_l"))
        .or(skeleton.find("head"))
        .unwrap_or(0);
    let lod = mesh.lod0();
    let mut allowed = vec![false; lod.vertices.len()];
    let mut face_indices: Vec<u32> = Vec::new();
    for section in &lod.sections {
        let Some(material) = mesh.materials.get(section.material as usize) else {
            continue;
        };
        if !is_face_skin_material(&material.name) {
            continue;
        }
        face_indices.extend_from_slice(&section.indices);
        for &index in &section.indices {
            if let Some(cell) = allowed.get_mut(index as usize) {
                *cell = true;
            }
        }
    }
    let (center_x, top_y, bottom_y, half_w, center_z) =
        mouth_opening_loop(mesh, &face_indices, midline_x, eye_y)?;
    let center_y = (top_y + bottom_y) * 0.5;
    let half_w = half_w.clamp(0.016, 0.040);
    let h_up = (half_w * 2.0 * 0.17).clamp(0.0065, 0.0105);
    let h_low = (half_w * 2.0 * 0.21).clamp(0.0080, 0.0125);
    Some(LipRig {
        bone,
        center: Vec3::new(center_x, center_y, center_z),
        right: Vec3::X,
        up: Vec3::Y,
        forward: Vec3::Z,
        half_w,
        top_v: top_y - center_y,
        bottom_v: bottom_y - center_y,
        h_up,
        h_low,
        allowed,
    })
}
