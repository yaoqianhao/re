//! §18.7 M6 断言基建的判据：实体位移 × 蒙皮网格 AABB 中心的一致性探针。
//!
//! 这里钉死的是「探针本身」的行为，不是渲染结果：
//!
//! 1. **同步平移 = 零漂移**：实体与网格中心同步走，`drift ≡ 0`（修复后的目标态）；
//! 2. **网格被落下 = 违约**：只有实体走、中心不走，`drift` 等于脱节距离；
//! 3. **阈值分档**：同一偏差在地面档违约、飞行档通过；
//! 4. **节拍与记账**：非采样帧不记账，峰值带骨架名与帧号，坏输入不污染统计；
//! 5. **基准来自 M1 常量**：`AlignAnchor::from_skin` 只用绑定姿态矩阵，不采首帧。
//!
//! 全程只吃矩阵与盒子，不开窗口、不建 GPU。

use glam::{Mat4, Vec3};
use r3e_core::{
    world_aabb_center, Aabb, AlignAnchor, AlignProbe, AlignVerdict, LocomotionKind, SkinInstance,
    ALIGN_SAMPLE_EVERY,
};

/// 网格局部包围盒：以原点为中心、半高 1 m 的盒子（角色高度量级）。
fn local_box() -> Aabb {
    Aabb::from_center_half(Vec3::ZERO, Vec3::new(0.4, 1.0, 0.4))
}

fn near(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() <= eps
}

#[test]
fn entity_and_mesh_move_together_yield_zero_drift() {
    let anchor = AlignAnchor::new(
        "tiger",
        Vec3::new(-5.6, 0.0, 0.0),
        Vec3::new(-5.6, 0.9, 0.0),
    );
    let mut probe = AlignProbe::new(LocomotionKind::Ground);

    let verdict = probe.observe(
        ALIGN_SAMPLE_EVERY,
        &anchor,
        Vec3::new(-2.6, 0.0, 0.0),
        Vec3::new(-2.6, 0.9, 0.0),
    );

    match verdict {
        AlignVerdict::Ok { drift } => assert!(drift < 1e-6, "同步平移应零漂移，实测 {drift}"),
        other => panic!("期望 Ok，实际 {other:?}"),
    }
    let stats = probe.stats();
    assert_eq!(stats.samples, 1);
    assert_eq!(stats.violations, 0);
    assert!(stats.peak < 1e-6);
}

#[test]
fn mesh_left_behind_is_a_violation_with_distance() {
    let anchor = AlignAnchor::new("tiger", Vec3::ZERO, Vec3::new(0.0, 0.9, 0.0));
    let mut probe = AlignProbe::new(LocomotionKind::Ground);

    // 实体走了 3 m，网格中心一动不动：drift = 3 m，远超 0.05 m。
    let verdict = probe.observe(
        30,
        &anchor,
        Vec3::new(3.0, 0.0, 0.0),
        Vec3::new(0.0, 0.9, 0.0),
    );

    match verdict {
        AlignVerdict::Violation { drift, threshold } => {
            assert!(near(drift, 3.0, 1e-5), "drift 应等于脱节距离，实测 {drift}");
            assert!(near(threshold, 0.05, 1e-6));
        }
        other => panic!("期望 Violation，实际 {other:?}"),
    }
    assert_eq!(probe.stats().violations, 1);
    assert!(near(probe.stats().peak, 3.0, 1e-5));
}

#[test]
fn threshold_follows_locomotion_kind() {
    let anchor = AlignAnchor::new("drone", Vec3::ZERO, Vec3::new(0.0, 1.2, 0.0));
    let entity_now = Vec3::new(0.10, 0.0, 0.0);

    let mut ground = AlignProbe::new(LocomotionKind::Ground);
    assert!(ground
        .observe(30, &anchor, entity_now, Vec3::new(0.0, 1.2, 0.0))
        .is_violation());

    let mut flying = AlignProbe::new(LocomotionKind::Flying);
    assert!(!flying
        .observe(30, &anchor, entity_now, Vec3::new(0.0, 1.2, 0.0))
        .is_violation());

    // 切档不重置计数：同一趟运行里起降都要累计。
    flying.observe(60, &anchor, entity_now, Vec3::new(0.0, 1.2, 0.0));
    let before = flying.stats();
    flying.set_kind(LocomotionKind::Ground);
    assert_eq!(flying.stats().samples, before.samples);
    assert_eq!(flying.stats().violations, before.violations);
    assert!(near(flying.threshold(), 0.05, 1e-6));
}

#[test]
fn off_beat_frames_are_skipped() {
    let anchor = AlignAnchor::new("tiger", Vec3::ZERO, Vec3::ZERO);
    let mut probe = AlignProbe::new(LocomotionKind::Ground);

    for frame in 1..ALIGN_SAMPLE_EVERY {
        assert_eq!(
            probe.observe(frame, &anchor, Vec3::new(9.0, 0.0, 0.0), Vec3::ZERO),
            AlignVerdict::Skipped
        );
    }
    let stats = probe.stats();
    assert_eq!(stats.samples, 0);
    assert_eq!(stats.violations, 0);
    assert_eq!(stats.peak, 0.0);
    assert!(stats.peak_name.is_empty());
}

#[test]
fn due_frames_are_on_a_fixed_cadence() {
    let probe = AlignProbe::new(LocomotionKind::Ground);
    assert!(probe.due(0));
    assert!(probe.due(ALIGN_SAMPLE_EVERY));
    assert!(probe.due(ALIGN_SAMPLE_EVERY * 2));
    assert!(!probe.due(ALIGN_SAMPLE_EVERY + 1));
    assert!(!probe.due(ALIGN_SAMPLE_EVERY - 1));
}

#[test]
fn peak_keeps_name_and_frame() {
    let mut probe = AlignProbe::new(LocomotionKind::Ground);
    let small = AlignAnchor::new("small", Vec3::ZERO, Vec3::ZERO);
    let big = AlignAnchor::new("big", Vec3::ZERO, Vec3::ZERO);

    probe.observe(30, &small, Vec3::new(0.20, 0.0, 0.0), Vec3::ZERO);
    probe.observe(60, &big, Vec3::new(1.50, 0.0, 0.0), Vec3::ZERO);
    probe.observe(90, &small, Vec3::new(0.10, 0.0, 0.0), Vec3::ZERO);

    let stats = probe.stats();
    assert!(near(stats.peak, 1.50, 1e-5));
    assert_eq!(stats.peak_name, "big");
    assert_eq!(stats.peak_frame, 60);
    assert_eq!(stats.samples, 3);
    assert_eq!(stats.violations, 3);
}

#[test]
fn invalid_inputs_do_not_pollute_stats() {
    let anchor = AlignAnchor::new("tiger", Vec3::ZERO, Vec3::ZERO);
    let mut probe = AlignProbe::new(LocomotionKind::Ground);

    assert_eq!(
        probe.observe(30, &anchor, Vec3::new(f32::NAN, 0.0, 0.0), Vec3::ZERO),
        AlignVerdict::Invalid
    );
    assert_eq!(
        probe.observe(30, &anchor, Vec3::ZERO, Vec3::new(f32::INFINITY, 0.0, 0.0)),
        AlignVerdict::Invalid
    );

    let stats = probe.stats();
    assert_eq!(stats.samples, 0);
    assert_eq!(stats.violations, 0);
    assert_eq!(stats.peak, 0.0);
}

#[test]
fn anchor_from_skin_uses_bind_matrices_and_skips_entity_less_skins() {
    let local = local_box();

    let mut skin = SkinInstance::new("tiger", 7);
    skin.bind_entity(
        3,
        Mat4::from_translation(Vec3::new(-5.6, 0.0, 0.0)),
        Mat4::IDENTITY,
    );

    // 网格绑定世界矩阵把局部中心抬到 0.9 m：基准偏移应是 0.9 m，而不是 0。
    skin.mesh_bind = Mat4::from_translation(Vec3::new(-5.6, 0.9, 0.0));
    let anchor = AlignAnchor::from_skin("tiger", &skin, &local).expect("有实体 + 有几何应可建基准");
    assert!(near(anchor.entity.x, -5.6, 1e-5));
    assert!(near(anchor.center.y, 0.9, 1e-5));
    assert!(near(anchor.bind_offset().length(), 0.9, 1e-5));

    // 网格中心同步跟随实体：模型矩阵 = entity_now · entity_bind⁻¹ · mesh_bind。
    let entity_now = Mat4::from_translation(Vec3::new(-2.6, 0.0, 0.0));
    let model = skin.model_world(Some(entity_now), skin.mesh_bind);
    let center_now = world_aabb_center(model, &local);
    let drift = anchor
        .drift(entity_now.w_axis.truncate(), center_now)
        .expect("有限输入");
    assert!(
        drift.length() < 1e-5,
        "模型跟随实体后应零漂移，实测 {drift:?}"
    );

    // 没有实体概念 / 空几何的蒙皮不参与断言。
    let orphan = SkinInstance::new("script-built", 9);
    assert!(AlignAnchor::from_skin("script-built", &orphan, &local).is_none());
    assert!(AlignAnchor::from_skin("tiger", &skin, &Aabb::EMPTY).is_none());
}

#[test]
fn world_aabb_center_follows_rotation_and_translation() {
    let local = Aabb::from_center_half(Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 2.0, 0.5));
    let model = Mat4::from_translation(Vec3::new(4.0, 1.0, -2.0))
        * Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2);
    let center = world_aabb_center(model, &local);
    assert!(near(center.x, 4.0, 1e-5));
    assert!(near(center.y, 1.0, 1e-5));
    assert!(near(center.z, -2.0, 1e-5));

    // 空盒退化为「原点被变换」，不 panic。
    let empty_center = world_aabb_center(
        Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0)),
        &Aabb::EMPTY,
    );
    assert!(near(empty_center.x, 1.0, 1e-5));
}

#[test]
fn hud_line_reports_cadence_counts_and_threshold() {
    let mut probe = AlignProbe::new(LocomotionKind::Ground);
    assert!(probe.hud_line().contains("采样 0"));
    assert!(probe.hud_line().contains("0.050m"));

    let anchor = AlignAnchor::new("tiger", Vec3::ZERO, Vec3::ZERO);
    probe.observe(30, &anchor, Vec3::new(0.0, 0.0, 0.0), Vec3::ZERO);
    probe.observe(60, &anchor, Vec3::new(0.5, 0.0, 0.0), Vec3::ZERO);

    let line = probe.hud_line();
    assert!(line.contains("采样 2"), "{line}");
    assert!(line.contains("违约 1"), "{line}");
    assert!(line.contains("tiger@f60"), "{line}");

    probe.reset();
    assert_eq!(probe.stats().samples, 0);
    assert!(probe.stats().peak_name.is_empty());
}
