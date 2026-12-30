mod common;

use common::*;
use glam::Vec3;
use r3e_combat::*;
use r3e_core::{BonePose, ChannelRegistry, PoseSnapshot, PoseSource, SocketPose};

fn standard_world() -> (CombatWorld, Vec<ActorSnapshot>) {
    let mut w = CombatWorld::new();
    bind_two(&mut w, ATTACK_JSON, TARGET_JSON);
    w.activate("hero", "atk", None);
    (w, hero_and_dummy(0.0, 0.0, 1.0))
}

#[test]
fn explicit_activation_hits_once_and_respects_ledger() {
    let (mut w, snaps) = standard_world();
    let ev = w.resolve_frame(1.0 / 60.0, &snaps);
    let h = hits(&ev);
    assert_eq!(h.len(), 1);
    let hit = h[0];
    assert_eq!(hit.attacker, "hero");
    assert_eq!(hit.target, "dummy");
    assert_eq!(hit.hitbox_id, "atk");
    assert_eq!(hit.hurtbox_id, "body");
    assert_eq!(hit.group, "atk");
    assert_eq!(hit.attack_id, "atk");
    assert_eq!(hit.damage_type, "slash");
    assert_eq!(hit.element, None);
    assert_eq!(hit.base_damage, 10.0);
    assert_eq!(hit.hurtbox_multiplier, 1.0);
    assert_eq!(hit.hitzone_multiplier, 1.0);
    assert_eq!(hit.affinity_multiplier, 1.0);
    assert_eq!(hit.outgoing_scale, 1.0);
    assert_eq!(hit.raw_damage, 10.0);
    assert_eq!(hit.absorbed_damage, 0.0);
    assert_eq!(hit.damage, 10.0);
    assert_eq!(hit.combo_damage_scale, 1.0);
    assert_eq!(hit.combo_hitstun_scale, 1.0);
    assert_eq!(hit.hitstun, 0.3);
    assert!((hit.hitstop - 0.05).abs() < 1e-6);
    assert_eq!(hit.knockback_speed, 2.0);
    assert_eq!(hit.target_defense_after, "hitstun");
    assert_eq!(hit.hit_index, 1);
    assert_eq!(hit.target_received_total, 1);
    assert_eq!(hit.target_combo_hits, 1);
    assert!(!hit.swept);
    assert_eq!(hit.tags, vec!["blade", "body"]);
    assert_eq!(hit.payload, None);
    assert!((hit.normal - Vec3::Z).length() < 1e-5);
    assert_eq!(w.stats().hits, 1);
    // 状态：命中硬直与顿帧计时、计数
    let st = w.state("dummy").unwrap();
    assert_eq!(st.defense, DefenseState::HitStun);
    assert!((st.hitstun_remaining - 0.3).abs() < 1e-6);
    assert!((st.hitstop_remaining - 0.05).abs() < 1e-6);
    let c = w.counters("dummy").unwrap();
    assert_eq!(c.received_total, 1);
    assert_eq!(c.dealt_total, 0);
    assert_eq!(w.counters("hero").unwrap().dealt_total, 1);

    // 同一攻击实例第二帧不再命中（max_hits_per_target=1）
    let ev2 = w.resolve_frame(1.0 / 60.0, &snaps);
    assert!(hits(&ev2).is_empty());
    assert!(w.stats().suppressed_ledger >= 1);

    // 清台账后重新允许命中
    assert!(w.reset_hits("hero"));
    let ev3 = w.resolve_frame(1.0 / 60.0, &snaps);
    let h3 = hits(&ev3);
    assert_eq!(h3.len(), 1);
    assert_eq!(h3[0].hit_index, 1);

    // 关闭显式激活后不再命中
    assert!(w.deactivate("hero", "atk"));
    assert!(w.reset_hits("hero"));
    let ev4 = w.resolve_frame(1.0 / 60.0, &snaps);
    assert!(hits(&ev4).is_empty());
}

#[test]
fn activate_for_expires_and_unknown_ids_rejected() {
    let mut w = CombatWorld::new();
    bind_two(&mut w, ATTACK_JSON, TARGET_JSON);
    assert!(w.activate_for("hero", "atk", Some("slash"), 0.05));
    let ev = w.resolve_frame(0.03, &hero_and_dummy(0.0, 0.0, 1.0));
    let h = hits(&ev);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].attack_id, "slash");
    w.reset_hits("hero");
    let ev = w.resolve_frame(0.03, &hero_and_dummy(0.0, 0.0, 1.0));
    assert!(hits(&ev).is_empty());
    assert!(w.state("hero").unwrap().explicit_active.is_empty());
    // 非法输入
    let rejected = w.stats().rejected_inputs;
    assert!(!w.activate("hero", "nope", None));
    assert!(!w.activate("ghost", "atk", None));
    assert!(!w.activate_for("hero", "atk", None, 0.0));
    assert!(!w.deactivate("hero", "nope"));
    assert!(w.stats().rejected_inputs > rejected);
}

#[test]
fn action_window_boundaries_crossing_and_reset() {
    let hero_json = r#"{
      "schema_version": 1, "id": "attacker",
      "response": { "hitstun": 0.2 },
      "hitboxes": [{
        "id": "swing", "action": "slash", "window": [0.1, 0.2],
        "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.8],
        "base_damage": 10.0, "damage_type": "slash"
      }]
    }"#;
    let mut w = CombatWorld::new();
    bind_two(&mut w, hero_json, TARGET_JSON);
    let act = |elapsed: f32| {
        vec![
            hero(0.0, 0.0, 0.0).with_action(ActionSnapshot {
                id: "slash".into(),
                elapsed,
                duration: 0.5,
                cancelled: false,
                finished: false,
            }),
            dummy(1.0),
        ]
    };
    // 窗口前
    assert!(hits(&w.resolve_frame(0.016, &act(0.05))).is_empty());
    // 窗口内
    let ev = w.resolve_frame(0.016, &act(0.12));
    let h = hits(&ev);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].attack_id, "slash");
    // 仍在窗口内但台账已记
    assert!(hits(&w.resolve_frame(0.016, &act(0.15))).is_empty());
    assert!(w.stats().suppressed_ledger >= 1);
    // 窗口右端开区间：prev=0.19 -> curr=0.20 仍视为跨过窗口但台账阻止；重置后台账清空
    w.reset_hits("hero");
    // 新实例：elapsed 回退 -> 清台账，0.12 命中
    let ev = w.resolve_frame(0.016, &act(0.12));
    assert_eq!(hits(&ev).len(), 1);
    // 取消后不命中且清台账
    let cancelled = vec![
        hero(0.0, 0.0, 0.0).with_action(ActionSnapshot {
            id: "slash".into(),
            elapsed: 0.12,
            duration: 0.5,
            cancelled: true,
            finished: false,
        }),
        dummy(1.0),
    ];
    assert!(hits(&w.resolve_frame(0.016, &cancelled)).is_empty());
    // 取消后重新开始同一动作在窗口内仍可命中
    let ev = w.resolve_frame(0.016, &act(0.12));
    assert_eq!(hits(&ev).len(), 1);

    // 大步长跨过整个窗口：prev=0.0 -> curr=0.25 仍激活一次
    let mut w2 = CombatWorld::new();
    bind_two(&mut w2, hero_json, TARGET_JSON);
    let cross = vec![
        hero(0.0, 0.0, 0.0).with_action(ActionSnapshot {
            id: "slash".into(),
            elapsed: 0.25,
            duration: 0.5,
            cancelled: false,
            finished: false,
        }),
        dummy(1.0),
    ];
    let ev = w2.resolve_frame(0.25, &cross);
    assert_eq!(hits(&ev).len(), 1);
}

#[test]
fn aggregation_picks_priority_and_merges_tags() {
    let target_json = r#"{
      "schema_version": 1, "id": "target",
      "hurtboxes": [
        { "id": "body", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.0],
          "priority": 1, "multiplier": 1.0, "hitzones": { "slash": 1.0 }, "tags": ["body"] },
        { "id": "head", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.0],
          "priority": 2, "multiplier": 1.25, "hitzones": { "slash": 1.5 }, "tags": ["head"] }
      ]
    }"#;
    let (mut w, snaps) = {
        let mut w = CombatWorld::new();
        bind_two(&mut w, ATTACK_JSON, target_json);
        w.activate("hero", "atk", None);
        (w, hero_and_dummy(0.0, 0.0, 1.0))
    };
    let ev = w.resolve_frame(1.0 / 60.0, &snaps);
    let h = hits(&ev);
    assert_eq!(h.len(), 1, "同组聚合只产一条事件");
    let hit = h[0];
    assert_eq!(hit.hurtbox_id, "head");
    assert!((hit.damage - 18.75).abs() < 1e-4, "damage={}", hit.damage);
    assert_eq!(hit.hurtbox_multiplier, 1.25);
    assert_eq!(hit.hitzone_multiplier, 1.5);
    assert!(hit.tags.contains(&"blade".to_string()));
    assert!(hit.tags.contains(&"head".to_string()));
    assert!(hit.tags.contains(&"body".to_string()));
}

#[test]
fn channels_inherit_override_star_unknown_and_reject() {
    let target_json = r#"{
      "schema_version": 1, "id": "target",
      "hurtboxes": [{ "id": "body", "shape": { "kind": "sphere", "radius": 0.5 },
        "offset": [0.0, 1.0, 0.0], "channels": ["red"] }]
    }"#;
    let mut w = CombatWorld::new();
    bind_two(&mut w, ATTACK_JSON, target_json);
    w.set_channel_registry(ChannelRegistry::from_names(["red", "blue"]).expect("registry"));
    w.activate("hero", "atk", None);

    // 默认频道（继承 default）与 red 无交集
    let ev = w.resolve_frame(1.0 / 60.0, &hero_and_dummy(0.0, 0.0, 1.0));
    assert!(hits(&ev).is_empty());
    assert!(w.stats().suppressed_channel >= 1);

    // 运动生效频道切到 red：同帧生效
    let mut snaps = hero_and_dummy(0.0, 0.0, 1.0);
    snaps[0] = snaps[0].clone().with_channels(&["red"]);
    let ev = w.resolve_frame(1.0 / 60.0, &snaps);
    assert_eq!(hits(&ev).len(), 1);

    // 换成 blue 不命中
    w.reset_hits("hero");
    let mut snaps_blue = hero_and_dummy(0.0, 0.0, 1.0);
    snaps_blue[0] = snaps_blue[0].clone().with_channels(&["blue"]);
    assert!(hits(&w.resolve_frame(1.0 / 60.0, &snaps_blue)).is_empty());

    // combat_channel 覆盖为 ["red"] 优先于运动频道
    w.reset_hits("hero");
    let red = vec!["red".to_string()];
    assert!(w.set_channels("hero", Some(&red)));
    let ev = w.resolve_frame(1.0 / 60.0, &snaps_blue);
    assert_eq!(hits(&ev).len(), 1);

    // "*" 全频道匹配
    w.reset_hits("hero");
    let all = vec!["*".to_string()];
    assert!(w.set_channels("hero", Some(&all)));
    let mut snaps_default = hero_and_dummy(0.0, 0.0, 1.0);
    snaps_default[0] = snaps_default[0].clone().with_channels(&["blue"]);
    // 目标 hurtbox 显式 red，actor "*" 交集非空
    assert_eq!(hits(&w.resolve_frame(1.0 / 60.0, &snaps_default)).len(), 1);

    // 非法频道名拒绝且计 rejected_inputs
    let rejected = w.stats().rejected_inputs;
    let bad = vec!["bad name".to_string()];
    assert!(!w.set_channels("hero", Some(&bad)));
    assert!(w.stats().rejected_inputs > rejected);

    // 清覆盖恢复继承（default 打不中 red）
    w.reset_hits("hero");
    assert!(w.set_channels("hero", None));
    assert!(hits(&w.resolve_frame(1.0 / 60.0, &snaps_default)).is_empty());

    // hurtbox 频道覆盖：覆盖为 blue 后与 hero blue 命中
    assert!(w.set_channels("hero", Some(&snaps_blue[0].channels.clone())));
    w.reset_hits("hero");
    assert!(hits(&w.resolve_frame(1.0 / 60.0, &snaps_blue)).is_empty());
    let blue = vec!["blue".to_string()];
    assert!(w.set_hurtbox_channels("dummy", "body", Some(&blue)));
    assert_eq!(hits(&w.resolve_frame(1.0 / 60.0, &snaps_blue)).len(), 1);
}

#[test]
fn weapon_cost_and_hitbox_disable() {
    let hero_json = r#"{
      "schema_version": 1, "id": "attacker",
      "resources": [{ "id": "weapon", "max": 2.0, "min": 0.0 }],
      "hitboxes": [{
        "id": "atk", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.8],
        "base_damage": 10.0, "cost": { "weapon": 1.0 }, "disable_when_depleted": true,
        "max_hits_per_target": 0
      }]
    }"#;
    let mut w = CombatWorld::new();
    bind_two(&mut w, hero_json, TARGET_JSON);
    w.activate("hero", "atk", None);

    let ev1 = w.resolve_frame(1.0 / 60.0, &hero_and_dummy(0.0, 0.0, 1.0));
    let hit_seq = hits(&ev1)[0].seq;
    let res = resources(&ev1);
    assert_eq!(res.len(), 1);
    assert_eq!(res[0].source, "hit_cost");
    assert_eq!(res[0].actor, "hero");
    assert_eq!(res[0].resource, "weapon");
    assert_eq!(res[0].before, 2.0);
    assert_eq!(res[0].after, 1.0);
    assert_eq!(res[0].delta, -1.0);
    assert!(!res[0].depleted);
    assert_eq!(res[0].hit_seq, Some(hit_seq));
    assert_eq!(res[0].link.as_deref(), Some("atk"));
    assert!(res[0].seq > hit_seq);

    let ev2 = w.resolve_frame(1.0 / 60.0, &hero_and_dummy(0.0, 0.0, 1.0));
    assert_eq!(hits(&ev2).len(), 1);
    let res = resources(&ev2);
    assert!(res[0].depleted);
    let n = notices(&ev2);
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].kind, "hitbox_disabled");
    assert_eq!(n[0].actor, "hero");
    assert_eq!(n[0].id, "atk");
    assert!(!n[0].active);

    let ev3 = w.resolve_frame(1.0 / 60.0, &hero_and_dummy(0.0, 0.0, 1.0));
    assert!(hits(&ev3).is_empty());
    assert!(w.state("hero").unwrap().hitbox_disabled.contains("atk"));

    // 挥空不消耗资源
    let mut w2 = CombatWorld::new();
    bind_two(&mut w2, hero_json, TARGET_JSON);
    w2.activate("hero", "atk", None);
    let ev = w2.resolve_frame(1.0 / 60.0, &hero_and_dummy(0.0, 0.0, 10.0));
    assert!(hits(&ev).is_empty());
    assert!(resources(&ev).is_empty());
    assert_eq!(w2.state("hero").unwrap().resources["weapon"], 2.0);
}

#[test]
fn shield_absorb_threshold_and_broken_hurtbox() {
    let target_json = r#"{
      "schema_version": 1, "id": "target",
      "resources": [
        { "id": "shield", "max": 60.0, "min": 0.0 },
        { "id": "armor", "max": 2.0, "min": 0.0 }
      ],
      "hurtboxes": [
        { "id": "body", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.0],
          "durability": { "resource": "shield", "mode": "absorb", "disable_on_depleted": true } },
        { "id": "core", "shape": { "kind": "sphere", "radius": 0.3 }, "offset": [0.0, 1.0, 5.0],
          "amorUnused": 1 }
      ]
    }"#;
    // 注意：上例含未知字段应被拒绝——先验证这一点
    assert!(parse(target_json).is_err());

    let target_json = r#"{
      "schema_version": 1, "id": "target",
      "resources": [
        { "id": "shield", "max": 60.0, "min": 0.0 },
        { "id": "armor", "max": 2.0, "min": 0.0 }
      ],
      "hurtboxes": [
        { "id": "body", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.0],
          "durability": { "resource": "shield", "mode": "absorb", "disable_on_depleted": true } }
      ]
    }"#;
    let hero_json = ATTACK_JSON.replace("10.0", "25.0");
    let mut w = CombatWorld::new();
    bind_two(&mut w, &hero_json, target_json);
    w.activate("hero", "atk", None);

    // 第一次：raw 25，全吸收，shield 60 -> 35，damage 0
    let ev = w.resolve_frame(1.0 / 60.0, &hero_and_dummy(0.0, 0.0, 1.0));
    let h = hits(&ev);
    assert_eq!(h[0].raw_damage, 25.0);
    assert_eq!(h[0].absorbed_damage, 25.0);
    assert_eq!(h[0].damage, 0.0);
    let r = resources(&ev);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].source, "hit_absorb");
    assert_eq!(r[0].after, 35.0);
    assert!(!r[0].depleted);

    // 第二次：shield 35 -> 10，全吸收
    w.reset_hits("hero");
    let ev = w.resolve_frame(1.0 / 60.0, &hero_and_dummy(0.0, 0.0, 1.0));
    assert_eq!(hits(&ev)[0].damage, 0.0);

    // 第三次：shield 10 -> 0，吸收 10，穿透 15，broken 通知
    w.reset_hits("hero");
    let ev = w.resolve_frame(1.0 / 60.0, &hero_and_dummy(0.0, 0.0, 1.0));
    let h = hits(&ev);
    assert_eq!(h[0].absorbed_damage, 10.0);
    assert_eq!(h[0].damage, 15.0);
    let n = notices(&ev);
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].kind, "hurtbox_broken");
    assert_eq!(n[0].id, "body");
    assert!(!n[0].active);
    assert!(resources(&ev)[0].depleted);

    // 下一帧起 hurtbox 被过滤
    w.reset_hits("hero");
    let ev = w.resolve_frame(1.0 / 60.0, &hero_and_dummy(0.0, 0.0, 1.0));
    assert!(hits(&ev).is_empty());
    assert!(!w.state("dummy").unwrap().hurtbox_enabled["body"]);

    // 重新启用部位发 active=true 通知，可再次命中
    assert!(w.set_hurtbox_enabled("dummy", "body", true));
    let ev = w.resolve_frame(1.0 / 60.0, &hero_and_dummy(0.0, 0.0, 1.0));
    assert_eq!(hits(&ev).len(), 1);
    let n = notices(&ev);
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].kind, "hurtbox_broken");
    assert!(n[0].active);

    // threshold 模式：固定扣 1，不吸伤
    let target_threshold = r#"{
      "schema_version": 1, "id": "target",
      "resources": [{ "id": "armor", "max": 2.0, "min": 0.0 }],
      "hurtboxes": [{ "id": "body", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.0],
        "durability": { "resource": "armor", "mode": "threshold", "amount": 1.0 } }]
    }"#;
    let mut w2 = CombatWorld::new();
    bind_two(&mut w2, ATTACK_JSON, target_threshold);
    w2.activate("hero", "atk", None);
    let ev = w2.resolve_frame(1.0 / 60.0, &hero_and_dummy(0.0, 0.0, 1.0));
    let h = hits(&ev);
    assert_eq!(h[0].absorbed_damage, 0.0);
    assert_eq!(h[0].damage, 10.0);
    let r = resources(&ev);
    assert_eq!(r[0].source, "hit_threshold");
    assert_eq!(r[0].after, 1.0);
}

#[test]
fn hitzones_affinities_and_factor_decomposition() {
    let target_json = r#"{
      "schema_version": 1, "id": "target",
      "affinities": { "fire": 0.5 },
      "hurtboxes": [
        { "id": "body", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.0],
          "multiplier": 1.2, "hitzones": { "slash": 2.0 } }
      ]
    }"#;
    let hero_json = r#"{
      "schema_version": 1, "id": "attacker",
      "hitboxes": [
        { "id": "atk", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.8],
          "base_damage": 20.0, "damage_type": "slash", "element": "fire" },
        { "id": "plain", "shape": { "kind": "sphere", "radius": 0.5 }, "offset": [0.0, 1.0, 0.8],
          "base_damage": 20.0, "damage_type": "blunt" }
      ]
    }"#;
    let mut w = CombatWorld::new();
    bind_two(&mut w, hero_json, target_json);
    w.activate("hero", "atk", None);
    let mut snaps = hero_and_dummy(0.0, 0.0, 1.0);
    snaps[0] = snaps[0].clone().with_outgoing_scale(1.5);
    let ev = w.resolve_frame(1.0 / 60.0, &snaps);
    let h = hits(&ev);
    let hit = h[0];
    assert_eq!(hit.base_damage, 20.0);
    assert_eq!(hit.hurtbox_multiplier, 1.2);
    assert_eq!(hit.hitzone_multiplier, 2.0);
    assert_eq!(hit.affinity_multiplier, 0.5);
    assert_eq!(hit.outgoing_scale, 1.5);
    assert!(
        (hit.raw_damage - 36.0).abs() < 1e-3,
        "raw={}",
        hit.raw_damage
    );
    assert!((hit.damage - 36.0).abs() < 1e-3);

    // hurtbox affinities 覆盖 actor 级表；element 为空时 1.0；未知键缺省 1.0
    let target_override = r#"{
      "schema_version": 1, "id": "target",
      "affinities": { "fire": 0.5 },
      "hurtboxes": [{ "id": "body", "shape": { "kind": "sphere", "radius": 0.5 },
        "offset": [0.0, 1.0, 0.0], "affinities": { "fire": 2.0 } }]
    }"#;
    let mut w2 = CombatWorld::new();
    bind_two(&mut w2, hero_json, target_override);
    w2.activate("hero", "atk", None);
    w2.activate("hero", "plain", None);
    let ev = w2.resolve_frame(1.0 / 60.0, &hero_and_dummy(0.0, 0.0, 1.0));
    let h = hits(&ev);
    // 两个不同 group（atk 与 plain 各自 hit_group 缺省 = id），各一条事件，按 hitbox_id 排序
    assert_eq!(h.len(), 2);
    let fire = h.iter().find(|e| e.hitbox_id == "atk").unwrap();
    assert_eq!(fire.affinity_multiplier, 2.0);
    assert_eq!(fire.hitzone_multiplier, 1.0);
    assert_eq!(fire.raw_damage, 40.0);
    let plain = h.iter().find(|e| e.hitbox_id == "plain").unwrap();
    assert_eq!(plain.affinity_multiplier, 1.0);
    assert_eq!(plain.element, None);
    assert_eq!(plain.raw_damage, 20.0);
}

#[test]
fn counters_combo_window_and_reset() {
    let hero_json = ATTACK_JSON.replace(
        "\"base_damage\": 10.0,",
        "\"base_damage\": 10.0, \"max_hits_per_target\": 0,",
    );
    let target_json = TARGET_JSON.replace(
        "\"id\": \"target\",",
        "\"id\": \"target\", \"combo_window_sec\": 1.0,",
    );
    let mut w = CombatWorld::new();
    bind_two(&mut w, &hero_json, &target_json);
    w.activate("hero", "atk", None);
    let snaps = hero_and_dummy(0.0, 0.0, 1.0);
    let ev1 = w.resolve_frame(0.1, &snaps);
    assert_eq!(hits(&ev1)[0].target_combo_hits, 1);
    let ev2 = w.resolve_frame(0.1, &snaps);
    assert_eq!(hits(&ev2)[0].target_combo_hits, 2);
    assert_eq!(hits(&ev2)[0].target_received_total, 2);
    let c = w.counters("dummy").unwrap();
    assert_eq!(c.received_total, 2);
    assert_eq!(c.received_by_hurtbox["body"], 2);
    assert_eq!(c.received_by_tag["body"], 2);
    assert_eq!(c.received_by_tag["blade"], 2);
    assert_eq!(c.received_by_damage_type["slash"], 2);
    assert_eq!(c.received_by_attacker["hero"], 2);
    assert_eq!(c.last_hit_frame, Some(2));
    assert_eq!(w.counters("hero").unwrap().dealt_total, 2);

    // 窗口过期后连段重置为 1
    assert!(w.deactivate("hero", "atk"));
    for _ in 0..12 {
        w.resolve_frame(0.1, &snaps);
    }
    assert!(w.activate("hero", "atk", None));
    let ev = w.resolve_frame(0.1, &snaps);
    assert_eq!(hits(&ev)[0].target_combo_hits, 1);
    assert_eq!(hits(&ev)[0].target_received_total, 3);

    // reset_counters 清计数但不动台账
    assert!(w.reset_counters("dummy"));
    let c = w.counters("dummy").unwrap();
    assert_eq!(c.received_total, 0);
    assert_eq!(c.last_hit_frame, None);
    let ev = w.resolve_frame(0.1, &snaps);
    // 台账已记满一次（max_hits=0 允许继续），因此仍命中
    assert_eq!(hits(&ev).len(), 1);
    assert_eq!(hits(&ev)[0].target_received_total, 1);

    // 窗口为 0：每次命中 combo_hits 恒为 1
    let mut w0 = CombatWorld::new();
    bind_two(&mut w0, &hero_json, TARGET_JSON);
    w0.activate("hero", "atk", None);
    let ev1 = w0.resolve_frame(0.1, &snaps);
    let ev2 = w0.resolve_frame(0.1, &snaps);
    assert_eq!(hits(&ev1)[0].target_combo_hits, 1);
    assert_eq!(hits(&ev2)[0].target_combo_hits, 1);
}

#[test]
fn invulnerable_suppresses_everything_and_ignore_flag() {
    let (mut w, snaps) = standard_world();
    assert!(w.set_invulnerable("dummy", true, 0.1));
    let ev = w.resolve_frame(0.05, &snaps);
    assert!(hits(&ev).is_empty());
    assert!(w.stats().suppressed_invulnerable >= 1);
    let c = w.counters("dummy").unwrap();
    assert_eq!(c.received_total, 0);
    assert_eq!(c.last_hit_frame, None);
    let st = w.state("dummy").unwrap();
    assert!((st.hitstun_remaining).abs() < 1e-6);
    assert!((st.hitstop_remaining).abs() < 1e-6);

    // 无敌到期后同一攻击实例仍可命中（台账未被写）
    let ev = w.resolve_frame(0.06, &snaps);
    let h = hits(&ev);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].hit_index, 1);

    // 常驻无敌 + ignore_invulnerable 穿透
    let hero_ignore = ATTACK_JSON.replace(
        "\"base_damage\": 10.0,",
        "\"base_damage\": 10.0, \"ignore_invulnerable\": true,",
    );
    let mut w2 = CombatWorld::new();
    bind_two(&mut w2, &hero_ignore, TARGET_JSON);
    w2.activate("hero", "atk", None);
    assert!(w2.set_invulnerable("dummy", true, 0.0));
    let ev = w2.resolve_frame(0.1, &snaps);
    assert_eq!(hits(&ev).len(), 1);
    assert!(w2.state("dummy").unwrap().invulnerable_permanent);
    assert!(w2.set_invulnerable("dummy", false, 0.0));
    assert!(!w2.state("dummy").unwrap().invulnerable_permanent);
}

#[test]
fn attach_bone_socket_and_missing_counts() {
    let hero_json = r#"{
      "schema_version": 1, "id": "attacker",
      "hitboxes": [
        { "id": "bone_box", "attach": "bone:hand", "shape": { "kind": "sphere", "radius": 0.5 },
          "offset": [0.0, 0.0, 0.0], "base_damage": 10.0 },
        { "id": "socket_box", "attach": "socket:tip", "shape": { "kind": "sphere", "radius": 0.5 },
          "offset": [0.0, 0.0, 0.0], "base_damage": 10.0 }
      ]
    }"#;
    let mut w = CombatWorld::new();
    bind_two(&mut w, hero_json, TARGET_JSON);
    w.activate("hero", "bone_box", None);
    w.activate("hero", "socket_box", None);
    let mut snaps = hero_and_dummy(0.0, 0.0, 1.0);
    // 缺失：没有 pose -> missing_attach 计数且不静默回退 root
    let ev = w.resolve_frame(1.0 / 60.0, &snaps);
    assert!(hits(&ev).is_empty());
    assert!(w.stats().missing_attach >= 2);

    let mut pose = PoseSnapshot::empty("hero", PoseSource::SceneNodes);
    pose.bones.push(BonePose {
        name: "root/hand".into(),
        short_name: "hand".into(),
        world: glam::Mat4::from_translation(Vec3::new(0.0, 1.0, 0.8)),
        parent: None,
    });
    pose.sockets.push(SocketPose {
        name: "tip".into(),
        world: glam::Mat4::from_translation(Vec3::new(0.0, 1.0, 0.8)),
    });
    snaps[0] = snaps[0].clone().with_pose(pose);
    let ev = w.resolve_frame(1.0 / 60.0, &snaps);
    let h = hits(&ev);
    assert_eq!(h.len(), 2);
    assert!(h.iter().any(|e| e.hitbox_id == "bone_box"));
    assert!(h.iter().any(|e| e.hitbox_id == "socket_box"));
}

#[test]
fn determinism_order_independence_and_nan_rejection() {
    let run = |reverse: bool| {
        let mut w = CombatWorld::new();
        bind_two(&mut w, ATTACK_JSON, TARGET_JSON);
        w.activate("hero", "atk", None);
        let mut snaps = hero_and_dummy(0.0, 0.0, 1.0);
        if reverse {
            snaps.reverse();
        }
        let ev = w.resolve_frame(1.0 / 60.0, &snaps);
        let h = hits(&ev);
        assert_eq!(h.len(), 1);
        (
            h[0].damage,
            h[0].point,
            h[0].normal,
            h[0].hitstun,
            w.counters("dummy").unwrap().received_total,
        )
    };
    assert_eq!(run(false), run(true));
    assert_eq!(run(false), run(false));

    // NaN dt / 非有限 outgoing_scale 被拒绝且不污染
    let (mut w, snaps) = standard_world();
    let rejected = w.stats().rejected_inputs;
    let mut bad_snaps = snaps.clone();
    bad_snaps[0] = bad_snaps[0].clone().with_outgoing_scale(f32::NAN);
    let ev = w.resolve_frame(f32::NAN, &bad_snaps);
    assert_eq!(hits(&ev).len(), 1);
    assert_eq!(hits(&ev)[0].outgoing_scale, 1.0);
    assert!(w.stats().rejected_inputs > rejected);
    assert!(hits(&ev)[0].raw_damage.is_finite());
}

#[test]
fn greatsword_hitboxes_cover_full_weapon_local_bounds() {
    let spec = CombatSpec::from_json(include_str!("../../../assets/combat/greatsword_hero.json"))
        .expect("greatsword_hero.json 必须通过校验");
    // AIR 资产中 GreatSword01_M 在 ik_hand_r 局部空间的包围盒（米，X 为刀身轴）：
    // X ∈ [-0.596, 2.052]、Y ∈ [-0.034, 0.034]、Z ∈ [-0.138, 0.138]。
    let blade_min = [-0.596_f32, -0.034, -0.138];
    let blade_max = [2.052_f32, 0.034, 0.138];
    for id in [
        "slash_1", "slash_2", "slash_3", "slash_4", "slash_5", "slash_6", "slash_7", "slash_8",
        "slash_9", "slash_10", "slash_11", "slash_12", "slash_13",
    ] {
        let hb = spec.hitbox(id).unwrap();
        assert_eq!(hb.attach, "bone:ik_hand_r", "{id} 必须挂在武器骨骼");
        let CombatShapeDef::Box { half_extents } = hb.shape else {
            panic!("{id} 必须是 box");
        };
        let min = [
            hb.offset[0] - half_extents[0],
            hb.offset[1] - half_extents[1],
            hb.offset[2] - half_extents[2],
        ];
        let max = [
            hb.offset[0] + half_extents[0],
            hb.offset[1] + half_extents[1],
            hb.offset[2] + half_extents[2],
        ];
        for i in 0..3 {
            assert!(
                min[i] <= blade_min[i] + 1e-6 && max[i] >= blade_max[i] - 1e-6,
                "{id} 轴 {i} 未覆盖完整刀身：hitbox=[{}, {}] blade=[{}, {}]",
                min[i],
                max[i],
                blade_min[i],
                blade_max[i]
            );
            // 贴合但不虚胖：不得超过刀身包围盒 1 cm。
            assert!(
                blade_min[i] - min[i] < 0.01 && max[i] - blade_max[i] < 0.01,
                "{id} 轴 {i} 超出刀身包围盒 1 cm 以上"
            );
        }
    }
    // 连招全 13 段（combo_01..combo_13）每段都必须有窗口 hitbox，避免连招后半段无判定/无特效。
    for idx in 1..=13 {
        let action = format!("combo_{idx:02}");
        let hitboxes: Vec<_> = spec
            .hitboxes
            .iter()
            .filter(|hb| hb.action.as_deref() == Some(action.as_str()))
            .collect();
        assert_eq!(hitboxes.len(), 1, "{action} 应绑定 1 个 hitbox");
        let hb = hitboxes[0];
        let [s, e] = hb.window.expect("动作 hitbox 必须有窗口");
        assert!(s >= 0.0 && s < e, "{action} window 非法: {s}..{e}");
        assert!(
            hb.fx.contains_key("hit") && spec.fx_profiles.contains_key(&hb.fx["hit"]),
            "{action} 应配置有效命中表现档，保证 combat 击中特效"
        );
    }
    // 旋风动作（Start / Loop / End / PowerEnd1 / PowerEnd2）都必须有 hitbox；
    // Loop 为持续可重复命中（max_hits_per_target=0 + rehit_interval > 0）。
    for action in [
        "whirl_start",
        "whirl_loop",
        "whirl_end",
        "whirl_p1",
        "whirl_p2",
    ] {
        let hb = spec
            .hitboxes
            .iter()
            .find(|hb| hb.action.as_deref() == Some(action))
            .unwrap_or_else(|| panic!("{action} 缺少 hitbox"));
        assert!(hb.fx.contains_key("hit"), "{action} 应配置命中表现档");
        if action == "whirl_loop" {
            assert_eq!(hb.max_hits_per_target, 0);
            assert!(hb.rehit_interval > 0.0 && hb.rehit_interval < 1.0);
        }
    }
}
