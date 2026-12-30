//! 连招全段与旋风 hitbox 的运行时回归：动作驱动 + combat 判定 + 命中表现描述符。

mod common;
use common::AttachTestBlade;

use std::cell::RefCell;
use std::rc::Rc;

use r3e_core::host::{
    ActionMotionHost, CombatHost as CombatHostTrait, FxCueDto, MotionCommandDto, WritebackModeDto,
};
use r3e_core::{ObjectDesc, Scene};
use r3e_doc::Document;
use r3e_physics::port::{
    Capsule, CapsulePort, CastRay, GroundPort, GroundSample, PhysicsQueryPort, PortCaps, PortHit,
    RaycastPort,
};
use r3e_runtime::{CombatHost, CombatTemplateRegistry, MotionHost, TemplateRegistry};

const HERO_JSON: &str = include_str!("../../../assets/combat/greatsword_hero.json");
const DEFAULT_JSON: &str = include_str!("../../../assets/combat/dummy_default.json");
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
    reg
}

fn spawn(scene: &mut Scene, name: &str, pos: [f32; 3], yaw_deg: f32) {
    scene
        .spawn(ObjectDesc {
            name: name.to_string(),
            position: Some(pos),
            rotation: Some([0.0, yaw_deg, 0.0]),
            channels: Some(vec!["default".to_string()]),
            ..ObjectDesc::default()
        })
        .expect("spawn");
    if name == "hero" {
        scene.attach_test_blade(name);
    }
}

/// 构造带测试动作的基础运动模板（距离 0 → 原地播放，duration 覆盖全部 hitbox 窗口）。
fn motion_with_actions(actions: &[String], duration: f32) -> String {
    let mut entries = String::new();
    for action in actions {
        entries.push_str(&format!(
            "\"{action}\": {{ \"drive\": {{ \"kind\": \"distance\", \"total\": [0.0, 0.0, 0.0], \"duration\": {duration}, \"ease\": \"linear\" }}, \"base_speed\": 0.5, \"lock_facing\": true, \"gravity_scale\": 0.0, \"cancel_policy\": \"complete\", \"attribute_scale\": \"default\" }},"
        ));
    }
    BASIC_MOTION_JSON.replacen("\"actions\": {", &format!("\"actions\": {{ {entries}"), 1)
}

fn combat_motion_host(
    actions: &[String],
    duration: f32,
    queue: Rc<RefCell<Vec<FxCueDto>>>,
) -> (CombatHost, Rc<dyn ActionMotionHost>) {
    let mut scene = Scene::new();
    spawn(&mut scene, "hero", [0.0, 0.0, 0.0], 0.0);
    spawn(&mut scene, "dummy", [0.0, 0.0, 1.0], 180.0);
    scene.update_world_transforms();
    let doc = Rc::new(RefCell::new(Document::new(scene)));
    let src = motion_with_actions(actions, duration);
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
    let combat = CombatHost::new_with_fx(doc.clone(), motion.clone(), templates(), queue);
    assert!(combat.bind("hero", "greatsword_hero"));
    assert!(combat.bind("dummy", "dummy_default"));
    (combat, motion)
}

#[test]
fn combo_04_to_13_all_hit_and_emit_fx_cues() {
    let actions: Vec<String> = (4..=13).map(|idx| format!("combo_{idx:02}")).collect();
    let queue = Rc::new(RefCell::new(Vec::<FxCueDto>::new()));
    let (combat, motion) = combat_motion_host(&actions, 2.0, queue.clone());
    let dt = 1.0 / 60.0;
    for (n, action) in actions.iter().enumerate() {
        let idx = n + 4;
        queue.borrow_mut().clear();
        assert!(combat.reset_hits("hero"));
        assert!(combat.reset_counters("dummy"));
        assert!(motion.request_action("hero", action, [0.0, 1.0], 1.0));
        let mut hit = None;
        for _ in 0..150 {
            let _ = motion.step(
                "hero",
                &MotionCommandDto {
                    dt,
                    ..MotionCommandDto::default()
                },
            );
            combat.frame_end(dt);
            if let Some(ev) = combat.events().into_iter().find(|e| e.kind == "hit") {
                hit = Some(ev);
                break;
            }
        }
        let hit = hit.unwrap_or_else(|| panic!("{action} 应命中木桩"));
        assert_eq!(hit.hitbox_id, format!("slash_{idx}"), "{action}");
        let cues = queue.borrow();
        assert_eq!(cues.len(), 1, "{action} 命中应产出 1 条表现描述符");
        assert!(
            cues[0].profile.vfx.is_some(),
            "{action} 表现描述符应包含粒子特效"
        );
    }
}

#[test]
fn whirl_loop_repeats_hits_and_fx_cues() {
    let actions = vec!["whirl_loop".to_string()];
    let queue = Rc::new(RefCell::new(Vec::<FxCueDto>::new()));
    let (combat, motion) = combat_motion_host(&actions, 2.0, queue.clone());
    assert!(combat.reset_hits("hero"));
    assert!(motion.request_action("hero", "whirl_loop", [0.0, 1.0], 1.0));
    let dt = 1.0 / 60.0;
    let mut hits = 0;
    let mut cues = 0;
    for _ in 0..130 {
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
                assert_eq!(ev.hitbox_id, "whirl_loop");
                hits += 1;
            }
        }
        let fresh = std::mem::take(&mut *queue.borrow_mut());
        cues += fresh.len();
    }
    assert!(
        hits >= 4,
        "whirl_loop 应按 rehit_interval 重复命中，实际 {hits}"
    );
    assert_eq!(cues, hits, "每次旋风命中都应产出表现描述符");
}
