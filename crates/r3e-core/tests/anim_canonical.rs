//! 规范动作片段 ID（canonical clip ID）解析：P1 G3 判据。

use r3e_core::anim_canonical::{
    canonical_clip_id, pick_clip_index, split_duplicate_suffix, strip_action_set_prefix,
};
use r3e_core::{AnimClip, AnimInstance, Scene};
use std::sync::Arc;

fn names(list: &[&'static str]) -> Vec<&'static str> {
    list.to_vec()
}

fn empty_clip(name: &str) -> Arc<AnimClip> {
    Arc::new(AnimClip {
        name: name.to_string(),
        duration: 1.0,
        tracks: Vec::new(),
    })
}

#[test]
fn splits_duplicate_suffix_and_action_set_prefix() {
    assert_eq!(
        split_duplicate_suffix("GreatSword_Walk (2)"),
        ("GreatSword_Walk", Some(2))
    );
    assert_eq!(split_duplicate_suffix("Walk (12)"), ("Walk", Some(12)));
    // 非重复后缀不剥
    assert_eq!(split_duplicate_suffix("Walk (abc)"), ("Walk (abc)", None));
    assert_eq!(split_duplicate_suffix("Walk (0)"), ("Walk (0)", None));
    assert_eq!(split_duplicate_suffix("Walk(2)"), ("Walk(2)", None));
    assert_eq!(split_duplicate_suffix("Walk"), ("Walk", None));

    assert_eq!(
        strip_action_set_prefix("GreatSword_Common_Idle"),
        "Common_Idle"
    );
    assert_eq!(strip_action_set_prefix("Common_Idle"), "Idle");
    assert_eq!(strip_action_set_prefix("Equip"), "Equip");
    assert_eq!(strip_action_set_prefix("_leading"), "_leading");
    assert_eq!(strip_action_set_prefix("trailing_"), "trailing_");

    assert_eq!(
        canonical_clip_id("GreatSword_Strafe_Walk_F (2)"),
        "Strafe_Walk_F"
    );
    assert_eq!(canonical_clip_id("GreatSword_Equip"), "Equip");
}

#[test]
fn resolves_canonical_names_for_pack_prefixes() {
    // 本包：GreatSword_<Action>
    let pack = names(&[
        "GreatSword_Common_Idle",
        "GreatSword_Common_Run_Loop",
        "GreatSword_Strafe_Walk_F",
        "GreatSword_Equip",
    ]);
    assert_eq!(pick_clip_index(&pack, "Common_Run_Loop"), Some(1));
    assert_eq!(pick_clip_index(&pack, "common_run_loop"), Some(1));
    assert_eq!(pick_clip_index(&pack, "Strafe_Walk_F"), Some(2));
    assert_eq!(pick_clip_index(&pack, "Equip"), Some(3));
    assert_eq!(pick_clip_index(&pack, "common run loop"), None);
    assert_eq!(
        pick_clip_index(&pack, "Idle"),
        None,
        "不得把短名当 Common_Idle"
    );

    // 换包：前缀含下划线（WeaponMaster_LongSword_...）也命中同一套规范名
    let longsword = names(&["WeaponMaster_LongSword_Common_Run_Loop"]);
    assert_eq!(pick_clip_index(&longsword, "Common_Run_Loop"), Some(0));
}

#[test]
fn exact_raw_name_wins_and_duplicate_copy_prefers_matching_suffix() {
    let pack = names(&["GreatSword_Walk", "GreatSword_Walk (2)", "GreatSword_Idle"]);
    // 原始名精确优先（含 ` (2)` 直达）
    assert_eq!(pick_clip_index(&pack, "GreatSword_Walk (2)"), Some(1));
    assert_eq!(pick_clip_index(&pack, "GreatSword_Walk"), Some(0));
    // 规范名：优先无 ` (n)` 的基础名
    assert_eq!(pick_clip_index(&pack, "Walk"), Some(0));
    // 显式带 ` (2)` 时优先同序号副本
    assert_eq!(pick_clip_index(&pack, "Walk (2)"), Some(1));
    // 显式带不存在的 ` (3)`：回落到基础名
    assert_eq!(pick_clip_index(&pack, "Walk (3)"), Some(0));
}

#[test]
fn ambiguous_candidates_return_none() {
    // 两个不同动作集前缀都能规范成 Walk：仍多义 → 不猜
    let colliding = names(&["GreatSword_Walk", "TwinSword_Walk"]);
    assert_eq!(pick_clip_index(&colliding, "Walk"), None);
    // 后缀回退同样多义 → None
    let suffix = names(&[
        "WeaponMaster_LongSword_Walk",
        "WeaponMaster_GreatSword_Walk",
    ]);
    assert_eq!(pick_clip_index(&suffix, "Walk"), None);
    // 只有副本且不唯一 → None
    let only_dups = names(&["A_Walk (2)", "B_Walk (3)"]);
    assert_eq!(pick_clip_index(&only_dups, "Walk"), None);
    // 只有唯一副本 → 取它
    let one_dup = names(&["GreatSword_Walk (2)"]);
    assert_eq!(pick_clip_index(&one_dup, "Walk"), Some(0));
}

#[test]
fn scene_clip_switch_accepts_canonical_ids_and_duplicate_raw_name() {
    let mut scene = Scene::new();
    for raw in [
        "GreatSword_Common_Idle",
        "GreatSword_Common_Run_Loop",
        "GreatSword_Walk (2)",
    ] {
        scene.register_anim_clip(format!("WeaponMaster_GreatSword/{raw}"), empty_clip(raw));
    }
    let first = empty_clip("GreatSword_Common_Idle");
    scene.add_anim_instance(AnimInstance::new(
        "WeaponMaster_GreatSword/GreatSword_Common_Idle",
        first,
    ));

    assert!(scene.set_anim_clip("", "Common_Run_Loop"));
    assert_eq!(scene.anim_clip_name(""), "GreatSword_Common_Run_Loop");

    // ` (2)` Root 副本只能靠原始名直达，不会被基础名查询误选
    assert!(scene.set_anim_clip("", "GreatSword_Walk (2)"));
    assert_eq!(scene.anim_clip_name(""), "GreatSword_Walk (2)");
    assert!(scene.set_anim_clip("", "Common_Idle"));
    assert_eq!(scene.anim_clip_name(""), "GreatSword_Common_Idle");

    assert!(!scene.set_anim_clip("", "NoSuchAction"));
}
