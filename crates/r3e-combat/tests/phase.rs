mod common;

use common::*;
use r3e_combat::*;

fn attacker_with_phases() -> &'static str {
    r#"{
      "schema_version": 1, "id": "boss_attacker",
      "phases": ["p1", "p2"],
      "response": { "hitstun": 0.2, "hitstop": 0.02 },
      "hitboxes": [
        { "id": "p1_only", "phase": "p1", "shape": { "kind": "sphere", "radius": 0.5 },
          "offset": [0.0, 1.0, 0.8], "base_damage": 10.0, "damage_type": "slash" },
        { "id": "p2_only", "phase": "p2", "shape": { "kind": "sphere", "radius": 0.5 },
          "offset": [0.0, 1.0, 0.8], "base_damage": 20.0, "damage_type": "slash" },
        { "id": "always", "shape": { "kind": "sphere", "radius": 0.5 },
          "offset": [0.0, 1.0, 0.8], "base_damage": 5.0, "damage_type": "blunt" }
      ]
    }"#
}

fn target_with_phases() -> &'static str {
    r#"{
      "schema_version": 1, "id": "boss_target",
      "phases": ["p1", "p2"],
      "guard": { "resource": "guard_bar" },
      "resources": [{ "id": "rage", "max": 100.0, "min": 0.0 }, { "id": "guard_bar", "max": 50.0, "min": 0.0 }],
      "hurtboxes": [
        { "id": "body", "shape": { "kind": "sphere", "radius": 0.6 },
          "offset": [0.0, 1.0, 0.0], "priority": 0, "multiplier": 1.0, "tags": ["body"] },
        { "id": "core", "phase": "p1", "shape": { "kind": "sphere", "radius": 0.5 },
          "offset": [0.0, 1.0, 0.0], "priority": 1, "multiplier": 1.0, "tags": ["core"] },
        { "id": "exposed", "phase": "p2", "shape": { "kind": "sphere", "radius": 0.5 },
          "offset": [0.0, 1.0, 0.0], "priority": 2, "multiplier": 2.0, "tags": ["exposed"] }
      ]
    }"#
}

#[test]
fn phase_filters_hitboxes_and_validates_input() {
    let mut w = CombatWorld::new();
    bind_two(&mut w, attacker_with_phases(), TARGET_JSON);
    for id in ["p1_only", "p2_only", "always"] {
        assert!(w.activate("hero", id, None));
    }
    let snaps = hero_and_dummy(0.0, 0.0, 1.0);

    // 未设置阶段（None）：只有不带 phase 的 hitbox 生效
    let ev = w.resolve_frame(0.05, &snaps);
    let h = hits(&ev);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].hitbox_id, "always");

    // 切到 p1：切换清空显式激活，重新激活后 p1_only + always（p2_only 被阶段过滤）
    assert!(w.set_phase("hero", Some("p1")));
    assert_eq!(w.phase("hero"), Some("p1"));
    assert!(w.state("hero").unwrap().explicit_active.is_empty());
    for id in ["p1_only", "p2_only", "always"] {
        assert!(w.activate("hero", id, None));
    }
    let ev = w.resolve_frame(0.05, &snaps);
    let mut ids: Vec<&str> = hits(&ev).iter().map(|e| e.hitbox_id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, vec!["always", "p1_only"]);
    assert_eq!(w.state("hero").unwrap().phase.as_deref(), Some("p1"));

    // 切到 p2：p2_only + always（切换清显式激活 → 需重新激活）
    assert!(w.set_phase("hero", Some("p2")));
    assert!(w.state("hero").unwrap().explicit_active.is_empty());
    assert!(w.activate("hero", "p2_only", None));
    assert!(w.activate("hero", "always", None));
    let ev = w.resolve_frame(0.05, &snaps);
    let ids: Vec<&str> = hits(&ev).iter().map(|e| e.hitbox_id.as_str()).collect();
    assert!(ids.contains(&"p2_only"));
    assert!(ids.contains(&"always"));
    assert!(!ids.contains(&"p1_only"));

    // 清除阶段（None）：只剩 always
    assert!(w.set_phase("hero", None));
    assert_eq!(w.phase("hero"), None);
    assert!(w.activate("hero", "always", None));
    assert!(w.activate("hero", "p1_only", None));
    let ev = w.resolve_frame(0.05, &snaps);
    let ids: Vec<&str> = hits(&ev).iter().map(|e| e.hitbox_id.as_str()).collect();
    assert_eq!(ids, vec!["always"]);

    // 非法阶段输入被拒绝并计 rejected_inputs
    let rejected = w.stats().rejected_inputs;
    assert!(!w.set_phase("hero", Some("p3")));
    assert!(!w.set_phase("hero", Some("")));
    assert!(!w.set_phase("hero", Some("p 1")));
    assert!(!w.set_phase("ghost", Some("p1")));
    assert!(w.stats().rejected_inputs > rejected);
    assert_eq!(w.phase("hero"), None);
}

#[test]
fn phase_switches_boss_hurtboxes_and_keeps_runtime_state() {
    let mut w = CombatWorld::new();
    bind_two(&mut w, ATTACK_JSON, target_with_phases());
    w.activate("hero", "atk", None);
    let snaps = hero_and_dummy(0.0, 0.0, 1.0);

    // 目标初始 None：只有常驻 body
    let ev = w.resolve_frame(0.05, &snaps);
    let h = hits(&ev);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].hurtbox_id, "body");
    assert_eq!(h[0].damage, 10.0);

    // p1：core（priority 1）覆盖 body
    assert!(w.set_phase("dummy", Some("p1")));
    w.reset_hits("hero");
    let ev = w.resolve_frame(0.05, &snaps);
    let h = hits(&ev);
    assert_eq!(h[0].hurtbox_id, "core");
    assert_eq!(h[0].damage, 10.0);

    // p2：exposed（priority 2, multiplier 2.0）→ 20 伤害
    assert!(w.set_phase("dummy", Some("p2")));
    w.reset_hits("hero");
    let ev = w.resolve_frame(0.05, &snaps);
    let h = hits(&ev);
    assert_eq!(h[0].hurtbox_id, "exposed");
    assert_eq!(h[0].damage, 20.0);

    // 切换阶段保留资源、计数与防御状态；发出 phase_changed 通知
    assert!(w.set_resource("dummy", "rage", 42.0));
    // 等硬直结束并排空 script 资源事件（台账阻止再次命中）
    let _ = w.resolve_frame(0.4, &snaps);
    assert!(w.set_guard("dummy", true));
    let before_total = w.counters("dummy").unwrap().received_total;
    assert!(w.set_phase("dummy", Some("p1")));
    let st = w.state("dummy").unwrap();
    assert_eq!(st.resources["rage"], 42.0);
    assert_eq!(st.resources["guard_bar"], 50.0);
    assert!(st.guard_enabled);
    assert_eq!(st.defense, DefenseState::Guarding);
    assert_eq!(st.counters.received_total, before_total);
    w.reset_hits("hero");
    let ev = w.resolve_frame(0.05, &snaps);
    let n = notices(&ev);
    let phase_notice = n
        .iter()
        .find(|n| n.kind == "phase_changed")
        .expect("phase_changed 通知");
    assert_eq!(phase_notice.actor, "dummy");
    assert_eq!(phase_notice.id, "p1");
    // 防御状态在阶段切换后保留（Guarding 仍生效）；清台账后接触重新计数
    let b = blocks(&ev);
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].hurtbox_id, "core");
    assert_eq!(b[0].hit_index, 1);
}

#[test]
fn phase_switch_clears_ledger_and_allows_fresh_attack_instance() {
    let mut w = CombatWorld::new();
    bind_two(&mut w, ATTACK_JSON, TARGET_JSON);
    w.activate("hero", "atk", None);
    let snaps = hero_and_dummy(0.0, 0.0, 1.0);
    let ev = w.resolve_frame(0.05, &snaps);
    assert_eq!(hits(&ev)[0].hit_index, 1);

    // 同阶段再次设置不切实例、不清台账
    assert!(w.set_phase("hero", None));
    w.reset_hits("hero");
    assert!(w.activate("hero", "atk", None));
    let ev = w.resolve_frame(0.05, &snaps);
    assert_eq!(hits(&ev)[0].hit_index, 1);
    assert!(w.set_phase("hero", None));
    // 台账仍在：立即再解析不命中
    let ev = w.resolve_frame(0.05, &snaps);
    assert!(hits(&ev).is_empty());

    // 阶段实际变化清台账与显式激活 → 需要重新激活，且 hit_index 归 1
    assert!(w.set_phase("hero", Some("enrage")));
    assert!(w.state("hero").unwrap().explicit_active.is_empty());
    assert!(w.activate("hero", "atk", None));
    let ev = w.resolve_frame(0.05, &snaps);
    let h = hits(&ev);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].hit_index, 1);
}

#[test]
fn phase_mismatch_between_hitbox_and_hurtbox_is_isolated() {
    // 攻击者 p1 的 hitbox 只在自己的 p1 生效；目标 p2 的 hurtbox 只在目标 p2 存在
    let mut w = CombatWorld::new();
    bind_two(&mut w, attacker_with_phases(), target_with_phases());
    assert!(w.set_phase("hero", Some("p1")));
    assert!(w.set_phase("dummy", Some("p2")));
    assert!(w.activate("hero", "p1_only", None));
    let ev = w.resolve_frame(0.05, &hero_and_dummy(0.0, 0.0, 1.0));
    let h = hits(&ev);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].hitbox_id, "p1_only");
    // 目标处于 p2：p1 专属 hurtbox 不存在，命中落到 p2 exposed（priority 2）
    assert_eq!(h[0].hurtbox_id, "exposed");
    assert!((h[0].damage - 20.0).abs() < 1e-4);
}

#[test]
fn single_box_phase_only_affects_its_own_actor() {
    // 未声明 phases 的模板也可自由命名 phase；hurtbox 带 phase 时只在匹配阶段存在
    let target = r#"{
      "schema_version": 1, "id": "target",
      "hurtboxes": [
        { "id": "shell", "shape": { "kind": "sphere", "radius": 0.8 }, "offset": [0.0, 1.0, 0.0],
          "multiplier": 0.5, "phase": "armored" },
        { "id": "body", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.0] }
      ]
    }"#;
    let mut w = CombatWorld::new();
    bind_two(&mut w, ATTACK_JSON, target);
    w.activate("hero", "atk", None);
    let snaps = hero_and_dummy(0.0, 0.0, 1.0);
    assert_eq!(hits(&w.resolve_frame(0.05, &snaps))[0].damage, 10.0);
    assert!(w.set_phase("dummy", Some("armored")));
    w.reset_hits("hero");
    let ev = w.resolve_frame(0.05, &snaps);
    let h = hits(&ev);
    assert_eq!(h[0].hurtbox_id, "shell");
    assert!((h[0].damage - 5.0).abs() < 1e-4);
}
