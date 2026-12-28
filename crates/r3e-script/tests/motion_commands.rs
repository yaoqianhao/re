//! P2 脚本层测试：`motion_*` 统一运动入口（契约 §5）。
//!
//! 用闭包/记录型假后端验证：参数 → DTO 的搬运、输出 Map 形状（§5.2）、
//! `motion_set_rule` 白名单（§5.3）、`motion_set_channels/view_channels`、
//! 未注入 Null host 的安全降级。P4 起 legacy `character_*` 已移除。

use std::cell::RefCell;
use std::rc::Rc;

use r3e_core::host::{
    ActionMotionHost, ActionMotionReq, ActionMotionRsp, MotionEventDto, MotionOutputDto,
    MotionRuleDto, MotionStateDto, MotionStatsDto, NullAudioHost, NullPhysicsHost, NullTerrainHost,
    WritebackModeDto,
};
use r3e_core::InputState;
use r3e_doc::Document;
use r3e_script::ScriptHost;

type Log = Rc<RefCell<Vec<String>>>;

fn base_output() -> MotionOutputDto {
    MotionOutputDto {
        ok: true,
        writeback_mode: WritebackModeDto::Host,
        feet: [1.0, 2.0, 3.0],
        facing_deg: 30.0,
        orientation: [0.0, 0.2588, 0.0, 0.9659],
        velocity: [0.0, 0.0, 1.0],
        velocity_xz: [0.0, 0.0, 1.0],
        speed: 1.0,
        desired_speed: 3.0,
        vertical_speed: 0.0,
        move_dir: [0.0, 0.0, 1.0],
        wish_dir: [0.0, 0.0, 1.0],
        grounded: true,
        ground_normal: [0.0, 1.0, 0.0],
        jump: r3e_core::host::JumpDto {
            phase: "grounded".to_string(),
            ..Default::default()
        },
        sensors: vec![r3e_core::host::SensorDto { node: 7, body: 9 }],
        channels: vec!["red".to_string()],
        view_channels: vec!["red".to_string()],
        channel_changed: true,
        events: vec![
            MotionEventDto {
                cue_id: Some("cue_a".to_string()),
                ..MotionEventDto::new("notify_cue")
            },
            MotionEventDto {
                node: Some(7),
                body: Some(9),
                ..MotionEventDto::new("sensor_enter")
            },
            MotionEventDto {
                channels: Some(vec!["red".to_string()]),
                ..MotionEventDto::new("channel_changed")
            },
        ],
        ..MotionOutputDto::default()
    }
}

fn spy_motion(log: Log) -> Rc<dyn ActionMotionHost> {
    Rc::new(move |req: ActionMotionReq<'_>| -> ActionMotionRsp {
        match req {
            ActionMotionReq::Bind { name, template } => {
                log.borrow_mut().push(format!("bind {name} {template}"));
                ActionMotionRsp::Bool(template != "missing")
            }
            ActionMotionReq::Unbind { name } => {
                log.borrow_mut().push(format!("unbind {name}"));
                ActionMotionRsp::Bool(name == "hero")
            }
            ActionMotionReq::Teleport {
                name,
                feet,
                facing_deg,
            } => {
                log.borrow_mut().push(format!(
                    "teleport {name} {} {} {} {}",
                    feet[0], feet[1], feet[2], facing_deg
                ));
                ActionMotionRsp::Bool(true)
            }
            ActionMotionReq::Step { name, cmd } => {
                log.borrow_mut().push(format!(
                    "step {name} dt={} wish={} {} {} tier={} js={} sp={:?} jump={} act={:?} dir={} {} scale={} cancel={} face={:?}/{:?}/{:?} ext={} {} {} clip={:?} ch={:?} notifies={}",
                    cmd.dt,
                    cmd.wish_dir[0],
                    cmd.wish_dir[1],
                    cmd.wish_dir[2],
                    cmd.tier,
                    cmd.tier_speed.is_some(),
                    cmd.tier_speed,
                    cmd.jump,
                    cmd.action,
                    cmd.action_dir[0],
                    cmd.action_dir[1],
                    cmd.action_speed_scale,
                    cmd.cancel_action,
                    cmd.face_target_deg,
                    cmd.face_target_x,
                    cmd.face_target_z,
                    cmd.external_delta[0],
                    cmd.external_delta[1],
                    cmd.external_delta[2],
                    cmd.clip_base_speed,
                    cmd.channels,
                    cmd.notifies.len(),
                ));
                if name == "ghost" {
                    return ActionMotionRsp::Output(Box::default());
                }
                ActionMotionRsp::Output(Box::new(base_output()))
            }
            ActionMotionReq::RequestAction {
                name,
                action,
                dir,
                speed_scale,
            } => {
                log.borrow_mut().push(format!(
                    "action {name} {action} {} {} {speed_scale}",
                    dir[0], dir[1]
                ));
                ActionMotionRsp::Bool(action == "dodge")
            }
            ActionMotionReq::CancelAction { name } => {
                log.borrow_mut().push(format!("cancel {name}"));
                ActionMotionRsp::Bool(true)
            }
            ActionMotionReq::PushExternal { name, delta } => {
                log.borrow_mut().push(format!(
                    "push {name} {} {} {}",
                    delta[0], delta[1], delta[2]
                ));
                ActionMotionRsp::Bool(true)
            }
            ActionMotionReq::SetAttributes { name, attrs } => {
                log.borrow_mut().push(format!(
                    "attrs {name} {} {} extra={}",
                    attrs.mass,
                    attrs.strength,
                    attrs.extra.len()
                ));
                ActionMotionRsp::Bool(attrs.mass > 0.0)
            }
            ActionMotionReq::SetRuleOverride { name, rule } => {
                log.borrow_mut().push(describe_rule(name, rule));
                ActionMotionRsp::Bool(true)
            }
            ActionMotionReq::SetChannels { name, channels } => {
                log.borrow_mut()
                    .push(format!("channels {name} {}", channels.join(",")));
                ActionMotionRsp::Bool(!channels.iter().any(|c| c.contains(' ')))
            }
            ActionMotionReq::SetViewChannels { name, channels } => {
                let text = channels
                    .map(|list| list.join(","))
                    .unwrap_or_else(|| "<follow>".to_string());
                log.borrow_mut().push(format!("view {name} {text}"));
                ActionMotionRsp::Bool(true)
            }
            ActionMotionReq::State { name } => {
                if name == "hero" {
                    ActionMotionRsp::State(Box::new(MotionStateDto {
                        output: base_output(),
                        base_channels: vec!["red".to_string()],
                        external_pending: [0.1, 0.0, 0.0],
                        knockback_velocity: [0.0; 3],
                        active_cues: vec!["cue_a".to_string()],
                    }))
                } else {
                    ActionMotionRsp::Unit
                }
            }
            ActionMotionReq::Stats => ActionMotionRsp::Stats(MotionStatsDto {
                steps: 11,
                blocked: 2,
                step_ups: 1,
                jumps: 3,
                action_cancels: 4,
                cues_applied: 5,
                cues_rejected: 6,
                spin_events: 7,
                depenetrations: 8,
                overlap_stuck_frames: 9,
                filter_fallbacks: 10,
                channel_switches: 12,
                skeletal_contacts: 13,
                skeletal_corrections: 14,
                skeletal_missing_bones: 15,
                skeletal_physics_skips: 16,
                writeback_mode: WritebackModeDto::Host,
            }),
            ActionMotionReq::WritebackMode => {
                ActionMotionRsp::WritebackMode(WritebackModeDto::Host)
            }
            ActionMotionReq::Clear => {
                log.borrow_mut().push("clear".to_string());
                ActionMotionRsp::Bool(true)
            }
        }
    })
}

fn describe_rule(name: &str, rule: Option<&MotionRuleDto>) -> String {
    match rule {
        None => format!("rule {name} <clear>"),
        Some(r) => format!(
            "rule {name} filter={:?} channels={:?} velocity={:?} rotation={:?} ignore={:?} gravity={:?} keep={:?} overlap={:?}",
            r.filter,
            r.channels,
            r.velocity_on_block,
            r.rotation,
            r.ignore_attributes,
            r.gravity_scale,
            r.keep_action_progress_on_block,
            r.overlap_resolve
        ),
    }
}

fn host_with(motion: Rc<dyn ActionMotionHost>) -> ScriptHost {
    let scene_src = r#"{"name":"motion_test","objects":[
        {"name":"hero","position":[0.0,0.0,0.0]}
    ]}"#;
    let doc = Rc::new(RefCell::new(
        Document::from_json_str(scene_src).expect("最小场景应解析成功"),
    ));
    let input = Rc::new(RefCell::new(InputState::default()));
    ScriptHost::new_with_motion(
        doc,
        Rc::new(NullPhysicsHost),
        input,
        Rc::new(NullAudioHost),
        Rc::new(r3e_core::host::NullCharacterHost::new()),
        Rc::new(NullTerrainHost::new()),
        motion,
    )
}

fn eval<T: 'static>(host: &mut ScriptHost, src: &str) -> T {
    let v = host
        .eval(src)
        .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"));
    v.try_cast::<T>()
        .unwrap_or_else(|| panic!("脚本返回值类型不符: {src}"))
}

#[test]
fn motion_commands_roundtrip_and_map_shape() {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let mut host = host_with(spy_motion(log.clone()));

    assert!(!eval::<bool>(
        &mut host,
        r#"motion_create("hero", "missing")"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"motion_create("hero", "basic_locomotion")"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"motion_teleport("hero", 1.5, 2.5, 3.5, 45.0)"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"motion_action("hero", "dodge", 1.0, 0.0, 1.5)"#
    ));
    assert!(!eval::<bool>(
        &mut host,
        r#"motion_action("hero", "nope", 0.0, 0.0, 1.0)"#
    ));
    assert!(eval::<bool>(&mut host, r#"motion_cancel_action("hero")"#));
    assert!(eval::<bool>(
        &mut host,
        r#"motion_push_external("hero", 0.1, 0.2, 0.3)"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"motion_set_attributes("hero", 2.5, 3.5)"#
    ));
    assert!(!eval::<bool>(
        &mut host,
        r#"motion_set_attributes("hero", -1.0, 1.0)"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"motion_set_channels("hero", ["red"])"#
    ));
    assert!(!eval::<bool>(
        &mut host,
        r#"motion_set_channels("hero", ["bad name"])"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"motion_set_view_channels("hero")"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"motion_set_view_channels("hero", ["default", "red"])"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"motion_set_view_channels("hero", [])"#
    ));
    assert!(eval::<bool>(&mut host, r#"motion_remove("hero")"#));

    // motion_step：完整输入键 → DTO；返回 Map 形状。
    let out: rhai::Map = eval(
        &mut host,
        r#"motion_step("hero", #{
            wish_x: 0.5, wish_z: -0.25,
            tier: "sprint", tier_speed: 4.5,
            jump: true,
            action: "dodge", action_dir_x: 1.0, action_dir_z: 0.0, action_speed_scale: 1.25,
            cancel_action: true,
            face_target_deg: 90.0, face_target_x: 1.0, face_target_z: 2.0,
            external_x: 0.1, external_y: 0.0, external_z: -0.1,
            clip_base_speed: 2.5,
            channels: ["red"],
            notifies: [
                #{ clip: "Attack01", frame: 3, name: "hit", payload: #{ scale: 2.0 } },
                #{ clip: "Run", frame: 0, name: "foot" }
            ],
            dt: 1.0 / 60.0
        })"#,
    );
    assert!(out.get("ok").unwrap().as_bool().unwrap());
    assert_eq!(
        out.get("writeback_mode")
            .unwrap()
            .clone()
            .into_string()
            .unwrap(),
        "host"
    );
    let feet = out.get("feet").unwrap().clone().into_array().unwrap();
    assert_eq!(feet.len(), 3);
    assert_eq!(feet[0].as_float().unwrap(), 1.0);
    let jump = out
        .get("jump")
        .unwrap()
        .clone()
        .try_cast::<rhai::Map>()
        .unwrap();
    assert_eq!(
        jump.get("phase").unwrap().clone().into_string().unwrap(),
        "grounded"
    );
    // action 为空时是 unit。
    assert!(out.get("action").unwrap().is_unit());
    let sensors = out.get("sensors").unwrap().clone().into_array().unwrap();
    assert_eq!(sensors.len(), 1);
    let sensor0 = sensors[0].clone().try_cast::<rhai::Map>().unwrap();
    assert_eq!(sensor0.get("node").unwrap().as_int().unwrap(), 7);
    let channels = out.get("channels").unwrap().clone().into_array().unwrap();
    assert_eq!(channels[0].clone().into_string().unwrap(), "red");
    assert!(out.get("channel_changed").unwrap().as_bool().unwrap());
    let rule = out
        .get("rule")
        .unwrap()
        .clone()
        .try_cast::<rhai::Map>()
        .unwrap();
    assert!(rule.get("filter").unwrap().is_map());
    assert_eq!(
        rule.get("velocity_on_block")
            .unwrap()
            .clone()
            .into_string()
            .unwrap(),
        "clip"
    );
    let eff = out
        .get("attributes_eff")
        .unwrap()
        .clone()
        .try_cast::<rhai::Map>()
        .unwrap();
    assert_eq!(eff.get("accel_scale").unwrap().as_float().unwrap(), 1.0);
    assert_eq!(eff.get("jump_scale").unwrap().as_float().unwrap(), 1.0);
    assert_eq!(eff.get("anim_rate_scale").unwrap().as_float().unwrap(), 1.0);
    let events = out.get("events").unwrap().clone().into_array().unwrap();
    assert_eq!(events.len(), 3);
    let first = events[0].clone().try_cast::<rhai::Map>().unwrap();
    assert_eq!(
        first.get("kind").unwrap().clone().into_string().unwrap(),
        "notify_cue"
    );
    assert_eq!(
        first.get("cue_id").unwrap().clone().into_string().unwrap(),
        "cue_a"
    );
    let last = events[2].clone().try_cast::<rhai::Map>().unwrap();
    assert_eq!(
        last.get("kind").unwrap().clone().into_string().unwrap(),
        "channel_changed"
    );
    assert!(last.get("channels").unwrap().is_array());

    // 未绑定 actor（假后端返回 ok=false 零输出）。
    let ghost: rhai::Map = eval(&mut host, r#"motion_step("ghost", #{ dt: 0.016 })"#);
    assert!(!ghost.get("ok").unwrap().as_bool().unwrap());

    // 缺 dt → 安全降级 ok=false 而不是脚本报错。
    let bad: rhai::Map = eval(&mut host, r#"motion_step("hero", #{ wish_x: 1.0 })"#);
    assert!(!bad.get("ok").unwrap().as_bool().unwrap());
    // 未知 tier → 拒绝该命令。
    let bad_tier: rhai::Map = eval(
        &mut host,
        r#"motion_step("hero", #{ dt: 0.016, tier: "fly" })"#,
    );
    assert!(!bad_tier.get("ok").unwrap().as_bool().unwrap());

    // motion_state / motion_stats。
    let state: rhai::Map = eval(&mut host, r#"motion_state("hero")"#);
    assert!(state.get("ok").unwrap().as_bool().unwrap());
    assert_eq!(
        state
            .get("base_channels")
            .unwrap()
            .clone()
            .into_array()
            .unwrap()
            .len(),
        1
    );
    let missing: rhai::Map = eval(&mut host, r#"motion_state("ghost")"#);
    assert!(!missing.get("ok").unwrap().as_bool().unwrap());

    let stats: rhai::Map = eval(&mut host, r#"motion_stats()"#);
    assert_eq!(stats.get("steps").unwrap().as_int().unwrap(), 11);
    assert_eq!(stats.get("channel_switches").unwrap().as_int().unwrap(), 12);
    assert_eq!(
        stats.get("skeletal_contacts").unwrap().as_int().unwrap(),
        13
    );
    assert_eq!(
        stats.get("skeletal_corrections").unwrap().as_int().unwrap(),
        14
    );
    assert_eq!(
        stats
            .get("skeletal_missing_bones")
            .unwrap()
            .as_int()
            .unwrap(),
        15
    );
    assert_eq!(
        stats
            .get("skeletal_physics_skips")
            .unwrap()
            .as_int()
            .unwrap(),
        16
    );
    assert_eq!(
        stats
            .get("writeback_mode")
            .unwrap()
            .clone()
            .into_string()
            .unwrap(),
        "host"
    );

    // 核对 spy 收到的命令内容。
    let calls = log.borrow().clone();
    assert_eq!(calls[0], "bind hero missing");
    assert_eq!(calls[1], "bind hero basic_locomotion");
    assert_eq!(calls[2], "teleport hero 1.5 2.5 3.5 45");
    assert_eq!(calls[3], "action hero dodge 1 0 1.5");
    assert_eq!(calls[4], "action hero nope 0 0 1");
    assert_eq!(calls[5], "cancel hero");
    assert_eq!(calls[6], "push hero 0.1 0.2 0.3");
    assert!(calls[7].starts_with("attrs hero 2.5 3.5"));
    assert_eq!(calls[8], "channels hero red");
    assert_eq!(calls[9], "channels hero bad name");
    assert_eq!(calls[10], "view hero <follow>");
    assert_eq!(calls[11], "view hero default,red");
    assert_eq!(calls[12], "view hero <follow>");
    assert_eq!(calls[13], "unbind hero");
    let step_call = calls.iter().find(|c| c.starts_with("step hero")).unwrap();
    assert!(step_call.contains("dt=0.016666666666666666"));
    assert!(step_call.contains("wish=0.5 0 -0.25"));
    assert!(step_call.contains("tier=sprint"));
    assert!(step_call.contains("sp=Some(4.5)"));
    assert!(step_call.contains("jump=true"));
    assert!(step_call.contains("act=Some(\"dodge\")"));
    assert!(step_call.contains("dir=1 0"));
    assert!(step_call.contains("scale=1.25"));
    assert!(step_call.contains("cancel=true"));
    assert!(step_call.contains("face=Some(90.0)/Some(1.0)/Some(2.0)"));
    assert!(step_call.contains("ext=0.1 0 -0.1"));
    assert!(step_call.contains("clip=Some(2.5)"));
    assert!(step_call.contains("ch=Some([\"red\"])"));
    assert!(step_call.contains("notifies=2"));
    assert!(!log.borrow().contains(&"clear".to_string()));
}

#[test]
fn motion_set_rule_whitelist_and_clear() {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let mut host = host_with(spy_motion(log.clone()));

    assert!(eval::<bool>(
        &mut host,
        r#"motion_set_rule("hero", #{
            pass_all: true,
            collide_tags: ["wall"],
            pass_tags: ["ghost"],
            sense_tags: ["trigger"],
            ignore_sensors: true,
            channels: ["red"],
            velocity_on_block: "preserve",
            rotation: "resolve",
            ignore_attributes: true,
            gravity_scale: 0.5,
            keep_action_progress_on_block: true,
            overlap_resolve: "allow_exit_only"
        })"#
    ));
    // 未知键整条拒绝。
    assert!(!eval::<bool>(
        &mut host,
        r#"motion_set_rule("hero", #{ nope: 1 })"#
    ));
    // 非法取值拒绝。
    assert!(!eval::<bool>(
        &mut host,
        r#"motion_set_rule("hero", #{ velocity_on_block: "bounce" })"#
    ));
    assert!(!eval::<bool>(
        &mut host,
        r#"motion_set_rule("hero", #{ gravity_scale: -1.0 })"#
    ));
    // 空 map 清除覆盖。
    assert!(eval::<bool>(&mut host, r#"motion_set_rule("hero", #{})"#));
    // 仅给 channels 空数组 = 清除频道覆盖。
    assert!(eval::<bool>(
        &mut host,
        r#"motion_set_rule("hero", #{ channels: [] })"#
    ));

    let calls = log.borrow().clone();
    assert!(calls[0].contains("filter=Some("));
    assert!(calls[0].contains("pass_all: true"));
    assert!(calls[0].contains("channels=Some([\"red\"])"));
    assert!(calls[0].contains("velocity=Some(\"preserve\")"));
    assert!(calls[0].contains("rotation=Some(\"resolve\")"));
    assert!(calls[0].contains("gravity=Some(0.5)"));
    assert_eq!(calls[1], "rule hero <clear>");
    assert!(calls[2].contains("channels=Some([])"));
    assert!(calls[2].contains("filter=None"));
}

#[test]
fn null_motion_host_degrades_safely() {
    let mut host = host_with(Rc::new(r3e_core::host::NullActionMotionHost::new()));
    assert!(!eval::<bool>(
        &mut host,
        r#"motion_create("hero", "basic_locomotion")"#
    ));
    assert!(!eval::<bool>(&mut host, r#"motion_remove("hero")"#));
    assert!(!eval::<bool>(
        &mut host,
        r#"motion_teleport("hero", 0.0, 0.0, 0.0, 0.0)"#
    ));
    let out: rhai::Map = eval(&mut host, r#"motion_step("hero", #{ dt: 0.016 })"#);
    assert!(!out.get("ok").unwrap().as_bool().unwrap());
    assert_eq!(
        out.get("writeback_mode")
            .unwrap()
            .clone()
            .into_string()
            .unwrap(),
        "script"
    );
    let state: rhai::Map = eval(&mut host, r#"motion_state("hero")"#);
    assert!(!state.get("ok").unwrap().as_bool().unwrap());
    let stats: rhai::Map = eval(&mut host, r#"motion_stats()"#);
    assert_eq!(stats.get("steps").unwrap().as_int().unwrap(), 0);
    assert_eq!(
        stats
            .get("writeback_mode")
            .unwrap()
            .clone()
            .into_string()
            .unwrap(),
        "script"
    );
    assert!(!eval::<bool>(
        &mut host,
        r#"motion_action("hero", "dodge", 0.0, 0.0, 1.0)"#
    ));
    assert!(!eval::<bool>(
        &mut host,
        r#"motion_set_channels("hero", ["red"])"#
    ));
    assert!(!eval::<bool>(&mut host, r#"motion_set_rule("hero", #{})"#));
}

#[test]
fn legacy_character_commands_are_removed_and_motion_queries_stay_consistent() {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let mut host = host_with(spy_motion(log));

    // P4：legacy `character_*` 已从脚本引擎注销，调用回 Function not found。
    for src in [
        r#"character_step("hero", 1.0, 0.0, false, 0.016)"#,
        r#"character_teleport("hero", 0.0, 0.0, 0.0)"#,
        r#"character_create("hero", 0.3, 1.8, 45.0, 0.35, 0.1)"#,
        r#"character_mode("hero", "fly")"#,
    ] {
        assert!(host.eval(src).is_err(), "legacy 命令应已移除: {src}");
    }

    // 统一入口 motion_* 正常绑定，句柄查询一致。
    assert!(eval::<bool>(
        &mut host,
        r#"motion_create("hero", "basic_locomotion")"#
    ));
    assert!(host.motion_actor_bound("hero"));
    assert!(host.action_motion_handle().has_actor("hero"));
    assert!(!host.motion_actor_bound("npc"));
}
