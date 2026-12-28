//! 战斗判定 DTO 转换：`r3e-combat` 内部类型 → `r3e-core::host` 扁平 f64 DTO。

use glam::{Mat3, Quat, Vec3};
use r3e_combat::{
    BlockEvent, CombatEvent, CombatNotice, CombatState, CombatStats, DebugVolume, HitCounters,
    HitEvent, ResourceEvent, WorldShape,
};
use r3e_core::host::{
    CombatEventDto, CombatStateDto, CombatStatsDto, CombatVolumeDto, HitCountersDto,
};

fn v3a(v: Vec3) -> [f64; 3] {
    [v.x as f64, v.y as f64, v.z as f64]
}

fn counters_to_dto(c: &HitCounters) -> HitCountersDto {
    let pairs = |m: &std::collections::BTreeMap<String, u32>| -> Vec<(String, u32)> {
        m.iter().map(|(k, v)| (k.clone(), *v)).collect()
    };
    HitCountersDto {
        received_total: c.received_total,
        dealt_total: c.dealt_total,
        received_by_hurtbox: pairs(&c.received_by_hurtbox),
        received_by_tag: pairs(&c.received_by_tag),
        received_by_damage_type: pairs(&c.received_by_damage_type),
        received_by_attacker: pairs(&c.received_by_attacker),
        combo_hits: c.combo_hits,
        combo_timer: c.combo_timer as f64,
        last_hit_frame: c.last_hit_frame,
        blocked_total: c.blocked_total,
        blocked_by_hurtbox: pairs(&c.blocked_by_hurtbox),
        guard_breaks: c.guard_breaks,
    }
}

fn hit_to_dto(h: &HitEvent) -> CombatEventDto {
    CombatEventDto {
        kind: "hit".to_string(),
        seq: h.seq,
        frame: h.frame,
        attacker: h.attacker.clone(),
        target: h.target.clone(),
        attack_id: h.attack_id.clone(),
        hitbox_id: h.hitbox_id.clone(),
        hurtbox_id: h.hurtbox_id.clone(),
        group: h.group.clone(),
        point: v3a(h.point),
        normal: v3a(h.normal),
        damage_type: h.damage_type.clone(),
        element: h.element.clone(),
        base_damage: h.base_damage as f64,
        hurtbox_multiplier: h.hurtbox_multiplier as f64,
        hitzone_multiplier: h.hitzone_multiplier as f64,
        affinity_multiplier: h.affinity_multiplier as f64,
        outgoing_scale: h.outgoing_scale as f64,
        raw_damage: h.raw_damage as f64,
        absorbed_damage: h.absorbed_damage as f64,
        damage: h.damage as f64,
        combo_damage_scale: h.combo_damage_scale as f64,
        combo_hitstun_scale: h.combo_hitstun_scale as f64,
        hitstun: h.hitstun as f64,
        hitstop: h.hitstop as f64,
        knockback_speed: h.knockback_speed as f64,
        target_defense_after: h.target_defense_after.clone(),
        hit_index: h.hit_index,
        target_received_total: h.target_received_total,
        target_combo_hits: h.target_combo_hits,
        swept: h.swept,
        tags: h.tags.clone(),
        payload: h.payload.clone(),
        ..CombatEventDto::default()
    }
}

fn block_to_dto(b: &BlockEvent) -> CombatEventDto {
    CombatEventDto {
        kind: "block".to_string(),
        seq: b.seq,
        frame: b.frame,
        attacker: b.attacker.clone(),
        target: b.target.clone(),
        attack_id: b.attack_id.clone(),
        hitbox_id: b.hitbox_id.clone(),
        hurtbox_id: b.hurtbox_id.clone(),
        group: b.group.clone(),
        point: v3a(b.point),
        normal: v3a(b.normal),
        damage_type: b.damage_type.clone(),
        element: b.element.clone(),
        raw_damage: b.raw_damage as f64,
        combo_guard_scale: b.combo_guard_scale as f64,
        combo_blockstun_scale: b.combo_blockstun_scale as f64,
        blockstun: b.blockstun as f64,
        hitstop: b.hitstop as f64,
        knockback_speed: b.knockback_speed as f64,
        target_defense_after: b.target_defense_after.clone(),
        chip_damage: b.chip_damage as f64,
        guard_damage: b.guard_damage as f64,
        guard_before: b.guard_before as f64,
        guard_after: b.guard_after as f64,
        guard_broken: b.guard_broken,
        target_blocked_total: b.target_blocked_total,
        hit_index: b.hit_index,
        swept: b.swept,
        tags: b.tags.clone(),
        payload: b.payload.clone(),
        ..CombatEventDto::default()
    }
}

fn resource_to_dto(r: &ResourceEvent) -> CombatEventDto {
    CombatEventDto {
        kind: "resource".to_string(),
        seq: r.seq,
        frame: r.frame,
        actor: r.actor.clone(),
        resource: r.resource.clone(),
        before: r.before as f64,
        after: r.after as f64,
        delta: r.delta as f64,
        depleted: r.depleted,
        source: r.source.clone(),
        hit_seq: r.hit_seq,
        link: r.link.clone(),
        tags: r.tags.clone(),
        ..CombatEventDto::default()
    }
}

fn notice_to_dto(n: &CombatNotice) -> CombatEventDto {
    CombatEventDto {
        kind: "notice".to_string(),
        seq: n.seq,
        frame: n.frame,
        actor: n.actor.clone(),
        resource: n.resource.clone(),
        notice_kind: n.kind.clone(),
        notice_id: n.id.clone(),
        notice_active: n.active,
        ..CombatEventDto::default()
    }
}

/// 事件转换。
pub fn event_to_dto(ev: &CombatEvent) -> CombatEventDto {
    match ev {
        CombatEvent::Hit(h) => hit_to_dto(h),
        CombatEvent::Block(b) => block_to_dto(b),
        CombatEvent::Resource(r) => resource_to_dto(r),
        CombatEvent::Notice(n) => notice_to_dto(n),
    }
}

/// 状态转换。
pub fn state_to_dto(actor: &str, st: &CombatState) -> CombatStateDto {
    CombatStateDto {
        actor: actor.to_string(),
        template_id: st.template_id.clone(),
        phase: st.phase.clone(),
        defense: st.defense.as_str().to_string(),
        guard_enabled: st.guard_enabled,
        resources: st
            .resources
            .iter()
            .map(|(k, v)| (k.clone(), *v as f64))
            .collect(),
        hurtbox_enabled: st
            .hurtbox_enabled
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect(),
        hitbox_disabled: st.hitbox_disabled.iter().cloned().collect(),
        hitstun_remaining: st.hitstun_remaining as f64,
        blockstun_remaining: st.blockstun_remaining as f64,
        hitstop_remaining: st.hitstop_remaining as f64,
        guard_break_remaining: st.guard_break_remaining as f64,
        guard_break_immunity_remaining: st.guard_break_immunity_remaining as f64,
        guard_regen_delay_remaining: st.guard_regen_delay_remaining as f64,
        invulnerable_remaining: st.invulnerable_remaining as f64,
        invulnerable_permanent: st.invulnerable_permanent,
        combat_channels: st.combat_channels.clone(),
        explicit_active: st.explicit_active.clone(),
        counters: Box::new(counters_to_dto(&st.counters)),
    }
}

/// 累计计数转换。
pub fn counters_map_to_dto(c: &HitCounters) -> HitCountersDto {
    counters_to_dto(c)
}

/// 全局统计转换。
pub fn stats_to_dto(s: &CombatStats) -> CombatStatsDto {
    CombatStatsDto {
        frames: s.frames,
        active_hitboxes: s.active_hitboxes,
        candidates: s.candidates,
        overlaps: s.overlaps,
        hits: s.hits,
        blocks: s.blocks,
        guard_breaks: s.guard_breaks,
        suppressed_ledger: s.suppressed_ledger,
        suppressed_invulnerable: s.suppressed_invulnerable,
        suppressed_channel: s.suppressed_channel,
        suppressed_self: s.suppressed_self,
        suppressed_disabled: s.suppressed_disabled,
        missing_attach: s.missing_attach,
        rejected_inputs: s.rejected_inputs,
    }
}

/// 调试体积转换（世界空间形状 + 变换，便于脚本画框）。
pub fn debug_to_dto(d: &DebugVolume) -> CombatVolumeDto {
    let mut out = CombatVolumeDto {
        kind: d.kind.clone(),
        actor: d.actor.clone(),
        id: d.id.clone(),
        active: d.active,
        attach: d.attach.clone(),
        attach_source: d.attach_source.clone(),
        phase: d.phase.clone(),
        ..CombatVolumeDto::default()
    };
    match d.shape {
        WorldShape::Sphere { center, radius } => {
            out.shape = "sphere".to_string();
            out.center = v3a(center);
            out.radius = radius as f64;
        }
        WorldShape::Capsule { a, b, radius } => {
            out.shape = "capsule".to_string();
            out.center = v3a((a + b) * 0.5);
            out.a = v3a(a);
            out.b = v3a(b);
            out.radius = radius as f64;
            let dir = (b - a).normalize_or_zero();
            let q = if dir.length_squared() > 1e-12 {
                Quat::from_rotation_arc(Vec3::Y, dir)
            } else {
                Quat::IDENTITY
            };
            out.rotation = q.to_array().map(|v| v as f64);
        }
        WorldShape::Box {
            center,
            axes,
            half_extents,
        } => {
            out.shape = "box".to_string();
            out.center = v3a(center);
            out.half_extents = v3a(half_extents);
            let m = Mat3::from_cols(axes[0], axes[1], axes[2]);
            let q = Quat::from_mat3(&m).normalize();
            out.rotation = q.to_array().map(|v| v as f64);
        }
    }
    out
}
