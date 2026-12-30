//! 坐标系体系与转换。
//!
//! | 体系 | 单位 | 轴向 | 手性 | 前向 |
//! |------|------|------|------|------|
//! | glTF | 米 | +Y up | 右手 | -Z |
//! | UE   | 厘米 | +Z up | 左手 | +X |
//!
//! 映射矩阵 M 的列向量为基向量的像：
//! `M = [ (0,1,0), (0,0,1), (-1,0,0) ]`，即 `p_ue = (-z, x, y) * 100`。
//!
//! 由于 M 是反射（det = -1），旋转必须按 `R' = M R Mᵀ` 共轭变换，
//! 而不是直接把四元数分量重排 —— 直接重排会得到反向旋转，这是 UE/glTF
//! 互导时最常见的隐性错误。

use crate::Transform;
use glam::{Mat3, Quat, Vec3};

/// 1 米 = 100 厘米。
pub const UE_UNITS_PER_METER: f32 = 100.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxisSystem {
    /// glTF 2.0：右手、Y 轴向上、米。
    Gltf,
    /// Unreal Engine：左手、Z 轴向上、厘米、X 前向。
    Unreal,
}

impl AxisSystem {
    pub fn unit_scale(&self) -> f32 {
        match self {
            AxisSystem::Gltf => 1.0,
            AxisSystem::Unreal => UE_UNITS_PER_METER,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            AxisSystem::Gltf => "glTF (m, Y-up, right-handed)",
            AxisSystem::Unreal => "Unreal (cm, Z-up, left-handed, X-forward)",
        }
    }
}

/// glTF → UE 的基变换矩阵。
pub fn gltf_to_unreal_basis() -> Mat3 {
    Mat3::from_cols(
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
        Vec3::new(-1.0, 0.0, 0.0),
    )
}

/// UE → glTF 的基变换矩阵（上者之逆/转置）。
pub fn unreal_to_gltf_basis() -> Mat3 {
    gltf_to_unreal_basis().transpose()
}

pub fn gltf_to_unreal_vector(v: Vec3) -> Vec3 {
    Vec3::new(-v.z, v.x, v.y)
}

pub fn gltf_to_unreal_point(p: Vec3) -> Vec3 {
    gltf_to_unreal_vector(p) * UE_UNITS_PER_METER
}

pub fn unreal_to_gltf_point(p: Vec3) -> Vec3 {
    let m = p / UE_UNITS_PER_METER;
    Vec3::new(m.y, m.z, -m.x)
}

/// 旋转共轭变换：`R_ue = M · R_gltf · Mᵀ`。
pub fn gltf_to_unreal_rotation(q: Quat) -> Quat {
    let m = gltf_to_unreal_basis();
    let r = m * Mat3::from_quat(q) * m.transpose();
    Quat::from_mat3(&r).normalize()
}

pub fn unreal_to_gltf_rotation(q: Quat) -> Quat {
    let m = unreal_to_gltf_basis();
    let r = m * Mat3::from_quat(q) * m.transpose();
    Quat::from_mat3(&r).normalize()
}

/// 非均匀缩放需要按轴重排：diag(s) 在基变换后为 diag(s.y, s.z, s.x)。
pub fn gltf_to_unreal_scale(s: Vec3) -> Vec3 {
    Vec3::new(s.y, s.z, s.x)
}

pub fn gltf_to_unreal_transform(t: &Transform) -> Transform {
    Transform::new(
        gltf_to_unreal_point(t.translation),
        gltf_to_unreal_rotation(t.rotation),
        gltf_to_unreal_scale(t.scale),
    )
}

pub fn unreal_to_gltf_transform(t: &Transform) -> Transform {
    Transform::new(
        unreal_to_gltf_point(t.translation),
        unreal_to_gltf_rotation(t.rotation),
        Vec3::new(t.scale.z, t.scale.x, t.scale.y),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    #[test]
    fn forward_axis_maps_to_plus_x() {
        // glTF 前向是 -Z
        let fwd = gltf_to_unreal_vector(Vec3::new(0.0, 0.0, -1.0));
        assert!((fwd - Vec3::X).length() < 1e-6);
        // glTF 上方是 +Y → UE +Z
        let up = gltf_to_unreal_vector(Vec3::new(0.0, 1.0, 0.0));
        assert!((up - Vec3::Z).length() < 1e-6);
        // glTF 右方是 +X → UE +Y
        let right = gltf_to_unreal_vector(Vec3::new(1.0, 0.0, 0.0));
        assert!((right - Vec3::Y).length() < 1e-6);
    }

    #[test]
    fn rotation_conversion_preserves_rotation_semantics() {
        // 绕 glTF +Y（上方）转 90°：应变成 UE 绕 +Z 转 90°
        let q = Quat::from_axis_angle(Vec3::Y, FRAC_PI_2);
        let ue = gltf_to_unreal_rotation(q);
        let v_gltf = Vec3::new(1.0, 0.0, 0.0);
        let rotated_gltf = q * v_gltf;
        let rotated_ue = ue * gltf_to_unreal_vector(v_gltf);
        assert!((gltf_to_unreal_vector(rotated_gltf) - rotated_ue).length() < 1e-5);
    }

    #[test]
    fn point_round_trip() {
        let p = Vec3::new(1.5, -2.0, 0.25);
        let ue = gltf_to_unreal_point(p);
        assert!((ue - Vec3::new(-25.0, 150.0, -200.0)).length() < 1e-4);
        assert!((unreal_to_gltf_point(ue) - p).length() < 1e-5);
    }
}
