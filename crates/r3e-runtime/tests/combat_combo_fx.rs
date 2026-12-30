//! 运行时元素组合特效测试：FxCueDto 分侧输出、倍率缩放与反应特效。
//!
//! 使用样例 `assets/combat/element_matrix.json`：hitbox[无/火/水/雷] × hurtbox[无/火/水/雷]，
//! 通过 target phase 隔离具体 hurtbox。

use std::cell::RefCell;
use std::rc::Rc;

use r3e_core::host::{CombatHost as CombatHostTrait, FxCueDto, NullActionMotionHost};
use r3e_core::{ObjectDesc, Scene};
use r3e_doc::Document;
use r3e_runtime::{CombatHost, CombatTemplateRegistry};

const ELEMENT_JSON: &str = include_str!("../../../assets/combat/element_matrix.json");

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
}

fn host() -> (CombatHost, Rc<RefCell<Vec<FxCueDto>>>) {
    let mut scene = Scene::new();
    spawn(&mut scene, "hero", [0.0, 0.0, 0.0], 0.0, &["default"]);
    spawn(&mut scene, "dummy", [0.0, 0.0, 1.0], 180.0, &["default"]);
    scene.update_world_transforms();
    let queue = Rc::new(RefCell::new(Vec::<FxCueDto>::new()));
    let doc = Rc::new(RefCell::new(Document::new(scene)));
    let mut reg = CombatTemplateRegistry::new();
    assert!(reg.insert_json(ELEMENT_JSON));
    let combat = CombatHost::new_with_fx(
        doc,
        Rc::new(NullActionMotionHost::new()),
        reg,
        queue.clone(),
    );
    assert!(combat.bind("hero", "element_matrix"));
    assert!(combat.bind("dummy", "element_matrix"));
    (combat, queue)
}

fn tint_eq(actual: Option<[f64; 4]>, expect: [f64; 4], msg: &str) {
    let t = actual.unwrap_or_else(|| panic!("{msg}: 缺 tint"));
    for i in 0..4 {
        assert!(
            (t[i] - expect[i]).abs() < 1e-4,
            "{msg}: tint[{i}]={} expect {}",
            t[i],
            expect[i]
        );
    }
}

fn hit_once(
    combat: &CombatHost,
    queue: &Rc<RefCell<Vec<FxCueDto>>>,
    hitbox: &str,
    hurt_phase: &str,
) -> Vec<FxCueDto> {
    queue.borrow_mut().clear();
    assert!(combat.set_phase("dummy", Some(hurt_phase)));
    assert!(combat.reset_hits("hero"));
    assert!(
        combat.activate("hero", hitbox, Some(hitbox)),
        "激活 hitbox {hitbox}"
    );
    combat.frame_end(0.016);
    assert!(combat.deactivate("hero", hitbox));
    let cues = queue.borrow().clone();
    cues
}

#[test]
fn runtime_emits_separate_hit_hurt_and_reaction_cues() {
    let (combat, queue) = host();

    // 无属性 × 无属性：无命中特效。
    let none_none = hit_once(&combat, &queue, "hit_none", "none");
    assert!(none_none.is_empty(), "无属性无特效：{none_none:?}");

    // 火 × 火：hit 侧 + hurt 侧各一条，倍率 1.0，关系为空。
    let fire_fire = hit_once(&combat, &queue, "hit_fire", "fire");
    assert_eq!(fire_fire.len(), 2, "{fire_fire:?}");
    let hit = fire_fire.iter().find(|c| c.side == "hit").unwrap();
    assert_eq!(hit.profile.id, "hit_fire");
    assert_eq!(hit.element, "fire");
    assert_eq!(hit.hurt_element, "fire");
    assert_eq!(hit.trigger, "hit");
    assert_eq!(hit.fx_scale, 1.0);
    let fire_vfx = hit.profile.vfx.as_ref().unwrap();
    assert_eq!(fire_vfx.scale, 1.0);
    tint_eq(fire_vfx.tint, [1.0, 0.32, 0.08, 1.0], "火属性应染成橙红");
    let hurt = fire_fire.iter().find(|c| c.side == "hurt").unwrap();
    assert_eq!(hurt.profile.id, "hurt_fire");
    assert_eq!(hurt.profile.vfx.as_ref().unwrap().scale, 1.0);

    // 水克火（overcome）：hit + hurt + reaction 三侧，全部 1.5x 放大。
    let overcome = hit_once(&combat, &queue, "hit_water", "fire");
    assert_eq!(overcome.len(), 3, "{overcome:?}");
    for expected in [
        ("hit", "hit_water"),
        ("hurt", "hurt_fire"),
        ("reaction", "reaction_steam"),
    ] {
        let cue = overcome
            .iter()
            .find(|c| c.side == expected.0)
            .unwrap_or_else(|| panic!("缺 {expected:?} 侧 cue"));
        assert_eq!(cue.profile.id, expected.1);
        assert_eq!(cue.relation, "overcome");
        assert_eq!(cue.fx_scale, 1.5);
        let vfx = cue.profile.vfx.as_ref().expect("vfx");
        assert!((vfx.scale - 1.5).abs() < 1e-6, "vfx scale {}", vfx.scale);
        let expect_tint = if cue.side == "reaction" {
            [0.72, 0.90, 1.0, 1.0]
        } else if cue.side == "hit" {
            [0.12, 0.52, 1.0, 1.0]
        } else {
            [1.0, 0.32, 0.08, 1.0]
        };
        tint_eq(vfx.tint, expect_tint, &cue.side);
        let rumble = cue.profile.rumble.as_ref().expect("rumble");
        assert!((rumble.low - 0.6).abs() < 1e-6, "rumble low {}", rumble.low);
    }

    // 雷遇水（generate）：1.25x + reaction_spark。
    let generate = hit_once(&combat, &queue, "hit_lightning", "water");
    assert_eq!(generate.len(), 3, "{generate:?}");
    let reaction = generate.iter().find(|c| c.side == "reaction").unwrap();
    assert_eq!(reaction.profile.id, "reaction_spark");
    assert_eq!(reaction.relation, "generate");
    assert_eq!(reaction.fx_scale, 1.25);
    assert!((reaction.profile.vfx.as_ref().unwrap().scale - 1.25).abs() < 1e-6);
    tint_eq(
        reaction.profile.vfx.as_ref().unwrap().tint,
        [0.78, 0.45, 1.0, 1.0],
        "反应档应使用独立颜色",
    );

    // 火打水（cancel）：只剩 hit/hurt 两侧 0.5x 削弱，无 reaction cue。
    let cancel = hit_once(&combat, &queue, "hit_fire", "water");
    assert_eq!(cancel.len(), 2, "{cancel:?}");
    assert!(cancel.iter().all(|c| c.side != "reaction"));
    for cue in &cancel {
        assert_eq!(cue.relation, "cancel");
        assert_eq!(cue.fx_scale, 0.5);
        assert!((cue.profile.vfx.as_ref().unwrap().scale - 0.5).abs() < 1e-6);
    }

    // 单侧属性：火 × 无属性 → 仅 hit 侧；无属性 × 火 → 仅 hurt 侧。
    let only_hit = hit_once(&combat, &queue, "hit_fire", "none");
    assert_eq!(only_hit.len(), 1);
    assert_eq!(only_hit[0].side, "hit");
    let only_hurt = hit_once(&combat, &queue, "hit_none", "fire");
    assert_eq!(only_hurt.len(), 1);
    assert_eq!(only_hurt[0].side, "hurt");
    assert_eq!(only_hurt[0].profile.id, "hurt_fire");
}

#[test]
fn legacy_templates_without_combo_fx_keep_single_cue_path() {
    // 现有模板未配置 element_fx/fx_reactions，不应进入组合管线。
    let hero = include_str!("../../../assets/combat/greatsword_hero.json");
    let hero_spec = r3e_combat::CombatSpec::from_json(hero).unwrap();
    assert!(!hero_spec.has_combo_fx());
}
