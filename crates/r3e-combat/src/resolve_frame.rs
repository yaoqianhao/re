//! 每帧统一结算：时间窗激活、频道/阶段/无敌过滤、保守扫掠窄相、聚合与稳定排序。

use std::collections::BTreeMap;

use glam::{Mat4, Quat, Vec3};
use r3e_core::{normalize_channels, ChannelMask, PoseSnapshot};

use crate::resolve::Contact;
use crate::schema::{HitboxDef, HurtboxDef};
use crate::shape::{CombatShape, WorldShape};
use crate::state::*;
use crate::world::CombatWorld;

/// 命中候选（已通过过滤、未聚合）。
struct Candidate {
    contact: Contact,
    priority: i32,
    depth: f32,
    hurtbox_id: String,
}

impl CombatWorld {
    fn resolve_mask(
        &self,
        volume: Option<&Vec<String>>,
        override_channels: Option<&Vec<String>>,
        snapshot_channels: &[String],
    ) -> ChannelMask {
        let pick = |list: &[String]| -> Option<ChannelMask> {
            let norm = normalize_channels(list.iter().map(|s| s.as_str()));
            if norm.is_empty() {
                None
            } else {
                Some(
                    self.registry
                        .mask_for_names(&norm)
                        .unwrap_or(ChannelMask(0)),
                )
            }
        };
        if let Some(v) = volume {
            if let Some(m) = pick(v) {
                return m;
            }
        }
        if let Some(v) = override_channels {
            if let Some(m) = pick(v) {
                return m;
            }
        }
        if let Some(m) = pick(snapshot_channels) {
            return m;
        }
        ChannelMask::DEFAULT
    }

    fn base_matrix(attach: &str, root: Mat4, pose: Option<&PoseSnapshot>) -> Option<Mat4> {
        if attach == "root" {
            return Some(root);
        }
        if let Some(name) = attach.strip_prefix("bone:") {
            return pose.and_then(|p| p.bone_world(name));
        }
        if let Some(name) = attach.strip_prefix("socket:") {
            return pose.and_then(|p| p.socket_world(name));
        }
        None
    }

    fn root_of(snap: &ActorSnapshot) -> (Mat4, Vec3, Vec3) {
        if let Some(root) = snap.root {
            let yaw = Quat::from_rotation_y(root.facing_deg.to_radians());
            let m = Mat4::from_translation(root.feet) * Mat4::from_quat(yaw);
            let fwd = yaw * Vec3::Z;
            return (m, root.feet, horizontal(fwd));
        }
        if let Some(pose) = &snap.pose {
            let m = pose.root_world;
            let (_, rot, trans) = m.to_scale_rotation_translation();
            let fwd = horizontal(rot * Vec3::Z);
            return (m, trans, fwd);
        }
        (Mat4::IDENTITY, Vec3::ZERO, Vec3::Z)
    }

    fn raw_volume_shape(
        shape: &CombatShape,
        offset: [f32; 3],
        rotation_deg: [f32; 3],
        attach: &str,
        root: Mat4,
        pose: Option<&PoseSnapshot>,
    ) -> Option<WorldShape> {
        let base = Self::base_matrix(attach, root, pose)?;
        Some(shape.to_world(base, offset, rotation_deg))
    }

    fn volume_shape(
        &mut self,
        shape: &CombatShape,
        offset: [f32; 3],
        rotation_deg: [f32; 3],
        attach: &str,
        root: Mat4,
        pose: Option<&PoseSnapshot>,
    ) -> Option<WorldShape> {
        match Self::raw_volume_shape(shape, offset, rotation_deg, attach, root, pose) {
            Some(world) => Some(world),
            None => {
                self.stats.missing_attach += 1;
                None
            }
        }
    }

    // ------------------------------------------------------------ 帧解析

    /// 每帧统一结算：先推进计时器/资源恢复，再按 actor 名升序过滤、聚合、稳定排序并逐个结算。
    pub fn resolve_frame(&mut self, dt: f32, snapshots: &[ActorSnapshot]) -> Vec<CombatEvent> {
        let dt = if dt.is_finite() {
            dt.max(0.0)
        } else {
            self.reject(0.0)
        };
        self.frame += 1;
        self.world_time += dt as f64;
        self.stats.frames += 1;

        for state in self.actors.values_mut() {
            state.tick_timers(dt);
            state.regenerate(dt);
            for act in state.explicit.values_mut() {
                if let Some(rem) = &mut act.remaining {
                    *rem -= dt;
                }
            }
            state
                .explicit
                .retain(|_, a| a.remaining.map_or(true, |r| r > 0.0));
        }

        let snap_map: BTreeMap<&str, &ActorSnapshot> =
            snapshots.iter().map(|s| (s.actor.as_str(), s)).collect();
        let actor_names: Vec<String> = self.actors.keys().cloned().collect();
        let mut contacts: Vec<Candidate> = Vec::new();

        // 调试体积缓存预扫：全部 actor 的 hurtbox（含阶段不匹配/未启用者，active=false）。
        let mut debug_map: BTreeMap<String, Vec<DebugVolume>> = BTreeMap::new();
        for actor in &actor_names {
            let Some(snap) = snap_map.get(actor.as_str()).copied() else {
                continue;
            };
            let (spec, phase) = {
                let st = &self.actors[actor];
                (st.spec.clone(), st.phase.clone())
            };
            let (root, _, _) = Self::root_of(snap);
            let mut vols: Vec<DebugVolume> = Vec::new();
            for hb_def in &spec.hurtboxes {
                let phase_ok = phase_matches(hb_def.phase.as_deref(), phase.as_deref());
                let enabled = self
                    .actors
                    .get(actor)
                    .and_then(|ts| ts.hurtbox_enabled.get(&hb_def.id).copied())
                    .unwrap_or(hb_def.enabled);
                let shape = CombatShape::from(&hb_def.shape);
                if let Some(world) = Self::raw_volume_shape(
                    &shape,
                    hb_def.offset,
                    hb_def.rotation_deg,
                    &hb_def.attach,
                    root,
                    snap.pose.as_ref(),
                ) {
                    vols.push(DebugVolume {
                        kind: "hurtbox".to_string(),
                        actor: actor.clone(),
                        id: hb_def.id.clone(),
                        active: phase_ok && enabled,
                        attach: hb_def.attach.clone(),
                        attach_source: attach_source(&hb_def.attach).to_string(),
                        phase: hb_def.phase.clone(),
                        shape: world,
                    });
                }
            }
            debug_map.insert(actor.clone(), vols);
        }

        let mut active_total: usize = 0;
        for attacker in &actor_names {
            let (spec, mut state_phase, mut prev_shapes) = {
                let st = self.actors.get(attacker).unwrap();
                (
                    st.spec.clone(),
                    st.phase.clone(),
                    st.prev_hitbox_shapes.clone(),
                )
            };
            let snap = snap_map.get(attacker.as_str()).copied();
            let action = snap.and_then(|s| s.action.as_ref());

            // 动作实例变更检测：切换/取消/结束/重播都重置台账与显式激活。
            let did_reset = {
                let st = self.actors.get_mut(attacker).unwrap();
                let reset = match action {
                    None => st.prev_action_id.is_some(),
                    Some(act) => {
                        st.prev_action_id.as_deref() != Some(act.id.as_str())
                            || st.prev_action_ended
                            || act.elapsed + 1e-6 < st.prev_action_elapsed
                            || act.cancelled
                            || act.finished
                    }
                };
                if reset {
                    st.reset_attack_instance();
                    prev_shapes.clear();
                    state_phase = st.phase.clone();
                }
                reset
            };
            let prev_elapsed = if did_reset {
                0.0
            } else {
                self.actors
                    .get(attacker)
                    .map(|st| st.prev_action_elapsed)
                    .unwrap_or(0.0)
            };
            let curr_elapsed = action.map(|a| a.elapsed).unwrap_or(0.0);
            let action_usable = action.is_some_and(|a| !a.cancelled && !a.finished);

            let (root, feet, _facing_fwd) =
                snap.map(Self::root_of)
                    .unwrap_or((Mat4::IDENTITY, Vec3::ZERO, Vec3::Z));
            let outgoing = snap.map(|s| s.outgoing_scale).unwrap_or(1.0);
            let outgoing = if outgoing.is_finite() {
                outgoing
            } else {
                self.reject(1.0)
            };

            // 枚举本帧生效 hitbox（模板顺序）并缓存调试体积。
            let mut new_shapes: BTreeMap<String, WorldShape> = BTreeMap::new();
            let explicit_snapshot: BTreeMap<String, String> = {
                let st = self.actors.get(attacker).unwrap();
                st.explicit
                    .iter()
                    .map(|(k, v)| (k.clone(), v.attack_id.clone()))
                    .collect()
            };
            let mut active: Vec<(HitboxDef, String, WorldShape, Option<WorldShape>, bool)> =
                Vec::new();
            let mut debug_hitboxes: Vec<DebugVolume> = Vec::new();
            for hb in &spec.hitboxes {
                let phase_ok = phase_matches(hb.phase.as_deref(), state_phase.as_deref());
                let disabled = self
                    .actors
                    .get(attacker)
                    .is_some_and(|s| s.hitbox_disabled.contains(&hb.id));
                let window_hit = match (&hb.action, &hb.window) {
                    (Some(aid), Some([s, e])) if action_usable => {
                        action.is_some_and(|a| a.id == *aid)
                            && curr_elapsed >= *s
                            && prev_elapsed < *e
                    }
                    _ => false,
                };
                let explicit_hit = explicit_snapshot.contains_key(&hb.id);
                let active_state = phase_ok && !disabled && (window_hit || explicit_hit);
                let shape_world = snap.and_then(|s| {
                    let shape = CombatShape::from(&hb.shape);
                    let world = Self::raw_volume_shape(
                        &shape,
                        hb.offset,
                        hb.rotation_deg,
                        &hb.attach,
                        root,
                        s.pose.as_ref(),
                    );
                    if world.is_none() && active_state {
                        self.stats.missing_attach += 1;
                    }
                    world
                });
                if let Some(world) = shape_world {
                    debug_hitboxes.push(DebugVolume {
                        kind: "hitbox".to_string(),
                        actor: attacker.clone(),
                        id: hb.id.clone(),
                        active: active_state,
                        attach: hb.attach.clone(),
                        attach_source: attach_source(&hb.attach).to_string(),
                        phase: hb.phase.clone(),
                        shape: world,
                    });
                }
                if !phase_ok {
                    continue;
                }
                if disabled {
                    self.stats.suppressed_disabled += 1;
                    continue;
                }
                if !active_state {
                    continue;
                }
                if let Some(curr) = shape_world {
                    let prev = prev_shapes.get(&hb.id).copied();
                    new_shapes.insert(hb.id.clone(), curr);
                    let attack_id = explicit_snapshot
                        .get(&hb.id)
                        .cloned()
                        .or_else(|| hb.action.clone())
                        .unwrap_or_else(|| hb.id.clone());
                    active.push((hb.clone(), attack_id, curr, prev, window_hit));
                }
            }
            if let Some(entry) = debug_map.get_mut(attacker) {
                let mut combined = debug_hitboxes;
                combined.append(entry);
                *entry = combined;
            }
            active.sort_by(|a, b| a.0.id.cmp(&b.0.id));
            for item in &active {
                active_total += 1;
                if active_total > 256 {
                    self.stats.rejected_inputs += 1;
                    continue;
                }
                let (hb, attack_id, curr_shape, prev_shape, _) = item;
                self.stats.active_hitboxes += 1;
                let group = hb.hit_group.clone().unwrap_or_else(|| hb.id.clone());
                let hit_mask = {
                    let st = self.actors.get(attacker).unwrap();
                    self.resolve_mask(
                        hb.channels.as_ref(),
                        st.combat_channels.as_ref(),
                        snap.map(|s| s.channels.as_slice()).unwrap_or(&[]),
                    )
                };
                let hb_center = curr_shape.center();
                // 扫掠体：当前帧静态优先，否则用保守扫掠体（sweep=false 不扫掠）。
                let swept_shape = if hb.sweep {
                    prev_shape.map(|p| WorldShape::swept(&p, curr_shape))
                } else {
                    None
                };

                for target in &actor_names {
                    if target == attacker {
                        self.stats.suppressed_self += 1;
                        continue;
                    }
                    let target_snap = snap_map.get(target.as_str()).copied();
                    let (target_phase, invulnerable) = {
                        let ts = self.actors.get(target).unwrap();
                        (ts.phase.clone(), ts.is_invulnerable())
                    };
                    if invulnerable && !hb.ignore_invulnerable {
                        self.stats.suppressed_invulnerable += 1;
                        continue;
                    }
                    let hit_ledger_blocked = {
                        let as_ = self.actors.get(attacker).unwrap();
                        ledger_blocked(&as_.ledger, &group, &hb.id, target, self.world_time, hb)
                    };
                    if hit_ledger_blocked {
                        self.stats.suppressed_ledger += 1;
                        continue;
                    }
                    let Some(target_snap) = target_snap else {
                        continue;
                    };
                    let (t_root, t_feet, t_fwd) = Self::root_of(target_snap);
                    let target_spec = {
                        let ts = self.actors.get(target).unwrap();
                        ts.spec.clone()
                    };
                    let mut hurtboxes: Vec<&HurtboxDef> = target_spec.hurtboxes.iter().collect();
                    hurtboxes.sort_by(|a, b| a.id.cmp(&b.id));
                    for hb_def in hurtboxes {
                        if !phase_matches(hb_def.phase.as_deref(), target_phase.as_deref()) {
                            continue;
                        }
                        let enabled = {
                            let ts = self.actors.get(target).unwrap();
                            ts.hurtbox_enabled
                                .get(&hb_def.id)
                                .copied()
                                .unwrap_or(hb_def.enabled)
                        };
                        if !enabled {
                            self.stats.suppressed_disabled += 1;
                            continue;
                        }
                        let hurt_mask = {
                            let ts = self.actors.get(target).unwrap();
                            let override_ch = ts
                                .hurtbox_channel_overrides
                                .get(&hb_def.id)
                                .and_then(|v| v.as_ref());
                            // 运行期 hurtbox 频道覆盖优先于模板 channels。
                            self.resolve_mask(
                                override_ch,
                                hb_def.channels.as_ref(),
                                target_snap.channels.as_slice(),
                            )
                        };
                        if !hit_mask.contains_any(hurt_mask) {
                            self.stats.suppressed_channel += 1;
                            continue;
                        }
                        let shape = CombatShape::from(&hb_def.shape);
                        let Some(t_shape) = self.volume_shape(
                            &shape,
                            hb_def.offset,
                            hb_def.rotation_deg,
                            &hb_def.attach,
                            t_root,
                            target_snap.pose.as_ref(),
                        ) else {
                            continue;
                        };
                        self.stats.candidates += 1;
                        if !curr_shape.aabb().intersects(&t_shape.aabb())
                            && swept_shape.map_or(true, |s| !s.aabb().intersects(&t_shape.aabb()))
                        {
                            continue;
                        }
                        let hit = match curr_shape.overlap(&t_shape) {
                            Some(depth) => Some((depth, false)),
                            None => swept_shape
                                .and_then(|s| s.overlap(&t_shape))
                                .map(|d| (d, true)),
                        };
                        let Some((depth, swept)) = hit else {
                            continue;
                        };
                        self.stats.overlaps += 1;
                        let t_center = t_shape.center();
                        let normal = knockback_normal(feet, t_center, t_fwd);
                        let point = t_shape.surface_point_towards(hb_center);
                        let mut tags = hb.tags.clone();
                        for t in &hb_def.tags {
                            if !tags.contains(t) {
                                tags.push(t.clone());
                            }
                        }
                        contacts.push(Candidate {
                            contact: Contact {
                                attacker: attacker.clone(),
                                target: target.clone(),
                                hitbox_id: hb.id.clone(),
                                hurtbox_id: hb_def.id.clone(),
                                group: group.clone(),
                                attack_id: attack_id.clone(),
                                point,
                                normal,
                                swept,
                                tags,
                                outgoing_scale: outgoing,
                                attacker_pos: feet,
                                target_pos: t_feet,
                                target_facing: t_fwd,
                            },
                            priority: hb_def.priority,
                            depth,
                            hurtbox_id: hb_def.id.clone(),
                        });
                    }
                }
            }

            // 更新状态：动作游标 + 扫掠缓存。
            if let Some(st) = self.actors.get_mut(attacker) {
                match action {
                    Some(act) => {
                        st.prev_action_id = Some(act.id.clone());
                        st.prev_action_elapsed = act.elapsed;
                        st.prev_action_ended = act.cancelled || act.finished;
                    }
                    None => {
                        st.prev_action_id = None;
                        st.prev_action_elapsed = 0.0;
                        st.prev_action_ended = false;
                    }
                }
                st.prev_hitbox_shapes = new_shapes;
            }
        }

        // 同 (attacker,target,group) 聚合：priority 降序 → depth 降序 → hurtbox.id 升序。
        let mut groups: BTreeMap<(String, String, String), Candidate> = BTreeMap::new();
        for cand in contacts {
            let key = (
                cand.contact.attacker.clone(),
                cand.contact.target.clone(),
                cand.contact.group.clone(),
            );
            if let Some(existing) = groups.get_mut(&key) {
                let best = &*existing;
                let better = cand.priority > best.priority
                    || (cand.priority == best.priority && cand.depth > best.depth)
                    || (cand.priority == best.priority
                        && (cand.depth - best.depth).abs() <= 1e-6
                        && cand.hurtbox_id < best.hurtbox_id);
                let merged = merge_tags(&existing.contact.tags, &cand.contact.tags);
                if better {
                    *existing = Candidate {
                        contact: Contact {
                            tags: merged,
                            ..cand.contact
                        },
                        priority: cand.priority,
                        depth: cand.depth,
                        hurtbox_id: cand.hurtbox_id,
                    };
                } else {
                    existing.contact.tags = merged;
                }
            } else {
                groups.insert(key, cand);
            }
        }
        let mut ordered: Vec<(String, String, String)> = groups.keys().cloned().collect();
        ordered.sort();

        // 帧事件：先排空命令排队事件，再结算并追加。
        let mut events: Vec<CombatEvent> = std::mem::take(&mut self.pending);
        for key in ordered {
            let cand = groups.remove(&key).unwrap();
            self.process_contact(&cand.contact, &mut events);
        }
        // 结算后刷新调试体积 active：反映本帧命中导致的护盾/耐久破坏与 hitbox 禁用。
        for (actor, vols) in debug_map.iter_mut() {
            let Some(st) = self.actors.get(actor) else {
                continue;
            };
            for v in vols.iter_mut() {
                let phase_ok = phase_matches(v.phase.as_deref(), st.phase.as_deref());
                if v.kind == "hurtbox" {
                    let def_enabled = st.spec.hurtbox(&v.id).is_some_and(|d| d.enabled);
                    let enabled = st
                        .hurtbox_enabled
                        .get(&v.id)
                        .copied()
                        .unwrap_or(def_enabled);
                    v.active = phase_ok && enabled;
                } else {
                    let disabled = st.hitbox_disabled.contains(&v.id);
                    v.active = v.active && phase_ok && !disabled;
                }
            }
        }
        self.last_events = events.clone();
        self.debug_volumes = debug_map;
        events
    }
}

fn attach_source(attach: &str) -> &'static str {
    if attach == "root" {
        "root"
    } else if attach.starts_with("bone:") {
        "bone"
    } else if attach.starts_with("socket:") {
        "socket"
    } else {
        "missing"
    }
}

fn phase_matches(required: Option<&str>, current: Option<&str>) -> bool {
    match required {
        None => true,
        Some(p) => current == Some(p),
    }
}

fn horizontal(v: Vec3) -> Vec3 {
    let h = Vec3::new(v.x, 0.0, v.z);
    if h.length_squared() > 1e-12 {
        h.normalize()
    } else {
        Vec3::Z
    }
}

fn knockback_normal(attacker_pos: Vec3, target_center: Vec3, target_fwd: Vec3) -> Vec3 {
    let d = Vec3::new(
        target_center.x - attacker_pos.x,
        0.0,
        target_center.z - attacker_pos.z,
    );
    if d.length_squared() > 1e-12 {
        d.normalize()
    } else {
        horizontal(-target_fwd)
    }
}

fn ledger_blocked(
    ledger: &BTreeMap<(String, String, String), HitRecord>,
    group: &str,
    hitbox_id: &str,
    target: &str,
    world_time: f64,
    hb: &HitboxDef,
) -> bool {
    let key = (group.to_string(), hitbox_id.to_string(), target.to_string());
    let Some(rec) = ledger.get(&key) else {
        return false;
    };
    if hb.max_hits_per_target > 0 && rec.count >= hb.max_hits_per_target as u32 {
        return true;
    }
    hb.rehit_interval > 0.0 && world_time - rec.last_time + 1e-9 < hb.rehit_interval as f64
}

fn merge_tags(a: &[String], b: &[String]) -> Vec<String> {
    let mut out = a.to_vec();
    for t in b {
        if !out.contains(t) {
            out.push(t.clone());
        }
    }
    out
}
