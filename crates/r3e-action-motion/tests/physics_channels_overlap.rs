//! 频道 / filter / 传感器 / 重叠去穿 / 端口预算 / 阻挡策略（P1 契约测试）。

mod common;

use common::{cmd, test_spec, BoxObj, FakeWorld};
use glam::Vec3;
use r3e_action_motion::{
    ActionRequest, CancelPolicy, CollisionFilter, MotionDrive, MotionEvent, MotionProfile,
    MotionRuntime, MoveTier, OverlapResolve, RuleOverride, RuleSelector, VelocityPolicy,
};
use r3e_core::{ChannelMask, ChannelRegistry, CollisionClass};
use r3e_physics::port::PortCaps;

const DT: f32 = 1.0 / 60.0;

fn approx(a: f32, b: f32, eps: f32) {
    assert!((a - b).abs() <= eps, "expected {b}, got {a} (eps {eps})");
}

fn channel_masks() -> (ChannelMask, ChannelMask) {
    let reg = ChannelRegistry::from_names(["red", "blue"]).unwrap();
    let red = ChannelMask::from_names(&["red".to_string()], &reg).unwrap();
    let blue = ChannelMask::from_names(&["blue".to_string()], &reg).unwrap();
    (red, blue)
}

fn override_with(channels: Option<ChannelMask>) -> RuleOverride {
    RuleOverride {
        id: "ov".into(),
        apply_to: RuleSelector::CharacterId("x".into()),
        channels: Some(channels),
        ..Default::default()
    }
}

fn settle(rt: &mut MotionRuntime, world: &FakeWorld) {
    for _ in 0..4 {
        rt.step(&cmd(DT), world);
    }
}

#[test]
fn channel_objects_only_block_in_same_channel_and_solid_always_blocks() {
    let (red, _blue) = channel_masks();
    let world = FakeWorld::new().with_boxes([BoxObj::channel(
        Vec3::new(2.0, 0.0, -1.0),
        Vec3::new(3.0, 3.0, 1.0),
        "red",
    )
    .with_node(11)]);
    let mut c = cmd(DT);
    c.tier = MoveTier::Walk;
    c.wish_dir = Vec3::X;

    // 默认频道：红频道墙被忽略，可以穿过
    let mut rt = MotionRuntime::new(test_spec(), Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);
    for _ in 0..120 {
        rt.step(&c, &world);
    }
    assert!(rt.state().feet.x > 2.5, "default channel passes red wall");

    // 切到 red：被挡在墙前，记录 Wall 接触
    let mut rt = MotionRuntime::new(test_spec(), Vec3::ZERO, 0.0).unwrap();
    rt.set_base_channels(red);
    settle(&mut rt, &world);
    let mut saw_block = false;
    let mut saw_event = false;
    for _ in 0..120 {
        let out = rt.step(&c, &world);
        if out.collision.blocked {
            saw_block = true;
            if !out.collision.contacts.is_empty() {
                let contact = &out.collision.contacts[0];
                assert_eq!(contact.kind, r3e_action_motion::ContactKind::Wall);
                assert_eq!(contact.node, 11);
                assert!(contact.normal.x < -0.9);
            }
        }
        if out.events.contains(&MotionEvent::Blocked) {
            saw_event = true;
        }
    }
    assert!(saw_block && saw_event);
    approx(rt.state().feet.x, 2.0 - 0.35, 0.02);
    assert!(rt.stats().blocked > 0);

    // Solid：即使 pass_all 也不能穿过
    let solid_world = FakeWorld::new().with_boxes([BoxObj::solid(
        Vec3::new(2.0, 0.0, -1.0),
        Vec3::new(3.0, 3.0, 1.0),
    )]);
    let mut rt = MotionRuntime::new(test_spec(), Vec3::ZERO, 0.0).unwrap();
    rt.set_rule_override(Some(RuleOverride {
        id: "pass".into(),
        apply_to: RuleSelector::CharacterId("x".into()),
        filter: Some(CollisionFilter {
            pass_all: true,
            ..CollisionFilter::default()
        }),
        ..Default::default()
    }));
    settle(&mut rt, &solid_world);
    for _ in 0..120 {
        rt.step(&c, &solid_world);
    }
    approx(rt.state().feet.x, 2.0 - 0.35, 0.02);

    // None：任何频道/过滤都不碰撞
    let none_world = FakeWorld::new().with_boxes([BoxObj::new(
        Vec3::new(2.0, 0.0, -1.0),
        Vec3::new(3.0, 3.0, 1.0),
        CollisionClass::None,
    )]);
    let mut rt = MotionRuntime::new(test_spec(), Vec3::ZERO, 0.0).unwrap();
    rt.set_base_channels(red);
    settle(&mut rt, &none_world);
    for _ in 0..120 {
        rt.step(&c, &none_world);
    }
    assert!(rt.state().feet.x > 2.5);
}

#[test]
fn rule_layers_channels_changed_and_channel_switches() {
    let (red, blue) = channel_masks();
    let world = FakeWorld::new();
    let mut spec = test_spec();
    spec.character_rules.push(RuleOverride {
        id: "boss_rule".into(),
        apply_to: RuleSelector::Tag("boss".into()),
        channels: Some(Some(blue)),
        ..Default::default()
    });
    spec.actions.insert(
        "dash".into(),
        MotionProfile {
            drive: MotionDrive::Velocity {
                speed: 2.0,
                ramp: 0.1,
            },
            rule: Some(RuleOverride {
                id: "dash_ch".into(),
                apply_to: RuleSelector::ActionId("dash".into()),
                channels: Some(Some(red)),
                ..Default::default()
            }),
            cancel_policy: CancelPolicy::Freeze,
            ..MotionProfile::default()
        },
    );
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);
    assert_eq!(rt.state().active_channels, ChannelMask::DEFAULT);

    // 标签规则 → blue
    rt.set_character_identity("hero", vec!["boss".into()]);
    let out = rt.step(&cmd(DT), &world);
    assert!(out.channel_changed);
    assert_eq!(out.active_channels, blue);
    assert_eq!(out.view_channels, blue);
    assert_eq!(rt.stats().channel_switches, 1);

    // 动作规则覆盖 → red；动作结束回落到 blue
    let mut c = cmd(DT);
    c.action = Some(ActionRequest::new("dash"));
    let out = rt.step(&c, &world);
    assert_eq!(out.active_channels, red);
    assert!(out.channel_changed);
    for _ in 0..10 {
        rt.step(&cmd(DT), &world);
    }
    let out = rt.step(&cmd(DT), &world);
    assert_eq!(out.active_channels, blue);

    // 运行期覆盖：Some(None) 清空 rule channels → 回落到 base
    rt.set_base_channels(red);
    rt.set_rule_override(Some(override_with(None)));
    let out = rt.step(&cmd(DT), &world);
    assert_eq!(out.active_channels, red);
    assert!(out.channel_changed);
    // 独立视野频道：不影响碰撞
    rt.set_view_channels(Some(blue));
    let out = rt.step(&cmd(DT), &world);
    assert_eq!(out.active_channels, red);
    assert_eq!(out.view_channels, blue);
    assert_eq!(out.state.view_channels, blue);
    assert!(out.channel_changed);
    rt.set_rule_override(None);
    let out = rt.step(&cmd(DT), &world);
    // 标签规则仍生效 → blue 覆盖 base(red)
    assert_eq!(out.active_channels, blue);
    assert_eq!(out.view_channels, blue);
}

#[test]
fn sensors_enter_exit_with_channel_and_ignore_sensors() {
    let (red, _blue) = channel_masks();
    let sensor =
        BoxObj::sensor(Vec3::new(-0.5, 0.0, -0.5), Vec3::new(0.5, 2.0, 0.5), "red").with_node(77);
    let world = FakeWorld::new().with_boxes([sensor]);
    let mut rt = MotionRuntime::new(test_spec(), Vec3::ZERO, 0.0).unwrap();

    // 默认频道：红 sensor 不可感知
    let out = rt.step(&cmd(DT), &world);
    assert!(out.sensors.is_empty());
    assert!(!out
        .events
        .iter()
        .any(|e| matches!(e, MotionEvent::SensorEnter { .. })));

    // 切到 red：SensorEnter
    let mut c = cmd(DT);
    c.channels = Some(red);
    let out = rt.step(&c, &world);
    assert!(out
        .events
        .iter()
        .any(|e| matches!(e, MotionEvent::SensorEnter { node: 77, .. })));
    assert_eq!(out.sensors.len(), 1);

    // ignore_sensors：退出
    rt.set_rule_override(Some(RuleOverride {
        id: "ign".into(),
        apply_to: RuleSelector::CharacterId("x".into()),
        filter: Some(CollisionFilter {
            ignore_sensors: true,
            ..CollisionFilter::default()
        }),
        ..Default::default()
    }));
    let out = rt.step(&c, &world);
    assert!(out
        .events
        .iter()
        .any(|e| matches!(e, MotionEvent::SensorExit { node: 77, .. })));
    assert!(out.sensors.is_empty());
    rt.set_rule_override(None);

    // 切回默认频道：离开前先重新感知（仍在红 sensor 内）→ Enter，再切回 → Exit
    let out = rt.step(&c, &world);
    assert!(out
        .events
        .iter()
        .any(|e| matches!(e, MotionEvent::SensorEnter { node: 77, .. })));
    let mut back = cmd(DT);
    back.channels = Some(ChannelMask::DEFAULT);
    let out = rt.step(&back, &world);
    assert!(out
        .events
        .iter()
        .any(|e| matches!(e, MotionEvent::SensorExit { node: 77, .. })));
}

#[test]
fn filter_unsupported_never_moves_silently() {
    let (red, _blue) = channel_masks();
    let world = FakeWorld::new().with_caps(PortCaps {
        collision_filter: false,
        channels: false,
        ..PortCaps::FULL
    });
    let mut rt = MotionRuntime::new(test_spec(), Vec3::ZERO, 0.0).unwrap();
    let mut c = cmd(DT);
    c.tier = MoveTier::Run;
    c.wish_dir = Vec3::X;
    // 默认 filter 受支持：正常移动
    let out = rt.step(&c, &world);
    assert!(out.feet.x > 0.0);
    assert_eq!(rt.stats().filter_fallbacks, 0);

    // 非默认频道但端口不支持：不移动、计数 +1
    let mut c2 = c.clone();
    c2.channels = Some(red);
    let before = rt.state().feet;
    let out = rt.step(&c2, &world);
    assert_eq!(
        out.feet, before,
        "must not move silently when filter unsupported"
    );
    assert!(out.collision.applied_delta == Vec3::ZERO);
    assert!(rt.stats().filter_fallbacks >= 1);
}

#[test]
fn filter_change_ignores_touch_only_overlap_like_ground() {
    let (red, _blue) = channel_masks();
    let world = FakeWorld::new().with_touch_only_overlap(true);
    let mut rt = MotionRuntime::new(test_spec(), Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);
    let mut c = cmd(DT);
    c.channels = Some(red);
    c.tier = MoveTier::Walk;
    c.wish_dir = Vec3::Z;
    let out = rt.step(&c, &world);
    assert!(
        !out.collision.overlapped,
        "贴合地面不算嵌在障碍内部，不得标记卡死"
    );
    assert!(!out.events.contains(&MotionEvent::OverlapStuck));
    assert_eq!(rt.stats().overlap_stuck_frames, 0);
    assert!(out.feet.z > 0.0, "切换频道当帧仍应能正常移动");
}

#[test]
fn depenetration_success_and_partial_budget_failure_then_escape() {
    let (red, _blue) = channel_masks();

    // 浅重叠：depth=0.15，去穿成功
    let shallow = FakeWorld::new().with_boxes([BoxObj::channel(
        Vec3::new(0.2, 0.0, -1.0),
        Vec3::new(1.2, 3.0, 1.0),
        "red",
    )
    .with_node(5)]);
    let mut rt = MotionRuntime::new(test_spec(), Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &shallow);
    let mut c = cmd(DT);
    c.channels = Some(red);
    let out = rt.step(&c, &shallow);
    assert!(out.collision.depenetrated);
    assert!(!out.collision.overlapped);
    assert!(out.events.iter().any(|e| matches!(
        e,
        MotionEvent::Depenetrated { distance } if (*distance - 0.16).abs() < 0.03
    )));
    approx(out.feet.x, -0.16, 0.03);
    assert_eq!(rt.stats().depenetrations, 1);
    assert_eq!(rt.stats().overlap_stuck_frames, 0);

    // 深重叠（需要 > radius*2=0.7）：去穿失败不瞬移；只允许脱出
    let deep = FakeWorld::new().with_boxes([BoxObj::channel(
        Vec3::new(-0.5, 0.0, -1.0),
        Vec3::new(5.0, 3.0, 1.0),
        "red",
    )
    .with_node(6)]);
    let mut rt = MotionRuntime::new(test_spec(), Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &deep);
    let mut c = cmd(DT);
    c.channels = Some(red);
    let out = rt.step(&c, &deep);
    assert!(!out.collision.depenetrated);
    assert!(out.collision.overlapped);
    assert_eq!(out.feet.x, 0.0, "failed depenetration must not teleport");
    assert!(out.events.contains(&MotionEvent::OverlapStuck));
    assert_eq!(rt.stats().overlap_stuck_frames, 1);
    assert!(rt.stats().depenetrations == 0);

    // 往盒内（+X）移动被限制为 0
    let mut inside = cmd(DT);
    inside.channels = Some(red);
    inside.tier = MoveTier::Walk;
    inside.wish_dir = Vec3::X;
    for _ in 0..5 {
        rt.step(&inside, &deep);
    }
    approx(rt.state().feet.x, 0.0, 1e-4);
    assert!(rt.state().collision.overlapped);

    // 往外（-X）移动逐步脱出，脱出后 overlapped 清除
    let mut outside = cmd(DT);
    outside.channels = Some(red);
    outside.tier = MoveTier::Walk;
    outside.wish_dir = -Vec3::X;
    let mut cleared = false;
    for _ in 0..120 {
        let out = rt.step(&outside, &deep);
        if !out.collision.overlapped {
            cleared = true;
            assert!(out.feet.x <= -0.84, "cleared at x={}", out.feet.x);
            break;
        }
    }
    assert!(cleared, "escape movement should clear overlap");
    assert!(rt.stats().overlap_stuck_frames > 1);

    // AllowExitOnly：不去穿，直接 overlapped + OverlapStuck
    let mut rt = MotionRuntime::new(test_spec(), Vec3::ZERO, 0.0).unwrap();
    rt.set_rule_override(Some(RuleOverride {
        id: "exit_only".into(),
        apply_to: RuleSelector::CharacterId("x".into()),
        overlap_resolve: Some(OverlapResolve::AllowExitOnly),
        ..Default::default()
    }));
    settle(&mut rt, &shallow);
    let out = rt.step(&c, &shallow);
    assert!(!out.collision.depenetrated);
    assert!(out.collision.overlapped);
    assert_eq!(out.feet.x, 0.0);
    assert!(out.events.contains(&MotionEvent::OverlapStuck));
}

#[test]
fn depenetration_fallback_probe_without_penetration_capability() {
    let (red, _blue) = channel_masks();
    let world = FakeWorld::new()
        .with_boxes([BoxObj::channel(
            Vec3::new(0.2, 0.0, -1.0),
            Vec3::new(1.2, 3.0, 1.0),
            "red",
        )])
        .with_caps(PortCaps {
            penetration: false,
            ..PortCaps::FULL
        });
    let mut rt = MotionRuntime::new(test_spec(), Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);
    let mut c = cmd(DT);
    c.channels = Some(red);
    let out = rt.step(&c, &world);
    assert!(out.collision.depenetrated);
    assert!(!out.collision.overlapped);
    assert!(!out.events.contains(&MotionEvent::OverlapStuck));
    assert!(out
        .events
        .iter()
        .any(|e| matches!(e, MotionEvent::Depenetrated { .. })));
    assert_eq!(rt.stats().filter_fallbacks, 1, "fallback probe counted");
    approx(out.feet.x, -0.15, 0.06);
}

#[test]
fn query_budget_penetration_only_on_filter_change_and_sensor_once_per_step() {
    let (red, _blue) = channel_masks();
    let world = FakeWorld::new().with_boxes([BoxObj::channel(
        Vec3::new(0.2, 0.0, -1.0),
        Vec3::new(1.2, 3.0, 1.0),
        "red",
    )]);
    let mut rt = MotionRuntime::new(test_spec(), Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);
    world.reset_counts();
    for _ in 0..10 {
        rt.step(&cmd(DT), &world);
    }
    assert_eq!(world.penetration_calls.get(), 0);
    assert!(world.sensor_calls.get() <= 10);
    assert_eq!(
        world.sensor_calls.get(),
        10,
        "sensor_overlap at most once per step"
    );

    // 一次过滤变化：去穿调用 ≤ 4 轮
    let mut c = cmd(DT);
    c.channels = Some(red);
    world.reset_counts();
    let out = rt.step(&c, &world);
    assert!(out.collision.depenetrated);
    assert!(world.penetration_calls.get() >= 1);
    assert!(world.penetration_calls.get() <= 4);
    assert!(world.sensor_calls.get() <= 1);
}

#[test]
fn velocity_on_block_policies_clip_preserve_zero() {
    let world = FakeWorld::new().with_boxes([BoxObj::solid(
        Vec3::new(2.0, 0.0, -1.0),
        Vec3::new(3.0, 3.0, 1.0),
    )]);
    let mut c = cmd(DT);
    c.tier = MoveTier::Run;
    c.wish_dir = Vec3::X;

    for (policy, expect_speed_nonzero) in [
        (VelocityPolicy::Clip, false),
        (VelocityPolicy::Preserve, true),
        (VelocityPolicy::Zero, false),
    ] {
        let mut rt = MotionRuntime::new(test_spec(), Vec3::ZERO, 0.0).unwrap();
        let ov = RuleOverride {
            id: "vb".into(),
            apply_to: RuleSelector::CharacterId("x".into()),
            velocity_on_block: Some(policy),
            ..Default::default()
        };
        rt.set_rule_override(Some(ov));
        settle(&mut rt, &world);
        let mut last = None;
        for _ in 0..120 {
            let out = rt.step(&c, &world);
            if out.collision.blocked {
                last = Some(out);
                break;
            }
        }
        let out = last.unwrap_or_else(|| panic!("never blocked under {policy:?}"));
        if expect_speed_nonzero {
            approx(out.speed, 3.0, 1e-3);
        } else {
            approx(out.speed, 0.0, 1e-4);
        }
    }
}

#[test]
fn action_blocked_interrupt_respects_keep_progress_flag() {
    let world = FakeWorld::new().with_boxes([BoxObj::solid(
        Vec3::new(-1.0, 0.0, 2.0),
        Vec3::new(1.0, 3.0, 4.0),
    )]);
    let mut spec = test_spec();
    spec.actions.insert(
        "dash".into(),
        MotionProfile {
            drive: MotionDrive::Distance {
                total: Vec3::new(0.0, 0.0, 4.0),
                duration: 0.5,
                ease: r3e_action_motion::Ease::Linear,
            },
            cancel_policy: CancelPolicy::Freeze,
            ..MotionProfile::default()
        },
    );

    // 默认 keep=false：撞墙打断
    let mut rt = MotionRuntime::new(spec.clone(), Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);
    let mut c = cmd(DT);
    c.action = Some(ActionRequest::new("dash"));
    let out = rt.step(&c, &world);
    assert!(out.events.contains(&MotionEvent::ActionStart));
    let mut cancelled = false;
    for _ in 0..60 {
        let out = rt.step(&cmd(DT), &world);
        if out.events.contains(&MotionEvent::ActionCancelled) {
            cancelled = true;
            let rep = out.action.unwrap();
            assert!(rep.cancelled && rep.finished);
            break;
        }
    }
    assert!(cancelled);
    assert_eq!(rt.state().action, None);
    assert_eq!(rt.stats().action_cancels, 1);
    assert!(rt.state().feet.z <= 2.0 - 0.35 + 1e-2);

    // keep=true：动作继续推进直到自然结束
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    rt.set_rule_override(Some(RuleOverride {
        id: "keep".into(),
        apply_to: RuleSelector::CharacterId("x".into()),
        keep_action_progress_on_block: Some(true),
        ..Default::default()
    }));
    settle(&mut rt, &world);
    rt.step(&c, &world);
    let mut ended = false;
    let mut saw_cancel = false;
    for _ in 0..60 {
        let out = rt.step(&cmd(DT), &world);
        if out.events.contains(&MotionEvent::ActionCancelled) {
            saw_cancel = true;
        }
        if out.events.contains(&MotionEvent::ActionEnd) {
            ended = true;
            break;
        }
    }
    assert!(ended && !saw_cancel);
    assert_eq!(rt.state().action, None);
}

#[test]
fn blocked_action_keeps_animation_rate_hint_from_desired_speed() {
    let world = FakeWorld::new().with_boxes([BoxObj::solid(
        Vec3::new(-1.0, 0.0, 2.0),
        Vec3::new(1.0, 3.0, 4.0),
    )]);
    let mut spec = test_spec();
    spec.actions.insert(
        "swing".into(),
        MotionProfile {
            drive: MotionDrive::Velocity {
                speed: 2.0,
                ramp: 0.0,
            },
            base_speed: Some(2.0),
            lock_facing: true,
            cancel_policy: CancelPolicy::Freeze,
            ..MotionProfile::default()
        },
    );
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    rt.set_rule_override(Some(RuleOverride {
        id: "keep".into(),
        apply_to: RuleSelector::CharacterId("x".into()),
        keep_action_progress_on_block: Some(true),
        ..Default::default()
    }));
    settle(&mut rt, &world);
    let mut c = cmd(DT);
    c.action = Some(ActionRequest::new("swing"));
    let out = rt.step(&c, &world);
    assert!(out.events.contains(&MotionEvent::ActionStart));
    let mut blocked_out = None;
    for _ in 0..120 {
        let out = rt.step(&cmd(DT), &world);
        if out.collision.blocked {
            blocked_out = Some(out);
            break;
        }
    }
    let out = blocked_out.expect("动作应撞到木桩/墙");
    assert!(out.speed < 0.1, "撞墙后实际速度被裁剪：{}", out.speed);
    approx(out.anim_rate_hint, 1.0, 1e-3);
    assert!(rt.state().action.is_some(), "keep=true 时动作应继续推进");
}
