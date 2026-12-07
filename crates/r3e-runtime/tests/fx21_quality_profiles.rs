//! FX-21A / FX-21B 质量档位资产契约。
//!
//! 六个 RON 位于 `assets/quality/stage3/quality/`，由
//! `tools/generate_quality_profiles.py` 从基准资产派生。生成器脚本未入库，
//! 因此这里锁定「可解析 + 结构不变 + 档位单调 + high 与基准等价」，
//! 让这些资产即便无法重生成也不会静默损坏。

use std::path::{Path, PathBuf};

use particle_core::{load_effect, EffectAsset};

fn assets_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/quality/stage3")
}

fn load(stem: &str) -> EffectAsset {
    let path = assets_dir().join("quality").join(format!("{stem}.ron"));
    load_effect(&path).unwrap_or_else(|e| panic!("{path:?} 必须能被 load_effect 解析与校验: {e}"))
}

/// 取 emitter 的 spawn_rate 参数；缺失视为契约破坏（档位缩放依赖它）。
fn spawn_rate(effect: &EffectAsset, emitter_id: &str) -> f32 {
    let emitter = effect
        .emitters
        .iter()
        .find(|e| e.id == emitter_id)
        .unwrap_or_else(|| panic!("emitter {emitter_id} 缺失"));
    emitter
        .modules
        .iter()
        .find(|m| m.id == "spawn_rate" && m.enabled)
        .unwrap_or_else(|| panic!("emitter {emitter_id} 缺少启用的 spawn_rate"))
        .parameters
        .get("rate")
        .copied()
        .unwrap_or_else(|| panic!("emitter {emitter_id} 的 spawn_rate 缺少 rate 参数"))
}

fn trail_samples(effect: &EffectAsset, emitter_id: &str) -> usize {
    let emitter = effect
        .emitters
        .iter()
        .find(|e| e.id == emitter_id)
        .unwrap_or_else(|| panic!("emitter {emitter_id} 缺失"));
    emitter
        .renderers
        .iter()
        .filter(|r| r.enabled && r.kind == "trail")
        .map(|r| r.trail_max_samples)
        .max()
        .unwrap_or_else(|| panic!("emitter {emitter_id} 没有启用的 trail renderer"))
}

fn capacity(effect: &EffectAsset, emitter_id: &str) -> u32 {
    effect
        .emitters
        .iter()
        .find(|e| e.id == emitter_id)
        .unwrap_or_else(|| panic!("emitter {emitter_id} 缺失"))
        .capacity
}

#[test]
fn all_six_profiles_parse_and_validate() {
    for stem in [
        "fx21a_high",
        "fx21a_standard",
        "fx21a_low",
        "fx21b_high",
        "fx21b_standard",
        "fx21b_low",
    ] {
        let effect = load(stem);
        assert!(!effect.emitters.is_empty(), "{stem} 不应有空 emitter 表");
    }
}

#[test]
fn fx21a_profiles_keep_structure_and_seed() {
    let ids: Vec<&str> = vec![
        "filaments_outer",
        "filaments_mid",
        "filaments_inner",
        "wander_sparks",
        "gather_probe",
    ];
    for tier in ["high", "standard", "low"] {
        let effect = load(&format!("fx21a_{tier}"));
        assert_eq!(effect.seed, 421, "fx21a_{tier} 的 seed 应保留基准值");
        let actual: Vec<&str> = effect.emitters.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(actual, ids, "fx21a_{tier} 的 emitter 集合与顺序不得改变");
        assert!(
            effect.color_gradients.contains_key("gold_stay"),
            "fx21a_{tier} 必须保留 gold_stay 渐变"
        );
    }
}

#[test]
fn fx21b_profiles_keep_structure_and_seed() {
    let ids: Vec<&str> = vec!["left_band", "right_band", "sparks"];
    for tier in ["high", "standard", "low"] {
        let effect = load(&format!("fx21b_{tier}"));
        assert_eq!(effect.seed, 912, "fx21b_{tier} 的 seed 应保留基准值");
        let actual: Vec<&str> = effect.emitters.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(actual, ids, "fx21b_{tier} 的 emitter 集合与顺序不得改变");
        assert!(
            effect.color_gradients.contains_key("cyan_stay"),
            "fx21b_{tier} 必须保留 cyan_stay 渐变"
        );
    }
}

#[test]
fn tier_scaling_is_monotonic() {
    for (prefix, emitter_id) in [("fx21a", "filaments_outer"), ("fx21b", "left_band")] {
        let high = load(&format!("{prefix}_high"));
        let standard = load(&format!("{prefix}_standard"));
        let low = load(&format!("{prefix}_low"));

        // 生成器口径：high≈基准、standard≈0.7、low≈0.4（rate/capacity/samples）
        assert!(
            spawn_rate(&high, emitter_id) > spawn_rate(&standard, emitter_id),
            "{prefix}: high rate 应高于 standard"
        );
        assert!(
            spawn_rate(&standard, emitter_id) > spawn_rate(&low, emitter_id),
            "{prefix}: standard rate 应高于 low"
        );
        assert!(
            capacity(&high, emitter_id) > capacity(&standard, emitter_id),
            "{prefix}: high capacity 应高于 standard"
        );
        assert!(
            capacity(&standard, emitter_id) > capacity(&low, emitter_id),
            "{prefix}: standard capacity 应高于 low（曾因生成时丢末尾 0 而反转）"
        );
        assert!(
            trail_samples(&high, emitter_id) > trail_samples(&standard, emitter_id),
            "{prefix}: high trail samples 应高于 standard"
        );
        assert!(
            trail_samples(&standard, emitter_id) > trail_samples(&low, emitter_id),
            "{prefix}: standard trail samples 应高于 low"
        );
    }
}

#[test]
fn capacity_matches_baseline_scaled_by_tier_factor() {
    // 精确锁住生成器注释里的 capacity 系数：standard x0.75、low x0.45。
    // 只比单调性不足以发现「末尾 0 被吃掉」——24 仍可能大于 18。
    for (prefix, baseline) in [
        ("fx21a", "fx21a_energy_filaments"),
        ("fx21b", "fx21b_flow_band"),
    ] {
        let base_path = assets_dir().join(format!("{baseline}.ron"));
        let base = load_effect(&base_path)
            .unwrap_or_else(|e| panic!("{base_path:?} 基准资产必须可解析: {e}"));

        for (tier, factor) in [("standard", 0.75_f32), ("low", 0.45_f32)] {
            let profiled = load(&format!("{prefix}_{tier}"));
            for (b, p) in base.emitters.iter().zip(profiled.emitters.iter()) {
                let expected = ((b.capacity as f32) * factor).round() as u32;
                assert_eq!(
                    p.capacity, expected,
                    "{prefix}_{tier}: {} capacity 应为基准 {}×{factor}={expected}",
                    b.id, b.capacity
                );
            }
        }
    }
}

#[test]
fn high_tier_matches_committed_baseline() {
    let cases = [
        ("fx21a_high", "fx21a_energy_filaments"),
        ("fx21b_high", "fx21b_flow_band"),
    ];
    for (profile, baseline) in cases {
        let high = load(profile);
        let base_path = assets_dir().join(format!("{baseline}.ron"));
        let base = load_effect(&base_path)
            .unwrap_or_else(|e| panic!("{base_path:?} 基准资产必须可解析: {e}"));

        assert_eq!(high.seed, base.seed, "{profile}: seed 应与基准一致");
        assert_eq!(
            high.emitters.len(),
            base.emitters.len(),
            "{profile}: emitter 数量应与基准一致"
        );
        for (h, b) in high.emitters.iter().zip(base.emitters.iter()) {
            assert_eq!(h.id, b.id, "{profile}: emitter id 顺序应与基准一致");
            assert_eq!(
                h.capacity, b.capacity,
                "{profile}: {} capacity 应与基准一致",
                h.id
            );
            assert_eq!(
                spawn_rate(&high, &h.id),
                spawn_rate(&base, &b.id),
                "{profile}: {} rate 应与基准一致",
                h.id
            );
        }
    }
}
