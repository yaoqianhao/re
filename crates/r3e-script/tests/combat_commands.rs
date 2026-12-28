//! H2 脚本层测试：`combat_*` 命令（契约 §7.2）。
//!
//! 用闭包式假后端验证：参数 → DTO 搬运、输出 Map 键集合固定齐全、
//! 重载（channel / hurtbox_channel / phase / activate / debug_boxes）与
//! 未注入 [`NullCombatHost`] 时的安全降级。

use std::cell::RefCell;
use std::rc::Rc;

use r3e_core::host::{
    ActionMotionHost, CombatEventDto, CombatHost, CombatReq, CombatRsp, CombatStateDto,
    CombatStatsDto, CombatVolumeDto, HitCountersDto, NullActionMotionHost, NullAudioHost,
    NullCombatHost, NullPhysicsHost, NullTerrainHost,
};
use r3e_core::InputState;
use r3e_doc::Document;
use r3e_script::ScriptHost;

type Log = Rc<RefCell<Vec<String>>>;

fn hit_dto() -> CombatEventDto {
    CombatEventDto {
        kind: "hit".to_string(),
        seq: 1,
        frame: 2,
        attacker: "hero".to_string(),
        target: "dummy".to_string(),
        attack_id: "greatsword_slash_1".to_string(),
        hitbox_id: "slash_1".to_string(),
        hurtbox_id: "body".to_string(),
        group: "greatsword_slash_1".to_string(),
        point: [0.0, 1.0, 1.2],
        normal: [0.0, 0.0, 1.0],
        damage_type: "slash".to_string(),
        element: Some("fire".to_string()),
        base_damage: 24.0,
        hurtbox_multiplier: 1.0,
        hitzone_multiplier: 1.0,
        affinity_multiplier: 1.0,
        outgoing_scale: 1.0,
        raw_damage: 24.0,
        absorbed_damage: 0.0,
        damage: 21.6,
        combo_damage_scale: 0.9,
        combo_hitstun_scale: 0.95,
        hitstun: 0.3325,
        hitstop: 0.06,
        knockback_speed: 3.0,
        target_defense_after: "hitstun".to_string(),
        hit_index: 1,
        target_received_total: 1,
        target_combo_hits: 1,
        swept: false,
        tags: vec!["blade".to_string(), "heavy".to_string()],
        payload: Some("{\"hitstop\":0.06}".to_string()),
        ..CombatEventDto::default()
    }
}

fn block_dto() -> CombatEventDto {
    CombatEventDto {
        kind: "block".to_string(),
        seq: 2,
        frame: 3,
        attacker: "hero".to_string(),
        target: "guard".to_string(),
        attack_id: "slash_1".to_string(),
        hitbox_id: "slash_1".to_string(),
        hurtbox_id: "body".to_string(),
        group: "slash_1".to_string(),
        raw_damage: 24.0,
        chip_damage: 3.6,
        guard_damage: 12.0,
        guard_before: 100.0,
        guard_after: 88.0,
        guard_broken: false,
        combo_guard_scale: 1.0,
        combo_blockstun_scale: 0.9,
        blockstun: 0.18,
        hitstop: 0.04,
        knockback_speed: 3.0,
        target_defense_after: "blockstun".to_string(),
        target_blocked_total: 1,
        hit_index: 1,
        ..CombatEventDto::default()
    }
}

fn resource_dto() -> CombatEventDto {
    CombatEventDto {
        kind: "resource".to_string(),
        seq: 3,
        frame: 3,
        actor: "guard".to_string(),
        resource: "guard_bar".to_string(),
        before: 100.0,
        after: 88.0,
        delta: -12.0,
        depleted: false,
        source: "guard_block".to_string(),
        hit_seq: Some(2),
        link: Some("guard".to_string()),
        ..CombatEventDto::default()
    }
}

fn notice_dto() -> CombatEventDto {
    CombatEventDto {
        kind: "notice".to_string(),
        seq: 4,
        frame: 3,
        actor: "boss".to_string(),
        resource: String::new(),
        notice_kind: "phase_changed".to_string(),
        notice_id: "p1".to_string(),
        notice_active: true,
        ..CombatEventDto::default()
    }
}

fn counters_dto() -> HitCountersDto {
    HitCountersDto {
        received_total: 2,
        dealt_total: 3,
        received_by_hurtbox: vec![("body".to_string(), 2)],
        received_by_tag: vec![("blade".to_string(), 2)],
        received_by_damage_type: vec![("slash".to_string(), 2)],
        received_by_attacker: vec![("hero".to_string(), 2)],
        combo_hits: 2,
        combo_timer: 1.25,
        last_hit_frame: Some(7),
        blocked_total: 1,
        blocked_by_hurtbox: vec![("body".to_string(), 1)],
        guard_breaks: 1,
    }
}

fn state_dto() -> CombatStateDto {
    CombatStateDto {
        actor: "hero".to_string(),
        template_id: "greatsword_hero".to_string(),
        phase: Some("p2".to_string()),
        defense: "guarding".to_string(),
        guard_enabled: true,
        resources: vec![("weapon".to_string(), 80.0)],
        hurtbox_enabled: vec![("body".to_string(), true), ("head".to_string(), false)],
        hitbox_disabled: vec!["slash_1".to_string()],
        hitstun_remaining: 0.0,
        blockstun_remaining: 0.15,
        hitstop_remaining: 0.0,
        guard_break_remaining: 0.0,
        guard_break_immunity_remaining: 0.25,
        guard_regen_delay_remaining: 0.5,
        invulnerable_remaining: 0.4,
        invulnerable_permanent: false,
        combat_channels: Some(vec!["red".to_string()]),
        explicit_active: vec!["slash_1".to_string()],
        counters: Box::new(counters_dto()),
    }
}

fn volume_dto() -> CombatVolumeDto {
    CombatVolumeDto {
        kind: "hitbox".to_string(),
        actor: "hero".to_string(),
        id: "slash_1".to_string(),
        active: true,
        attach: "root".to_string(),
        attach_source: "root".to_string(),
        phase: None,
        shape: "sphere".to_string(),
        center: [0.0, 1.0, 0.9],
        radius: 0.5,
        rotation: [0.0, 0.0, 0.0, 1.0],
        ..CombatVolumeDto::default()
    }
}

fn spy_combat(log: Log) -> Rc<dyn CombatHost> {
    Rc::new(move |req: CombatReq<'_>| -> CombatRsp {
        let mut l = log.borrow_mut();
        match req {
            CombatReq::Bind { actor, template } => {
                l.push(format!("bind {actor} {template}"));
                CombatRsp::Bool(template != "missing")
            }
            CombatReq::Unbind { actor } => {
                l.push(format!("unbind {actor}"));
                CombatRsp::Bool(true)
            }
            CombatReq::SetChannels { actor, channels } => {
                l.push(format!("channels {actor} {channels:?}"));
                let ok = channels.map_or(true, |c| c != ["bad name"]);
                CombatRsp::Bool(ok)
            }
            CombatReq::SetHurtboxChannels {
                actor,
                hurtbox,
                channels,
            } => {
                l.push(format!("hurtbox_channel {actor} {hurtbox} {channels:?}"));
                CombatRsp::Bool(true)
            }
            CombatReq::SetHurtboxEnabled {
                actor,
                hurtbox,
                enabled,
            } => {
                l.push(format!("hurtbox {actor} {hurtbox} {enabled}"));
                CombatRsp::Bool(true)
            }
            CombatReq::SetGuard { actor, enabled } => {
                l.push(format!("guard {actor} {enabled}"));
                CombatRsp::Bool(actor != "locked")
            }
            CombatReq::SetInvulnerable {
                actor,
                enabled,
                duration,
            } => {
                l.push(format!("invuln {actor} {enabled} {duration}"));
                CombatRsp::Bool(true)
            }
            CombatReq::SetPhase { actor, phase } => {
                l.push(format!("phase {actor} {phase:?}"));
                CombatRsp::Bool(true)
            }
            CombatReq::Activate {
                actor,
                hitbox,
                attack_id,
            } => {
                l.push(format!("activate {actor} {hitbox} {attack_id:?}"));
                CombatRsp::Bool(true)
            }
            CombatReq::Deactivate { actor, hitbox } => {
                l.push(format!("deactivate {actor} {hitbox}"));
                CombatRsp::Bool(true)
            }
            CombatReq::ResetHits { actor } => {
                l.push(format!("reset_hits {actor}"));
                CombatRsp::Bool(true)
            }
            CombatReq::ResetCounters { actor } => {
                l.push(format!("reset_counters {actor}"));
                CombatRsp::Bool(true)
            }
            CombatReq::SetResource {
                actor,
                resource,
                value,
            } => {
                l.push(format!("set_resource {actor} {resource} {value}"));
                CombatRsp::Bool(true)
            }
            CombatReq::AddResource {
                actor,
                resource,
                delta,
            } => {
                l.push(format!("add_resource {actor} {resource} {delta}"));
                CombatRsp::Bool(true)
            }
            CombatReq::ResetResource { actor, resource } => {
                l.push(format!("reset_resource {actor} {resource}"));
                CombatRsp::Bool(true)
            }
            CombatReq::ResolveFrame { dt } => {
                l.push(format!("resolve {dt}"));
                CombatRsp::Events(vec![hit_dto(), block_dto(), resource_dto(), notice_dto()])
            }
            CombatReq::Events => {
                l.push("events".to_string());
                CombatRsp::Events(vec![hit_dto()])
            }
            CombatReq::State { actor } => {
                l.push(format!("state {actor}"));
                if actor == "ghost" {
                    CombatRsp::Unit
                } else {
                    CombatRsp::State(Box::new(state_dto()))
                }
            }
            CombatReq::Counters { actor } => {
                l.push(format!("counters {actor}"));
                CombatRsp::Counters(Box::new(counters_dto()))
            }
            CombatReq::Stats => {
                l.push("stats".to_string());
                CombatRsp::Stats(CombatStatsDto {
                    frames: 9,
                    active_hitboxes: 2,
                    hits: 3,
                    blocks: 1,
                    guard_breaks: 1,
                    suppressed_channel: 4,
                    ..CombatStatsDto::default()
                })
            }
            CombatReq::DebugBoxes { actor } => {
                l.push(format!("debug boxes {actor:?}"));
                CombatRsp::DebugBoxes(vec![volume_dto()])
            }
            CombatReq::Clear => {
                l.push("clear".to_string());
                CombatRsp::Bool(true)
            }
        }
    })
}

fn host_with_combat(combat: Rc<dyn CombatHost>) -> ScriptHost {
    let scene_src = r#"{"name":"combat_test","objects":[
        {"name":"hero","position":[0.0,0.0,0.0]},
        {"name":"dummy","position":[0.0,0.0,1.0]}
    ]}"#;
    let doc = Rc::new(RefCell::new(
        Document::from_json_str(scene_src).expect("最小场景应解析成功"),
    ));
    let motion: Rc<dyn ActionMotionHost> = Rc::new(NullActionMotionHost::new());
    let input = Rc::new(RefCell::new(InputState::default()));
    ScriptHost::new_with_combat(
        doc,
        Rc::new(NullPhysicsHost),
        input,
        Rc::new(NullAudioHost),
        Rc::new(r3e_core::host::NullCharacterHost::new()),
        Rc::new(NullTerrainHost::new()),
        motion,
        combat,
    )
}

fn eval<T: 'static>(host: &mut ScriptHost, src: &str) -> T {
    let v = host
        .eval(src)
        .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"));
    v.try_cast::<T>()
        .unwrap_or_else(|| panic!("脚本返回类型不符: {src}"))
}

#[test]
fn combat_commands_forward_and_expose_fixed_map_keys() {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let mut host = host_with_combat(spy_combat(log.clone()));

    // 写入类命令 + 重载。
    assert!(!eval::<bool>(
        &mut host,
        r#"combat_create("hero", "missing")"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"combat_create("hero", "greatsword_hero")"#
    ));
    assert!(eval::<bool>(&mut host, r#"combat_channel("hero")"#));
    assert!(eval::<bool>(
        &mut host,
        r#"combat_channel("hero", ["red"])"#
    ));
    assert!(!eval::<bool>(
        &mut host,
        r#"combat_channel("hero", ["bad name"])"#
    ));
    assert!(eval::<bool>(&mut host, r#"combat_channel("hero", [])"#));
    assert!(eval::<bool>(
        &mut host,
        r#"combat_hurtbox_channel("hero", "body")"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"combat_hurtbox_channel("hero", "body", ["red"])"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"combat_hurtbox("hero", "body", false)"#
    ));
    assert!(eval::<bool>(&mut host, r#"combat_phase("hero")"#));
    assert!(eval::<bool>(&mut host, r#"combat_phase("hero", "p2")"#));
    assert!(eval::<bool>(&mut host, r#"combat_phase("hero", "")"#));
    assert!(eval::<bool>(&mut host, r#"combat_guard("hero", true)"#));
    assert!(!eval::<bool>(&mut host, r#"combat_guard("locked", true)"#));
    assert!(eval::<bool>(
        &mut host,
        r#"combat_invulnerable("hero", true, 0.5)"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"combat_activate("hero", "slash_1")"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"combat_activate("hero", "slash_1", "greatsword_slash_1")"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"combat_deactivate("hero", "slash_1")"#
    ));
    assert!(eval::<bool>(&mut host, r#"combat_reset_hits("hero")"#));
    assert!(eval::<bool>(&mut host, r#"combat_reset_counters("hero")"#));
    assert!(eval::<bool>(
        &mut host,
        r#"combat_set_resource("hero", "weapon", 42.0)"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"combat_add_resource("hero", "weapon", -3.5)"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"combat_reset_resource("hero", "weapon")"#
    ));
    assert_eq!(
        eval::<f64>(&mut host, r#"combat_resource("hero", "weapon")"#),
        80.0
    );
    assert_eq!(
        eval::<f64>(&mut host, r#"combat_resource("ghost", "weapon")"#),
        0.0
    );

    // resolve 返回事件数组，四种事件 kind 与字段齐全。
    let events: rhai::Array = eval(&mut host, r#"combat_resolve(0.016)"#);
    assert_eq!(events.len(), 4);
    let hit = events[0].clone().cast::<rhai::Map>();
    assert_eq!(hit["kind"].clone().into_string().unwrap(), "hit");
    assert_eq!(hit["target"].clone().into_string().unwrap(), "dummy");
    assert_eq!(hit["damage"].clone().as_float().unwrap(), 21.6);
    assert_eq!(hit["outgoing_scale"].clone().as_float().unwrap(), 1.0);
    assert_eq!(hit["hitstop"].clone().as_float().unwrap(), 0.06);
    let point = hit["point"].clone().into_array().unwrap();
    assert_eq!(point.len(), 3);
    assert_eq!(point[1].clone().as_float().unwrap(), 1.0);
    assert_eq!(
        hit["payload"].clone().into_string().unwrap(),
        "{\"hitstop\":0.06}"
    );
    assert_eq!(hit["tags"].clone().into_array().unwrap().len(), 2);
    // 固定齐全：hit 事件也带 block/resource/notice 专属键。
    for key in [
        "chip_damage",
        "guard_broken",
        "blockstun",
        "target_blocked_total",
        "before",
        "source",
        "hit_seq",
        "notice_kind",
        "notice_active",
        "actor",
        "resource",
    ] {
        assert!(hit.contains_key(key), "hit 事件缺少固定键 {key}");
    }
    let block = events[1].clone().cast::<rhai::Map>();
    assert_eq!(block["kind"].clone().into_string().unwrap(), "block");
    assert_eq!(block["guard_after"].clone().as_float().unwrap(), 88.0);
    assert!(!block["guard_broken"].clone().as_bool().unwrap());
    assert_eq!(
        block["target_defense_after"].clone().into_string().unwrap(),
        "blockstun"
    );
    let res = events[2].clone().cast::<rhai::Map>();
    assert_eq!(res["kind"].clone().into_string().unwrap(), "resource");
    assert_eq!(res["source"].clone().into_string().unwrap(), "guard_block");
    assert_eq!(res["hit_seq"].clone().as_int().unwrap(), 2);
    let notice = events[3].clone().cast::<rhai::Map>();
    assert_eq!(notice["kind"].clone().into_string().unwrap(), "notice");
    assert_eq!(
        notice["notice_kind"].clone().into_string().unwrap(),
        "phase_changed"
    );
    assert!(notice["notice_active"].clone().as_bool().unwrap());

    let cached: rhai::Array = eval(&mut host, r#"combat_events()"#);
    assert_eq!(cached.len(), 1);

    // state map：全部字段与嵌套结构。
    let state: rhai::Map = eval(&mut host, r#"combat_state("hero")"#);
    assert_eq!(state["actor"].clone().into_string().unwrap(), "hero");
    assert_eq!(state["phase"].clone().into_string().unwrap(), "p2");
    assert_eq!(state["defense"].clone().into_string().unwrap(), "guarding");
    assert!(state["guard_enabled"].clone().as_bool().unwrap());
    assert_eq!(
        state["resources"].clone().cast::<rhai::Map>()["weapon"]
            .clone()
            .as_float()
            .unwrap(),
        80.0
    );
    assert!(
        !state["hurtbox_enabled"].clone().cast::<rhai::Map>()["head"]
            .clone()
            .as_bool()
            .unwrap()
    );
    assert_eq!(
        state["hitbox_disabled"].clone().into_array().unwrap().len(),
        1
    );
    assert_eq!(
        state["blockstun_remaining"].clone().as_float().unwrap(),
        0.15
    );
    assert_eq!(
        state["guard_break_immunity_remaining"]
            .clone()
            .as_float()
            .unwrap(),
        0.25
    );
    assert_eq!(
        state["combat_channels"].clone().into_array().unwrap().len(),
        1
    );
    assert_eq!(
        state["explicit_active"].clone().into_array().unwrap().len(),
        1
    );
    let nested = state["counters"].clone().cast::<rhai::Map>();
    assert_eq!(nested["received_total"].clone().as_int().unwrap(), 2);
    // 未绑定 actor：仍返回固定键集合，defense = none。
    let ghost: rhai::Map = eval(&mut host, r#"combat_state("ghost")"#);
    assert_eq!(ghost["defense"].clone().into_string().unwrap(), "none");
    assert!(ghost.contains_key("counters"));

    let counters: rhai::Map = eval(&mut host, r#"combat_counters("dummy")"#);
    assert_eq!(counters["received_total"].clone().as_int().unwrap(), 2);
    assert_eq!(counters["combo_hits"].clone().as_int().unwrap(), 2);
    assert_eq!(counters["guard_breaks"].clone().as_int().unwrap(), 1);
    assert_eq!(
        counters["received_by_hurtbox"].clone().cast::<rhai::Map>()["body"]
            .clone()
            .as_int()
            .unwrap(),
        2
    );
    assert_eq!(counters["last_hit_frame"].clone().as_int().unwrap(), 7);

    let stats: rhai::Map = eval(&mut host, r#"combat_stats()"#);
    assert_eq!(stats["frames"].clone().as_int().unwrap(), 9);
    assert_eq!(stats["hits"].clone().as_int().unwrap(), 3);
    assert_eq!(stats["suppressed_channel"].clone().as_int().unwrap(), 4);

    // debug boxes（0/1 参重载）形状。
    let boxes: rhai::Array = eval(&mut host, r#"combat_debug_boxes()"#);
    assert_eq!(boxes.len(), 1);
    let b = boxes[0].clone().cast::<rhai::Map>();
    assert_eq!(b["kind"].clone().into_string().unwrap(), "hitbox");
    assert!(b["active"].clone().as_bool().unwrap());
    assert_eq!(b["shape"].clone().into_string().unwrap(), "sphere");
    assert_eq!(b["center"].clone().into_array().unwrap().len(), 3);
    assert_eq!(b["rotation"].clone().into_array().unwrap().len(), 4);
    assert_eq!(b["radius"].clone().as_float().unwrap(), 0.5);
    assert!(b.contains_key("phase"));
    let only: rhai::Array = eval(&mut host, r#"combat_debug_boxes("hero")"#);
    assert_eq!(only.len(), 1);

    // 参数搬运日志核对。
    let lines = log.borrow().clone();
    for expected in [
        "bind hero missing",
        "bind hero greatsword_hero",
        "channels hero None",
        "channels hero Some([\"red\"])",
        "hurtbox_channel hero body None",
        "hurtbox_channel hero body Some([\"red\"])",
        "hurtbox hero body false",
        "phase hero None",
        "phase hero Some(\"p2\")",
        "guard hero true",
        "guard locked true",
        "invuln hero true 0.5",
        "activate hero slash_1 None",
        "activate hero slash_1 Some(\"greatsword_slash_1\")",
        "deactivate hero slash_1",
        "reset_hits hero",
        "reset_counters hero",
        "set_resource hero weapon 42",
        "add_resource hero weapon -3.5",
        "reset_resource hero weapon",
        "resolve 0.016",
        "events",
        "state hero",
        "state ghost",
        "counters dummy",
        "stats",
        "debug boxes None",
        "debug boxes Some(\"hero\")",
    ] {
        assert!(
            lines.iter().any(|l| l == expected),
            "日志缺少 `{expected}`:\n{lines:#?}"
        );
    }
}

#[test]
fn combat_commands_degrade_safely_with_null_host() {
    let mut host = host_with_combat(Rc::new(NullCombatHost::new()));
    assert!(!eval::<bool>(
        &mut host,
        r#"combat_create("hero", "greatsword_hero")"#
    ));
    assert!(!eval::<bool>(
        &mut host,
        r#"combat_channel("hero", ["red"])"#
    ));
    assert!(!eval::<bool>(
        &mut host,
        r#"combat_hurtbox_channel("hero", "body")"#
    ));
    assert!(!eval::<bool>(
        &mut host,
        r#"combat_hurtbox("hero", "body", true)"#
    ));
    assert!(!eval::<bool>(&mut host, r#"combat_phase("hero", "p2")"#));
    assert!(!eval::<bool>(&mut host, r#"combat_guard("hero", true)"#));
    assert!(!eval::<bool>(
        &mut host,
        r#"combat_invulnerable("hero", true, 1.0)"#
    ));
    assert!(!eval::<bool>(
        &mut host,
        r#"combat_activate("hero", "slash_1")"#
    ));
    assert!(!eval::<bool>(
        &mut host,
        r#"combat_deactivate("hero", "slash_1")"#
    ));
    assert!(!eval::<bool>(&mut host, r#"combat_reset_hits("hero")"#));
    assert!(!eval::<bool>(&mut host, r#"combat_reset_counters("hero")"#));
    assert!(!eval::<bool>(
        &mut host,
        r#"combat_set_resource("hero", "weapon", 1.0)"#
    ));
    assert!(!eval::<bool>(
        &mut host,
        r#"combat_add_resource("hero", "weapon", -1.0)"#
    ));
    assert!(!eval::<bool>(
        &mut host,
        r#"combat_reset_resource("hero", "weapon")"#
    ));
    assert_eq!(
        eval::<f64>(&mut host, r#"combat_resource("hero", "weapon")"#),
        0.0
    );
    let events: rhai::Array = eval(&mut host, r#"combat_resolve(0.016)"#);
    assert!(events.is_empty());
    let events: rhai::Array = eval(&mut host, r#"combat_events()"#);
    assert!(events.is_empty());
    let boxes: rhai::Array = eval(&mut host, r#"combat_debug_boxes()"#);
    assert!(boxes.is_empty());
    let state: rhai::Map = eval(&mut host, r#"combat_state("hero")"#);
    assert_eq!(state["defense"].clone().into_string().unwrap(), "none");
    assert!(state.contains_key("counters"));
    let counters: rhai::Map = eval(&mut host, r#"combat_counters("hero")"#);
    assert_eq!(counters["received_total"].clone().as_int().unwrap(), 0);
    let stats: rhai::Map = eval(&mut host, r#"combat_stats()"#);
    assert_eq!(stats["frames"].clone().as_int().unwrap(), 0);
    assert_eq!(stats["hits"].clone().as_int().unwrap(), 0);
}
