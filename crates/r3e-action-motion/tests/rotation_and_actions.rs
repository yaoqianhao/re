//! 旋转（默认关 / 接触旋转 / 偏心冲量 / 脚本 cue / 斜坡 / 回正）与动作队列（P1 契约测试）。

mod common;

use common::{cmd, test_spec, BoxObj, FakeWorld};
use glam::{Quat, Vec3};
use r3e_action_motion::{
    ActionRequest, ContactKind, CueKind, CueRepeat, MotionCommand, MotionEvent, MotionProfile,
    MotionRuntime, MotionSpace, MotionSpec, MoveTier, NotifyCue, NotifyKey, RotationPolicy,
    RotationSpec, SpinSource,
};

const DT: f32 = 1.0 / 60.0;

fn approx(a: f32, b: f32, eps: f32) {
    assert!((a - b).abs() <= eps, "expected {b}, got {a} (eps {eps})");
}

fn settle(rt: &mut MotionRuntime, world: &FakeWorld) {
    for _ in 0..5 {
        rt.step(&cmd(DT), world);
    }
    assert!(rt.state().grounded);
}

fn yaw_quat(facing_deg: f32) -> Quat {
    Quat::from_rotation_y(facing_deg.to_radians())
}

fn tilt_angles(out_facing: f32, orientation: Quat) -> (f32, f32) {
    let t = yaw_quat(out_facing).inverse() * orientation;
    let pitch = 2.0 * t.x.atan2(t.w);
    let roll = 2.0 * t.z.atan2(t.w);
    (pitch, roll)
}

fn wall_world() -> FakeWorld {
    FakeWorld::new().with_boxes([BoxObj::solid(
        Vec3::new(-5.0, 0.0, 2.0),
        Vec3::new(5.0, 3.0, 5.0),
    )])
}

#[test]
fn rotation_default_off_is_yaw_only() {
    let world = wall_world();
    let spec = test_spec();
    assert!(!spec.rotation.enabled);
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);
    let mut c = cmd(DT);
    c.tier = MoveTier::Run;
    c.wish_dir = Vec3::new(1.0, 0.0, 1.0);
    for _ in 0..120 {
        let out = rt.step(&c, &world);
        assert_eq!(out.rotation_delta, Vec3::ZERO);
        assert_eq!(out.angular_velocity, Vec3::ZERO);
        assert_eq!(out.collision.rotation_delta, Vec3::ZERO);
        assert_eq!(out.collision.spin_source, SpinSource::None);
        let expected = yaw_quat(out.facing_deg);
        assert!((out.orientation - expected).length() < 1e-6);
    }
}

fn rotation_spec(policy: RotationPolicy, enabled: bool) -> MotionSpec {
    let mut spec = test_spec();
    spec.move_speed_cap = 10.0;
    spec.tiers.sprint = 10.0;
    spec.rotation = RotationSpec {
        enabled,
        contact_lever_gain: 1.0,
        angular_damping: 4.0,
        inertia_scale: 1.0,
        max_angular_speed: 6.0,
        max_tilt_deg: 25.0,
        max_contacts: 4,
        ..RotationSpec::default()
    };
    spec.default_rule.rotation = policy;
    spec
}

#[test]
fn contact_rotation_enabled_glancing_wall_and_policies() {
    let world = wall_world();
    let mut c = cmd(DT);
    c.tier = MoveTier::Sprint;
    c.tier_speed = Some(10.0);
    c.wish_dir = Vec3::new(1.0, 0.0, 1.0);

    // Resolve：斜向撞墙产生接触旋转
    let mut rt = MotionRuntime::new(
        rotation_spec(RotationPolicy::Resolve, true),
        Vec3::ZERO,
        0.0,
    )
    .unwrap();
    settle(&mut rt, &world);
    let mut hit_out = None;
    for _ in 0..120 {
        let out = rt.step(&c, &world);
        if out.collision.blocked {
            hit_out = Some(out);
            break;
        }
    }
    let out = hit_out.expect("should hit wall");
    assert!(out
        .collision
        .contacts
        .iter()
        .any(|k| k.kind == ContactKind::Wall));
    assert_eq!(out.collision.spin_source, SpinSource::ContactLever);
    assert!(out.angular_velocity.length() > 1e-3);
    assert!(out.collision.lever_arm != Vec3::ZERO);
    assert_eq!(out.collision.rotation_delta, out.rotation_delta);
    assert!(out.rotation_delta.length() > 0.0);
    assert_eq!(out.rotation_delta, out.angular_velocity * DT);
    // yaw 变化并入 facing（斜向擦墙的 yaw 自旋）
    assert!(out.rotation_delta.y.abs() > 1e-4);
    assert!(rt.stats().steps > 0);

    // Preserve / Off / enabled=false：接触不产生旋转
    for (policy, enabled) in [
        (RotationPolicy::Preserve, true),
        (RotationPolicy::Off, true),
        (RotationPolicy::Resolve, false),
    ] {
        let mut rt = MotionRuntime::new(rotation_spec(policy, enabled), Vec3::ZERO, 0.0).unwrap();
        settle(&mut rt, &world);
        for _ in 0..120 {
            let out = rt.step(&c, &world);
            assert_eq!(out.angular_velocity, Vec3::ZERO, "{policy:?}/{enabled}");
            assert_eq!(out.collision.spin_source, SpinSource::None);
            assert_eq!(out.rotation_delta, Vec3::ZERO);
        }
    }
}

fn cue_notify(clip: &str, name: &str, frame: u32) -> r3e_action_motion::MotionNotify {
    r3e_action_motion::MotionNotify {
        clip: clip.into(),
        frame,
        name: name.into(),
        payload: None,
    }
}

#[test]
fn impulse_offcenter_spin_respects_rotation_enabled() {
    let make = |enabled: bool| {
        let mut spec = rotation_spec(RotationPolicy::Resolve, enabled);
        spec.rotation.offcenter_spin_gain = 0.1;
        spec.notify_cues.insert(
            NotifyKey::new("Clip", "hit"),
            vec![NotifyCue {
                id: "imp".into(),
                kind: CueKind::Impulse,
                space: MotionSpace::EntityWorld,
                vector: Vec3::new(3.0, 0.0, 0.0),
                apply_point: Some(Vec3::new(0.0, 0.5, 0.2)),
                use_strength: false,
                use_mass: false,
                repeat: CueRepeat::Once,
                ..NotifyCue::default()
            }],
        );
        spec
    };

    let world = FakeWorld::new();
    let mut rt = MotionRuntime::new(make(true), Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);
    let facing_before = rt.state().facing_deg;
    let mut c = cmd(DT);
    c.notifies = vec![cue_notify("Clip", "hit", 0)];
    let out = rt.step(&c, &world);
    assert_eq!(out.collision.spin_source, SpinSource::ImpulseOffCenter);
    assert!(out.collision.lever_arm == Vec3::new(0.0, 0.5, 0.2));
    // p × (m·Δv) = (0,0.5,0.2) × (3,0,0) = (0, 0.6, -1.5); ×gain×inv_inertia
    let inv_i = 1.0 / (0.35_f32 * 0.35);
    let expected = Vec3::new(0.0, 0.6, -1.5) * 0.1 * inv_i;
    assert!((out.angular_velocity - expected).length() < 1e-3);
    assert_eq!(out.rotation_delta, out.angular_velocity * DT);
    assert!(out.facing_deg != facing_before);
    assert!(out.feet.x > 0.0);

    let mut rt = MotionRuntime::new(make(false), Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);
    let out = rt.step(&c, &world);
    assert_eq!(out.collision.spin_source, SpinSource::None);
    assert_eq!(out.angular_velocity, Vec3::ZERO);
    assert_eq!(out.rotation_delta, Vec3::ZERO);
    assert!(out.feet.x > 0.0);
}

#[test]
fn scripted_rotation_cues_instant_window_clamp_and_spin_lock() {
    let make = || {
        let mut spec = test_spec();
        spec.notify_cues.insert(
            NotifyKey::new("Clip", "turn"),
            vec![NotifyCue {
                id: "turn".into(),
                kind: CueKind::AddRotation,
                space: MotionSpace::EntityWorld,
                angular: Vec3::new(0.0, std::f32::consts::FRAC_PI_2, 0.0),
                duration: 0.0,
                repeat: CueRepeat::EveryLoop,
                ..NotifyCue::default()
            }],
        );
        spec.notify_cues.insert(
            NotifyKey::new("Clip", "spin"),
            vec![NotifyCue {
                id: "spin".into(),
                kind: CueKind::AddRotation,
                space: MotionSpace::EntityWorld,
                angular: Vec3::new(0.0, 20.0, 0.0),
                duration: 1.0,
                repeat: CueRepeat::EveryLoop,
                ..NotifyCue::default()
            }],
        );
        spec.notify_cues.insert(
            NotifyKey::new("Clip", "lock"),
            vec![NotifyCue {
                id: "lock".into(),
                kind: CueKind::Spin,
                space: MotionSpace::EntityWorld,
                angular: Vec3::ZERO,
                duration: 0.5,
                repeat: CueRepeat::EveryLoop,
                ..NotifyCue::default()
            }],
        );
        spec
    };
    let world = FakeWorld::new();

    // 瞬发 yaw +90°（脚本 cue 即使 rotation.enabled=false 也生效）
    let mut rt = MotionRuntime::new(make(), Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);
    let mut c = cmd(DT);
    c.notifies = vec![cue_notify("Clip", "turn", 0)];
    let out = rt.step(&c, &world);
    approx(out.rotation_delta.y, std::f32::consts::FRAC_PI_2, 1e-5);
    approx(out.facing_deg, 90.0, 1e-3);
    assert_eq!(out.collision.spin_source, SpinSource::Scripted);
    assert_eq!(
        out.angular_velocity,
        Vec3::ZERO,
        "instant rotation does not persist"
    );
    assert!((out.orientation - yaw_quat(90.0)).length() < 1e-4);

    // 窗口角速度 20 rad/s：超过 max_angular_speed=6 被夹紧并计 SpinClamped
    let mut rt = MotionRuntime::new(make(), Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);
    let mut clamped = false;
    for i in 0..30u32 {
        let mut cc = cmd(DT);
        cc.notifies = vec![cue_notify("Clip", "spin", i)];
        let out = rt.step(&cc, &world);
        assert!(out.angular_velocity.y <= 6.0 + 1e-4);
        assert!(out.angular_velocity.y >= -1e-6);
        if out.events.contains(&MotionEvent::SpinClamped) {
            clamped = true;
        }
    }
    assert!(clamped);
    assert!(rt.stats().spin_events >= 1);
    approx(rt.state().angular_velocity.y, 6.0, 1e-4);
    assert!(rt.state().facing_deg > 1.0);

    // Spin 窗口锁朝向：期间 face_target 不改朝向；到期后恢复追踪
    let mut rt = MotionRuntime::new(make(), Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);
    let mut lock_cmd = cmd(DT);
    lock_cmd.notifies = vec![cue_notify("Clip", "lock", 0)];
    rt.step(&lock_cmd, &world);
    for _ in 0..5 {
        let mut cc = cmd(DT);
        cc.face_target_deg = Some(90.0);
        let out = rt.step(&cc, &world);
        approx(out.facing_deg, 0.0, 1e-5);
    }
    let mut expired = false;
    for _ in 0..30 {
        let out = rt.step(&cmd(DT), &world);
        if out
            .events
            .iter()
            .any(|e| matches!(e, MotionEvent::CueExpired { cue_id } if cue_id == "lock"))
        {
            expired = true;
        }
    }
    assert!(expired);
    let mut cc = cmd(DT);
    cc.face_target_deg = Some(90.0);
    let out = rt.step(&cc, &world);
    approx(out.facing_deg, 12.0, 1e-3);
}

#[test]
fn slope_tilt_align_and_upright_restore_and_tilt_clamp() {
    // 20° 斜坡：站坡姿态向法线倾斜并标 SlopeAlign
    let ang = 20f32.to_radians();
    let slope_world = FakeWorld::new().with_ground_normal(Vec3::new(ang.sin(), ang.cos(), 0.0));
    let mut spec = test_spec();
    spec.rotation = RotationSpec {
        enabled: true,
        slope_tilt_align: 0.5,
        max_tilt_deg: 25.0,
        ..RotationSpec::default()
    };
    spec.default_rule.rotation = RotationPolicy::Resolve;
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    let mut saw_align = false;
    for _ in 0..5 {
        let out = rt.step(&cmd(DT), &slope_world);
        if out.collision.spin_source == SpinSource::SlopeAlign {
            saw_align = true;
        }
    }
    assert!(saw_align, "slope align should mark SlopeAlign");
    let out = rt.state();
    let (pitch, roll) = tilt_angles(out.facing_deg, out.orientation);
    assert!(pitch.abs() < 1e-4);
    assert!(
        roll.abs() > 0.05,
        "tilt should align to slope normal: {roll}"
    );
    assert!((-0.36..=0.0).contains(&roll));
}

#[test]
fn upright_restore_decays_tilt_and_max_tilt_clamps() {
    let mut spec = test_spec();
    spec.rotation = RotationSpec {
        enabled: true,
        upright_restore_rate: 5.0,
        max_tilt_deg: 25.0,
        ..RotationSpec::default()
    };
    spec.default_rule.rotation = RotationPolicy::Resolve;
    spec.notify_cues.insert(
        NotifyKey::new("Clip", "tilt"),
        vec![NotifyCue {
            id: "tilt".into(),
            kind: CueKind::AddRotation,
            space: MotionSpace::EntityWorld,
            angular: Vec3::new(0.2, 0.0, 0.0),
            duration: 0.0,
            repeat: CueRepeat::EveryLoop,
            ..NotifyCue::default()
        }],
    );
    spec.notify_cues.insert(
        NotifyKey::new("Clip", "huge"),
        vec![NotifyCue {
            id: "huge".into(),
            kind: CueKind::AddRotation,
            space: MotionSpace::EntityWorld,
            angular: Vec3::new(10.0, 0.0, 0.0),
            duration: 0.0,
            repeat: CueRepeat::EveryLoop,
            ..NotifyCue::default()
        }],
    );
    let world = FakeWorld::new();
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);

    let mut c = cmd(DT);
    c.notifies = vec![cue_notify("Clip", "tilt", 0)];
    let out = rt.step(&c, &world);
    let (p0, _) = tilt_angles(out.facing_deg, out.orientation);
    // 瞬发 0.2 rad 加上同帧回正 5·dt
    approx(p0, 0.2 - 5.0 * DT, 1e-3);
    assert_eq!(out.collision.spin_source, SpinSource::Scripted);
    let out2 = rt.step(&cmd(DT), &world);
    let (p1, _) = tilt_angles(out2.facing_deg, out2.orientation);
    assert!(p1 < p0 && p1 > 0.0);
    approx(p0 - p1, 5.0 * DT, 1e-3);
    for _ in 0..5 {
        rt.step(&cmd(DT), &world);
    }
    let (p2, _) = tilt_angles(rt.state().facing_deg, rt.state().orientation);
    approx(p2, 0.0, 1e-4);

    // 超大瞬发倾斜被夹到 max_tilt_deg=25°
    let mut huge = cmd(DT);
    huge.notifies = vec![cue_notify("Clip", "huge", 1)];
    let out = rt.step(&huge, &world);
    let (ph, _) = tilt_angles(out.facing_deg, out.orientation);
    approx(ph, 25f32.to_radians(), 1e-2);
}

#[test]
fn request_action_queue_and_cancel_flags() {
    let mut spec = test_spec();
    spec.actions.insert(
        "dodge".into(),
        MotionProfile {
            drive: r3e_action_motion::MotionDrive::Velocity {
                speed: 2.0,
                ramp: 0.2,
            },
            ..MotionProfile::default()
        },
    );
    let world = FakeWorld::new();
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);

    assert!(rt.request_action(ActionRequest::new("dodge")));
    assert!(rt.cancel_action(), "queued action can be cancelled");
    let out = rt.step(&cmd(DT), &world);
    assert!(!out.events.contains(&MotionEvent::ActionStart));
    assert_eq!(rt.state().action, None);

    assert!(rt.request_action(ActionRequest::new("dodge")));
    let out = rt.step(
        &MotionCommand {
            dt: DT,
            ..Default::default()
        },
        &world,
    );
    assert!(out.events.contains(&MotionEvent::ActionStart));
    assert!(out.action.is_some());
    assert!(rt.cancel_action(), "active action can be cancelled");
    let out = rt.step(&cmd(DT), &world);
    assert!(out.events.contains(&MotionEvent::ActionCancelled));
    assert_eq!(rt.state().action, None);
    assert!(!rt.cancel_action());
}
