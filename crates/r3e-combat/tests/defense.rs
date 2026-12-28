mod common;

use common::*;
use glam::Vec3;
use r3e_combat::*;

fn attacker_json() -> &'static str {
    r#"{
      "schema_version": 1, "id": "attacker",
      "combo_window_sec": 2.0,
      "response": { "hitstun": 0.3, "blockstun": 0.2, "hitstop": 0.06, "block_hitstop": 0.04,
                    "knockback_speed": 3.0, "guard_damage": 12.0, "chip_ratio": 0.15,
                    "blockable": true, "hitstop_scope": "target" },
      "resources": [{ "id": "weapon", "max": 10.0, "min": 0.0 }],
      "hitboxes": [{
        "id": "atk", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.8],
        "base_damage": 20.0, "damage_type": "slash", "max_hits_per_target": 0,
        "cost": { "weapon": 1.0 }, "cost_on_block": true
      }]
    }"#
}

fn target_json() -> &'static str {
    r#"{
      "schema_version": 1, "id": "target",
      "combo_window_sec": 2.0,
      "combo_scaling": {
        "damage_scales": [1.0, 0.8, 0.6],
        "hitstun_scales": [1.0, 0.5],
        "blockstun_scales": [1.0, 0.9],
        "guard_damage_scales": [1.0, 0.5]
      },
      "response": { "hitstun": 0.3, "blockstun": 0.2, "hitstop": 0.06, "block_hitstop": 0.04,
                    "knockback_speed": 3.0, "guard_damage": 12.0, "chip_ratio": 0.15,
                    "blockable": true, "hitstop_scope": "target" },
      "guard": { "resource": "guard_bar", "front_only": true, "front_arc_deg": 60.0,
                 "guard_break_stun": 1.0, "reset_guard_on_break": true,
                 "regen_delay_sec": 0.5, "guard_break_immunity_sec": 0.3 },
      "resources": [{ "id": "guard_bar", "max": 30.0, "min": 0.0, "regen_per_sec": 10.0 }],
      "hurtboxes": [{
        "id": "body", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.0],
        "hitzones": { "slash": 1.0 }, "stun_resist": 0.0, "hitstop_resist": 0.0,
        "guard_damage_taken_scale": 1.0
      }]
    }"#
}

fn guard_world() -> (CombatWorld, Vec<ActorSnapshot>) {
    let mut w = CombatWorld::new();
    bind_two(&mut w, attacker_json(), target_json());
    w.activate("hero", "atk", None);
    assert!(w.set_guard("dummy", true));
    (w, hero_and_dummy(0.0, 0.0, 1.0))
}

#[test]
fn guard_requires_config_and_blocks_front() {
    // 无 guard 配置：开启防御被拒
    let mut bare = CombatWorld::new();
    bind_two(&mut bare, attacker_json(), TARGET_JSON);
    let rejected = bare.stats().rejected_inputs;
    assert!(!bare.set_guard("dummy", true));
    assert!(bare.stats().rejected_inputs > rejected);
    assert_eq!(bare.state("dummy").unwrap().defense, DefenseState::None);

    let (mut w, snaps) = guard_world();
    assert_eq!(w.state("dummy").unwrap().defense, DefenseState::Guarding);
    let ev = w.resolve_frame(0.05, &snaps);
    assert!(hits(&ev).is_empty());
    let b = blocks(&ev);
    assert_eq!(b.len(), 1);
    let blk = b[0];
    assert_eq!(blk.attacker, "hero");
    assert_eq!(blk.target, "dummy");
    assert_eq!(blk.hitbox_id, "atk");
    assert_eq!(blk.hurtbox_id, "body");
    assert_eq!(blk.raw_damage, 20.0);
    assert!((blk.chip_damage - 3.0).abs() < 1e-5);
    assert_eq!(blk.guard_damage, 12.0);
    assert_eq!(blk.guard_before, 30.0);
    assert_eq!(blk.guard_after, 18.0);
    assert!(!blk.guard_broken);
    assert_eq!(blk.combo_guard_scale, 1.0);
    assert_eq!(blk.combo_blockstun_scale, 1.0);
    assert!((blk.blockstun - 0.2).abs() < 1e-6);
    assert!((blk.hitstop - 0.04).abs() < 1e-6);
    assert_eq!(blk.knockback_speed, 3.0);
    assert_eq!(blk.target_defense_after, "blockstun");
    assert_eq!(blk.hit_index, 1);
    assert_eq!(blk.target_blocked_total, 1);
    assert!(!blk.swept);
    assert!(blk.tags.is_empty());
    assert!((blk.normal - Vec3::Z).length() < 1e-5);

    // 事件顺序：Block -> 攻击侧 cost(weapon) -> 防御条 guard_block，seq 递增且 hit_seq 回指
    let ev_seqs: Vec<u64> = ev.iter().map(|e| e.seq()).collect();
    assert!(ev_seqs.windows(2).all(|x| x[1] == x[0] + 1));
    assert_eq!(ev[0].seq(), blk.seq);
    let r = resources(&ev);
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].source, "hit_cost");
    assert_eq!(r[0].actor, "hero");
    assert_eq!(r[0].resource, "weapon");
    assert_eq!(r[0].after, 9.0);
    assert_eq!(r[0].hit_seq, Some(blk.seq));
    assert_eq!(r[1].source, "guard_block");
    assert_eq!(r[1].actor, "dummy");
    assert_eq!(r[1].resource, "guard_bar");
    assert_eq!(r[1].before, 30.0);
    assert_eq!(r[1].after, 18.0);
    assert_eq!(r[1].link.as_deref(), Some("guard"));
    assert_eq!(r[1].hit_seq, Some(blk.seq));

    // 计数：格挡不增 combo_hits / received_total，只增 blocked_total
    let c = w.counters("dummy").unwrap();
    assert_eq!(c.blocked_total, 1);
    assert_eq!(c.blocked_by_hurtbox["body"], 1);
    assert_eq!(c.combo_hits, 0);
    assert_eq!(c.received_total, 0);
    assert_eq!(w.stats().blocks, 1);
    let st = w.state("dummy").unwrap();
    assert_eq!(st.defense, DefenseState::BlockStun);
    assert!((st.blockstun_remaining - 0.2).abs() < 1e-6);
    assert!((st.hitstop_remaining - 0.04).abs() < 1e-6);
    assert!(st.guard_enabled);

    // BlockStun 结束回到 Guarding（期间不格挡）
    assert!(w.deactivate("hero", "atk"));
    w.resolve_frame(0.25, &snaps);
    assert_eq!(w.state("dummy").unwrap().defense, DefenseState::Guarding);
}

#[test]
fn block_requires_front_guard_and_blockable() {
    // 背后攻击（目标朝 +Z，攻击者在 -Z 侧）→ clean hit
    let (mut w, _) = guard_world();
    let behind = vec![
        hero(0.0, 0.0, 0.0),
        ActorSnapshot::new("dummy", Vec3::new(0.0, 0.0, 1.0), 0.0),
    ];
    let ev = w.resolve_frame(0.05, &behind);
    assert_eq!(hits(&ev).len(), 1);
    assert!(blocks(&ev).is_empty());
    assert!(w.counters("dummy").unwrap().blocked_total == 0);

    // 不防御 → clean hit
    let (mut w2, snaps) = guard_world();
    assert!(w2.set_guard("dummy", false));
    let ev = w2.resolve_frame(0.05, &snaps);
    assert_eq!(hits(&ev).len(), 1);
    assert!(blocks(&ev).is_empty());

    // 不可防御攻击无视 Guarding
    let unblockable = attacker_json().replace(
        "\"cost_on_block\": true",
        "\"cost_on_block\": true, \"response\": { \"blockable\": false, \"hitstun\": 0.4 }",
    );
    let mut w3 = CombatWorld::new();
    bind_two(&mut w3, &unblockable, target_json());
    w3.activate("hero", "atk", None);
    assert!(w3.set_guard("dummy", true));
    let ev = w3.resolve_frame(0.05, &snaps);
    let h = hits(&ev);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].hitstun, 0.4);
    assert!(blocks(&ev).is_empty());
    // 被击中清空 guard_enabled
    assert!(!w3.state("dummy").unwrap().guard_enabled);
    assert_eq!(w3.state("dummy").unwrap().defense, DefenseState::HitStun);

    // front_only=false 背后也能格挡
    let back_guard = target_json().replace("\"front_only\": true", "\"front_only\": false");
    let mut w4 = CombatWorld::new();
    bind_two(&mut w4, attacker_json(), &back_guard);
    w4.activate("hero", "atk", None);
    assert!(w4.set_guard("dummy", true));
    let behind2 = vec![
        hero(0.0, 0.0, 0.0),
        ActorSnapshot::new("dummy", Vec3::new(0.0, 0.0, 1.0), 0.0),
    ];
    let ev = w4.resolve_frame(0.05, &behind2);
    assert_eq!(blocks(&ev).len(), 1);
}

#[test]
fn hitstun_clears_guard_rejects_reenable_and_timers_take_max() {
    let (mut w, snaps) = guard_world();
    // 第一次格挡，进入 BlockStun；不是 HitStun，可关闭再开启
    let ev = w.resolve_frame(0.05, &snaps);
    assert_eq!(blocks(&ev).len(), 1);
    // 用不可防御招制造 HitStun：队友 hero2? 简化：直接关闭防御后等 BlockStun 结束
    assert!(w.deactivate("hero", "atk"));
    w.resolve_frame(0.25, &snaps);
    assert_eq!(w.state("dummy").unwrap().defense, DefenseState::Guarding);
    assert!(w.set_guard("dummy", false));
    assert!(w.set_guard("dummy", true));
    // 命中（关闭防御后）→ HitStun 并清 guard_enabled
    assert!(w.set_guard("dummy", false));
    assert!(w.activate("hero", "atk", None));
    w.reset_hits("hero");
    let ev = w.resolve_frame(0.05, &snaps);
    let h = hits(&ev);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].target_defense_after, "hitstun");
    let st = w.state("dummy").unwrap();
    assert_eq!(st.defense, DefenseState::HitStun);
    assert!(!st.guard_enabled);
    let rejected = w.stats().rejected_inputs;
    assert!(!w.set_guard("dummy", true));
    assert!(w.stats().rejected_inputs > rejected);
    assert!(!w.state("dummy").unwrap().guard_enabled);

    // 计时取 max：硬直/顿帧不被较弱后续命中缩短
    w.resolve_frame(0.01, &snaps); // hitstun 0.29, hitstop 0.05 (0.06-0.01)
    w.reset_hits("hero");
    let ev = w.resolve_frame(0.01, &snaps);
    assert_eq!(hits(&ev).len(), 1);
    // 该目标模板带连段硬直修正（第 2 连起 ×0.5），弱后续命中不缩短已有硬直（取 max）
    let st = w.state("dummy").unwrap();
    assert!(
        (st.hitstun_remaining - 0.28).abs() < 1e-5,
        "{}",
        st.hitstun_remaining
    );
    assert!(
        (st.hitstop_remaining - 0.06).abs() < 1e-5,
        "{}",
        st.hitstop_remaining
    );

    // 硬直到期后回到 None（guard 已被清空，需重新开启）
    assert!(w.deactivate("hero", "atk"));
    w.resolve_frame(0.31, &snaps);
    assert_eq!(w.state("dummy").unwrap().defense, DefenseState::None);
    assert!(w.set_guard("dummy", true));
    assert_eq!(w.state("dummy").unwrap().defense, DefenseState::Guarding);
}

#[test]
fn guard_bar_break_reset_and_aftermath() {
    let (mut w, snaps) = guard_world();
    // 30 -> 18
    let ev = w.resolve_frame(0.25, &snaps);
    assert_eq!(blocks(&ev)[0].guard_after, 18.0);
    // 18 -> 6
    let ev = w.resolve_frame(0.25, &snaps);
    assert_eq!(blocks(&ev)[0].guard_after, 6.0);
    // 6 -> 0 破防：回满 30 + guard_broken 通知 + GuardBroken 状态
    let ev = w.resolve_frame(0.25, &snaps);
    let b = blocks(&ev);
    assert_eq!(b.len(), 1);
    let blk = b[0];
    assert!(blk.guard_broken);
    assert_eq!(blk.guard_before, 6.0);
    assert_eq!(blk.guard_after, 0.0);
    assert_eq!(blk.target_defense_after, "guard_broken");
    assert_eq!(blk.hit_index, 3);
    let r = resources(&ev);
    let guard_block = r.iter().find(|e| e.source == "guard_block").unwrap();
    assert_eq!(guard_block.after, 0.0);
    assert!(guard_block.depleted);
    let reset = r.iter().find(|e| e.source == "guard_break_reset").unwrap();
    assert_eq!(reset.before, 0.0);
    assert_eq!(reset.after, 30.0);
    assert_eq!(reset.hit_seq, Some(blk.seq));
    let n = notices(&ev);
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].kind, "guard_broken");
    assert_eq!(n[0].id, "guard");
    assert_eq!(n[0].resource, "guard_bar");
    assert!(!n[0].active);
    let st = w.state("dummy").unwrap();
    assert_eq!(st.defense, DefenseState::GuardBroken);
    assert!((st.guard_break_remaining - 1.0).abs() < 1e-6);
    assert!((st.guard_break_immunity_remaining - 0.3).abs() < 1e-6);
    assert_eq!(st.blockstun_remaining, 0.2, "blockstun 仍写入但优先级让位");
    assert!(!st.guard_enabled);
    assert_eq!(st.resources["guard_bar"], 30.0);
    assert_eq!(w.counters("dummy").unwrap().guard_breaks, 1);
    assert_eq!(w.stats().guard_breaks, 1);
    // GuardBroken 中置 true 被拒绝
    let rejected = w.stats().rejected_inputs;
    assert!(!w.set_guard("dummy", true));
    assert!(w.stats().rejected_inputs > rejected);

    // 破防期间后续接触按 clean hit 结算
    let ev = w.resolve_frame(0.05, &snaps);
    assert_eq!(hits(&ev).len(), 1);
    assert!(blocks(&ev).is_empty());
    // 资源恢复在 regen_delay 内暂停（0.55s 后 delay 归零）
    let bar = w.state("dummy").unwrap().resources["guard_bar"];
    assert_eq!(bar, 30.0);
}

#[test]
fn guard_regen_delay_pauses_recovery() {
    let target = r#"{
      "schema_version": 1, "id": "target",
      "response": { "blockstun": 0.1, "guard_damage": 10.0 },
      "guard": { "resource": "guard_bar", "regen_delay_sec": 0.5 },
      "resources": [{ "id": "guard_bar", "max": 30.0, "min": 0.0, "regen_per_sec": 10.0 }],
      "hurtboxes": [{ "id": "body", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.0] }]
    }"#;
    let attacker = r#"{
      "schema_version": 1, "id": "attacker",
      "response": { "guard_damage": 10.0, "blockstun": 0.1 },
      "hitboxes": [{ "id": "atk", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.8],
        "base_damage": 10.0, "max_hits_per_target": 0 }]
    }"#;
    let mut w = CombatWorld::new();
    bind_two(&mut w, attacker, target);
    w.activate("hero", "atk", None);
    assert!(w.set_guard("dummy", true));
    let snaps = hero_and_dummy(0.0, 0.0, 1.0);
    let ev = w.resolve_frame(0.05, &snaps);
    assert_eq!(blocks(&ev)[0].guard_after, 20.0);
    assert!(w.deactivate("hero", "atk"));
    // 0.2s：delay 0.5-0.2=0.3 > 0，暂停恢复
    w.resolve_frame(0.2, &snaps);
    assert_eq!(w.state("dummy").unwrap().resources["guard_bar"], 20.0);
    // 再 0.4s：delay 归零，本帧恢复 10*0.4=4
    w.resolve_frame(0.4, &snaps);
    assert!((w.state("dummy").unwrap().resources["guard_bar"] - 24.0).abs() < 1e-4);
    // 自然恢复不刷 ResourceEvent
    let ev = w.resolve_frame(0.1, &snaps);
    assert!(resources(&ev).is_empty());
    assert!((w.state("dummy").unwrap().resources["guard_bar"] - 25.0).abs() < 1e-4);
}

#[test]
fn guard_break_immunity_prevents_second_break() {
    let target = r#"{
      "schema_version": 1, "id": "target",
      "response": { "blockstun": 0.05, "guard_damage": 10.0 },
      "guard": { "resource": "guard_bar", "guard_break_stun": 0.2, "reset_guard_on_break": false,
                 "guard_break_immunity_sec": 1.0 },
      "resources": [{ "id": "guard_bar", "max": 15.0, "min": 0.0 }],
      "hurtboxes": [{ "id": "body", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.0] }]
    }"#;
    let attacker = r#"{
      "schema_version": 1, "id": "attacker",
      "response": { "guard_damage": 10.0, "blockstun": 0.05 },
      "hitboxes": [{ "id": "atk", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.8],
        "base_damage": 10.0, "max_hits_per_target": 0 }]
    }"#;
    let mut w = CombatWorld::new();
    bind_two(&mut w, attacker, target);
    w.activate("hero", "atk", None);
    assert!(w.set_guard("dummy", true));
    let snaps = hero_and_dummy(0.0, 0.0, 1.0);
    // 15 -> 5
    let ev = w.resolve_frame(0.1, &snaps);
    assert_eq!(blocks(&ev)[0].guard_after, 5.0);
    assert!(!blocks(&ev)[0].guard_broken);
    // 5 -> 0 破防，不回满
    let ev = w.resolve_frame(0.1, &snaps);
    assert!(blocks(&ev)[0].guard_broken);
    assert_eq!(w.state("dummy").unwrap().resources["guard_bar"], 0.0);
    // 等 guard_break_stun 结束（0.2s）但 immunity 仍剩（1.0-0.2=0.8）
    assert!(w.deactivate("hero", "atk"));
    w.resolve_frame(0.25, &snaps);
    let st = w.state("dummy").unwrap();
    assert_eq!(st.defense, DefenseState::None);
    assert!(st.guard_break_immunity_remaining > 0.0);
    // 重新开防御并注入防御条
    assert!(w.set_guard("dummy", true));
    assert!(w.set_resource("dummy", "guard_bar", 10.0));
    assert!(w.activate("hero", "atk", None));
    w.reset_hits("hero");
    // 10 -> 0，仍在保护期：不触发二次破防
    let ev = w.resolve_frame(0.1, &snaps);
    let b = blocks(&ev);
    assert_eq!(b.len(), 1);
    assert!(!b[0].guard_broken);
    assert_eq!(b[0].guard_after, 0.0);
    assert!(!notices(&ev).iter().any(|n| n.kind == "guard_broken"));
    assert_eq!(w.counters("dummy").unwrap().guard_breaks, 1);
}

#[test]
fn response_override_resistances_and_hitstop_scope() {
    let attacker = r#"{
      "schema_version": 1, "id": "attacker",
      "response": { "hitstun": 0.3, "blockstun": 0.2, "hitstop": 0.06, "block_hitstop": 0.04,
                    "guard_damage": 12.0, "hitstop_scope": "both" },
      "hitboxes": [{ "id": "atk", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.8],
        "base_damage": 20.0, "max_hits_per_target": 0,
        "response": { "hitstun": 0.5, "hitstop": 0.1, "block_hitstop": 0.08 } }]
    }"#;
    let target = r#"{
      "schema_version": 1, "id": "target",
      "response": { "hitstun": 0.1, "blockstun": 0.2, "hitstop": 0.01, "block_hitstop": 0.04, "guard_damage": 12.0 },
      "guard": { "resource": "guard_bar" },
      "resources": [{ "id": "guard_bar", "max": 100.0, "min": 0.0 }],
      "hurtboxes": [{
        "id": "body", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.0],
        "stun_resist": 0.2, "hitstop_resist": 0.5, "guard_damage_taken_scale": 2.0,
        "response": { "hitstun": 0.4, "blockstun": 0.3 }
      }]
    }"#;
    let mut w = CombatWorld::new();
    bind_two(&mut w, attacker, target);
    w.activate("hero", "atk", None);
    let snaps = hero_and_dummy(0.0, 0.0, 1.0);
    // clean hit：hitstun = 0.5*1*(1-0.2)=0.4（hitbox 覆盖 hurtbox）、hitstop=0.1*(1-0.5)=0.05
    let ev = w.resolve_frame(0.01, &snaps);
    let h = hits(&ev);
    assert!(
        (h[0].hitstun - 0.4).abs() < 1e-5,
        "hitstun={}",
        h[0].hitstun
    );
    assert!(
        (h[0].hitstop - 0.05).abs() < 1e-5,
        "hitstop={}",
        h[0].hitstop
    );
    let st = w.state("hero").unwrap();
    assert!(
        (st.hitstop_remaining - 0.05).abs() < 1e-6,
        "hitstop_scope=both 写攻击者"
    );

    // block：blockstun = 0.3*(1-0.2)=0.24、block_hitstop=0.08*(1-0.5)=0.04、guard_damage=12*2=24
    assert!(w.deactivate("hero", "atk"));
    w.resolve_frame(0.4, &snaps);
    assert!(w.set_guard("dummy", true));
    assert!(w.activate("hero", "atk", None));
    w.reset_hits("hero");
    let ev = w.resolve_frame(0.01, &snaps);
    let b = blocks(&ev);
    assert_eq!(b.len(), 1);
    assert!((b[0].blockstun - 0.24).abs() < 1e-5);
    assert!((b[0].hitstop - 0.04).abs() < 1e-5);
    assert_eq!(b[0].guard_damage, 24.0);
    assert_eq!(b[0].raw_damage, 20.0);
    // 该模板未配置 chip_ratio，削血默认 0
    assert_eq!(b[0].chip_damage, 0.0);
}

#[test]
fn combo_scaling_applies_to_hit_and_block() {
    let mut w = CombatWorld::new();
    bind_two(&mut w, attacker_json(), target_json());
    w.activate("hero", "atk", None);
    let snaps = hero_and_dummy(0.0, 0.0, 1.0);
    // 1 连：damage 20，hitstun 0.3
    let ev = w.resolve_frame(0.05, &snaps);
    let h1 = hits(&ev)[0];
    assert_eq!(h1.combo_damage_scale, 1.0);
    assert_eq!(h1.combo_hitstun_scale, 1.0);
    assert_eq!(h1.raw_damage, 20.0);
    assert!((h1.hitstun - 0.3).abs() < 1e-6);
    // 2 连：damage 20*0.8=16，hitstun 0.3*0.5=0.15
    let ev = w.resolve_frame(0.05, &snaps);
    let h2 = hits(&ev)[0];
    assert_eq!(h2.target_combo_hits, 2);
    assert_eq!(h2.combo_damage_scale, 0.8);
    assert_eq!(h2.combo_hitstun_scale, 0.5);
    assert!((h2.raw_damage - 16.0).abs() < 1e-4);
    assert!((h2.hitstun - 0.15).abs() < 1e-5);
    // 3 连：damage 20*0.6=12（hitstun 表越界取末项 0.5）
    let ev = w.resolve_frame(0.05, &snaps);
    let h3 = hits(&ev)[0];
    assert_eq!(h3.target_combo_hits, 3);
    assert!((h3.raw_damage - 12.0).abs() < 1e-4);
    assert!((h3.hitstun - 0.15).abs() < 1e-5);

    // 等硬直结束（组合窗口 2s 仍有效，combo_hits 保持 3）再格挡：
    // block 用 idx = max(combo_hits,1) = 3 → damage_scale 末项 0.6、guard_scale 末项 0.5、blockstun 末项 0.9
    assert!(w.deactivate("hero", "atk"));
    w.resolve_frame(0.4, &snaps); // hitstun 清 0；combo_timer 仍在
    assert!(w.set_guard("dummy", true));
    assert!(w.activate("hero", "atk", None));
    w.reset_hits("hero");
    let ev = w.resolve_frame(0.05, &snaps);
    let b = blocks(&ev);
    assert_eq!(b.len(), 1);
    assert!((b[0].raw_damage - 12.0).abs() < 1e-4);
    assert!((b[0].chip_damage - 1.8).abs() < 1e-4);
    assert_eq!(b[0].combo_guard_scale, 0.5);
    assert_eq!(b[0].guard_damage, 6.0);
    assert!((b[0].combo_blockstun_scale - 0.9).abs() < 1e-5);
    assert!((b[0].blockstun - 0.18).abs() < 1e-5);
    assert_eq!(
        w.counters("dummy").unwrap().combo_hits,
        3,
        "格挡不递增 combo_hits"
    );
}
