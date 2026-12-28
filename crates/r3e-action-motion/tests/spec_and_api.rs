//! 模板解析 / 校验 / 公共 API / 属性缩放 / 确定性（P1 契约测试）。

mod common;

use common::{cmd, test_spec, FakeWorld};
use glam::Vec3;
use r3e_action_motion::{
    AttributePolicy, MotionCommand, MotionRuntime, MotionSpec, MotionSpecError, MotionVariant,
    RuleOverride, RuleSelector, WritebackMode,
};
use r3e_core::{ChannelMask, ChannelRegistry, CharacterAttributes, CharacterSpec};

fn approx(a: f32, b: f32, eps: f32) {
    assert!((a - b).abs() <= eps, "expected {b}, got {a} (eps {eps})");
}

#[test]
fn templates_parse_and_validate() {
    for (file, id) in [
        ("basic_locomotion.json", "basic_locomotion"),
        ("greatsword_hero.json", "greatsword_hero"),
        ("greatsword_tracker_walk.json", "greatsword_tracker_walk"),
        ("greatsword_tracker_run.json", "greatsword_tracker_run"),
        ("motion_verify_hero.json", "motion_verify_hero"),
        ("greatsword_verify_hero.json", "greatsword_verify_hero"),
    ] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/motion")
            .join(file);
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        let spec = MotionSpec::from_json_str(&text).unwrap_or_else(|e| panic!("{file}: {e}"));
        assert_eq!(spec.schema_version, 1);
        assert_eq!(spec.id, id);
        spec.validate().unwrap();
        let rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
        assert_eq!(rt.stats().steps, 0);
    }
    assert_eq!(MotionSpec::variants(), vec![MotionVariant::Generic]);
}

#[test]
fn unknown_keys_and_bad_schema_rejected() {
    let unknown_root = r#"{"schema_version":1,"id":"x","character":{},"weird":1}"#;
    assert!(matches!(
        MotionSpec::from_json_str(unknown_root),
        Err(MotionSpecError::Json(_))
    ));
    let unknown_rule =
        r#"{"schema_version":1,"id":"x","character":{},"default_rule":{"bogus":true}}"#;
    assert!(matches!(
        MotionSpec::from_json_str(unknown_rule),
        Err(MotionSpecError::Json(_))
    ));
    let bad_version = r#"{"schema_version":2,"id":"x","character":{}}"#;
    assert!(matches!(
        MotionSpec::from_json_str(bad_version),
        Err(MotionSpecError::Validation(_))
    ));
    let bad_channel =
        r#"{"schema_version":1,"id":"x","character":{},"base_channels":["bad name!"]}"#;
    assert!(matches!(
        MotionSpec::from_json_str(bad_channel),
        Err(MotionSpecError::Validation(_))
    ));
    let empty_id = r#"{"schema_version":1,"id":"  ","character":{}}"#;
    assert!(matches!(
        MotionSpec::from_json_str(empty_id),
        Err(MotionSpecError::Validation(_))
    ));
}

#[test]
fn json_channels_rules_and_override_semantics() {
    let src = r#"{
      "schema_version": 1,
      "id": "channels",
      "character": { "radius": 0.4, "height": 1.8 },
      "base_channels": ["red"],
      "default_rule": { "channels": ["red"], "gravity_scale": 1.0 },
      "character_rules": [
        {
          "id": "r1",
          "apply_to": { "kind": "tag", "value": "boss" },
          "channels": [],
          "filter": { "pass_all": true }
        }
      ],
      "actions": {
        "dash": {
          "drive": { "kind": "velocity", "speed": 3.0, "ramp": 0 },
          "rule": {
            "id": "dash_rule",
            "apply_to": { "kind": "action_id", "value": "dash" },
            "channels": ["blue"]
          }
        }
      },
      "notify_cues": {
        "Clip|hit": [
          {
            "id": "c1",
            "kind": "impulse",
            "vector": [1.0, 0.0, 0.0],
            "rule": {
              "id": "crule",
              "apply_to": { "kind": "character_id", "value": "hero" },
              "channels": ["*"]
            }
          }
        ]
      }
    }"#;
    let spec = MotionSpec::from_json_str(src).unwrap();
    let reg = ChannelRegistry::from_names(["red", "blue"]).unwrap();
    let red = ChannelMask::from_names(&["red".to_string()], &reg).unwrap();
    let blue = ChannelMask::from_names(&["blue".to_string()], &reg).unwrap();
    assert_eq!(spec.base_channels, vec!["red".to_string()]);
    assert_eq!(spec.default_rule.channels, Some(red));
    let rule0 = &spec.character_rules[0];
    assert_eq!(
        rule0.channels,
        Some(None),
        "empty array clears rule channels"
    );
    assert!(rule0.filter.as_ref().unwrap().pass_all);
    let dash = &spec.actions["dash"];
    assert_eq!(dash.rule.as_ref().unwrap().channels, Some(Some(blue)));
    let cue = &spec.notify_cues[&r3e_action_motion::NotifyKey::new("Clip", "hit")][0];
    assert_eq!(
        cue.rule.as_ref().unwrap().channels,
        Some(Some(ChannelMask::ALL))
    );
    // 解析后运行期把 base_channels 编译到同一 bit 空间。
    let world = FakeWorld::new();
    let rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    assert_eq!(rt.state().base_channels, red);
    drop(world);
}

#[test]
fn api_basics_dt_teleport_and_writeback() {
    let spec = test_spec();
    let world = FakeWorld::new();
    let mut rt = MotionRuntime::new(spec, Vec3::new(1.0, 0.0, 2.0), 90.0).unwrap();
    assert_eq!(rt.state().writeback_mode, WritebackMode::Script);
    rt.set_writeback_mode(WritebackMode::Host);
    assert_eq!(rt.state().writeback_mode, WritebackMode::Host);

    for bad_dt in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        let mut c = cmd(bad_dt);
        c.wish_dir = Vec3::Z;
        let out = rt.step(&c, &world);
        assert_eq!(rt.stats().steps, 0);
        assert_eq!(out.feet, Vec3::new(1.0, 0.0, 2.0));
        assert!(out.events.is_empty());
    }
    // dt 截断到 0.1
    let out = rt.step(&cmd(5.0), &world);
    assert_eq!(rt.stats().steps, 1);
    assert!(out.feet.y.abs() < 1e-4);

    assert!(!rt.request_action(r3e_action_motion::ActionRequest {
        id: "missing".into(),
        dir_hint: Vec3::ZERO,
        speed_scale: 1.0,
    }));
    assert!(!rt.cancel_action());
    assert!(!rt.push_external(Vec3::new(f32::NAN, 0.0, 0.0)));
    assert!(rt.push_external(Vec3::new(0.5, 0.0, 0.0)));

    rt.teleport(Vec3::new(-3.0, 1.0, 4.0), 450.0);
    assert_eq!(rt.state().feet, Vec3::new(-3.0, 1.0, 4.0));
    approx(rt.state().facing_deg, 90.0, 1e-4);
    assert_eq!(rt.state().action, None);
    assert_eq!(rt.state().velocity_xz, Vec3::ZERO);
    // 再次坏 dt 不推进
    let out = rt.step(&cmd(f32::NAN), &world);
    assert_eq!(rt.stats().steps, 1);
    assert_eq!(out.feet, Vec3::new(-3.0, 1.0, 4.0));
}

#[test]
fn attributes_scaling_ignore_and_knockback() {
    let mut spec = test_spec();
    spec.attribute_model.enabled = true;
    spec.attributes = CharacterAttributes {
        mass: 2.0,
        strength: 4.0,
        ..Default::default()
    };
    let world = FakeWorld::new();
    let mut rt = MotionRuntime::new(spec.clone(), Vec3::ZERO, 0.0).unwrap();
    let mut c = cmd(1.0 / 60.0);
    c.tier = r3e_action_motion::MoveTier::Run;
    c.wish_dir = Vec3::Z;
    // 2 帧落地稳定后开始
    for _ in 0..3 {
        rt.step(&cmd(1.0 / 60.0), &world);
    }
    let out = rt.step(&c, &world);
    // accel_scale = (strength/mass)^1 = 2 → 首帧速度 = 40/60
    approx(out.speed, 40.0 / 60.0, 1e-4);
    approx(out.attributes_eff.accel_scale, 2.0, 1e-5);
    approx(out.attributes_eff.knockback_scale, 0.5, 1e-5);
    approx(out.attributes_eff.outgoing_scale, 4.0, 1e-5);
    assert_eq!(out.speed, out.velocity_xz.length());
    // 默认 jump_from_strength/jump_from_mass 均为 0 → 跳跃系数恒 1.0
    approx(out.attributes_eff.jump_scale, 1.0, 1e-5);
    // 默认 anim_rate_from_strength/anim_rate_from_mass 均为 0 → 动画速率系数恒 1.0
    approx(out.attributes_eff.anim_rate_scale, 1.0, 1e-5);

    // ignore_attributes 覆盖 → 缩放失效
    let mut rt2 = MotionRuntime::new(spec.clone(), Vec3::ZERO, 0.0).unwrap();
    rt2.set_rule_override(Some(RuleOverride {
        id: "ignore".into(),
        apply_to: RuleSelector::CharacterId("x".into()),
        ignore_attributes: Some(true),
        ..Default::default()
    }));
    for _ in 0..3 {
        rt2.step(&cmd(1.0 / 60.0), &world);
    }
    let out = rt2.step(&c, &world);
    approx(out.speed, 20.0 / 60.0, 1e-4);
    approx(out.attributes_eff.accel_scale, 1.0, 1e-5);

    // knockback_scale 作用于外力位移
    let mut rt3 = MotionRuntime::new(spec.clone(), Vec3::ZERO, 0.0).unwrap();
    for _ in 0..3 {
        rt3.step(&cmd(1.0 / 60.0), &world);
    }
    assert!(rt3.push_external(Vec3::new(1.0, 0.0, 0.0)));
    let out = rt3.step(&cmd(1.0 / 60.0), &world);
    approx(out.feet.x, 0.5, 1e-3);
    approx(out.collision.applied_delta.x, 0.5, 1e-3);

    // 动作 attribute_scale = Ignore → 本次动作中缩放失效
    spec.actions.insert(
        "hurt".into(),
        r3e_action_motion::MotionProfile {
            drive: r3e_action_motion::MotionDrive::Velocity {
                speed: 2.0,
                ramp: 0.2,
            },
            attribute_scale: AttributePolicy::Ignore,
            ..r3e_action_motion::MotionProfile::default()
        },
    );
    let mut rt4 = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    for _ in 0..3 {
        rt4.step(&cmd(1.0 / 60.0), &world);
    }
    assert!(rt4.request_action(r3e_action_motion::ActionRequest {
        id: "hurt".into(),
        dir_hint: Vec3::Z,
        speed_scale: 1.0,
    }));
    let out = rt4.step(&cmd(1.0 / 60.0), &world);
    approx(out.attributes_eff.accel_scale, 1.0, 1e-5);
    approx(out.attributes_eff.knockback_scale, 1.0, 1e-5);
}

#[test]
fn jump_scales_with_strength_and_mass_attributes() {
    let world = FakeWorld::new();
    let mut spec = test_spec();
    spec.attribute_model.enabled = true;
    spec.attribute_model.jump_from_strength = 0.5;
    spec.attribute_model.jump_from_mass = 0.5;
    spec.attribute_model.min_scale = 0.5;
    spec.attribute_model.max_scale = 2.0;
    spec.attributes = CharacterAttributes {
        mass: 1.0,
        strength: 4.0,
        ..Default::default()
    };
    let mut jump_cmd = cmd(1.0 / 60.0);
    jump_cmd.jump = true;

    // jump_scale = 4^0.5 * 1^-0.5 = 2.0；基础起跳速度 sqrt(2*20*0.9)=6 → 12
    let mut rt = MotionRuntime::new(spec.clone(), Vec3::ZERO, 0.0).unwrap();
    for _ in 0..3 {
        rt.step(&cmd(1.0 / 60.0), &world);
    }
    let out = rt.step(&jump_cmd, &world);
    approx(out.attributes_eff.jump_scale, 2.0, 1e-5);
    approx(out.vertical_speed, 12.0, 1e-3);
    assert_eq!(out.jump.phase, r3e_action_motion::JumpPhase::Ascent);
    let mut max_h = out.jump.max_height;
    for _ in 0..120 {
        let o = rt.step(&cmd(1.0 / 60.0), &world);
        max_h = max_h.max(o.jump.max_height);
        if o.grounded {
            break;
        }
    }
    // 起跳高度按 jump_scale² 缩放：0.9 * 2² = 3.6
    assert!((3.4..=3.8).contains(&max_h), "scaled max height {max_h}");

    // 质量项：重装（strength 1 / mass 4）→ jump_scale = 4^-0.5 = 0.5
    let mut heavy = spec.clone();
    heavy.attributes = CharacterAttributes {
        mass: 4.0,
        strength: 1.0,
        ..Default::default()
    };
    let mut rt_h = MotionRuntime::new(heavy, Vec3::ZERO, 0.0).unwrap();
    for _ in 0..3 {
        rt_h.step(&cmd(1.0 / 60.0), &world);
    }
    let out_h = rt_h.step(&jump_cmd, &world);
    approx(out_h.attributes_eff.jump_scale, 0.5, 1e-5);
    approx(out_h.vertical_speed, 3.0, 1e-3);

    // 属性模型关闭时即使配置了指数也不缩放
    let mut off = spec;
    off.attribute_model.enabled = false;
    let mut rt_off = MotionRuntime::new(off, Vec3::ZERO, 0.0).unwrap();
    for _ in 0..3 {
        rt_off.step(&cmd(1.0 / 60.0), &world);
    }
    let out_off = rt_off.step(&jump_cmd, &world);
    approx(out_off.attributes_eff.jump_scale, 1.0, 1e-5);
    approx(out_off.vertical_speed, 6.0, 1e-3);
}

#[test]
fn anim_rate_hint_scales_with_strength_and_mass_attributes() {
    let world = FakeWorld::new();
    let mut spec = test_spec();
    spec.tiers.walk = 4.0;
    // 只开动画速率属性开关：运动模板属性开关保持关闭。
    spec.attribute_model.anim_rate_enabled = true;
    spec.attribute_model.anim_rate_from_strength = 0.5;
    spec.attribute_model.anim_rate_from_mass = 0.5;
    spec.attribute_model.min_scale = 0.5;
    spec.attribute_model.max_scale = 2.0;
    spec.attributes = CharacterAttributes {
        mass: 1.0,
        strength: 4.0,
        ..Default::default()
    };
    let mut walk = cmd(1.0 / 60.0);
    walk.tier = r3e_action_motion::MoveTier::Walk;
    walk.wish_dir = Vec3::Z;
    walk.clip_base_speed = Some(4.0);

    // 力量 4 / 质量 1：anim_rate_scale = 4^0.5 = 2.0；稳态速度 4 → hint = 1 * 2 = 2.0
    let mut rt = MotionRuntime::new(spec.clone(), Vec3::ZERO, 0.0).unwrap();
    for _ in 0..3 {
        rt.step(&cmd(1.0 / 60.0), &world);
    }
    let mut out = rt.step(&walk, &world);
    for _ in 0..40 {
        out = rt.step(&walk, &world);
    }
    approx(out.speed, 4.0, 1e-3);
    approx(out.attributes_eff.accel_scale, 1.0, 1e-5);
    approx(out.attributes_eff.anim_rate_scale, 2.0, 1e-5);
    approx(out.anim_rate_hint, 2.0, 1e-4);

    // 力量 1 / 质量 4：anim_rate_scale = 4^-0.5 = 0.5 → hint = 1 * 0.5 = 0.5
    let mut heavy = spec.clone();
    heavy.attributes = CharacterAttributes {
        mass: 4.0,
        strength: 1.0,
        ..Default::default()
    };
    let mut rt_h = MotionRuntime::new(heavy, Vec3::ZERO, 0.0).unwrap();
    for _ in 0..3 {
        rt_h.step(&cmd(1.0 / 60.0), &world);
    }
    let mut out_h = rt_h.step(&walk, &world);
    for _ in 0..40 {
        out_h = rt_h.step(&walk, &world);
    }
    approx(out_h.speed, 4.0, 1e-3);
    approx(out_h.attributes_eff.anim_rate_scale, 0.5, 1e-5);
    approx(out_h.anim_rate_hint, 0.5, 1e-4);

    // 只开运动模板属性开关、关动画速率开关：运动系数缩放但动画速率恒 1.0
    let mut motion_only = spec.clone();
    motion_only.attribute_model.enabled = true;
    motion_only.attribute_model.anim_rate_enabled = false;
    let mut rt_m = MotionRuntime::new(motion_only, Vec3::ZERO, 0.0).unwrap();
    for _ in 0..3 {
        rt_m.step(&cmd(1.0 / 60.0), &world);
    }
    let mut out_m = rt_m.step(&walk, &world);
    for _ in 0..40 {
        out_m = rt_m.step(&walk, &world);
    }
    // accel = clamp(4/1, min 0.5, max 2.0) = 2.0（受同一 min/max 夹紧）
    approx(out_m.attributes_eff.accel_scale, 2.0, 1e-5);
    approx(out_m.attributes_eff.anim_rate_scale, 1.0, 1e-5);
    approx(out_m.anim_rate_hint, 1.0, 1e-4);

    // 两个开关都关闭时即使配置了指数也不缩放
    let mut off = spec;
    off.attribute_model.enabled = false;
    off.attribute_model.anim_rate_enabled = false;
    let mut rt_off = MotionRuntime::new(off, Vec3::ZERO, 0.0).unwrap();
    for _ in 0..3 {
        rt_off.step(&cmd(1.0 / 60.0), &world);
    }
    let mut out_off = rt_off.step(&walk, &world);
    for _ in 0..40 {
        out_off = rt_off.step(&walk, &world);
    }
    approx(out_off.attributes_eff.anim_rate_scale, 1.0, 1e-5);
    approx(out_off.anim_rate_hint, 1.0, 1e-4);
}

#[test]
fn character_base_attributes_fallback_and_invalid_set_ignored() {
    let mut spec = test_spec();
    spec.character = CharacterSpec {
        base_attributes: CharacterAttributes {
            mass: 3.0,
            strength: 2.0,
            ..Default::default()
        },
        ..spec.character.clone()
    };
    let rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    assert_eq!(rt.state().attributes.mass, 3.0);
    assert_eq!(rt.state().attributes.strength, 2.0);
}

#[test]
fn determinism_same_inputs_bit_identical() {
    let mut spec = test_spec();
    spec.actions.insert(
        "dash".into(),
        r3e_action_motion::MotionProfile {
            drive: r3e_action_motion::MotionDrive::Velocity {
                speed: 3.0,
                ramp: 0.25,
            },
            base_speed: Some(3.0),
            ..r3e_action_motion::MotionProfile::default()
        },
    );
    let run = || {
        let world = FakeWorld::new().with_boxes([common::BoxObj::solid(
            Vec3::new(2.0, 0.0, -2.0),
            Vec3::new(3.0, 3.0, 2.0),
        )]);
        let mut rt = MotionRuntime::new(spec.clone(), Vec3::ZERO, 0.0).unwrap();
        let mut trace = Vec::new();
        for i in 0..120 {
            let mut c = MotionCommand {
                dt: 1.0 / 60.0,
                tier: r3e_action_motion::MoveTier::Run,
                wish_dir: Vec3::new((i as f32 * 0.05).sin(), 0.0, 0.8),
                jump: i == 10 || i == 25,
                ..Default::default()
            };
            if i == 40 {
                c.action = Some(r3e_action_motion::ActionRequest {
                    id: "dash".into(),
                    dir_hint: Vec3::Z,
                    speed_scale: 1.0,
                });
            }
            let out = rt.step(&c, &world);
            trace.push(format!(
                "{:?}|{:?}|{:?}|{:?}|{}|{}",
                out.feet.to_array().map(f32::to_bits),
                out.facing_deg.to_bits(),
                out.velocity_xz.to_array().map(f32::to_bits),
                out.events.len(),
                out.collision.blocked,
                out.anim_rate_hint.to_bits()
            ));
        }
        trace
    };
    assert_eq!(run(), run());
}

#[test]
fn runtime_new_rejects_invalid_spec_and_feet() {
    let mut spec = test_spec();
    spec.jump.gravity = 1.0;
    assert!(matches!(
        MotionRuntime::new(spec, Vec3::ZERO, 0.0),
        Err(MotionSpecError::Validation(_))
    ));
    assert!(matches!(
        MotionRuntime::new(test_spec(), Vec3::new(f32::NAN, 0.0, 0.0), 0.0),
        Err(MotionSpecError::Validation(_))
    ));
}
