//! H2 集成测试：战斗判定 runtime 宿主（模板扫描、场景快照、显式/自动结算、
//! 频道继承与切换、防御/破防、Boss 多阶段、骨骼缺失、重载清理）。

mod common;
use common::AttachTestBlade;

use std::cell::RefCell;
use std::rc::Rc;

use r3e_core::host::{
    ActionMotionHost, CombatHost as CombatHostTrait, FxCueDto, MotionCommandDto,
    NullActionMotionHost, WritebackModeDto,
};
use r3e_core::{CharacterSpec, ObjectDesc, Scene};
use r3e_doc::Document;
use r3e_physics::port::{
    Capsule, CapsulePort, CastRay, GroundPort, GroundSample, PhysicsQueryPort, PortCaps, PortHit,
    RaycastPort,
};
use r3e_runtime::{
    load_default_combat_templates, load_default_templates, CombatHost, CombatTemplateRegistry,
    MotionHost, TemplateRegistry,
};

const HERO_JSON: &str = include_str!("../../../assets/combat/greatsword_hero.json");
const DEFAULT_JSON: &str = include_str!("../../../assets/combat/dummy_default.json");
const RED_JSON: &str = include_str!("../../../assets/combat/dummy_red.json");
const BLUE_JSON: &str = include_str!("../../../assets/combat/dummy_blue.json");
const GUARD_JSON: &str = include_str!("../../../assets/combat/dummy_guard.json");
const PHASE_JSON: &str = include_str!("../../../assets/combat/dummy_phase.json");
const BASIC_MOTION_JSON: &str = include_str!("../../../assets/motion/basic_locomotion.json");

struct FlatPort;

impl RaycastPort for FlatPort {
    fn cast_ray(&self, _ray: &CastRay) -> Option<PortHit> {
        None
    }
}

impl CapsulePort for FlatPort {
    fn capsule_overlap(&self, _capsule: &Capsule) -> Vec<PortHit> {
        Vec::new()
    }
}

impl GroundPort for FlatPort {
    fn sample_ground(&self, _x: f32, _z: f32) -> Option<GroundSample> {
        Some(GroundSample::flat(0.0))
    }
}

impl PhysicsQueryPort for FlatPort {
    fn port_caps(&self) -> PortCaps {
        PortCaps::FULL
    }
}

fn templates() -> CombatTemplateRegistry {
    let mut reg = CombatTemplateRegistry::new();
    assert!(reg.insert_json(HERO_JSON));
    assert!(reg.insert_json(DEFAULT_JSON));
    assert!(reg.insert_json(RED_JSON));
    assert!(reg.insert_json(BLUE_JSON));
    assert!(reg.insert_json(GUARD_JSON));
    assert!(reg.insert_json(PHASE_JSON));
    reg
}

fn spawn(scene: &mut Scene, name: &str, pos: [f32; 3], yaw_deg: f32, channels: &[&str]) {
    scene
        .spawn(ObjectDesc {
            name: name.to_string(),
            position: Some(pos),
            rotation: Some([0.0, yaw_deg, 0.0]),
            channels: Some(channels.iter().map(|s| s.to_string()).collect()),
            ..ObjectDesc::default()
        })
        .expect("spawn");
    if name == "hero" {
        scene.attach_test_blade(name);
    }
}

fn scene_with_default_pairs() -> Scene {
    let mut scene = Scene::new();
    spawn(&mut scene, "hero", [0.0, 0.0, 0.0], 0.0, &["default"]);
    spawn(&mut scene, "dummy", [0.0, 0.0, 1.0], 180.0, &["default"]);
    spawn(&mut scene, "red", [0.0, 0.0, 1.0], 180.0, &["red"]);
    spawn(&mut scene, "blue", [0.0, 0.0, 1.0], 180.0, &["blue"]);
    scene.update_world_transforms();
    scene
}

fn build(scene: Scene) -> (Rc<RefCell<Document>>, CombatHost) {
    let doc = Rc::new(RefCell::new(Document::new(scene)));
    let combat = CombatHost::new(
        doc.clone(),
        Rc::new(NullActionMotionHost::new()),
        templates(),
    );
    (doc, combat)
}

fn approx(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-4, "期望 {b}，实际 {a}");
}

#[test]
fn template_registry_scans_assets_and_validates_id_filename() {
    let defaults = load_default_combat_templates();
    assert!(
        defaults.errors().is_empty(),
        "默认模板不应有错误: {:?}",
        defaults.errors()
    );
    let ids = defaults.ids();
    for id in [
        "greatsword_hero",
        "dummy_default",
        "dummy_red",
        "dummy_blue",
        "dummy_guard",
        "dummy_phase",
        "element_matrix",
    ] {
        assert!(ids.contains(&id.to_string()), "缺少模板 {id}");
    }

    // 目录扫描：id 与文件名不一致 / 非法 JSON 均跳过并记录错误。
    let dir = std::env::temp_dir().join(format!("r3e_combat_templates_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("greatsword_hero.json"), HERO_JSON).unwrap();
    std::fs::write(dir.join("wrong_name.json"), DEFAULT_JSON).unwrap();
    std::fs::write(dir.join("broken.json"), "{ not json").unwrap();
    let mut reg = CombatTemplateRegistry::new();
    assert_eq!(reg.load_dir(&dir), 1);
    assert_eq!(reg.errors().len(), 2);
    assert_eq!(reg.ids(), vec!["greatsword_hero".to_string()]);
    let _ = std::fs::remove_dir_all(&dir);

    assert!(!reg.insert_json("{}"), "缺字段的模板应被拒绝");
    assert!(!reg.insert_json(HERO_JSON), "重复 id 应被拒绝");
}

#[test]
fn explicit_hit_channel_inheritance_and_override() {
    let (doc, combat) = build(scene_with_default_pairs());
    assert!(!combat.bind("hero", "nope"), "未知模板应拒绝");
    assert!(combat.bind("hero", "greatsword_hero"));
    assert!(combat.bind("dummy", "dummy_default"));
    assert!(combat.bind("red", "dummy_red"));
    assert!(combat.bind("blue", "dummy_blue"));
    assert_eq!(combat.actor_names().len(), 4);

    // 显式激活：默认频道只命中 default 木桩。
    assert!(combat.activate("hero", "slash_1", None));
    combat.frame_end(0.016);
    let evs = combat.events();
    let hits: Vec<_> = evs.iter().filter(|e| e.kind == "hit").collect();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].target, "dummy");
    assert_eq!(hits[0].attacker, "hero");
    assert_eq!(hits[0].attack_id, "slash_1");
    assert_eq!(combat.stats().hits, 1);
    assert!(combat.stats().suppressed_channel >= 2);

    // 清台账后切红频道：同帧（命令后立即结算）命中红木桩。
    assert!(combat.reset_hits("hero"));
    let red = vec!["red".to_string()];
    assert!(combat.set_channels("hero", Some(&red)));
    combat.frame_end(0.016);
    let evs = combat.events();
    let hits: Vec<_> = evs.iter().filter(|e| e.kind == "hit").collect();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].target, "red");
    // 红木桩的 shield 优先级 3 先于 body 被选中。
    assert_eq!(hits[0].hurtbox_id, "shield");

    // 空数组 = 清除覆盖恢复继承场景节点频道 default。
    assert!(combat.reset_hits("hero"));
    assert!(combat.set_channels("hero", Some(&[])));
    combat.frame_end(0.016);
    let evs = combat.events();
    let hits: Vec<_> = evs.iter().filter(|e| e.kind == "hit").collect();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].target, "dummy");

    // 单 hurtbox 频道覆盖：把 dummy 的 body 改到 blue，default 打不中；切 blue 命中。
    assert!(combat.reset_hits("hero"));
    let blue = vec!["blue".to_string()];
    assert!(combat.set_hurtbox_channels("dummy", "body", Some(&blue)));
    combat.frame_end(0.016);
    assert_eq!(
        combat.events().iter().filter(|e| e.kind == "hit").count(),
        0
    );
    assert!(combat.set_channels("hero", Some(&blue)));
    combat.frame_end(0.016);
    let evs = combat.events();
    let hits: Vec<_> = evs.iter().filter(|e| e.kind == "hit").collect();
    // blue 频道同时命中被覆盖为 blue 的 dummy 与原生 blue 木桩；red 不命中。
    assert_eq!(hits.len(), 2);
    assert!(hits
        .iter()
        .all(|h| h.target == "dummy" || h.target == "blue"));
    let dummy_hit = hits
        .iter()
        .find(|h| h.target == "dummy")
        .expect("覆盖后 dummy 应命中");
    assert_eq!(dummy_hit.hurtbox_id, "body");
    assert!(combat.set_hurtbox_channels("dummy", "body", None));
    assert!(combat.set_channels("hero", None));
    assert!(!combat.set_channels("hero", Some(&["bad name!".to_string()])));

    // doc 未被 Combat 运行态污染（非破坏式只读快照）。
    assert!(doc.borrow().find("hero").is_some());
}

#[test]
fn action_bound_window_damage_factors_and_motion_snapshot() {
    let mut scene = Scene::new();
    let mut hero_char = CharacterSpec::default();
    hero_char.base_attributes.strength = 2.0;
    scene
        .spawn(ObjectDesc {
            name: "hero".to_string(),
            position: Some([0.0, 0.0, 0.0]),
            channels: Some(vec!["default".to_string()]),
            character: Some(hero_char),
            ..ObjectDesc::default()
        })
        .unwrap();
    scene.attach_test_blade("hero");
    spawn(&mut scene, "dummy", [0.0, 0.0, 1.0], 180.0, &["default"]);
    scene.update_world_transforms();
    let doc = Rc::new(RefCell::new(Document::new(scene)));

    // 在 basic_locomotion 上追加两个动作测试窗口（duration 0.6s / 1.2s；与控制器连招动作同名）。
    let extra = r#""combo_01": { "drive": { "kind": "distance", "total": [0.0, 0.0, 0.2], "duration": 0.6, "ease": "linear" }, "base_speed": 0.5, "lock_facing": true, "gravity_scale": 1.0, "cancel_policy": "complete", "attribute_scale": "default" }, "whirl_start": { "drive": { "kind": "distance", "total": [0.0, 0.0, 0.2], "duration": 1.2, "ease": "linear" }, "base_speed": 0.5, "lock_facing": true, "gravity_scale": 1.0, "cancel_policy": "complete", "attribute_scale": "default" },"#;
    let src = BASIC_MOTION_JSON
        .replacen("\"actions\": {", &format!("\"actions\": {{ {extra}"), 1)
        .replace(
            "\"attribute_model\": { \"enabled\": false }",
            "\"attribute_model\": { \"enabled\": true, \"outgoing_from_strength\": 1.0 }",
        );
    let mut motion_templates = TemplateRegistry::new();
    assert!(motion_templates.insert_json(&src), "测试运动模板应可解析");
    let motion: Rc<dyn ActionMotionHost> = Rc::new(MotionHost::new(
        doc.clone(),
        Rc::new(FlatPort),
        motion_templates,
        WritebackModeDto::Script,
        false,
    ));
    assert!(motion.bind("hero", "basic_locomotion"));

    let combat = CombatHost::new(doc.clone(), motion.clone(), templates());
    assert!(combat.bind("hero", "greatsword_hero"));
    assert!(combat.bind("dummy", "dummy_default"));
    assert!(motion.request_action("hero", "combo_01", [0.0, 1.0], 1.0));

    let dt = 1.0 / 60.0;
    let mut hits = Vec::new();
    let mut hit_state = None;
    for _ in 0..60 {
        let _ = motion.step(
            "hero",
            &MotionCommandDto {
                dt,
                ..MotionCommandDto::default()
            },
        );
        combat.frame_end(dt);
        for ev in combat.events() {
            if ev.kind == "hit" {
                if hit_state.is_none() {
                    hit_state = combat.state("dummy");
                }
                hits.push(ev);
            }
        }
    }
    assert_eq!(hits.len(), 1, "动作窗口 [0.50,0.67] 只应命中一次");
    let hit = &hits[0];
    assert_eq!(hit.attacker, "hero");
    assert_eq!(hit.target, "dummy");
    assert_eq!(hit.hitbox_id, "slash_1");
    assert_eq!(hit.attack_id, "combo_01");
    // 24 * 1.0(肉质) * 1.0(部位) * 1.0(相性) * 2.0(属性 outgoing_scale) = 48
    approx(hit.outgoing_scale, 2.0);
    approx(hit.raw_damage, 48.0);
    approx(hit.damage, 48.0);
    approx(hit.hitstun, 0.35);
    approx(hit.hitstop, 0.06);
    let st = hit_state.expect("命中当帧应能查询状态");
    assert_eq!(st.defense, "hitstun");
    approx(st.hitstun_remaining, 0.35);
    assert_eq!(st.counters.received_total, 1);
    assert_eq!(
        combat.counters("dummy").unwrap().received_by_hurtbox,
        vec![("body".to_string(), 1)]
    );
    // 武器耐久扣除 1（命中时消耗）。
    approx(combat.resource("hero", "weapon"), 99.0);
    // debug 体积暴露世界空间 shape（hero 命中窗口内 activated 已消失，仅验证 dummy hurtbox）。
    let dummy_boxes = combat.debug_boxes(Some("dummy"));
    assert_eq!(dummy_boxes.len(), 1);
    assert_eq!(dummy_boxes[0].kind, "hurtbox");
    assert_eq!(dummy_boxes[0].shape, "capsule");
    assert!(dummy_boxes[0].active);
}

#[test]
fn guard_block_guard_break_and_explicit_same_frame_dedupe() {
    let mut scene = Scene::new();
    spawn(&mut scene, "hero", [0.0, 0.0, 0.0], 0.0, &["default"]);
    spawn(&mut scene, "guard", [0.0, 0.0, 1.0], 180.0, &["default"]);
    scene.update_world_transforms();
    let (_doc, combat) = build(scene);
    assert!(combat.bind("hero", "greatsword_hero"));
    assert!(combat.bind("guard", "dummy_guard"));
    assert!(combat.set_guard("guard", true));
    assert!(combat.set_guard("guard", true));
    assert!(combat.activate("hero", "slash_1", Some("slash_1")));

    // 显式同帧结算。
    let evs = combat.resolve_frame(0.016);
    let block = evs
        .iter()
        .find(|e| e.kind == "block")
        .expect("应有 block 事件");
    assert_eq!(block.attacker, "hero");
    assert_eq!(block.target, "guard");
    approx(block.raw_damage, 24.0);
    approx(block.chip_damage, 3.6);
    // 响应取攻击者模板（greatsword_hero response.guard_damage = 12）。
    approx(block.guard_damage, 12.0);
    approx(block.guard_before, 100.0);
    approx(block.guard_after, 88.0);
    assert!(!block.guard_broken);
    approx(block.blockstun, 0.18);
    approx(block.hitstop, 0.04);
    assert_eq!(block.target_defense_after, "blockstun");
    assert_eq!(block.target_blocked_total, 1);
    assert!(evs
        .iter()
        .any(|e| e.kind == "resource" && e.resource == "guard_bar" && e.source == "guard_block"));
    assert_eq!(combat.stats().frames, 1);
    assert_eq!(combat.stats().blocks, 1);
    approx(combat.resource("guard", "guard_bar"), 88.0);
    assert_eq!(combat.state("guard").unwrap().defense, "blockstun");

    // 同帧重复显式结算去重（帧号不变、事件相同、计时不再推进）。
    let evs2 = combat.resolve_frame(0.016);
    assert_eq!(evs, evs2);
    assert_eq!(combat.stats().frames, 1);
    approx(combat.state("guard").unwrap().blockstun_remaining, 0.18);

    // 本帧已显式结算 → 帧末自动结算跳过（不推进帧）。
    combat.frame_end(0.016);
    assert_eq!(combat.stats().frames, 1);

    // 下一帧自动结算：计时递减、防御条延迟恢复期内不回复。
    combat.frame_end(0.016);
    assert_eq!(combat.stats().frames, 2);
    let st = combat.state("guard").unwrap();
    approx(st.blockstun_remaining, 0.18 - 0.016);
    approx(st.guard_regen_delay_remaining, 1.0 - 0.016);
    approx(combat.resource("guard", "guard_bar"), 88.0);

    // 退出 BlockStun 后才能再次格挡（BlockStun 中的命中按 clean hit 处理）。
    for _ in 0..15 {
        combat.frame_end(0.016);
    }
    assert_eq!(combat.state("guard").unwrap().defense, "guarding");
    // 清台账后再次格挡：防御条 88 → 76。
    assert!(combat.reset_hits("hero"));
    combat.frame_end(0.016);
    let evs = combat.events();
    let block = evs
        .iter()
        .find(|e| e.kind == "block")
        .expect("第二次 block");
    approx(block.guard_before, 88.0);
    approx(block.guard_after, 76.0);

    // 退出 BlockStun；压低防御条后第三次格挡 → 破防：guard_broken 通知、防御条重置回满、防御关闭。
    for _ in 0..15 {
        combat.frame_end(0.016);
    }
    assert_eq!(combat.state("guard").unwrap().defense, "guarding");
    assert!(combat.set_resource("guard", "guard_bar", 10.0));
    assert!(combat.reset_hits("hero"));
    combat.frame_end(0.016);
    let evs = combat.events();
    let block = evs.iter().find(|e| e.kind == "block").expect("破防 block");
    assert!(block.guard_broken);
    assert_eq!(block.target_defense_after, "guard_broken");
    assert!(evs
        .iter()
        .any(|e| e.kind == "notice" && e.notice_kind == "guard_broken"));
    let st = combat.state("guard").unwrap();
    assert_eq!(st.defense, "guard_broken");
    assert!(!st.guard_enabled);
    assert!(st.guard_break_remaining > 0.0);
    assert!(st.guard_break_immunity_remaining > 0.0);
    approx(combat.resource("guard", "guard_bar"), 100.0);
    assert!(!combat.set_guard("guard", true), "破防中应拒绝开启防御");
    assert_eq!(combat.counters("guard").unwrap().guard_breaks, 1);
    assert_eq!(combat.stats().guard_breaks, 1);
}

#[test]
fn boss_phase_switches_hurtboxes_and_hitboxes() {
    let mut scene = Scene::new();
    spawn(&mut scene, "hero", [0.0, 0.0, 0.0], 0.0, &["default"]);
    spawn(&mut scene, "boss", [0.0, 0.0, 1.0], 180.0, &["default"]);
    scene.update_world_transforms();
    let (_doc, combat) = build(scene);
    assert!(combat.bind("hero", "greatsword_hero"));
    assert!(combat.bind("boss", "dummy_phase"));

    // p1：core_p1 优先级 3 命中，倍率 1.5 → 24 * 1.5 * 1.0 = 36。
    assert!(combat.set_phase("boss", Some("p1")));
    assert!(combat.activate("hero", "slash_1", None));
    combat.frame_end(0.016);
    let evs = combat.events();
    let hit = evs.iter().find(|e| e.kind == "hit").expect("p1 hit");
    assert_eq!(hit.hurtbox_id, "core_p1");
    approx(hit.base_damage, 24.0);
    approx(hit.damage, 36.0);
    let boxes = combat.debug_boxes(Some("boss"));
    assert!(boxes.iter().find(|b| b.id == "core_p1").unwrap().active);
    assert!(!boxes.iter().find(|b| b.id == "core_p2").unwrap().active);
    assert_eq!(
        boxes
            .iter()
            .find(|b| b.id == "core_p2")
            .unwrap()
            .phase
            .as_deref(),
        Some("p2")
    );

    // 切 p2：core_p2 命中，倍率 2.0 → 24 * 2.0 = 48（清台账与连段计时避免连段修正）。
    assert!(combat.set_phase("boss", Some("p2")));
    assert!(combat.reset_hits("hero"));
    assert!(combat.reset_counters("boss"));
    combat.frame_end(0.016);
    let evs = combat.events();
    let hit = evs.iter().find(|e| e.kind == "hit").expect("p2 hit");
    assert_eq!(hit.hurtbox_id, "core_p2");
    approx(hit.damage, 48.0);
    let boxes = combat.debug_boxes(Some("boss"));
    assert!(!boxes.iter().find(|b| b.id == "core_p1").unwrap().active);
    assert!(boxes.iter().find(|b| b.id == "core_p2").unwrap().active);

    // Boss 切阶段攻击：p1 只激活 swing_p1（p2 hitbox 被标记 inactive）。
    assert!(combat.set_phase("boss", Some("p1")));
    assert!(combat.deactivate("hero", "slash_1"));
    assert!(combat.activate("boss", "swing_p1", None));
    assert!(combat.activate("boss", "swing_p2", None));
    combat.frame_end(0.016);
    let evs = combat.events();
    let hit = evs
        .iter()
        .find(|e| e.kind == "hit" && e.attacker == "boss")
        .expect("boss p1 swing");
    assert_eq!(hit.hitbox_id, "swing_p1");
    let boxes = combat.debug_boxes(Some("boss"));
    assert!(boxes.iter().find(|b| b.id == "swing_p1").unwrap().active);
    assert!(!boxes.iter().find(|b| b.id == "swing_p2").unwrap().active);

    // 清除阶段：带 phase 的体积全部 inactive，常驻 body 仍 active。
    assert!(combat.set_phase("boss", None));
    combat.frame_end(0.016);
    let boxes = combat.debug_boxes(Some("boss"));
    assert!(boxes
        .iter()
        .filter(|b| b.phase.is_some())
        .all(|b| !b.active));
    assert!(boxes.iter().find(|b| b.id == "body").unwrap().active);
}

#[test]
fn missing_attach_is_counted_and_debug_visible_and_clear_keeps_templates() {
    let mut reg = templates();
    assert!(reg.insert_json(
        r#"{
          "schema_version": 1, "id": "missing_attach",
          "hitboxes": [
            { "id": "bone_blade", "attach": "bone:hand", "base_damage": 10.0 }
          ],
          "hurtboxes": [
            { "id": "body", "shape": { "kind": "sphere", "radius": 0.5 } }
          ]
        }"#
    ));
    let mut scene = Scene::new();
    spawn(&mut scene, "hero", [0.0, 0.0, 0.0], 0.0, &["default"]);
    spawn(&mut scene, "dummy", [0.0, 0.0, 0.8], 180.0, &["default"]);
    scene.update_world_transforms();
    let doc = Rc::new(RefCell::new(Document::new(scene)));
    let combat = CombatHost::new(doc, Rc::new(NullActionMotionHost::new()), reg);
    assert!(combat.bind("hero", "missing_attach"));
    assert!(combat.bind("dummy", "dummy_default"));
    assert!(combat.activate("hero", "bone_blade", None));
    combat.frame_end(0.016);
    assert!(
        combat.events().is_empty(),
        "无骨骼姿态时 bone attach 不产生命中"
    );
    assert_eq!(combat.stats().missing_attach, 1);
    let hero_boxes = combat.debug_boxes(Some("hero"));
    assert!(
        hero_boxes.iter().all(|b| b.kind != "hitbox"),
        "骨骼缺失的 hitbox 不应产生调试体积"
    );
    assert_eq!(combat.debug_boxes(Some("dummy")).len(), 1);

    // 清运行态：绑定/事件/统计/调试体积清空，模板保留可再次绑定。
    assert!(combat.clear());
    assert!(combat.actor_names().is_empty());
    assert!(combat.state("hero").is_none());
    assert!(combat.events().is_empty());
    assert!(combat.debug_boxes(None).is_empty());
    assert_eq!(combat.stats().frames, 0);
    assert!(combat.bind("hero", "missing_attach"));
    assert!(combat.unbind("hero"));
    assert!(combat.actor_names().is_empty());
    assert!(!combat.unbind("hero"));
    // 节点无快照也能绑定（默认零位根姿态），未激活时不产生事件。
    assert!(combat.bind("ghost", "missing_attach"));
    combat.frame_end(0.016);
    assert!(combat.events().is_empty());
}

#[test]
fn invulnerability_suppresses_hits_permanent_and_timed() {
    let (_doc, combat) = build(scene_with_default_pairs());
    assert!(combat.bind("hero", "greatsword_hero"));
    assert!(combat.bind("dummy", "dummy_default"));
    assert!(combat.activate("hero", "slash_1", None));

    // 常驻无敌：命中被抑制，不写台账、不加计数。
    assert!(combat.set_invulnerable("dummy", true, 0.0));
    combat.frame_end(0.016);
    assert!(combat.events().iter().all(|e| e.kind != "hit"));
    assert!(combat.stats().suppressed_invulnerable >= 1);
    let st = combat.state("dummy").unwrap();
    assert!(st.invulnerable_permanent);
    assert_eq!(st.counters.received_total, 0);
    assert_eq!(combat.counters("dummy").unwrap().received_total, 0);

    // 关无敌后立刻可命中（抑制阶段未记台账）。
    assert!(combat.set_invulnerable("dummy", false, 0.0));
    combat.frame_end(0.016);
    assert_eq!(
        combat.events().iter().filter(|e| e.kind == "hit").count(),
        1
    );
    assert!(!combat.state("dummy").unwrap().invulnerable_permanent);

    // 限时无敌：0.04s ≈ 2 帧抑制，第 3 帧恢复可命中。
    assert!(combat.reset_hits("hero"));
    assert!(combat.reset_counters("dummy"));
    assert!(combat.set_invulnerable("dummy", true, 0.04));
    let mut hit_frames = 0;
    for _ in 0..3 {
        combat.frame_end(0.016);
        if combat.events().iter().any(|e| e.kind == "hit") {
            hit_frames += 1;
        }
    }
    assert_eq!(hit_frames, 1, "限时无敌结束后应恰好命中一次");
    let st = combat.state("dummy").unwrap();
    assert_eq!(st.invulnerable_remaining, 0.0);
    assert_eq!(st.counters.received_total, 1);
}

#[test]
fn durability_absorb_break_affinity_hitzone_and_combo_scaling() {
    let (_doc, combat) = build(scene_with_default_pairs());
    assert!(combat.bind("hero", "greatsword_hero"));
    assert!(combat.bind("red", "dummy_red"));
    let red = vec!["red".to_string()];
    assert!(combat.set_channels("hero", Some(&red)));
    assert!(combat.activate("hero", "slash_1", None));

    // 第 1 击打 red 的 shield：24 * 1.0(肉质) * 1.0(部位) * 1.5(火克制) = 36，
    // 全部被 shield 吸收（60 -> 24），实际伤害 0，但仍计入连段。
    combat.frame_end(0.016);
    let evs = combat.events();
    let hit = evs.iter().find(|e| e.kind == "hit").expect("hit #1");
    assert_eq!(hit.hurtbox_id, "shield");
    assert_eq!(hit.damage_type, "slash");
    assert_eq!(hit.element.as_deref(), Some("fire"));
    approx(hit.hurtbox_multiplier, 1.0);
    approx(hit.hitzone_multiplier, 1.0);
    approx(hit.affinity_multiplier, 1.5);
    approx(hit.raw_damage, 36.0);
    approx(hit.absorbed_damage, 36.0);
    approx(hit.damage, 0.0);
    approx(hit.combo_damage_scale, 1.0);
    assert_eq!(hit.target_combo_hits, 1);
    approx(combat.resource("red", "shield"), 24.0);
    assert!(evs.iter().any(|e| {
        e.kind == "resource" && e.resource == "shield" && e.source == "hit_absorb" && !e.depleted
    }));
    let boxes = combat.debug_boxes(Some("red"));
    assert!(boxes.iter().find(|b| b.id == "shield").unwrap().active);

    // 第 2 击：连段伤害修正 0.9 → 36 * 0.9 = 32.4；shield cap 24 吸收 24，溢出 8.4 打到本体；
    // shield 归零破坏，发 hurtbox_broken 通知，debug 体积转 inactive。
    assert!(combat.reset_hits("hero"));
    combat.frame_end(0.016);
    let evs = combat.events();
    let hit = evs.iter().find(|e| e.kind == "hit").expect("hit #2");
    assert_eq!(hit.hurtbox_id, "shield");
    approx(hit.combo_damage_scale, 0.9);
    approx(hit.raw_damage, 32.4);
    approx(hit.absorbed_damage, 24.0);
    approx(hit.damage, 8.4);
    approx(hit.combo_hitstun_scale, 0.95);
    approx(hit.hitstun, 0.35 * 0.95);
    assert_eq!(hit.target_combo_hits, 2);
    assert!(evs.iter().any(|e| {
        e.kind == "resource" && e.resource == "shield" && e.depleted && e.after == 0.0
    }));
    assert!(evs.iter().any(|e| {
        e.kind == "notice" && e.notice_kind == "hurtbox_broken" && e.notice_id == "shield"
    }));
    let st = combat.state("red").unwrap();
    assert_eq!(
        st.hurtbox_enabled
            .iter()
            .find(|(k, _)| k == "shield")
            .map(|(_, v)| *v),
        Some(false)
    );
    let boxes = combat.debug_boxes(Some("red"));
    assert!(!boxes.iter().find(|b| b.id == "shield").unwrap().active);

    // 第 3 击转打 body：hitzone slash 1.2 * 火 1.5 * 连段 0.8 → 24*1.2*1.5*0.8 = 34.56。
    assert!(combat.reset_hits("hero"));
    combat.frame_end(0.016);
    let evs = combat.events();
    let hit = evs.iter().find(|e| e.kind == "hit").expect("hit #3");
    assert_eq!(hit.hurtbox_id, "body");
    approx(hit.hitzone_multiplier, 1.2);
    approx(hit.affinity_multiplier, 1.5);
    approx(hit.combo_damage_scale, 0.8);
    approx(hit.raw_damage, 34.56);
    approx(hit.damage, 34.56);
    approx(hit.absorbed_damage, 0.0);

    // 清累计计数后连段归零：received_total / combo_hits 清零，下一击按 1.0 修正。
    assert!(combat.reset_counters("red"));
    assert!(combat.reset_hits("hero"));
    let c = combat.counters("red").unwrap();
    assert_eq!(c.received_total, 0);
    assert_eq!(c.combo_hits, 0);
    combat.frame_end(0.016);
    let evs = combat.events();
    let hit = evs.iter().find(|e| e.kind == "hit").expect("hit #4");
    assert_eq!(hit.hurtbox_id, "body");
    approx(hit.combo_damage_scale, 1.0);
    approx(hit.raw_damage, 43.2);
    approx(hit.damage, 43.2);
    assert_eq!(hit.target_combo_hits, 1);
    assert_eq!(combat.counters("red").unwrap().received_total, 1);
    // 4 次命中各消耗 1 点武器耐久。
    approx(combat.resource("hero", "weapon"), 96.0);
}

#[test]
fn fx_cues_cover_hit_crit_block_and_guard_break() {
    fn take_one(queue: &Rc<RefCell<Vec<FxCueDto>>>) -> FxCueDto {
        let mut q = queue.borrow_mut();
        assert_eq!(q.len(), 1, "每帧应恰好一条表现描述符，实际 {q:?}");
        q.remove(0)
    }

    // 1) 普通命中：dummy_default 火相性 1.0 → trigger=hit。
    let mut scene = Scene::new();
    spawn(&mut scene, "hero", [0.0, 0.0, 0.0], 0.0, &["default"]);
    spawn(&mut scene, "dummy", [0.0, 0.0, 1.0], 180.0, &["default"]);
    scene.update_world_transforms();
    let queue = Rc::new(RefCell::new(Vec::<FxCueDto>::new()));
    let doc = Rc::new(RefCell::new(Document::new(scene)));
    let combat = CombatHost::new_with_fx(
        doc,
        Rc::new(NullActionMotionHost::new()),
        templates(),
        queue.clone(),
    );
    assert!(combat.bind("hero", "greatsword_hero"));
    assert!(combat.bind("dummy", "dummy_default"));
    assert!(combat.activate("hero", "slash_1", None));
    combat.frame_end(0.016);
    let cue = take_one(&queue);
    assert_eq!(cue.trigger, "hit");
    assert_eq!(cue.attacker, "hero");
    assert_eq!(cue.target, "dummy");
    assert_eq!(cue.hitbox_id, "slash_1");
    assert_eq!(cue.hurtbox_id, "body");
    assert_eq!(cue.damage_type, "slash");
    assert_eq!(cue.element, "fire");
    assert!(cue.point[2] > 0.0);
    assert_eq!(cue.profile.id, "slash_hit");
    let vfx = cue.profile.vfx.as_ref().expect("vfx");
    assert!(vfx.effect.ends_with("hit_spark.ron"), "{}", vfx.effect);
    assert_eq!(vfx.backend, "cpu");
    assert!(cue.profile.sfx.as_ref().unwrap().path.ends_with("blip.wav"));
    assert!(cue.profile.camera_shake.is_some());
    assert!(cue.profile.rumble.is_some());
    assert_eq!(combat.pending_fx_cues(), 0, "消费后队列应已空");

    // 2) 克制命中（dummy_red 火 1.5）→ trigger=crit。
    let mut scene = Scene::new();
    spawn(&mut scene, "hero", [0.0, 0.0, 0.0], 0.0, &["red"]);
    spawn(&mut scene, "red", [0.0, 0.0, 1.0], 180.0, &["red"]);
    scene.update_world_transforms();
    let queue = Rc::new(RefCell::new(Vec::<FxCueDto>::new()));
    let doc = Rc::new(RefCell::new(Document::new(scene)));
    let combat = CombatHost::new_with_fx(
        doc,
        Rc::new(NullActionMotionHost::new()),
        templates(),
        queue.clone(),
    );
    assert!(combat.bind("hero", "greatsword_hero"));
    assert!(combat.bind("red", "dummy_red"));
    assert!(combat.activate("hero", "slash_1", None));
    combat.frame_end(0.016);
    let cue = take_one(&queue);
    assert_eq!(cue.trigger, "crit");
    assert_eq!(cue.profile.id, "slash_hit");

    // 3) 格挡 → trigger=block；压低防御条后破防 → trigger=guard_break。
    let mut scene = Scene::new();
    spawn(&mut scene, "hero", [0.0, 0.0, 0.0], 0.0, &["default"]);
    spawn(&mut scene, "guard", [0.0, 0.0, 1.0], 180.0, &["default"]);
    scene.update_world_transforms();
    let queue = Rc::new(RefCell::new(Vec::<FxCueDto>::new()));
    let doc = Rc::new(RefCell::new(Document::new(scene)));
    let combat = CombatHost::new_with_fx(
        doc,
        Rc::new(NullActionMotionHost::new()),
        templates(),
        queue.clone(),
    );
    assert!(combat.bind("hero", "greatsword_hero"));
    assert!(combat.bind("guard", "dummy_guard"));
    assert!(combat.set_guard("guard", true));
    assert!(combat.activate("hero", "slash_1", Some("slash_1")));
    combat.frame_end(0.016);
    let block_cue = take_one(&queue);
    assert_eq!(block_cue.trigger, "block");
    assert_eq!(block_cue.profile.id, "block_hit");
    assert!(block_cue
        .profile
        .vfx
        .as_ref()
        .unwrap()
        .effect
        .ends_with("block_spark.ron"));

    // 等格挡硬直退出（BlockStun 中的命中按 clean hit 处理，不会再触发 block）。
    for _ in 0..15 {
        combat.frame_end(0.016);
    }
    assert_eq!(combat.state("guard").unwrap().defense, "guarding");
    assert!(combat.set_resource("guard", "guard_bar", 10.0));
    assert!(combat.reset_hits("hero"));
    combat.frame_end(0.016);
    let break_cue = take_one(&queue);
    assert_eq!(break_cue.trigger, "guard_break");
    assert_eq!(break_cue.profile.id, "guard_break");
    assert!(break_cue.amount > 0.0);

    // 清运行态同时丢弃未消费描述符。
    queue.borrow_mut().push(FxCueDto::default());
    assert!(combat.clear());
    assert_eq!(combat.pending_fx_cues(), 0);
}

#[test]
fn default_motion_templates_untouched_by_combat_assets() {
    // 现有运动模板扫描不因新增 assets/combat 受影响（既有回放/场景金标不漂）。
    let motion = load_default_templates();
    assert!(motion.ids().contains(&"greatsword_hero".to_string()));
    let combat = load_default_combat_templates();
    assert!(combat.len() == 8 && combat.get("element_matrix").is_some());
    let qi = combat.get("sword_qi").expect("远程剑气模板应被扫描加载");
    assert!(qi.fx_profiles.contains_key("qi_hit"));
    assert!(qi.hitbox("qi_wave").is_some());
}
