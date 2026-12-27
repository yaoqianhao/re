//! F13 几何穿透原语单测：点-三角面、点-盒实体。
//!
//! | 测试 | 判据 |
//! | --- | --- |
//! | `point_below_triangle_reports_depth_and_surface_is_quiet` | 面下 > 容差报深度；贴合/上方/投影在三角形外不报 |
//! | `point_inside_aabb_reports_min_face_depth` | 盒内报最近面内距；表面/盒外/容差带内不报 |

use glam::Vec3;
use r3e_core::Aabb;
use r3e_physics::penetration::{point_aabb_penetration, point_triangle_penetration};

#[test]
fn point_below_triangle_reports_depth_and_surface_is_quiet() {
    let a = Vec3::new(0.0, 0.0, 0.0);
    let b = Vec3::new(1.0, 0.0, 0.0);
    let c = Vec3::new(0.0, 0.0, 1.0);
    let tol = 0.005;

    // 投影落在三角形内、低 5cm → 深度 0.05
    let depth = point_triangle_penetration(Vec3::new(0.2, -0.05, 0.2), a, b, c, tol)
        .expect("面下 5cm 必须命中");
    assert!(
        (depth - 0.05).abs() < 1e-4,
        "穿透深度应为 0.05，实际 {depth}"
    );

    // 贴在表面上 / 在表面上方 → 不命中
    assert!(point_triangle_penetration(Vec3::new(0.2, 0.0, 0.2), a, b, c, tol).is_none());
    assert!(point_triangle_penetration(Vec3::new(0.2, 0.03, 0.2), a, b, c, tol).is_none());

    // 3mm 低于表面但容差是 5mm → 在容差带内不命中；容差调到 1mm 则命中
    let p = Vec3::new(0.2, -0.003, 0.2);
    assert!(point_triangle_penetration(p, a, b, c, 0.005).is_none());
    assert!(point_triangle_penetration(p, a, b, c, 0.001).is_some());

    // 投影在三角形外（即使在平面下方）→ 不算扎进这块三角面
    assert!(point_triangle_penetration(Vec3::new(0.9, -0.05, 0.9), a, b, c, tol).is_none());
    // 退化三角形 / 非有限输入 → 不 panic 且不命中
    assert!(point_triangle_penetration(p, a, a, a, tol).is_none());
    assert!(point_triangle_penetration(Vec3::new(f32::NAN, 0.0, 0.0), a, b, c, tol).is_none());
}

#[test]
fn point_inside_aabb_reports_min_face_depth() {
    let aabb = Aabb::from_center_half(Vec3::new(0.0, 1.0, 0.0), Vec3::new(1.0, 0.5, 1.0));
    let tol = 0.005;

    // 盒心：到最近面（y 方向 0.5m）的内距
    let depth = point_aabb_penetration(Vec3::new(0.0, 1.0, 0.0), &aabb, tol).expect("盒心必命中");
    assert!((depth - 0.5).abs() < 1e-5, "盒心深度应为 0.5，实际 {depth}");

    // 离右侧面 2cm → 深度 0.02
    let depth =
        point_aabb_penetration(Vec3::new(0.98, 1.0, 0.0), &aabb, tol).expect("盒内近面命中");
    assert!(
        (depth - 0.02).abs() < 1e-4,
        "近面深度应为 0.02，实际 {depth}"
    );

    // 正好在表面 / 盒外 / 距面 2mm（容差内）→ 不命中
    assert!(point_aabb_penetration(Vec3::new(1.0, 1.0, 0.0), &aabb, tol).is_none());
    assert!(point_aabb_penetration(Vec3::new(1.01, 1.0, 0.0), &aabb, tol).is_none());
    assert!(point_aabb_penetration(Vec3::new(0.998, 1.0, 0.0), &aabb, tol).is_none());
    assert!(point_aabb_penetration(Vec3::new(0.998, 1.0, 0.0), &aabb, 0.001).is_some());

    // 空盒 / 非有限输入 → 不命中
    let empty = Aabb::EMPTY;
    assert!(point_aabb_penetration(Vec3::ZERO, &empty, tol).is_none());
    assert!(point_aabb_penetration(Vec3::new(f32::NAN, 1.0, 0.0), &aabb, tol).is_none());
}
