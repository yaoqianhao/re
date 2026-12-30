//! Hit / Hurt 元素属性组合特效样例测试（纯数据层）。
//!
//! 样例：`assets/combat/element_matrix.json`
//! - hitbox: 无属性 / 火 / 水 / 雷
//! - hurtbox: 无属性 / 火 / 水 / 雷
//! - 无属性 × 无属性 → 无特效；任一有属性 → 对应侧出特效
//! - 水克火（overcome）放大 1.5x + reaction_steam；雷遇水（generate）放大 1.25x + reaction_spark；
//!   火打水（cancel）抵消反应特效、双方基础档削弱到 0.5x。

use r3e_combat::{CombatSpec, FxSide};

const ELEMENT_JSON: &str = include_str!("../../../assets/combat/element_matrix.json");

fn sample() -> CombatSpec {
    CombatSpec::from_json(ELEMENT_JSON).expect("element_matrix.json 必须通过校验")
}

fn cues_for(
    spec: &CombatSpec,
    hitbox: &str,
    hurtbox: &str,
    trigger: &str,
) -> Vec<r3e_combat::ComboFxCue> {
    let hitbox = spec.hitbox(hitbox).expect("hitbox");
    let hurtbox = spec.hurtbox(hurtbox).expect("hurtbox");
    spec.resolve_combo_fx(hitbox, hurtbox, trigger)
}

#[test]
fn element_matrix_covers_none_fire_water_lightning_pairs() {
    let spec = sample();
    assert!(spec.has_combo_fx());
    let hit_ids = ["hit_none", "hit_fire", "hit_water", "hit_lightning"];
    let hurt_ids = ["hurt_none", "hurt_fire", "hurt_water", "hurt_lightning"];
    for (hi, hit_id) in hit_ids.iter().enumerate() {
        for (ti, hurt_id) in hurt_ids.iter().enumerate() {
            let cues = cues_for(&spec, hit_id, hurt_id, "hit");
            if hi == 0 && ti == 0 {
                assert!(cues.is_empty(), "无属性 × 无属性不得出特效：{cues:?}");
                continue;
            }
            assert!(!cues.is_empty(), "{hit_id} × {hurt_id} 有属性必须出特效");
            let has_hit_side = cues.iter().any(|c| c.side == FxSide::Hit);
            let has_hurt_side = cues.iter().any(|c| c.side == FxSide::Hurt);
            assert_eq!(has_hit_side, hi > 0, "{hit_id} × {hurt_id} hit 侧");
            assert_eq!(has_hurt_side, ti > 0, "{hit_id} × {hurt_id} hurt 侧");
        }
    }
}

#[test]
fn element_base_profiles_fire_separately_on_hit_and_hurt_sides() {
    let spec = sample();
    // 火 × 火：无特殊反应规则 → 两侧基础档各一条，倍率 1.0。
    let cues = cues_for(&spec, "hit_fire", "hurt_fire", "hit");
    assert_eq!(cues.len(), 2);
    let hit = cues.iter().find(|c| c.side == FxSide::Hit).unwrap();
    assert_eq!(hit.profile_id, "hit_fire");
    assert_eq!(hit.scale, 1.0);
    assert!(hit.relation.is_empty());
    let hurt = cues.iter().find(|c| c.side == FxSide::Hurt).unwrap();
    assert_eq!(hurt.profile_id, "hurt_fire");
    assert_eq!(hurt.scale, 1.0);

    // 火 × 无属性：仅 hit 侧；无属性 × 火：仅 hurt 侧。
    let only_hit = cues_for(&spec, "hit_fire", "hurt_none", "hit");
    assert_eq!(only_hit.len(), 1);
    assert_eq!(only_hit[0].side, FxSide::Hit);
    assert_eq!(only_hit[0].profile_id, "hit_fire");
    let only_hurt = cues_for(&spec, "hit_none", "hurt_fire", "hit");
    assert_eq!(only_hurt.len(), 1);
    assert_eq!(only_hurt[0].side, FxSide::Hurt);
    assert_eq!(only_hurt[0].profile_id, "hurt_fire");
}

#[test]
fn element_reaction_amplify_samples_overcome_and_generate() {
    let spec = sample();
    // 水克火（overcome）：hit / hurt / reaction 三侧都放大 1.5x。
    let cues = cues_for(&spec, "hit_water", "hurt_fire", "hit");
    assert_eq!(cues.len(), 3, "{cues:?}");
    let hit = cues.iter().find(|c| c.side == FxSide::Hit).unwrap();
    assert_eq!((hit.profile_id.as_str(), hit.scale), ("hit_water", 1.5));
    let hurt = cues.iter().find(|c| c.side == FxSide::Hurt).unwrap();
    assert_eq!((hurt.profile_id.as_str(), hurt.scale), ("hurt_fire", 1.5));
    let reaction = cues.iter().find(|c| c.side == FxSide::Reaction).unwrap();
    assert_eq!(
        (reaction.profile_id.as_str(), reaction.scale),
        ("reaction_steam", 1.5)
    );
    assert!(cues.iter().all(|c| c.relation == "overcome"));

    // 雷遇水（generate）：hit / hurt / reaction 三侧放大 1.25x。
    let cues = cues_for(&spec, "hit_lightning", "hurt_water", "hit");
    assert_eq!(cues.len(), 3, "{cues:?}");
    let reaction = cues.iter().find(|c| c.side == FxSide::Reaction).unwrap();
    assert_eq!(
        (reaction.profile_id.as_str(), reaction.scale),
        ("reaction_spark", 1.25)
    );
    assert!(cues.iter().all(|c| c.relation == "generate"));
    // 暴击触发口径（crit）同样命中默认 trigger=hit 的反应规则。
    let crit_cues = cues_for(&spec, "hit_water", "hurt_fire", "crit");
    assert_eq!(crit_cues.len(), 3);
}

#[test]
fn element_reaction_cancel_sample_removes_reaction_and_scales_down() {
    let spec = sample();
    // 火打水（cancel）：不产出 reaction 特效，hit / hurt 基础档都削弱到 0.5x（但仍有属性特效）。
    let cues = cues_for(&spec, "hit_fire", "hurt_water", "hit");
    assert_eq!(cues.len(), 2, "{cues:?}");
    assert!(cues.iter().all(|c| c.side != FxSide::Reaction));
    let hit = cues.iter().find(|c| c.side == FxSide::Hit).unwrap();
    assert_eq!((hit.profile_id.as_str(), hit.scale), ("hit_fire", 0.5));
    let hurt = cues.iter().find(|c| c.side == FxSide::Hurt).unwrap();
    assert_eq!((hurt.profile_id.as_str(), hurt.scale), ("hurt_water", 0.5));
    assert!(cues.iter().all(|c| c.relation == "cancel"));
}

#[test]
fn element_combo_validation_rejects_bad_references_and_ranges() {
    let base_profile =
        r#""fx_profiles": { "p": { "rumble": { "low": 0.2, "high": 0.2, "duration_ms": 50 } } }"#;
    let cases = [
        (
            format!(
                r#"{{"schema_version":1,"id":"t",{base_profile},"element_fx":{{"fire":{{"hit_profile":"missing"}}}}}}"#
            ),
            "element_fx.fire.hit_profile",
        ),
        (
            format!(
                r#"{{"schema_version":1,"id":"t",{base_profile},"fx_reactions":[{{"hit_element":"fire","hit_scale":-1.0}}]}}"#
            ),
            "fx_reactions[0].hit_scale",
        ),
        (
            format!(
                r#"{{"schema_version":1,"id":"t",{base_profile},"fx_reactions":[{{"hit_element":"fire","trigger":"block","hit_scale":1.0}}]}}"#
            ),
            "fx_reactions[0].trigger",
        ),
        (
            format!(
                r#"{{"schema_version":1,"id":"t",{base_profile},"fx_reactions":[{{"hit_element":"fire","reaction_profile":"nope"}}]}}"#
            ),
            "fx_reactions[0].reaction_profile",
        ),
        (
            format!(
                r#"{{"schema_version":1,"id":"t",{base_profile},"hurtboxes":[{{"id":"body","element":"bad element"}}]}}"#
            ),
            "hurtboxes[0].element",
        ),
    ];
    for (json, expected_path) in cases {
        let err = CombatSpec::from_json(&json).expect_err("非法组合特效配置必须被拒绝");
        assert!(
            err.path.starts_with(expected_path),
            "期望路径 {expected_path}，实际 {}（{}）",
            err.path,
            err.message
        );
    }
}
