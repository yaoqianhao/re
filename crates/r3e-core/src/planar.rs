//! G4-P3：平面反射的纯数学（镜像矩阵 + obliqueness 投影裁剪）。
//!
//! 与渲染层无耦合：输入平面方程 `n·p = distance` 与主相机矩阵，输出反射相机矩阵。
//! 契约测试逐项锁定矩阵元素，避免渲染层写错行列主序。

use glam::{Mat4, Vec3};

/// 由平面方程构造镜像矩阵 `R`：把世界空间中任意点关于平面 `n·p = d` 镜像。
///
/// standard householder：R = I - 2 * [n, -d] [n, -d]^T（齐次 4×4）。
/// 法线应已归一化（PlanarReflection::sanitized 保证）。
pub fn reflection_matrix(normal: [f32; 3], distance: f32) -> Mat4 {
    let n = Vec3::from_array(normal);
    // 列主序：col_i 是 R 作用于单位基 e_i 的结果。
    let r00 = 1.0 - 2.0 * n.x * n.x;
    let r01 = -2.0 * n.x * n.y;
    let r02 = -2.0 * n.x * n.z;
    let r10 = -2.0 * n.y * n.x;
    let r11 = 1.0 - 2.0 * n.y * n.y;
    let r12 = -2.0 * n.y * n.z;
    let r20 = -2.0 * n.z * n.x;
    let r21 = -2.0 * n.z * n.y;
    let r22 = 1.0 - 2.0 * n.z * n.z;
    let t = 2.0 * distance;
    Mat4::from_cols_array_2d(&[
        [r00, r10, r20, 0.0],
        [r01, r11, r21, 0.0],
        [r02, r12, r22, 0.0],
        [t * n.x, t * n.y, t * n.z, 1.0],
    ])
}

/// 由法线/距离算反射法线（世界空间，指向反射相机侧）。
pub fn reflection_normal(normal: [f32; 3], distance: f32, point: Vec3) -> Vec3 {
    let n = Vec3::from_array(normal);
    let signed = n.dot(point) - distance;
    if signed >= 0.0 { n } else { -n }
}

/// 斜投影（oblique near-plane clipping）：修改投影矩阵第 3 行，使近裁剪面贴合平面。
///
/// `clip_plane` 是裁剪平面（世界空间，法线指向"保留"侧）；`view` 是反射相机的 view 矩阵。
/// 返回修改后的投影矩阵；退化（平面与相机近平面平行）时原样返回。
///
/// 经典 Eric Lengyel 算法：在 view 空间把 clip plane 变换后，令
/// `P'[2] = (sign(plane.z) * plane - reflect_vector) / plane.z`，
/// 其中 reflect_vector 是原投影第 3 行（索引 2）与第 4 行（索引 3）的组合：
/// `Q = (sign(C.z) * C - P.row(2)) / C.z`，最终 `P'.row(2) = Q`。
pub fn oblique_projection(projection: Mat4, view: Mat4, clip_plane_world: Vec4Plane) -> Mat4 {
    let plane = clip_plane_world.to_view(view);
    let p = plane.0; // (nx, ny, nz, d)，view 空间
    if p.z.abs() < 1e-6 {
        return projection;
    }
    let sign = if p.z >= 0.0 { 1.0 } else { -1.0 };
    let q = Vec3::new(
        (sign * p.x - projection.to_cols_array_2d()[0][2]) / p.z,
        (sign * p.y - projection.to_cols_array_2d()[1][2]) / p.z,
        (sign * p.w - projection.to_cols_array_2d()[3][2]) / p.z,
    );
    let mut out = projection.to_cols_array_2d();
    out[0][2] = q.x;
    out[1][2] = q.y;
    // DirectX 风格 NDC [0,1]（wgpu 使用）：row2 固定为 0，
    // 否则深度映射错乱、RTT 内容全错（曾导致反射只剩天空色）。
    out[2][2] = 0.0;
    out[3][2] = q.z;
    Mat4::from_cols_array_2d(&out)
}

/// 世界空间平面 `(nx, ny, nz, d)`，其中 `n·p + d = 0`。
#[derive(Debug, Clone, Copy)]
pub struct Vec4Plane(pub glam::Vec4);

impl Vec4Plane {
    /// 由 `n·p = distance` 构造（法线指向保留侧）。
    pub fn from_normal_distance(normal: [f32; 3], distance: f32) -> Self {
        Self(glam::Vec4::new(normal[0], normal[1], normal[2], -distance))
    }

    /// 用 view 矩阵变换到 view 空间（列主序：M^-T * plane）。
    pub fn to_view(self, view: Mat4) -> Self {
        let inv = view.inverse();
        Self(inv.transpose() * self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflection_matrix_mirrors_point() {
        // 平面 y=0（法线 +Y, distance 0）：(1,2,3) → (1,-2,3)
        let r = reflection_matrix([0.0, 1.0, 0.0], 0.0);
        let p = r * Vec3::new(1.0, 2.0, 3.0).extend(1.0);
        assert!((p.x - 1.0).abs() < 1e-6);
        assert!((p.y + 2.0).abs() < 1e-6);
        assert!((p.z - 3.0).abs() < 1e-6);
    }

    #[test]
    fn reflection_matrix_offset_plane() {
        // 平面 y=2：(0,5,0) → (0,-1,0)（关于 y=2 镜像，5 距平面 3，映到 2-3=-1）
        let r = reflection_matrix([0.0, 1.0, 0.0], 2.0);
        let p = r * Vec3::new(0.0, 5.0, 0.0).extend(1.0);
        assert!((p.y + 1.0).abs() < 1e-6);
    }

    #[test]
    fn oblique_projection_is_idempotent_on_degenerate() {
        let cam = crate::camera::Camera {
            position: Vec3::ZERO, target: -Vec3::Z, up: Vec3::Y,
            fov_deg: 60.0, znear: 0.1, zfar: 100.0, aspect: 1.0,
        };
        let proj = cam.projection();
        let view = Mat4::IDENTITY;
        // 法线 z=0 且变换后 p.z≈0 → 原样返回
        let degenerate = Vec4Plane(glam::Vec4::new(1.0, 0.0, 0.0, 0.0));
        assert_eq!(oblique_projection(proj, view, degenerate), proj);
    }
}
