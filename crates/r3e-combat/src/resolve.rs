//! 命中/格挡逐条结算：因子分解、连段修正、耐久/防御条、硬直/顿帧、计数与事件发射。

use std::collections::BTreeSet;

use glam::Vec3;

use crate::schema::{ComboScalingDef, HitboxDef, HurtboxDef, ResourceDef};
use crate::state::*;
use crate::world::CombatWorld;

/// 已聚合、稳定排序后的一条最终接触。
#[derive(Debug, Clone)]
pub(crate) struct Contact {
    pub attacker: String,
    pub target: String,
    pub hitbox_id: String,
    pub hurtbox_id: String,
    pub group: String,
    pub attack_id: String,
    pub point: Vec3,
    pub normal: Vec3,
    pub swept: bool,
    pub tags: Vec<String>,
    pub outgoing_scale: f32,
    pub attacker_pos: Vec3,
    pub target_pos: Vec3,
    pub target_facing: Vec3,
}

impl CombatWorld {
    pub(crate) fn process_contact(&mut self, c: &Contact, events: &mut Vec<CombatEvent>) {
        let attacker_spec = self.actors[&c.attacker].spec.clone();
        let target_spec = self.actors[&c.target].spec.clone();
        let Some(hitbox) = attacker_spec.hitbox(&c.hitbox_id).cloned() else {
            return;
        };
        let Some(hurtbox) = target_spec.hurtbox(&c.hurtbox_id).cloned() else {
            return;
        };
        let resp = attacker_spec.resolve_response(&hitbox, &hurtbox);
        let guard = target_spec.guard.clone();
        let frame = self.frame;
        let world_time = self.world_time;

        let defense = self.actors[&c.target].defense_state();
        let front_ok = match &guard {
            Some(g) if g.front_only => front_in_arc(
                c.attacker_pos,
                c.target_pos,
                c.target_facing,
                g.front_arc_deg,
            ),
            _ => true,
        };
        let blocking =
            defense == DefenseState::Guarding && guard.is_some() && resp.blockable && front_ok;

        let stun_factor = 1.0 - hurtbox.stun_resist.clamp(0.0, 1.0);
        let hitstop_factor = 1.0 - hurtbox.hitstop_resist.clamp(0.0, 1.0);
        let hitzone_multiplier = hurtbox
            .hitzones
            .get(&hitbox.damage_type)
            .copied()
            .unwrap_or(1.0);
        let affinity_multiplier = match &hitbox.element {
            Some(el) => hurtbox
                .affinities
                .as_ref()
                .unwrap_or(&target_spec.affinities)
                .get(el)
                .copied()
                .unwrap_or(1.0),
            None => 1.0,
        };
        let raw_base = hitbox.base_damage
            * hurtbox.multiplier
            * hitzone_multiplier
            * affinity_multiplier
            * c.outgoing_scale;

        let cs = &target_spec.combo_scaling;
        let combo_hits_now = self.actors[&c.target].counters.combo_hits;
        let combo_timer_now = self.actors[&c.target].counters.combo_timer;
        let next_combo = if target_spec.combo_window_sec > 0.0 && combo_timer_now > 0.0 {
            combo_hits_now + 1
        } else {
            1
        };
        let idx = if blocking {
            combo_hits_now.max(1)
        } else {
            next_combo
        };
        let combo_damage_scale = ComboScalingDef::lookup(&cs.damage_scales, idx);
        let combo_hitstun_scale = ComboScalingDef::lookup(&cs.hitstun_scales, idx);
        let combo_blockstun_scale = ComboScalingDef::lookup(&cs.blockstun_scales, idx);
        let combo_guard_scale = ComboScalingDef::lookup(&cs.guard_damage_scales, idx);

        if blocking {
            let g = guard.unwrap();
            let raw_damage = raw_base * combo_damage_scale;
            let chip_damage = raw_damage * resp.chip_ratio.clamp(0.0, 1.0);
            let guard_damage =
                (resp.guard_damage * combo_guard_scale * hurtbox.guard_damage_taken_scale).max(0.0);
            let blockstun = ((resp.blockstun * combo_blockstun_scale) * stun_factor).max(0.0);
            let hitstop = (resp.block_hitstop * hitstop_factor).max(0.0);
            let block_seq = self.reserve_seq();
            let mut pending: Vec<CombatEvent> = Vec::new();

            if hitbox.cost_on_block {
                self.apply_hitbox_cost(&c.attacker, &hitbox, block_seq, frame, &mut pending);
            }

            let Some(g_def) = target_spec.resource(&g.resource).cloned() else {
                return;
            };
            let guard_before = *self.actors[&c.target]
                .resources
                .get(&g.resource)
                .unwrap_or(&g_def.min);
            let guard_after = (guard_before - guard_damage).clamp(g_def.min, g_def.max);
            {
                let ts = self.actors.get_mut(&c.target).unwrap();
                ts.resources.insert(g.resource.clone(), guard_after);
                ts.guard_regen_delay_remaining = g.regen_delay_sec;
            }
            self.emit_resource_event_into(
                &mut pending,
                &c.target,
                &g.resource,
                &g_def,
                guard_before,
                guard_after,
                "guard_block",
                Some(block_seq),
                Some("guard"),
            );

            let (guard_broken, target_defense_after, target_blocked_total) = {
                let ts = self.actors.get_mut(&c.target).unwrap();
                let broken_now = guard_before > g_def.min
                    && guard_after <= g_def.min
                    && ts.guard_break_immunity_remaining <= 0.0;
                ts.blockstun_remaining = ts.blockstun_remaining.max(blockstun);
                ts.counters.blocked_total += 1;
                *ts.counters
                    .blocked_by_hurtbox
                    .entry(hurtbox.id.clone())
                    .or_insert(0) += 1;
                if broken_now {
                    ts.guard_break_remaining = ts.guard_break_remaining.max(g.guard_break_stun);
                    ts.guard_break_immunity_remaining = g.guard_break_immunity_sec;
                    ts.guard_enabled = false;
                    ts.counters.guard_breaks += 1;
                }
                let after = ts.defense_state().as_str().to_string();
                (broken_now, after, ts.counters.blocked_total)
            };
            let hit_index = bump_ledger(
                &mut self.actors.get_mut(&c.attacker).unwrap().ledger,
                &c.group,
                &hitbox.id,
                &c.target,
                frame,
                world_time,
            );

            if guard_broken {
                self.stats.guard_breaks += 1;
                if g.reset_guard_on_break {
                    let before_reset = *self.actors[&c.target]
                        .resources
                        .get(&g.resource)
                        .unwrap_or(&g_def.min);
                    if before_reset < g_def.max {
                        self.actors
                            .get_mut(&c.target)
                            .unwrap()
                            .resources
                            .insert(g.resource.clone(), g_def.max);
                        self.emit_resource_event_into(
                            &mut pending,
                            &c.target,
                            &g.resource,
                            &g_def,
                            before_reset,
                            g_def.max,
                            "guard_break_reset",
                            Some(block_seq),
                            Some("guard"),
                        );
                    }
                }
                let nseq = self.reserve_seq();
                pending.push(CombatEvent::Notice(CombatNotice {
                    seq: nseq,
                    frame,
                    kind: "guard_broken".to_string(),
                    actor: c.target.clone(),
                    id: "guard".to_string(),
                    resource: g.resource.clone(),
                    active: false,
                }));
            }

            self.apply_hitstop(c, &resp, hitstop);

            self.stats.blocks += 1;
            let event = BlockEvent {
                seq: block_seq,
                frame,
                attacker: c.attacker.clone(),
                target: c.target.clone(),
                attack_id: c.attack_id.clone(),
                hitbox_id: hitbox.id.clone(),
                hurtbox_id: hurtbox.id.clone(),
                group: c.group.clone(),
                point: c.point,
                normal: c.normal,
                damage_type: hitbox.damage_type.clone(),
                element: hitbox.element.clone(),
                raw_damage,
                chip_damage,
                guard_damage,
                guard_before,
                guard_after,
                guard_broken,
                combo_guard_scale,
                combo_blockstun_scale,
                blockstun,
                hitstop,
                knockback_speed: resp.knockback_speed,
                target_defense_after,
                hit_index,
                target_blocked_total,
                swept: c.swept,
                tags: c.tags.clone(),
                payload: hitbox.payload.clone(),
            };
            events.push(CombatEvent::Block(event));
            events.extend(pending);
            return;
        }

        // ---- 命中分支（clean hit）----
        let raw_damage = raw_base * combo_damage_scale;
        let hitstun = ((resp.hitstun * combo_hitstun_scale) * stun_factor).max(0.0);
        let hitstop = (resp.hitstop * hitstop_factor).max(0.0);
        let hit_seq = self.reserve_seq();
        let mut pending: Vec<CombatEvent> = Vec::new();

        self.apply_hitbox_cost(&c.attacker, &hitbox, hit_seq, frame, &mut pending);
        let (absorbed_damage, damage) = self.apply_target_durability(
            &c.target,
            &hurtbox,
            raw_damage,
            hit_seq,
            frame,
            &mut pending,
        );

        let (target_received_total, target_combo_hits, target_defense_after) = {
            let ts = self.actors.get_mut(&c.target).unwrap();
            ts.hitstun_remaining = ts.hitstun_remaining.max(hitstun);
            if hitstun > 0.0 {
                ts.guard_enabled = false;
            }
            ts.counters.received_total += 1;
            *ts.counters
                .received_by_hurtbox
                .entry(hurtbox.id.clone())
                .or_insert(0) += 1;
            let mut tag_set: BTreeSet<String> = BTreeSet::new();
            for t in hitbox.tags.iter().chain(hurtbox.tags.iter()) {
                tag_set.insert(t.clone());
            }
            for t in tag_set {
                *ts.counters.received_by_tag.entry(t).or_insert(0) += 1;
            }
            *ts.counters
                .received_by_damage_type
                .entry(hitbox.damage_type.clone())
                .or_insert(0) += 1;
            *ts.counters
                .received_by_attacker
                .entry(c.attacker.clone())
                .or_insert(0) += 1;
            ts.counters.combo_hits = next_combo;
            ts.counters.combo_timer = target_spec.combo_window_sec;
            ts.counters.last_hit_frame = Some(frame);
            let defense_after = ts.defense_state().as_str().to_string();
            (
                ts.counters.received_total,
                ts.counters.combo_hits,
                defense_after,
            )
        };
        let hit_index = bump_ledger(
            &mut self.actors.get_mut(&c.attacker).unwrap().ledger,
            &c.group,
            &hitbox.id,
            &c.target,
            frame,
            world_time,
        );
        if let Some(as_) = self.actors.get_mut(&c.attacker) {
            as_.counters.dealt_total += 1;
        }

        self.apply_hitstop(c, &resp, hitstop);

        self.stats.hits += 1;
        let event = HitEvent {
            seq: hit_seq,
            frame,
            attacker: c.attacker.clone(),
            target: c.target.clone(),
            attack_id: c.attack_id.clone(),
            hitbox_id: hitbox.id.clone(),
            hurtbox_id: hurtbox.id.clone(),
            group: c.group.clone(),
            point: c.point,
            normal: c.normal,
            damage_type: hitbox.damage_type.clone(),
            element: hitbox.element.clone(),
            base_damage: hitbox.base_damage,
            hurtbox_multiplier: hurtbox.multiplier,
            hitzone_multiplier,
            affinity_multiplier,
            outgoing_scale: c.outgoing_scale,
            raw_damage,
            absorbed_damage,
            damage,
            combo_damage_scale,
            combo_hitstun_scale,
            hitstun,
            hitstop,
            knockback_speed: resp.knockback_speed,
            target_defense_after,
            hit_index,
            target_received_total,
            target_combo_hits,
            swept: c.swept,
            tags: c.tags.clone(),
            payload: hitbox.payload.clone(),
        };
        events.push(CombatEvent::Hit(event));
        events.extend(pending);
    }

    fn apply_hitstop(&mut self, c: &Contact, resp: &crate::schema::ResponseDef, hitstop: f32) {
        if hitstop <= 0.0 {
            return;
        }
        if let Some(ts) = self.actors.get_mut(&c.target) {
            ts.hitstop_remaining = ts.hitstop_remaining.max(hitstop);
        }
        if resp.hitstop_scope == "both" {
            if let Some(as_) = self.actors.get_mut(&c.attacker) {
                as_.hitstop_remaining = as_.hitstop_remaining.max(hitstop);
            }
        }
    }

    fn apply_hitbox_cost(
        &mut self,
        attacker: &str,
        hitbox: &HitboxDef,
        hit_seq: u64,
        frame: u64,
        pending: &mut Vec<CombatEvent>,
    ) {
        if hitbox.cost.is_empty() {
            return;
        }
        let spec = self.actors[attacker].spec.clone();
        for (res, amount) in &hitbox.cost {
            let Some(def) = spec.resource(res).cloned() else {
                continue;
            };
            let before = *self.actors[attacker].resources.get(res).unwrap_or(&def.min);
            let after = (before - *amount).clamp(def.min, def.max);
            self.actors
                .get_mut(attacker)
                .unwrap()
                .resources
                .insert(res.clone(), after);
            let depleted = before > def.min && after <= def.min;
            let seq = self.reserve_seq();
            pending.push(CombatEvent::Resource(ResourceEvent {
                seq,
                frame,
                actor: attacker.to_string(),
                resource: res.clone(),
                before,
                after,
                delta: after - before,
                depleted,
                source: "hit_cost".to_string(),
                hit_seq: Some(hit_seq),
                link: Some(hitbox.id.clone()),
                tags: vec![res.clone()],
            }));
            if depleted && hitbox.disable_when_depleted {
                let already = self.actors[attacker].hitbox_disabled.contains(&hitbox.id);
                if !already {
                    self.actors
                        .get_mut(attacker)
                        .unwrap()
                        .hitbox_disabled
                        .insert(hitbox.id.clone());
                    let nseq = self.reserve_seq();
                    pending.push(CombatEvent::Notice(CombatNotice {
                        seq: nseq,
                        frame,
                        kind: "hitbox_disabled".to_string(),
                        actor: attacker.to_string(),
                        id: hitbox.id.clone(),
                        resource: res.clone(),
                        active: false,
                    }));
                }
            }
        }
    }

    fn apply_target_durability(
        &mut self,
        target: &str,
        hurtbox: &HurtboxDef,
        raw_damage: f32,
        hit_seq: u64,
        frame: u64,
        pending: &mut Vec<CombatEvent>,
    ) -> (f32, f32) {
        let Some(d) = &hurtbox.durability else {
            return (0.0, raw_damage);
        };
        let spec = self.actors[target].spec.clone();
        let Some(def) = spec.resource(&d.resource).cloned() else {
            return (0.0, raw_damage);
        };
        let before = *self.actors[target]
            .resources
            .get(&d.resource)
            .unwrap_or(&def.min);
        let (after, absorbed, source) = if d.mode == "threshold" {
            let cost = d.amount.unwrap_or(1.0);
            (
                (before - cost).clamp(def.min, def.max),
                0.0,
                "hit_threshold",
            )
        } else {
            let cap = (before - def.min).max(0.0);
            let mut absorbed = raw_damage.min(cap);
            if let Some(limit) = d.amount {
                absorbed = absorbed.min(limit);
            }
            let absorbed = absorbed.max(0.0);
            (
                (before - absorbed).clamp(def.min, def.max),
                absorbed,
                "hit_absorb",
            )
        };
        self.actors
            .get_mut(target)
            .unwrap()
            .resources
            .insert(d.resource.clone(), after);
        let depleted = before > def.min && after <= def.min;
        let seq = self.reserve_seq();
        pending.push(CombatEvent::Resource(ResourceEvent {
            seq,
            frame,
            actor: target.to_string(),
            resource: d.resource.clone(),
            before,
            after,
            delta: after - before,
            depleted,
            source: source.to_string(),
            hit_seq: Some(hit_seq),
            link: Some(hurtbox.id.clone()),
            tags: vec![d.resource.clone()],
        }));
        if depleted && d.disable_on_depleted {
            let ts = self.actors.get_mut(target).unwrap();
            let prev = ts.hurtbox_enabled.get(&hurtbox.id).copied().unwrap_or(true);
            ts.hurtbox_enabled.insert(hurtbox.id.clone(), false);
            if prev {
                let nseq = self.reserve_seq();
                pending.push(CombatEvent::Notice(CombatNotice {
                    seq: nseq,
                    frame,
                    kind: "hurtbox_broken".to_string(),
                    actor: target.to_string(),
                    id: hurtbox.id.clone(),
                    resource: d.resource.clone(),
                    active: false,
                }));
            }
        }
        (absorbed, raw_damage - absorbed)
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_resource_event_into(
        &mut self,
        pending: &mut Vec<CombatEvent>,
        actor: &str,
        resource: &str,
        def: &ResourceDef,
        before: f32,
        after: f32,
        source: &str,
        hit_seq: Option<u64>,
        link: Option<&str>,
    ) {
        let seq = self.reserve_seq();
        let frame = self.frame;
        pending.push(CombatEvent::Resource(ResourceEvent {
            seq,
            frame,
            actor: actor.to_string(),
            resource: resource.to_string(),
            before,
            after,
            delta: after - before,
            depleted: before > def.min && after <= def.min,
            source: source.to_string(),
            hit_seq,
            link: link.map(|s| s.to_string()),
            tags: vec![resource.to_string()],
        }));
    }
}

fn front_in_arc(attacker_pos: Vec3, target_pos: Vec3, target_facing: Vec3, arc_deg: f32) -> bool {
    let d = Vec3::new(
        attacker_pos.x - target_pos.x,
        0.0,
        attacker_pos.z - target_pos.z,
    );
    if d.length_squared() <= 1e-12 {
        return true;
    }
    let dot = d.normalize().dot(target_facing);
    dot >= arc_deg.to_radians().cos() - 1e-6
}

fn bump_ledger(
    ledger: &mut std::collections::BTreeMap<(String, String, String), HitRecord>,
    group: &str,
    hitbox_id: &str,
    target: &str,
    frame: u64,
    world_time: f64,
) -> u32 {
    let rec = ledger
        .entry((group.to_string(), hitbox_id.to_string(), target.to_string()))
        .or_insert(HitRecord {
            count: 0,
            last_frame: 0,
            last_time: 0.0,
        });
    rec.count += 1;
    rec.last_frame = frame;
    rec.last_time = world_time;
    rec.count
}
