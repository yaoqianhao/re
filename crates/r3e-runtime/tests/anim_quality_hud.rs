//! M2 F15：动画质量 HUD 峰值采集与超阈值断言（clamped / foot error / 穿透）。
//!
//! | 测试 | 判据 |
//! | --- | --- |
//! | `hud_records_penetration_peak_and_renders_line` | 多帧采样取最大穿透深度与累计命中，HUD 行可读 |
//! | `assert_clean_reproduces_each_violation_kind` | clamped / foot error / 穿透各构造 1 例，断言均能触发 |

use glam::Vec3;
use r3e_character::{
    KeyPoint, KeyPointKind, PenetrationDetector, PenetrationStats, TerrainTriangle,
};
use r3e_core::anim_ik::IK_FOOT_ERROR_LIMIT;
use r3e_runtime::probe::{AnimQualityHud, PENETRATION_SAMPLE_EVERY};

fn ground_triangle() -> [TerrainTriangle; 1] {
    [TerrainTriangle::new(
        Vec3::new(-10.0, 0.0, -10.0),
        Vec3::new(10.0, 0.0, -10.0),
        Vec3::new(0.0, 0.0, 10.0),
    )]
}

#[test]
fn hud_records_penetration_peak_and_renders_line() {
    const { assert!(PENETRATION_SAMPLE_EVERY > 0) };
    let mut det = PenetrationDetector::new();
    let tri = ground_triangle();
    // 第 1 帧埋 1cm，第 2 帧埋 6cm：累计命中 2，峰值必须取 6cm。
    det.tick(
        &[KeyPoint::new(
            KeyPointKind::Sole,
            Vec3::new(0.0, -0.01, 0.0),
        )],
        &tri,
        &[],
    );
    det.tick(
        &[KeyPoint::new(
            KeyPointKind::Sole,
            Vec3::new(0.0, -0.06, 0.0),
        )],
        &tri,
        &[],
    );

    let hud = AnimQualityHud::from_parts(60, 0, 0.004, 0, det.stats());
    assert_eq!(hud.penetration_hits, 2, "跨帧累计命中数");
    assert_eq!(hud.penetration_last_hits, 1, "最近一帧命中数");
    assert!(
        (hud.penetration_max_depth - 0.06).abs() < 1e-3,
        "峰值应取最深 6cm，实际 {}",
        hud.penetration_max_depth
    );
    let line = hud.hud_line();
    assert!(
        line.contains("clamped 0 次"),
        "HUD 行应包含 clamped：{line}"
    );
    assert!(
        line.contains("foot error 峰值"),
        "HUD 行应包含 foot error：{line}"
    );
    assert!(
        line.contains("穿透命中 2 次"),
        "HUD 行应包含穿透累计：{line}"
    );
    assert!(line.contains("0.0600m"), "HUD 行应包含穿透峰值：{line}");
}

#[test]
fn assert_clean_reproduces_each_violation_kind() {
    // 全干净 → 通过
    let clean = AnimQualityHud::default();
    assert_eq!(clean.assert_clean(), Ok(()));

    // ① clamped
    let clamped = AnimQualityHud::from_parts(1, 1, 0.0, 0, PenetrationStats::default());
    let err = clamped.assert_clean().expect_err("clamped 必须违约");
    assert!(err.contains("clamped"), "错误信息需指明 clamped：{err}");

    // ② foot error 超阈值
    let foot = AnimQualityHud::from_parts(
        1,
        0,
        IK_FOOT_ERROR_LIMIT + 0.01,
        1,
        PenetrationStats::default(),
    );
    let err = foot.assert_clean().expect_err("foot error 超阈必须违约");
    assert!(
        err.contains("foot error"),
        "错误信息需指明 foot error：{err}"
    );

    // ③ 几何穿透命中
    let pen = AnimQualityHud::from_parts(
        1,
        0,
        0.0,
        0,
        PenetrationStats {
            frames: 1,
            hits: 1,
            max_depth: 0.03,
            last_hits: 1,
            ..PenetrationStats::default()
        },
    );
    let err = pen.assert_clean().expect_err("穿透命中必须违约");
    assert!(err.contains("几何穿透"), "错误信息需指明几何穿透：{err}");
    assert!(err.contains("0.0300m"), "错误信息需带峰值：{err}");
}
