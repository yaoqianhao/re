//! 战斗判定脚本输出 Map 构造（从 `combat.rs` 拆出；键集合固定齐全）。

use super::*;
use r3e_core::host::{
    CombatEventDto, CombatStateDto, CombatStatsDto, CombatVolumeDto, HitCountersDto,
};

fn strings_array(items: &[String]) -> Array {
    items
        .iter()
        .map(|s| Dynamic::from(s.clone()))
        .collect::<Array>()
}

fn opt_string(v: &Option<String>) -> Dynamic {
    match v {
        Some(s) => Dynamic::from(s.clone()),
        None => Dynamic::UNIT,
    }
}

fn opt_i64(v: Option<u64>) -> Dynamic {
    match v {
        Some(n) => Dynamic::from(n as i64),
        None => Dynamic::UNIT,
    }
}

fn count_map(pairs: &[(String, u32)]) -> Map {
    let mut m = Map::new();
    for (k, v) in pairs {
        m.insert(k.clone().into(), Dynamic::from(*v as i64));
    }
    m
}

fn f64_quad(v: [f64; 4]) -> Array {
    vec![
        Dynamic::from(v[0]),
        Dynamic::from(v[1]),
        Dynamic::from(v[2]),
        Dynamic::from(v[3]),
    ]
}

/// 事件 → 脚本 Map（全部键始终存在，按 `kind` 取有效字段）。
pub(super) fn event_map(e: &CombatEventDto) -> Map {
    let mut m = Map::new();
    m.insert("kind".into(), Dynamic::from(e.kind.clone()));
    m.insert("seq".into(), Dynamic::from(e.seq as i64));
    m.insert("frame".into(), Dynamic::from(e.frame as i64));
    m.insert("attacker".into(), Dynamic::from(e.attacker.clone()));
    m.insert("target".into(), Dynamic::from(e.target.clone()));
    m.insert("attack_id".into(), Dynamic::from(e.attack_id.clone()));
    m.insert("hitbox_id".into(), Dynamic::from(e.hitbox_id.clone()));
    m.insert("hurtbox_id".into(), Dynamic::from(e.hurtbox_id.clone()));
    m.insert("group".into(), Dynamic::from(e.group.clone()));
    m.insert("point".into(), Dynamic::from(f64_array(&e.point)));
    m.insert("normal".into(), Dynamic::from(f64_array(&e.normal)));
    m.insert("damage_type".into(), Dynamic::from(e.damage_type.clone()));
    m.insert("element".into(), opt_string(&e.element));
    m.insert("base_damage".into(), Dynamic::from(e.base_damage));
    m.insert(
        "hurtbox_multiplier".into(),
        Dynamic::from(e.hurtbox_multiplier),
    );
    m.insert(
        "hitzone_multiplier".into(),
        Dynamic::from(e.hitzone_multiplier),
    );
    m.insert(
        "affinity_multiplier".into(),
        Dynamic::from(e.affinity_multiplier),
    );
    m.insert("outgoing_scale".into(), Dynamic::from(e.outgoing_scale));
    m.insert("raw_damage".into(), Dynamic::from(e.raw_damage));
    m.insert("absorbed_damage".into(), Dynamic::from(e.absorbed_damage));
    m.insert("damage".into(), Dynamic::from(e.damage));
    m.insert(
        "combo_damage_scale".into(),
        Dynamic::from(e.combo_damage_scale),
    );
    m.insert(
        "combo_hitstun_scale".into(),
        Dynamic::from(e.combo_hitstun_scale),
    );
    m.insert("hitstun".into(), Dynamic::from(e.hitstun));
    m.insert("hitstop".into(), Dynamic::from(e.hitstop));
    m.insert("knockback_speed".into(), Dynamic::from(e.knockback_speed));
    m.insert(
        "target_defense_after".into(),
        Dynamic::from(e.target_defense_after.clone()),
    );
    m.insert("chip_damage".into(), Dynamic::from(e.chip_damage));
    m.insert("guard_damage".into(), Dynamic::from(e.guard_damage));
    m.insert("guard_before".into(), Dynamic::from(e.guard_before));
    m.insert("guard_after".into(), Dynamic::from(e.guard_after));
    m.insert("guard_broken".into(), Dynamic::from(e.guard_broken));
    m.insert(
        "combo_guard_scale".into(),
        Dynamic::from(e.combo_guard_scale),
    );
    m.insert(
        "combo_blockstun_scale".into(),
        Dynamic::from(e.combo_blockstun_scale),
    );
    m.insert("blockstun".into(), Dynamic::from(e.blockstun));
    m.insert("hit_index".into(), Dynamic::from(e.hit_index as i64));
    m.insert(
        "target_received_total".into(),
        Dynamic::from(e.target_received_total as i64),
    );
    m.insert(
        "target_combo_hits".into(),
        Dynamic::from(e.target_combo_hits as i64),
    );
    m.insert(
        "target_blocked_total".into(),
        Dynamic::from(e.target_blocked_total as i64),
    );
    m.insert("swept".into(), Dynamic::from(e.swept));
    m.insert("tags".into(), Dynamic::from(strings_array(&e.tags)));
    m.insert("payload".into(), opt_string(&e.payload));
    m.insert("actor".into(), Dynamic::from(e.actor.clone()));
    m.insert("resource".into(), Dynamic::from(e.resource.clone()));
    m.insert("before".into(), Dynamic::from(e.before));
    m.insert("after".into(), Dynamic::from(e.after));
    m.insert("delta".into(), Dynamic::from(e.delta));
    m.insert("depleted".into(), Dynamic::from(e.depleted));
    m.insert("source".into(), Dynamic::from(e.source.clone()));
    m.insert("hit_seq".into(), opt_i64(e.hit_seq));
    m.insert("link".into(), opt_string(&e.link));
    m.insert("notice_kind".into(), Dynamic::from(e.notice_kind.clone()));
    m.insert("notice_id".into(), Dynamic::from(e.notice_id.clone()));
    m.insert("notice_active".into(), Dynamic::from(e.notice_active));
    m
}

/// 事件数组 → 脚本 Array。
pub(super) fn events_array(events: &[CombatEventDto]) -> Array {
    events.iter().map(|e| Dynamic::from(event_map(e))).collect()
}

/// 累计计数 → 脚本 Map。
pub(super) fn counters_map(c: &HitCountersDto) -> Map {
    let mut m = Map::new();
    m.insert(
        "received_total".into(),
        Dynamic::from(c.received_total as i64),
    );
    m.insert("dealt_total".into(), Dynamic::from(c.dealt_total as i64));
    m.insert(
        "received_by_hurtbox".into(),
        Dynamic::from(count_map(&c.received_by_hurtbox)),
    );
    m.insert(
        "received_by_tag".into(),
        Dynamic::from(count_map(&c.received_by_tag)),
    );
    m.insert(
        "received_by_damage_type".into(),
        Dynamic::from(count_map(&c.received_by_damage_type)),
    );
    m.insert(
        "received_by_attacker".into(),
        Dynamic::from(count_map(&c.received_by_attacker)),
    );
    m.insert("combo_hits".into(), Dynamic::from(c.combo_hits as i64));
    m.insert("combo_timer".into(), Dynamic::from(c.combo_timer));
    m.insert("last_hit_frame".into(), opt_i64(c.last_hit_frame));
    m.insert(
        "blocked_total".into(),
        Dynamic::from(c.blocked_total as i64),
    );
    m.insert(
        "blocked_by_hurtbox".into(),
        Dynamic::from(count_map(&c.blocked_by_hurtbox)),
    );
    m.insert("guard_breaks".into(), Dynamic::from(c.guard_breaks as i64));
    m
}

/// 只读状态 → 脚本 Map。
pub(super) fn state_map(s: &CombatStateDto) -> Map {
    let mut m = Map::new();
    m.insert("actor".into(), Dynamic::from(s.actor.clone()));
    m.insert("template_id".into(), Dynamic::from(s.template_id.clone()));
    m.insert("phase".into(), opt_string(&s.phase));
    m.insert("defense".into(), Dynamic::from(s.defense.clone()));
    m.insert("guard_enabled".into(), Dynamic::from(s.guard_enabled));
    let mut resources = Map::new();
    for (k, v) in &s.resources {
        resources.insert(k.clone().into(), Dynamic::from(*v));
    }
    m.insert("resources".into(), Dynamic::from(resources));
    let mut hurtbox_enabled = Map::new();
    for (k, v) in &s.hurtbox_enabled {
        hurtbox_enabled.insert(k.clone().into(), Dynamic::from(*v));
    }
    m.insert("hurtbox_enabled".into(), Dynamic::from(hurtbox_enabled));
    m.insert(
        "hitbox_disabled".into(),
        Dynamic::from(strings_array(&s.hitbox_disabled)),
    );
    m.insert(
        "hitstun_remaining".into(),
        Dynamic::from(s.hitstun_remaining),
    );
    m.insert(
        "blockstun_remaining".into(),
        Dynamic::from(s.blockstun_remaining),
    );
    m.insert(
        "hitstop_remaining".into(),
        Dynamic::from(s.hitstop_remaining),
    );
    m.insert(
        "guard_break_remaining".into(),
        Dynamic::from(s.guard_break_remaining),
    );
    m.insert(
        "guard_break_immunity_remaining".into(),
        Dynamic::from(s.guard_break_immunity_remaining),
    );
    m.insert(
        "guard_regen_delay_remaining".into(),
        Dynamic::from(s.guard_regen_delay_remaining),
    );
    m.insert(
        "invulnerable_remaining".into(),
        Dynamic::from(s.invulnerable_remaining),
    );
    m.insert(
        "invulnerable_permanent".into(),
        Dynamic::from(s.invulnerable_permanent),
    );
    m.insert(
        "combat_channels".into(),
        Dynamic::from(strings_array(s.combat_channels.as_deref().unwrap_or(&[]))),
    );
    m.insert(
        "explicit_active".into(),
        Dynamic::from(strings_array(&s.explicit_active)),
    );
    m.insert("counters".into(), Dynamic::from(counters_map(&s.counters)));
    m
}

/// 全局统计 → 脚本 Map。
pub(super) fn stats_map(s: &CombatStatsDto) -> Map {
    let mut m = Map::new();
    m.insert("frames".into(), Dynamic::from(s.frames as i64));
    m.insert(
        "active_hitboxes".into(),
        Dynamic::from(s.active_hitboxes as i64),
    );
    m.insert("candidates".into(), Dynamic::from(s.candidates as i64));
    m.insert("overlaps".into(), Dynamic::from(s.overlaps as i64));
    m.insert("hits".into(), Dynamic::from(s.hits as i64));
    m.insert("blocks".into(), Dynamic::from(s.blocks as i64));
    m.insert("guard_breaks".into(), Dynamic::from(s.guard_breaks as i64));
    m.insert(
        "suppressed_ledger".into(),
        Dynamic::from(s.suppressed_ledger as i64),
    );
    m.insert(
        "suppressed_invulnerable".into(),
        Dynamic::from(s.suppressed_invulnerable as i64),
    );
    m.insert(
        "suppressed_channel".into(),
        Dynamic::from(s.suppressed_channel as i64),
    );
    m.insert(
        "suppressed_self".into(),
        Dynamic::from(s.suppressed_self as i64),
    );
    m.insert(
        "suppressed_disabled".into(),
        Dynamic::from(s.suppressed_disabled as i64),
    );
    m.insert(
        "missing_attach".into(),
        Dynamic::from(s.missing_attach as i64),
    );
    m.insert(
        "rejected_inputs".into(),
        Dynamic::from(s.rejected_inputs as i64),
    );
    m
}

/// 调试体积 → 脚本 Map。
pub(super) fn volume_map(v: &CombatVolumeDto) -> Map {
    let mut m = Map::new();
    m.insert("kind".into(), Dynamic::from(v.kind.clone()));
    m.insert("actor".into(), Dynamic::from(v.actor.clone()));
    m.insert("id".into(), Dynamic::from(v.id.clone()));
    m.insert("active".into(), Dynamic::from(v.active));
    m.insert("attach".into(), Dynamic::from(v.attach.clone()));
    m.insert(
        "attach_source".into(),
        Dynamic::from(v.attach_source.clone()),
    );
    m.insert("phase".into(), opt_string(&v.phase));
    m.insert("shape".into(), Dynamic::from(v.shape.clone()));
    m.insert("center".into(), Dynamic::from(f64_array(&v.center)));
    m.insert("a".into(), Dynamic::from(f64_array(&v.a)));
    m.insert("b".into(), Dynamic::from(f64_array(&v.b)));
    m.insert("radius".into(), Dynamic::from(v.radius));
    m.insert(
        "half_extents".into(),
        Dynamic::from(f64_array(&v.half_extents)),
    );
    m.insert("rotation".into(), Dynamic::from(f64_quad(v.rotation)));
    m
}

/// 调试体积数组 → 脚本 Array。
pub(super) fn volumes_array(vols: &[CombatVolumeDto]) -> Array {
    vols.iter().map(|v| Dynamic::from(volume_map(v))).collect()
}
