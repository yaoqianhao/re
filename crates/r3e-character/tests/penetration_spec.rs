//! M2 F13：角色几何穿透检测编排判据。
//!
//! | 测试 | 判据 |
//! | --- | --- |
//! | `buried_foot_hits_terrain_triangle` | 脚底关键点埋进地形三角面 → 命中并报出埋深 |
//! | `hand_inside_wall_box_hits` | 手伸进静态碰撞体 → 命中；盒外/贴面不命中 |
//! | `normal_walking_600_frames_has_zero_hits` | 平地正常行走 600 帧 0 命中 |
//! | `terrain_triangle_seam_is_not_a_false_positive` | 地形三角面接缝上贴合不误报，真埋才命中一次 |

use glam::Vec3;
use r3e_character::{KeyPoint, KeyPointKind, PenetrationDetector, TerrainTriangle};
use r3e_core::Aabb;

/// 一块朝上的平地三角面（覆盖 `[0, 1]²`，`y = 0`），拆成共享对角线的两块。
fn unit_ground() -> Vec<TerrainTriangle> {
    let p00 = Vec3::new(0.0, 0.0, 0.0);
    let p10 = Vec3::new(1.0, 0.0, 0.0);
    let p01 = Vec3::new(0.0, 0.0, 1.0);
    let p11 = Vec3::new(1.0, 0.0, 1.0);
    vec![
        TerrainTriangle::new(p00, p10, p01),
        TerrainTriangle::new(p10, p11, p01),
    ]
}

/// 大平地（覆盖 `[-100, 100]²`，`y = 0`），供 600 帧行走采样。
fn wide_ground() -> Vec<TerrainTriangle> {
    let a = Vec3::new(-100.0, 0.0, -100.0);
    let b = Vec3::new(100.0, 0.0, -100.0);
    let c = Vec3::new(-100.0, 0.0, 100.0);
    let d = Vec3::new(100.0, 0.0, 100.0);
    vec![TerrainTriangle::new(a, b, c), TerrainTriangle::new(b, d, c)]
}

#[test]
fn buried_foot_hits_terrain_triangle() {
    let mut det = PenetrationDetector::new();
    let points = [KeyPoint::new(
        KeyPointKind::Sole,
        Vec3::new(0.3, -0.05, 0.3),
    )];
    let hits = det.tick(&points, &unit_ground(), &[]);
    assert_eq!(hits, 1, "脚底埋在三角面下 5cm 必须命中");
    assert_eq!(det.stats().hits, 1);
    assert_eq!(det.stats().frames, 1);
    assert_eq!(det.stats().last_hits, 1);
    assert!(
        (det.max_depth() - 0.05).abs() < 1e-3,
        "峰值埋深应 ≈ 0.05，实际 {}",
        det.max_depth()
    );
}

#[test]
fn hand_inside_wall_box_hits() {
    let mut det = PenetrationDetector::new();
    let wall = Aabb::from_center_half(Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.5, 0.5, 0.5));
    // 手伸进墙面 2cm（x = 0.48，右面在 0.5）
    let inside = [KeyPoint::new(KeyPointKind::Hand, Vec3::new(0.48, 1.0, 0.0))];
    assert_eq!(det.tick(&inside, &[], &[wall]), 1, "手伸进墙内必须命中");
    assert!(
        (det.max_depth() - 0.02).abs() < 1e-4,
        "入墙深度应为 0.02，实际 {}",
        det.max_depth()
    );

    // 盒外 / 贴在墙面 → 不命中
    let mut quiet = PenetrationDetector::new();
    let outside = [
        KeyPoint::new(KeyPointKind::Hand, Vec3::new(0.52, 1.0, 0.0)),
        KeyPoint::new(KeyPointKind::Hand, Vec3::new(0.5, 1.0, 0.0)),
    ];
    assert_eq!(quiet.tick(&outside, &[], &[wall]), 0, "盒外或贴面不应命中");
    assert_eq!(quiet.hits(), 0);
}

#[test]
fn normal_walking_600_frames_has_zero_hits() {
    let mut det = PenetrationDetector::new();
    let ground = wide_ground();
    for frame in 0..600u32 {
        let x = frame as f32 * 0.075;
        // 脚底离地 2mm，正常行走在表面上不扎进地里
        let points = [
            KeyPoint::new(KeyPointKind::Sole, Vec3::new(x, 0.002, 0.0)),
            KeyPoint::new(KeyPointKind::Toe, Vec3::new(x + 0.1, 0.002, 0.0)),
        ];
        assert_eq!(
            det.tick(&points, &ground, &[]),
            0,
            "第 {frame} 帧正常行走不应命中"
        );
    }
    assert_eq!(det.stats().frames, 600);
    assert_eq!(det.hits(), 0, "600 帧正常行走必须 0 命中");
    assert_eq!(det.max_depth(), 0.0);
}

#[test]
fn terrain_triangle_seam_is_not_a_false_positive() {
    let ground = unit_ground();
    // 共享对角线是 p10(1,0,0) — p01(0,0,1)，中点 (0.5,0,0.5)
    let mut quiet = PenetrationDetector::new();
    let on_seam = [
        KeyPoint::new(KeyPointKind::Sole, Vec3::new(0.5, 0.0, 0.5)),
        KeyPoint::new(KeyPointKind::Sole, Vec3::new(0.5, 0.002, 0.5)),
        // 低于表面 3mm：仍在 5mm 容差内，不误报
        KeyPoint::new(KeyPointKind::Sole, Vec3::new(0.5, -0.003, 0.5)),
    ];
    assert_eq!(
        quiet.tick(&on_seam, &ground, &[]),
        0,
        "接缝贴合/容差内不误报"
    );

    // 真埋 2cm：两块三角形都可能相交，但同一关键点一帧只计一次
    let mut hit = PenetrationDetector::new();
    let buried = [KeyPoint::new(
        KeyPointKind::Sole,
        Vec3::new(0.5, -0.02, 0.5),
    )];
    assert_eq!(hit.tick(&buried, &ground, &[]), 1);
    assert_eq!(hit.stats().hits, 1);
    assert!((hit.max_depth() - 0.02).abs() < 1e-3);
}
