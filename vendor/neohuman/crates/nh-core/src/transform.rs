use glam::{Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// 与 UE `FTransform` 完全同构的仿射变换：
/// `p' = R * (S * p) + T`，四元数分量顺序 (x, y, z, w)，与 glTF / UE 一致。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

/// serde 表示：数组形式，避免给 glam 打开 serde feature（保持依赖面最小）。
#[derive(Serialize, Deserialize)]
#[serde(rename = "Transform")]
struct TransformRepr {
    translation: [f32; 3],
    rotation: [f32; 4],
    scale: [f32; 3],
}

impl Serialize for Transform {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        TransformRepr {
            translation: self.translation.to_array(),
            rotation: self.rotation.to_array(),
            scale: self.scale.to_array(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Transform {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let r = TransformRepr::deserialize(deserializer)?;
        Ok(Transform {
            translation: Vec3::from_array(r.translation),
            rotation: Quat::from_array(r.rotation).normalize(),
            scale: Vec3::from_array(r.scale),
        })
    }
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    pub fn new(translation: Vec3, rotation: Quat, scale: Vec3) -> Self {
        Self {
            translation,
            rotation: rotation.normalize(),
            scale,
        }
    }

    pub fn from_translation(t: Vec3) -> Self {
        Self {
            translation: t,
            ..Self::IDENTITY
        }
    }

    pub fn from_rotation(q: Quat) -> Self {
        Self {
            rotation: q.normalize(),
            ..Self::IDENTITY
        }
    }

    pub fn from_scale(s: Vec3) -> Self {
        Self {
            scale: s,
            ..Self::IDENTITY
        }
    }

    pub fn to_mat4(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    /// 从 4x4 矩阵分解（列主序，与 glam / glTF 一致）。
    ///
    /// 负行列式（镜像）时把负号吸收到 X 轴缩放上，保证旋转部分是纯旋转。
    pub fn from_mat4(m: &Mat4) -> Self {
        let translation = m.w_axis.truncate();
        let mut x = m.x_axis.truncate();
        let mut y = m.y_axis.truncate();
        let mut z = m.z_axis.truncate();

        let mut sx = x.length();
        let mut sy = y.length();
        let mut sz = z.length();

        if sx > 1e-8 {
            x /= sx;
        } else {
            x = Vec3::X;
            sx = 1.0;
        }
        if sy > 1e-8 {
            y /= sy;
        } else {
            y = Vec3::Y;
            sy = 1.0;
        }
        if sz > 1e-8 {
            z /= sz;
        } else {
            z = Vec3::Z;
            sz = 1.0;
        }

        let mut basis = Mat3::from_cols(x, y, z);
        if basis.determinant() < 0.0 {
            basis = Mat3::from_cols(-x, y, z);
            sx = -sx;
        }
        let rotation = Quat::from_mat3(&basis).normalize();

        Self {
            translation,
            rotation,
            scale: Vec3::new(sx, sy, sz),
        }
    }

    pub fn transform_point(&self, p: Vec3) -> Vec3 {
        self.rotation * (self.scale * p) + self.translation
    }

    pub fn transform_vector(&self, v: Vec3) -> Vec3 {
        self.rotation * (self.scale * v)
    }

    /// 求逆，语义与 UE `FTransform::Inverse()` 逐项对应：
    /// 旋转取共轭、缩放取倒数、平移取 `-(R^-1 * (S^-1 * T))`。
    ///
    /// 注意：与 UE 相同，非均匀缩放下线性部分为 `R^-1 * S^-1`（真实逆为
    /// `S^-1 * R^-1`），二者仅在缩放均匀时严格相等。骨骼绑定姿势（`RefBonePose`）
    /// 实践中几乎都是单位或均匀缩放，因此与 UE 行为保持一致比追求数学严格更有价值；
    /// 需要严格逆时用 [`Transform::to_mat4`] 求矩阵逆。
    pub fn inverse(&self) -> Self {
        let inv_scale = Vec3::new(
            safe_inv(self.scale.x),
            safe_inv(self.scale.y),
            safe_inv(self.scale.z),
        );
        let inv_rotation = self.rotation.conjugate();
        let translation = -(inv_rotation * (inv_scale * self.translation));
        Self {
            translation,
            rotation: inv_rotation,
            scale: inv_scale,
        }
    }

    /// `self ∘ child`：把子空间变换叠加到当前变换上（UE 的 `A * B`）。
    pub fn composed(&self, child: &Transform) -> Transform {
        Self {
            translation: self.translation + self.rotation * (self.scale * child.translation),
            rotation: (self.rotation * child.rotation).normalize(),
            scale: self.scale * child.scale,
        }
    }

    /// 求逆后复合，等于 `self^-1 ∘ child`，常用于从全局矩阵求相对骨骼的局部变换。
    pub fn inverse_composed(&self, child: &Transform) -> Transform {
        self.inverse().composed(child)
    }

    pub fn lerp(a: &Transform, b: &Transform, t: f32) -> Transform {
        let t = t.clamp(0.0, 1.0);
        Self {
            translation: a.translation.lerp(b.translation, t),
            rotation: a.rotation.slerp(b.rotation, t).normalize(),
            scale: a.scale.lerp(b.scale, t),
        }
    }

    pub fn is_finite(&self) -> bool {
        self.translation.is_finite() && self.rotation.is_finite() && self.scale.is_finite()
    }

    /// 只取旋转部分的角度（度），用于调试输出。
    pub fn yaw_pitch_roll_deg(&self) -> Vec3 {
        let (y, x, z) = self.rotation.to_euler(glam::EulerRot::YXZ);
        Vec3::new(y.to_degrees(), x.to_degrees(), z.to_degrees())
    }
}

fn safe_inv(v: f32) -> f32 {
    if v.abs() > 1e-8 {
        1.0 / v
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    #[test]
    fn compose_matches_matrix_product() {
        let a = Transform::new(
            Vec3::new(1.0, 2.0, 3.0),
            Quat::from_rotation_y(0.4),
            Vec3::splat(1.0),
        );
        let b = Transform::new(
            Vec3::new(-2.0, 0.5, 1.0),
            Quat::from_rotation_x(0.7),
            Vec3::splat(2.0),
        );
        let c = a.composed(&b);
        let m = a.to_mat4() * b.to_mat4();
        let p = Vec3::new(0.3, -1.2, 4.0);
        let from_compose = c.transform_point(p);
        let from_matrix = m.transform_point3(p);
        assert!((from_compose - from_matrix).length() < 1e-4);
    }

    #[test]
    fn inverse_round_trip_uniform_scale() {
        let t = Transform::new(
            Vec3::new(5.0, -3.0, 2.0),
            Quat::from_rotation_z(FRAC_PI_2 * 0.5),
            Vec3::splat(1.7),
        );
        let p = Vec3::new(1.0, 2.0, 3.0);
        let back = t.inverse().transform_point(t.transform_point(p));
        assert!((back - p).length() < 1e-4);
    }

    #[test]
    fn inverse_round_trip_nonuniform_scale_with_identity_rotation() {
        let t = Transform::new(
            Vec3::new(5.0, -3.0, 2.0),
            Quat::IDENTITY,
            Vec3::new(1.0, 2.0, 0.5),
        );
        let p = Vec3::new(1.0, 2.0, 3.0);
        let back = t.inverse().transform_point(t.transform_point(p));
        assert!((back - p).length() < 1e-4);
    }

    #[test]
    fn inverse_matches_matrix_inverse_for_bind_pose() {
        // 骨骼绑定姿势的典型形态：旋转 + 单位缩放，逆矩阵应逐点吻合。
        let t = Transform::new(
            Vec3::new(0.0, 1.6, 0.0),
            Quat::from_rotation_y(0.8) * Quat::from_rotation_x(-0.3),
            Vec3::ONE,
        );
        let expect = t.to_mat4().inverse();
        let p = Vec3::new(0.4, 1.2, -0.7);
        let got = t.inverse().transform_point(p);
        assert!((got - expect.transform_point3(p)).length() < 1e-4);
    }

    #[test]
    fn mat4_round_trip() {
        let t = Transform::new(
            Vec3::new(-1.5, 4.0, 0.25),
            Quat::from_rotation_x(0.3) * Quat::from_rotation_z(-0.9),
            Vec3::new(2.0, 2.0, 2.0),
        );
        let t2 = Transform::from_mat4(&t.to_mat4());
        assert!((t2.translation - t.translation).length() < 1e-5);
        assert!(t2.rotation.dot(t.rotation).abs() > 0.9999);
        assert!((t2.scale - t.scale).length() < 1e-5);
    }
}
