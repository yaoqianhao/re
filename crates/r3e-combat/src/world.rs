//! 战斗判定世界 `CombatWorld`：绑定/命令/查询、时间窗激活、过滤、聚合与稳定排序。

use std::collections::BTreeMap;
use std::sync::Arc;

use r3e_core::{normalize_channels, ChannelRegistry};

use crate::schema::CombatSpec;
use crate::state::*;
use crate::validate::CombatError;

/// 战斗判定世界（纯内存、确定性、不写 Scene/StateHash）。
pub struct CombatWorld {
    pub(crate) actors: BTreeMap<String, ActorState>,
    pub(crate) registry: ChannelRegistry,
    pub(crate) frame: u64,
    pub(crate) world_time: f64,
    pub(crate) next_seq: u64,
    pub(crate) last_events: Vec<CombatEvent>,
    pub(crate) pending: Vec<CombatEvent>,
    pub(crate) stats: CombatStats,
    pub(crate) debug_volumes: BTreeMap<String, Vec<DebugVolume>>,
}

impl Default for CombatWorld {
    fn default() -> Self {
        Self::new()
    }
}

impl CombatWorld {
    pub fn new() -> Self {
        Self {
            actors: BTreeMap::new(),
            registry: ChannelRegistry::new(),
            frame: 0,
            world_time: 0.0,
            next_seq: 1,
            last_events: Vec::new(),
            pending: Vec::new(),
            stats: CombatStats::default(),
            debug_volumes: BTreeMap::new(),
        }
    }

    /// 注入场景频道注册表（与物理/渲染同一份）。
    pub fn set_channel_registry(&mut self, registry: ChannelRegistry) {
        self.registry = registry;
    }

    pub fn channel_registry(&self) -> &ChannelRegistry {
        &self.registry
    }

    pub(crate) fn reserve_seq(&mut self) -> u64 {
        let s = self.next_seq;
        self.next_seq += 1;
        s
    }

    pub(crate) fn push_pending(&mut self, ev: CombatEvent) {
        self.pending.push(ev);
    }

    // ------------------------------------------------------------ 绑定与命令

    /// 绑定 actor 到模板（校验；重复绑定重建运行态）。actor 名不能为空。
    pub fn bind(&mut self, actor: &str, spec: Arc<CombatSpec>) -> Result<(), CombatError> {
        if actor.trim().is_empty() {
            self.stats.rejected_inputs += 1;
            return Err(CombatError::new("actor", "actor 名不能为空"));
        }
        if let Err(e) = spec.validate() {
            self.stats.rejected_inputs += 1;
            return Err(e);
        }
        self.actors.insert(actor.to_string(), ActorState::new(spec));
        Ok(())
    }

    pub fn bind_spec(&mut self, actor: &str, spec: CombatSpec) -> Result<(), CombatError> {
        self.bind(actor, Arc::new(spec))
    }

    pub fn unbind(&mut self, actor: &str) -> bool {
        self.debug_volumes.remove(actor);
        self.actors.remove(actor).is_some()
    }

    /// 清空全部运行态（场景重载）。
    pub fn clear(&mut self) {
        self.actors.clear();
        self.debug_volumes.clear();
        self.last_events.clear();
        self.pending.clear();
        self.stats = CombatStats::default();
        self.frame = 0;
        self.world_time = 0.0;
        self.next_seq = 1;
    }

    pub(crate) fn reject<T>(&mut self, value: T) -> T {
        self.stats.rejected_inputs += 1;
        value
    }

    fn validate_channel_names(&self, names: &[String]) -> bool {
        self.registry.mask_for_names(names).is_ok()
    }

    /// 覆盖 actor 战斗频道；`None` 或空 = 恢复继承。
    pub fn set_channels(&mut self, actor: &str, channels: Option<&[String]>) -> bool {
        let valid = channels.map_or(true, |c| {
            normalize_channels(c.iter().map(|s| s.as_str())).is_empty()
                || self.validate_channel_names(c)
        });
        if !valid {
            return self.reject(false);
        }
        let Some(state) = self.actors.get_mut(actor) else {
            return self.reject(false);
        };
        let normalized = channels.map(|c| normalize_channels(c.iter().map(|s| s.as_str())));
        state.combat_channels = normalized.filter(|v| !v.is_empty());
        true
    }

    /// 覆盖单个 hurtbox 的频道；`None` 或空 = 恢复继承。
    pub fn set_hurtbox_channels(
        &mut self,
        actor: &str,
        hurtbox: &str,
        channels: Option<&[String]>,
    ) -> bool {
        let valid = channels.map_or(true, |c| {
            normalize_channels(c.iter().map(|s| s.as_str())).is_empty()
                || self.validate_channel_names(c)
        });
        if !valid {
            return self.reject(false);
        }
        let Some(state) = self.actors.get_mut(actor) else {
            return self.reject(false);
        };
        if state.spec.hurtbox(hurtbox).is_none() {
            return self.reject(false);
        }
        let normalized = channels.map(|c| normalize_channels(c.iter().map(|s| s.as_str())));
        match normalized.filter(|v| !v.is_empty()) {
            Some(v) => {
                state
                    .hurtbox_channel_overrides
                    .insert(hurtbox.to_string(), Some(v));
            }
            None => {
                state.hurtbox_channel_overrides.remove(hurtbox);
            }
        }
        true
    }

    /// 开关某受击部位；重新启用时发 `hurtbox_broken`(active=true) 通知。
    pub fn set_hurtbox_enabled(&mut self, actor: &str, hurtbox: &str, enabled: bool) -> bool {
        let frame = self.frame;
        let Some(state) = self.actors.get_mut(actor) else {
            return self.reject(false);
        };
        let Some(def) = state.spec.hurtbox(hurtbox).cloned() else {
            return self.reject(false);
        };
        let prev = *state.hurtbox_enabled.get(hurtbox).unwrap_or(&def.enabled);
        state.hurtbox_enabled.insert(hurtbox.to_string(), enabled);
        if enabled && !prev {
            let resource = def
                .durability
                .as_ref()
                .map(|d| d.resource.clone())
                .unwrap_or_default();
            let seq = self.next_seq;
            self.next_seq += 1;
            self.push_pending(CombatEvent::Notice(CombatNotice {
                seq,
                frame,
                kind: "hurtbox_broken".to_string(),
                actor: actor.to_string(),
                id: hurtbox.to_string(),
                resource,
                active: true,
            }));
        }
        true
    }

    /// 开启/关闭防御（Guarding）。无 guard 配置或在 HitStun/GuardBroken 中置 true 被拒绝。
    pub fn set_guard(&mut self, actor: &str, enabled: bool) -> bool {
        let Some(state) = self.actors.get_mut(actor) else {
            return self.reject(false);
        };
        if enabled {
            if !state.has_guard() {
                return self.reject(false);
            }
            if matches!(
                state.defense_state(),
                DefenseState::HitStun | DefenseState::GuardBroken
            ) {
                return self.reject(false);
            }
        }
        state.guard_enabled = enabled;
        true
    }

    /// 无敌帧：`enabled && duration <= 0` 为常驻；`enabled == false` 立即清除。
    pub fn set_invulnerable(&mut self, actor: &str, enabled: bool, duration: f32) -> bool {
        if !duration.is_finite() {
            return self.reject(false);
        }
        let Some(state) = self.actors.get_mut(actor) else {
            return self.reject(false);
        };
        if !enabled {
            state.invulnerable_remaining = 0.0;
            state.invulnerable_permanent = false;
            return true;
        }
        if duration <= 0.0 {
            state.invulnerable_permanent = true;
        } else {
            state.invulnerable_permanent = false;
            state.invulnerable_remaining = duration;
        }
        true
    }

    /// 显式激活 hitbox（持续到 deactivate）。
    pub fn activate(&mut self, actor: &str, hitbox: &str, attack_id: Option<&str>) -> bool {
        self.activate_inner(actor, hitbox, attack_id, None)
    }

    /// 显式激活 hitbox 并指定持续秒数。
    pub fn activate_for(
        &mut self,
        actor: &str,
        hitbox: &str,
        attack_id: Option<&str>,
        duration: f32,
    ) -> bool {
        if !duration.is_finite() || duration <= 0.0 {
            return self.reject(false);
        }
        self.activate_inner(actor, hitbox, attack_id, Some(duration))
    }

    fn activate_inner(
        &mut self,
        actor: &str,
        hitbox: &str,
        attack_id: Option<&str>,
        duration: Option<f32>,
    ) -> bool {
        let Some(state) = self.actors.get_mut(actor) else {
            return self.reject(false);
        };
        let Some(def) = state.spec.hitbox(hitbox) else {
            return self.reject(false);
        };
        let attack = attack_id
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| def.id.clone());
        state.explicit.insert(
            hitbox.to_string(),
            ExplicitActivation {
                attack_id: attack,
                remaining: duration,
            },
        );
        true
    }

    pub fn deactivate(&mut self, actor: &str, hitbox: &str) -> bool {
        let Some(state) = self.actors.get_mut(actor) else {
            return self.reject(false);
        };
        if state.spec.hitbox(hitbox).is_none() {
            return self.reject(false);
        }
        state.explicit.remove(hitbox);
        true
    }

    /// 清命中台账与显式激活（允许同一攻击再次命中）。
    pub fn reset_hits(&mut self, actor: &str) -> bool {
        let Some(state) = self.actors.get_mut(actor) else {
            return self.reject(false);
        };
        state.clear_ledger();
        true
    }

    /// 清累计计数（不影响台账与资源）。
    pub fn reset_counters(&mut self, actor: &str) -> bool {
        let Some(state) = self.actors.get_mut(actor) else {
            return self.reject(false);
        };
        state.counters = HitCounters::default();
        true
    }

    /// 设置资源值（夹紧 [min,max]），发 `source="script"` 资源事件。
    pub fn set_resource(&mut self, actor: &str, resource: &str, value: f32) -> bool {
        if !value.is_finite() {
            return self.reject(false);
        }
        let Some(state) = self.actors.get(actor) else {
            return self.reject(false);
        };
        let Some(def) = state.spec.resource(resource).cloned() else {
            return self.reject(false);
        };
        let before = *state.resources.get(resource).unwrap_or(&0.0);
        let after = value.clamp(def.min, def.max);
        self.actors
            .get_mut(actor)
            .unwrap()
            .resources
            .insert(resource.to_string(), after);
        self.emit_resource_change(actor, resource, &def, before, after, "script", None, None);
        true
    }

    /// 增减资源。
    pub fn add_resource(&mut self, actor: &str, resource: &str, delta: f32) -> bool {
        if !delta.is_finite() {
            return self.reject(false);
        }
        let Some(state) = self.actors.get(actor) else {
            return self.reject(false);
        };
        let Some(def) = state.spec.resource(resource).cloned() else {
            return self.reject(false);
        };
        let current = *state.resources.get(resource).unwrap_or(&def.min);
        self.set_resource(actor, resource, current + delta)
    }

    /// 恢复资源到 initial（缺省 max）。
    pub fn reset_resource(&mut self, actor: &str, resource: &str) -> bool {
        let Some(state) = self.actors.get(actor) else {
            return self.reject(false);
        };
        let Some(def) = state.spec.resource(resource).cloned() else {
            return self.reject(false);
        };
        let v = def.initial.unwrap_or(def.max);
        self.set_resource(actor, resource, v)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn emit_resource_change(
        &mut self,
        actor: &str,
        resource: &str,
        def: &crate::schema::ResourceDef,
        before: f32,
        after: f32,
        source: &str,
        hit_seq: Option<u64>,
        link: Option<&str>,
    ) {
        let seq = self.reserve_seq();
        let frame = self.frame;
        self.push_pending(CombatEvent::Resource(ResourceEvent {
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

    // ------------------------------------------------------------ 阶段（Boss 多阶段）

    /// 读取 actor 当前阶段名。
    pub fn phase(&self, actor: &str) -> Option<&str> {
        self.actors.get(actor)?.phase.as_deref()
    }

    /// actor 当前绑定的模板 id（表现层按事件反查模板与 hitbox 配置用）。
    pub fn template_id(&self, actor: &str) -> Option<&str> {
        self.actors.get(actor).map(|s| s.spec.id.as_str())
    }

    /// 切换 actor 阶段（None = 清除阶段）。校验：非空、≤32 字符、无空白；若模板声明了
    /// `phases` 则必须在表内。切换成功时清命中台账与显式激活，并追加 `phase_changed` 通知；
    /// 资源、防御条、计时器与累计计数保留。
    pub fn set_phase(&mut self, actor: &str, phase: Option<&str>) -> bool {
        let Some(state) = self.actors.get(actor) else {
            return self.reject(false);
        };
        let spec = state.spec.clone();
        let new_phase = match phase {
            None => None,
            Some(name) => {
                if name.trim().is_empty()
                    || name.chars().count() > 32
                    || name.chars().any(|c| c.is_whitespace() || c.is_control())
                {
                    return self.reject(false);
                }
                if !spec.phases.is_empty() && !spec.phases.iter().any(|p| p == name) {
                    return self.reject(false);
                }
                Some(name.to_string())
            }
        };
        let state = self.actors.get_mut(actor).unwrap();
        let changed = state.phase != new_phase;
        if changed {
            state.phase = new_phase.clone();
            state.reset_attack_instance();
        }
        let frame = self.frame;
        let seq = self.reserve_seq();
        self.push_pending(CombatEvent::Notice(CombatNotice {
            seq,
            frame,
            kind: "phase_changed".to_string(),
            actor: actor.to_string(),
            id: new_phase.unwrap_or_default(),
            resource: String::new(),
            active: true,
        }));
        true
    }

    // ------------------------------------------------------------ 查询

    pub fn events(&self) -> &[CombatEvent] {
        &self.last_events
    }

    pub fn stats(&self) -> &CombatStats {
        &self.stats
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    pub fn state(&self, actor: &str) -> Option<CombatState> {
        self.actors.get(actor).map(|s| s.snapshot_state())
    }

    pub fn counters(&self, actor: &str) -> Option<&HitCounters> {
        self.actors.get(actor).map(|s| &s.counters)
    }

    pub fn bound_actors(&self) -> Vec<String> {
        self.actors.keys().cloned().collect()
    }

    /// 调试体积快照（最近一次 `resolve_frame` 缓存的世界空间 hitbox/hurtbox）。
    ///
    /// `actor = None` 返回全部已绑定 actor（按 actor 名升序）；`Some(name)` 只返回该 actor。
    /// 包含未激活/阶段不匹配的体积（`active = false`），便于调试与可视化。
    pub fn debug_boxes(&self, actor: Option<&str>) -> Vec<DebugVolume> {
        match actor {
            Some(name) => self.debug_volumes.get(name).cloned().unwrap_or_default(),
            None => self.debug_volumes.values().flatten().cloned().collect(),
        }
    }
}
