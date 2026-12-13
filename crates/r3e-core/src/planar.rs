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
    if signed >= 0.0 {
        n
    } else {
        -n
    }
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
                     // 平面法线在 view 空间的 z 分量接近 0 时（平面几乎平行视线），
                     // 投影会病态；退回原投影，由 shader 的距离窗兜底防污染。
    if p.z.abs() < 1e-5 || !p.z.is_finite() {
        return projection;
    }
    let a = projection.to_cols_array_2d();
    let p22 = a[2][2]; // DirectX 风格投影的 z 系数（约 -1）

    // Lengyel obliqueness 的 DirectX [0,1] 形式：
    // 用 k = p22 / Cz 缩放 view 空间平面 C，替换投影矩阵 row2 的四个分量，
    // 于是平面上的点被映射到近裁剪面（NDC z = 0），平面下方几何被裁掉。
    // 关键：必须保留 row2 的 z 系数 = k*Cz = p22（约 -1），
    // 之前误设为 0 导致深度映射崩溃、倒影主体被裁（NDC z < 0）。
    let k = p22 / p.z;
    let mut out = a;
    out[0][2] = k * p.x;
    out[1][2] = k * p.y;
    out[2][2] = k * p.z;
    out[3][2] = k * p.w;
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
    fn oblique_clipping_keeps_object_and_clips_plane_backside() {
        // 回归锁：斜裁剪必须保留平面上方的物体，裁掉平面下方的几何。
        // 曾因把投影 row2 的 z 系数误设为 0，导致球 NDC z=-1.75 被裁、倒影全空。
        let cam = crate::camera::Camera {
            position: Vec3::new(0.0, 2.5, 6.0),
            target: Vec3::new(0.0, 0.8, 0.0),
            up: Vec3::Y,
            fov_deg: 50.0,
            znear: 0.05,
            zfar: 100.0,
            aspect: 1.0,
            projection: crate::camera::Projection::Perspective,
        };
        let r = reflection_matrix([0.0, 1.0, 0.0], 0.0);
        let mp = r * Vec3::new(0.0, 2.5, 6.0).extend(1.0);
        let mt = r * Vec3::new(0.0, 0.8, 0.0).extend(1.0);
        let mu = (r * Vec3::Y.extend(0.0)).truncate().normalize();
        let rc = crate::camera::Camera {
            position: mp.truncate(),
            target: mt.truncate(),
            up: mu,
            fov_deg: cam.fov_deg,
            znear: cam.znear,
            zfar: cam.zfar,
            aspect: 1.0,
            projection: cam.projection,
        };
        let view = rc.view();
        let proj = oblique_projection(
            rc.projection(),
            view,
            Vec4Plane::from_normal_distance([0.0, 1.0, 0.0], 0.0),
        );
        let ball = (proj * view * Vec3::new(0.0, 1.0, 0.0).extend(1.0)).z;
        let w = (proj * view * Vec3::new(0.0, 1.0, 0.0).extend(1.0)).w;
        let ball_ndc = ball / w;
        assert!(
            (0.0..=1.0).contains(&ball_ndc),
            "平面上方的球必须保留在视锥内，实际 NDC z={ball_ndc}"
        );
        let below = proj * view * Vec3::new(0.0, -1.0, 0.0).extend(1.0);
        assert!(
            below.z < 0.0,
            "平面下方的几何必须被裁（NDC z<0），实际 {}",
            below.z / below.w
        );
    }

    #[test]
    fn oblique_projection_is_idempotent_on_degenerate() {
        let cam = crate::camera::Camera {
            position: Vec3::ZERO,
            target: -Vec3::Z,
            up: Vec3::Y,
            fov_deg: 60.0,
            znear: 0.1,
            zfar: 100.0,
            aspect: 1.0,
            projection: crate::camera::Projection::Perspective,
        };
        let proj = cam.projection();
        let view = Mat4::IDENTITY;
        // 法线 z=0 且变换后 p.z≈0 → 原样返回
        let degenerate = Vec4Plane(glam::Vec4::new(1.0, 0.0, 0.0, 0.0));
        assert_eq!(oblique_projection(proj, view, degenerate), proj);
    }
}
