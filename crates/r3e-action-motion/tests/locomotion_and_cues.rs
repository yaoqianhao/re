//! 行走 / 跳跃 / 动作驱动与取消策略 / notify cue 语义（P1 契约测试）。

mod common;

use common::{cmd, test_spec, FakeWorld};
use glam::Vec3;
use r3e_action_motion::{
    ActionRequest, CancelPolicy, CueKind, CueRepeat, MotionDrive, MotionEvent, MotionNotify,
    MotionProfile, MotionRuntime, MotionSpace, MotionSpec, MoveTier, NotifyCue, NotifyKey,
};

const DT: f32 = 1.0 / 60.0;

fn approx(a: f32, b: f32, eps: f32) {
    assert!((a - b).abs() <= eps, "expected {b}, got {a} (eps {eps})");
}

fn settled(rt: &mut MotionRuntime, world: &FakeWorld) {
    for _ in 0..4 {
        rt.step(&cmd(DT), world);
    }
    assert!(rt.state().grounded);
}

#[test]
fn walk_accel_decel_analog_and_tier_speed() {
    let world = FakeWorld::new();
    let spec = test_spec();
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    settled(&mut rt, &world);

    let mut c = cmd(DT);
    c.tier = MoveTier::Run;
    c.wish_dir = Vec3::Z;
    let out = rt.step(&c, &world);
    approx(out.desired_speed, 3.0, 1e-4);
    approx(out.speed, 20.0 * DT, 1e-4);
    assert_eq!(out.move_dir, Vec3::Z);
    approx(out.facing_deg, 0.0, 1e-4);

    // 收敛到档位上限
    for _ in 0..20 {
        rt.step(&c, &world);
    }
    approx(rt.state().speed, 3.0, 1e-4);

    // 模拟量输入（长度 0.5 → 目标 1.5）
    let mut analog = cmd(DT);
    analog.tier = MoveTier::Run;
    analog.wish_dir = Vec3::Z * 0.5;
    for _ in 0..20 {
        rt.step(&analog, &world);
    }
    approx(rt.state().speed, 1.5, 1e-3);
    assert_eq!(rt.state().desired_speed, 1.5);

    // 松手：按 decel 收敛到 0
    let out = rt.step(&cmd(DT), &world);
    assert!(out.speed < 1.5);
    approx(1.5 - out.speed, 30.0 * DT, 1e-4);
    for _ in 0..10 {
        rt.step(&cmd(DT), &world);
    }
    approx(rt.state().speed, 0.0, 1e-5);

    // tier_speed 覆盖并被 move_speed_cap 截断
    let mut fast = cmd(DT);
    fast.tier_speed = Some(99.0);
    fast.wish_dir = Vec3::Z;
    for _ in 0..60 {
        rt.step(&fast, &world);
    }
    approx(rt.state().speed, 4.5, 1e-4);
}

#[test]
fn facing_turns_toward_wish_and_face_target() {
    let world = FakeWorld::new();
    let mut spec = test_spec();
    spec.turn_rate_deg = 720.0;
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    settled(&mut rt, &world);

    let mut c = cmd(DT);
    c.tier = MoveTier::Walk;
    c.wish_dir = Vec3::X;
    let out = rt.step(&c, &world);
    approx(out.facing_deg, 12.0, 1e-3); // 720°/s * 1/60 = 12°
    assert!(out.velocity_xz.x > 0.0);
    for _ in 0..20 {
        rt.step(&c, &world);
    }
    approx(rt.state().facing_deg, 90.0, 1e-3);

    // face_target_deg 优先于移动方向
    let mut f = cmd(DT);
    f.tier = MoveTier::Walk;
    f.wish_dir = Vec3::Z;
    f.face_target_deg = Some(-180.0);
    for _ in 0..30 {
        rt.step(&f, &world);
    }
    approx(rt.state().facing_deg, 180.0, 1e-3);

    // face_target_x/z
    let mut f2 = cmd(DT);
    f2.face_target_x = Some(-1.0);
    f2.face_target_z = Some(0.0);
    for _ in 0..30 {
        rt.step(&f2, &world);
    }
    approx(rt.state().facing_deg.abs(), 90.0, 1e-3);

    // 朝向只影响 yaw：orientation 与 yaw_quat 一致
    let yaw = rt.state().facing_deg.to_radians();
    let expected = glam::Quat::from_rotation_y(yaw);
    let q = rt.state().orientation;
    assert!((q.x - expected.x).abs() < 1e-4 && (q.y - expected.y).abs() < 1e-4);
}

#[test]
fn jump_arc_phases_events_and_air_jump_rejected() {
    let world = FakeWorld::new();
    let mut rt = MotionRuntime::new(test_spec(), Vec3::ZERO, 0.0).unwrap();
    settled(&mut rt, &world);

    let mut jump_cmd = cmd(DT);
    jump_cmd.jump = true;
    let out = rt.step(&jump_cmd, &world);
    assert!(out.events.contains(&MotionEvent::Takeoff));
    assert_eq!(out.jump.phase, r3e_action_motion::JumpPhase::Ascent);
    assert!(!out.grounded);
    assert!(!out.jump.land_speed.is_some() || out.jump.land_speed.unwrap() < 0.0);
    approx(out.vertical_speed, 6.0, 1e-3);
    approx(out.jump.configured_height, 0.9, 1e-5);
    assert_eq!(rt.stats().jumps, 1);

    let mut saw_apex = false;
    let mut saw_land = false;
    let mut land_frame = None;
    let mut apex_at = None;
    let mut max_h = 0.0f32;
    for i in 1..120 {
        let mut c = cmd(DT);
        if i == 10 {
            c.jump = true; // 空中二段跳必须被拒
        }
        let out = rt.step(&c, &world);
        max_h = max_h.max(out.jump.max_height);
        if out.events.contains(&MotionEvent::Apex) && !saw_apex {
            saw_apex = true;
            apex_at = Some(i);
            assert_eq!(out.jump.phase, r3e_action_motion::JumpPhase::Apex);
            assert!(out.jump.apex_speed.unwrap() <= 0.0);
        }
        if out.events.contains(&MotionEvent::Land) && !saw_land {
            saw_land = true;
            land_frame = Some(i);
            assert_eq!(out.jump.phase, r3e_action_motion::JumpPhase::Land);
            assert!(out.jump.land_speed.unwrap() < 0.0);
            assert!(out.jump.air_time > 0.5);
        }
        if let Some(lf) = land_frame {
            if i == lf + 1 {
                assert_eq!(out.jump.phase, r3e_action_motion::JumpPhase::Grounded);
                break;
            }
        }
    }
    assert!(saw_apex && saw_land, "apex={saw_apex} land={saw_land}");
    assert!(apex_at.unwrap() > 10 && apex_at.unwrap() < 30);
    assert!((0.85..=1.05).contains(&max_h), "max height {max_h}");
    assert_eq!(rt.stats().jumps, 1, "air jump must be rejected");

    // 落地后可再次起跳
    let mut again = cmd(DT);
    again.jump = true;
    let out = rt.step(&again, &world);
    assert!(out.events.contains(&MotionEvent::Takeoff));
    assert_eq!(rt.stats().jumps, 2);
}

fn action_spec() -> MotionSpec {
    let mut spec = test_spec();
    spec.actions.insert(
        "dodge".into(),
        MotionProfile {
            drive: MotionDrive::Velocity {
                speed: 4.0,
                ramp: 0.35,
            },
            base_speed: Some(4.0),
            cancel_policy: CancelPolicy::Decay,
            ..MotionProfile::default()
        },
    );
    spec.actions.insert(
        "dash_comp".into(),
        MotionProfile {
            drive: MotionDrive::Distance {
                total: Vec3::new(0.0, 0.0, 4.0),
                duration: 1.0,
                ease: r3e_action_motion::Ease::Linear,
            },
            base_speed: Some(4.0),
            cancel_policy: CancelPolicy::Complete,
            ..MotionProfile::default()
        },
    );
    let base = spec.actions["dash_comp"].clone();
    spec.actions.insert(
        "dash_freeze".into(),
        MotionProfile {
            cancel_policy: CancelPolicy::Freeze,
            ..base.clone()
        },
    );
    spec.actions.insert(
        "dash_decay".into(),
        MotionProfile {
            cancel_policy: CancelPolicy::Decay,
            ..base.clone()
        },
    );
    spec.actions.insert(
        "kick".into(),
        MotionProfile {
            drive: MotionDrive::Impulse {
                delta: Vec3::new(0.0, 0.0, 1.5),
            },
            cancel_policy: CancelPolicy::Freeze,
            ..MotionProfile::default()
        },
    );
    spec.actions.insert(
        "lock_dash".into(),
        MotionProfile {
            lock_facing: true,
            cancel_policy: CancelPolicy::Freeze,
            ..base
        },
    );
    spec
}

#[test]
fn action_velocity_ramp_reports_and_anim_rate() {
    let world = FakeWorld::new();
    let mut rt = MotionRuntime::new(action_spec(), Vec3::ZERO, 0.0).unwrap();
    settled(&mut rt, &world);

    let mut c = cmd(DT);
    c.tier = MoveTier::Run;
    c.wish_dir = Vec3::Z; // 动作期间不叠加行走
    c.action = Some(ActionRequest {
        id: "dodge".into(),
        dir_hint: Vec3::Z,
        speed_scale: 1.0,
    });
    let out = rt.step(&c, &world);
    assert!(out.events.contains(&MotionEvent::ActionStart));
    let report = out.action.clone().unwrap();
    assert_eq!(report.id, "dodge");
    assert!(!report.finished);
    approx(report.elapsed, DT, 1e-5);
    approx(report.duration, 0.35, 1e-5);
    approx(out.speed, 4.0 * DT / (2.0 * 0.35), 1e-3);
    approx(out.anim_rate_hint, out.speed / 4.0, 1e-4);

    let mut finished = false;
    let mut end_events = 0;
    let mut finish_feet_z = 0.0f32;
    for _ in 0..30 {
        let cc = cmd(DT);
        let out = rt.step(&cc, &world);
        if out.events.contains(&MotionEvent::ActionEnd) {
            finished = true;
            end_events += 1;
            finish_feet_z = out.feet.z;
            let rep = out.action.unwrap();
            assert!(rep.finished && !rep.cancelled);
            approx(rep.elapsed, 0.35, 1e-4);
        }
    }
    assert!(finished && end_events == 1);
    assert_eq!(rt.state().action, None);
    approx(finish_feet_z, 0.7, 0.02); // 三角速度曲线面积
    assert_eq!(rt.stats().steps, 4 + 1 + 30);
}

#[test]
fn action_cancel_policies_complete_freeze_decay() {
    for (name, expect_z) in [
        ("dash_comp", 4.0f32),
        ("dash_freeze", 1.0f32),
        ("dash_decay", 2.5f32),
    ] {
        let world = FakeWorld::new();
        let mut rt = MotionRuntime::new(action_spec(), Vec3::ZERO, 0.0).unwrap();
        settled(&mut rt, &world);
        assert!(rt.request_action(ActionRequest::new(name)));
        for _ in 0..15 {
            rt.step(&cmd(DT), &world);
        }
        approx(rt.state().feet.z, 1.0, 0.01);
        assert!(rt.cancel_action());
        let mut c = cmd(DT);
        c.cancel_action = true;
        let out = rt.step(&c, &world);
        assert!(out.events.contains(&MotionEvent::ActionCancelled));
        let rep = out.action.clone().unwrap();
        assert!(rep.finished && rep.cancelled);
        assert_eq!(rt.state().action, None);
        approx(out.feet.z, expect_z, 0.02);
        assert_eq!(rt.stats().action_cancels, 1);
        let _ = name;
    }
}

#[test]
fn action_impulse_finishes_same_frame_and_lock_facing() {
    let world = FakeWorld::new();
    let mut rt = MotionRuntime::new(action_spec(), Vec3::ZERO, 0.0).unwrap();
    settled(&mut rt, &world);

    let mut c = cmd(DT);
    c.action = Some(ActionRequest {
        id: "kick".into(),
        dir_hint: Vec3::X, // 面朝 +X（yaw=90°）
        speed_scale: 1.0,
    });
    let out = rt.step(&c, &world);
    assert!(out.events.contains(&MotionEvent::ActionStart));
    assert!(out.events.contains(&MotionEvent::ActionEnd));
    let rep = out.action.unwrap();
    assert!(rep.finished && !rep.cancelled && rep.duration == 0.0);
    approx(out.feet.x, 1.5, 0.02);
    assert_eq!(rt.state().action, None);

    // lock_facing：动作期间面朝动作起始 yaw，不被 face_target / wish 改
    let mut c2 = cmd(DT);
    c2.action = Some(ActionRequest {
        id: "lock_dash".into(),
        dir_hint: Vec3::X,
        speed_scale: 1.0,
    });
    let out = rt.step(&c2, &world);
    approx(out.facing_deg, 90.0, 1e-3);
    let facing_start = out.facing_deg;
    for _ in 0..5 {
        let mut cc = cmd(DT);
        cc.face_target_deg = Some(-90.0);
        cc.wish_dir = Vec3::Z;
        let out = rt.step(&cc, &world);
        approx(out.facing_deg, facing_start, 1e-4);
    }
}

fn notify(clip: &str, name: &str, frame: u32, payload: Option<&str>) -> MotionNotify {
    MotionNotify {
        clip: clip.into(),
        frame,
        name: name.into(),
        payload: payload.map(|s| s.to_string()),
    }
}

fn cue_spec() -> MotionSpec {
    let mut spec = test_spec();
    spec.actions.insert(
        "go".into(),
        MotionProfile {
            drive: MotionDrive::Velocity {
                speed: 0.0,
                ramp: 0.1,
            },
            cancel_policy: CancelPolicy::Freeze,
            ..MotionProfile::default()
        },
    );
    let mut cues = std::collections::BTreeMap::new();
    cues.insert(
        NotifyKey::new("Clip", "push"),
        vec![NotifyCue {
            id: "acc".into(),
            kind: CueKind::Accel,
            space: MotionSpace::EntityForward,
            vector: Vec3::new(0.0, 0.0, 8.0),
            duration: 0.12,
            scale: 1.0,
            use_strength: false,
            use_mass: false,
            repeat: CueRepeat::EveryLoop,
            ..NotifyCue::default()
        }],
    );
    cues.insert(
        NotifyKey::new("Clip", "imp"),
        vec![NotifyCue {
            id: "imp".into(),
            kind: CueKind::Impulse,
            space: MotionSpace::EntityWorld,
            vector: Vec3::new(3.0, 0.0, 0.0),
            duration: 0.0,
            scale: 1.0,
            use_strength: false,
            use_mass: false,
            repeat: CueRepeat::Once,
            ..NotifyCue::default()
        }],
    );
    cues.insert(
        NotifyKey::new("Clip", "disp"),
        vec![NotifyCue {
            id: "disp".into(),
            kind: CueKind::AddDisplacement,
            space: MotionSpace::EntityWorld,
            vector: Vec3::new(0.0, 0.0, 2.0),
            duration: 0.0,
            scale: 1.0,
            repeat: CueRepeat::Once,
            ..NotifyCue::default()
        }],
    );
    spec.notify_cues = cues;
    spec
}

#[test]
fn notify_cues_payload_dedup_and_effects() {
    let world = FakeWorld::new();
    let mut rt = MotionRuntime::new(cue_spec(), Vec3::ZERO, 0.0).unwrap();
    settled(&mut rt, &world);

    // 窗口 accel + payload scale 覆盖 + 未知键忽略；同帧重复 notify 去重
    let mut c = cmd(DT);
    c.notifies = vec![
        notify("Clip", "push", 1, Some(r#"{"scale":0.5,"unknown":1}"#)),
        notify("Clip", "push", 1, None),
        notify("Nope", "unknown", 1, None),
    ];
    let out = rt.step(&c, &world);
    assert!(out.events.contains(&MotionEvent::NotifyCue {
        cue_id: "acc".into()
    }));
    assert_eq!(rt.stats().cues_applied, 1);
    assert_eq!(rt.stats().cues_rejected, 1, "unknown key rejected");
    approx(out.velocity_xz.z, 8.0 * 0.5 * DT, 1e-4);
    assert_eq!(rt.state().active_cues.len(), 1);

    // 窗口持续 0.12s：约 8 帧后到期并产生 CueExpired（不再重新触发）
    let mut expired = 0;
    for _ in 0..12 {
        let cc = cmd(DT);
        let out = rt.step(&cc, &world);
        if out
            .events
            .iter()
            .any(|e| matches!(e, MotionEvent::CueExpired { cue_id } if cue_id == "acc"))
        {
            expired += 1;
        }
    }
    assert_eq!(expired, 1);
    assert!(rt.state().active_cues.is_empty());

    // 非法 payload / 类型错 / 超限 → cues_rejected
    let before_rej = rt.stats().cues_rejected;
    let mut bad = cmd(DT);
    bad.notifies = vec![
        notify("Clip", "push", 100, Some("not-json")),
        notify("Clip", "push", 101, Some(r#"{"scale":"big"}"#)),
        notify("Clip", "push", 102, Some(r#"{"scale":999}"#)),
        notify("Clip", "push", 103, Some(r#"{"vector":[1,2]}"#)),
    ];
    let _ = rt.step(&bad, &world);
    assert_eq!(rt.stats().cues_rejected, before_rej + 4);

    // Impulse（Once）：触发一次后同 generation 再触发被忽略；新动作重置
    let mut imp_cmd = cmd(DT);
    imp_cmd.notifies = vec![notify("Clip", "imp", 1, None)];
    let before_x = rt.state().feet.x;
    let out = rt.step(&imp_cmd, &world);
    approx(out.feet.x - before_x, 3.0 * DT, 1e-3);
    let applied_after_first = rt.stats().cues_applied;
    let out2 = rt.step(&imp_cmd, &world);
    assert_eq!(rt.stats().cues_applied, applied_after_first);
    assert!(!out2
        .events
        .iter()
        .any(|e| matches!(e, MotionEvent::NotifyCue { cue_id } if cue_id == "imp")));
    // 新动作 → generation++ → once 可再触发
    let mut go = cmd(DT);
    go.action = Some(ActionRequest::new("go"));
    rt.step(&go, &world);
    let out3 = rt.step(&imp_cmd, &world);
    assert!(out3
        .events
        .iter()
        .any(|e| matches!(e, MotionEvent::NotifyCue { cue_id } if cue_id == "imp")));
    assert_eq!(rt.stats().cues_applied, applied_after_first + 1);

    // AddDisplacement：直接并入本帧位移
    let mut disp = cmd(DT);
    disp.notifies = vec![notify("Clip", "disp", 9, None)];
    let before_z = rt.state().feet.z;
    let out = rt.step(&disp, &world);
    approx(out.feet.z - before_z, 2.0, 1e-2);
    approx(out.collision.applied_delta.z, 2.0, 1e-2);
}

#[test]
fn gravity_scale_cue_linear_return() {
    let mut spec = test_spec();
    spec.notify_cues.insert(
        NotifyKey::new("Clip", "float"),
        vec![NotifyCue {
            id: "lowg".into(),
            kind: CueKind::SetGravityScale,
            duration: 0.1,
            scale: 0.0,
            repeat: CueRepeat::EveryLoop,
            ..NotifyCue::default()
        }],
    );
    let world = FakeWorld::new();
    let mut rt = MotionRuntime::new(spec, Vec3::new(0.0, 5.0, 0.0), 0.0).unwrap();
    let mut c = cmd(DT);
    c.notifies = vec![notify("Clip", "float", 0, None)];
    let out = rt.step(&c, &world);
    // 首帧因子 = scale = 0 → 重力关闭，竖直速度保持 0
    approx(out.vertical_speed, 0.0, 1e-5);
    assert_eq!(out.feet.y, 5.0);
    // 后续帧因子线性回到 1：竖直速度随帧增大（但小于纯重力）
    let out2 = rt.step(&cmd(DT), &world);
    assert!(out2.vertical_speed < 0.0);
    assert!(out2.vertical_speed > -20.0 * 2.0 * DT);
    assert_eq!(rt.state().jump.phase, r3e_action_motion::JumpPhase::Fall);
}
