//! 运行态数据结构、每帧输入快照与事件/统计定义。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::Vec3;
use r3e_core::PoseSnapshot;

use crate::schema::CombatSpec;
use crate::shape::WorldShape;

/// 防御状态（查询与事件中的稳定字符串：none / guarding / hitstun / blockstun / guard_broken）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DefenseState {
    #[default]
    None,
    Guarding,
    HitStun,
    BlockStun,
    GuardBroken,
}

impl DefenseState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Guarding => "guarding",
            Self::HitStun => "hitstun",
            Self::BlockStun => "blockstun",
            Self::GuardBroken => "guard_broken",
        }
    }
}

/// actor 根姿态（与运动模板一致：+Z 为 0°，朝向角单位度）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RootPose {
    pub feet: Vec3,
    pub facing_deg: f32,
}

/// 当前运动动作快照（来自 MotionOutput.action）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ActionSnapshot {
    pub id: String,
    pub elapsed: f32,
    pub duration: f32,
    pub cancelled: bool,
    pub finished: bool,
}

/// 每帧输入：一个已绑定 actor 的姿态与运动/频道信息。
#[derive(Debug, Clone, PartialEq)]
pub struct ActorSnapshot {
    pub actor: String,
    pub root: Option<RootPose>,
    pub pose: Option<PoseSnapshot>,
    pub action: Option<ActionSnapshot>,
    /// 运动 active_channels 或场景节点频道（生效碰撞频道）；空 = 回退 default。
    pub channels: Vec<String>,
    /// 属性模型 outgoing_scale（未启用 = 1.0）。
    pub outgoing_scale: f32,
}

impl ActorSnapshot {
    /// 仅给定根位置与朝向的最小快照。
    pub fn new(actor: impl Into<String>, feet: Vec3, facing_deg: f32) -> Self {
        Self {
            actor: actor.into(),
            root: Some(RootPose { feet, facing_deg }),
            pose: None,
            action: None,
            channels: Vec::new(),
            outgoing_scale: 1.0,
        }
    }

    pub fn with_action(mut self, action: ActionSnapshot) -> Self {
        self.action = Some(action);
        self
    }

    pub fn with_channels(mut self, channels: &[&str]) -> Self {
        self.channels = channels.iter().map(|s| s.to_string()).collect();
        self
    }

    pub fn with_pose(mut self, pose: PoseSnapshot) -> Self {
        self.pose = Some(pose);
        self
    }

    pub fn with_outgoing_scale(mut self, scale: f32) -> Self {
        self.outgoing_scale = scale;
        self
    }
}

/// 战斗事件（同帧按发射顺序缓存，`seq` 全局递增）。
#[derive(Debug, Clone, PartialEq)]
pub enum CombatEvent {
    Hit(HitEvent),
    Block(BlockEvent),
    Resource(ResourceEvent),
    Notice(CombatNotice),
}

impl CombatEvent {
    pub fn seq(&self) -> u64 {
        match self {
            Self::Hit(e) => e.seq,
            Self::Block(e) => e.seq,
            Self::Resource(e) => e.seq,
            Self::Notice(e) => e.seq,
        }
    }
}

/// 命中事件（因子分解 + 响应/连段修正 + 累计计数）。
#[derive(Debug, Clone, PartialEq)]
pub struct HitEvent {
    pub seq: u64,
    pub frame: u64,
    pub attacker: String,
    pub target: String,
    pub attack_id: String,
    pub hitbox_id: String,
    pub hurtbox_id: String,
    pub group: String,
    pub point: Vec3,
    /// 击退方向：攻击者 → 目标 hurtbox 中心（水平单位向量；退化取目标朝向反向）。
    pub normal: Vec3,
    pub damage_type: String,
    pub element: Option<String>,
    pub base_damage: f32,
    pub hurtbox_multiplier: f32,
    pub hitzone_multiplier: f32,
    pub affinity_multiplier: f32,
    pub outgoing_scale: f32,
    pub raw_damage: f32,
    pub absorbed_damage: f32,
    pub damage: f32,
    pub combo_damage_scale: f32,
    pub combo_hitstun_scale: f32,
    pub hitstun: f32,
    pub hitstop: f32,
    pub knockback_speed: f32,
    pub target_defense_after: String,
    pub hit_index: u32,
    pub target_received_total: u32,
    pub target_combo_hits: u32,
    pub swept: bool,
    pub tags: Vec<String>,
    pub payload: Option<String>,
}

/// 格挡事件。
#[derive(Debug, Clone, PartialEq)]
pub struct BlockEvent {
    pub seq: u64,
    pub frame: u64,
    pub attacker: String,
    pub target: String,
    pub attack_id: String,
    pub hitbox_id: String,
    pub hurtbox_id: String,
    pub group: String,
    pub point: Vec3,
    pub normal: Vec3,
    pub damage_type: String,
    pub element: Option<String>,
    pub raw_damage: f32,
    pub chip_damage: f32,
    pub guard_damage: f32,
    pub guard_before: f32,
    pub guard_after: f32,
    pub guard_broken: bool,
    pub combo_guard_scale: f32,
    pub combo_blockstun_scale: f32,
    pub blockstun: f32,
    pub hitstop: f32,
    pub knockback_speed: f32,
    pub target_defense_after: String,
    pub hit_index: u32,
    pub target_blocked_total: u32,
    pub swept: bool,
    pub tags: Vec<String>,
    pub payload: Option<String>,
}

/// 资源变化事件。
#[derive(Debug, Clone, PartialEq)]
pub struct ResourceEvent {
    pub seq: u64,
    pub frame: u64,
    pub actor: String,
    pub resource: String,
    pub before: f32,
    pub after: f32,
    pub delta: f32,
    pub depleted: bool,
    pub source: String,
    pub hit_seq: Option<u64>,
    pub link: Option<String>,
    pub tags: Vec<String>,
}

/// 通知事件：hurtbox_broken / hitbox_disabled / guard_broken / guard_recovered / phase_changed。
#[derive(Debug, Clone, PartialEq)]
pub struct CombatNotice {
    pub seq: u64,
    pub frame: u64,
    pub kind: String,
    pub actor: String,
    pub id: String,
    pub resource: String,
    pub active: bool,
}

/// 累计统计（每 actor 一份）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HitCounters {
    pub received_total: u32,
    pub dealt_total: u32,
    pub received_by_hurtbox: BTreeMap<String, u32>,
    pub received_by_tag: BTreeMap<String, u32>,
    pub received_by_damage_type: BTreeMap<String, u32>,
    pub received_by_attacker: BTreeMap<String, u32>,
    pub combo_hits: u32,
    pub combo_timer: f32,
    pub last_hit_frame: Option<u64>,
    pub blocked_total: u32,
    pub blocked_by_hurtbox: BTreeMap<String, u32>,
    pub guard_breaks: u32,
}

/// 全局统计。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CombatStats {
    pub frames: u64,
    pub active_hitboxes: u64,
    pub candidates: u64,
    pub overlaps: u64,
    pub hits: u64,
    pub blocks: u64,
    pub guard_breaks: u64,
    pub suppressed_ledger: u64,
    pub suppressed_invulnerable: u64,
    pub suppressed_channel: u64,
    pub suppressed_self: u64,
    pub suppressed_disabled: u64,
    pub missing_attach: u64,
    pub rejected_inputs: u64,
}

/// 只读状态查询结果。
#[derive(Debug, Clone, PartialEq)]
pub struct CombatState {
    pub template_id: String,
    pub phase: Option<String>,
    pub defense: DefenseState,
    pub guard_enabled: bool,
    pub resources: BTreeMap<String, f32>,
    pub hurtbox_enabled: BTreeMap<String, bool>,
    pub hitbox_disabled: BTreeSet<String>,
    pub hitstun_remaining: f32,
    pub blockstun_remaining: f32,
    pub hitstop_remaining: f32,
    pub guard_break_remaining: f32,
    pub guard_break_immunity_remaining: f32,
    pub guard_regen_delay_remaining: f32,
    pub invulnerable_remaining: f32,
    pub invulnerable_permanent: bool,
    pub combat_channels: Option<Vec<String>>,
    pub explicit_active: Vec<String>,
    pub counters: HitCounters,
}

/// 调试体积快照（世界空间）：每帧结算后缓存的全部 hitbox/hurtbox，含未激活/阶段不匹配者。
#[derive(Debug, Clone, PartialEq)]
pub struct DebugVolume {
    /// `"hitbox"` / `"hurtbox"`。
    pub kind: String,
    pub actor: String,
    pub id: String,
    /// 本帧是否参与判定（阶段匹配、未禁用/未破坏、时间窗或显式激活命中）。
    pub active: bool,
    /// 模板声明的附着点（`root` / `bone:<name>` / `socket:<name>`）。
    pub attach: String,
    /// 实际解析到的附着点来源（`root` / `bone` / `socket`）。
    pub attach_source: String,
    /// 模板声明的阶段（`None` = 任意阶段常驻）。
    pub phase: Option<String>,
    /// 世界空间形状。
    pub shape: WorldShape,
}

/// 命中台账记录。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct HitRecord {
    pub count: u32,
    pub last_frame: u64,
    pub last_time: f64,
}

/// 显式激活。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ExplicitActivation {
    pub attack_id: String,
    pub remaining: Option<f32>,
}

/// 每个已绑定 actor 的运行态。
pub(crate) struct ActorState {
    pub spec: Arc<CombatSpec>,
    pub phase: Option<String>,
    pub combat_channels: Option<Vec<String>>,
    pub hurtbox_channel_overrides: BTreeMap<String, Option<Vec<String>>>,
    pub resources: BTreeMap<String, f32>,
    pub hurtbox_enabled: BTreeMap<String, bool>,
    pub hitbox_disabled: BTreeSet<String>,
    pub counters: HitCounters,
    pub ledger: BTreeMap<(String, String, String), HitRecord>,
    pub explicit: BTreeMap<String, ExplicitActivation>,
    pub prev_hitbox_shapes: BTreeMap<String, WorldShape>,
    pub prev_action_id: Option<String>,
    pub prev_action_elapsed: f32,
    pub prev_action_ended: bool,
    pub guard_enabled: bool,
    pub hitstun_remaining: f32,
    pub blockstun_remaining: f32,
    pub hitstop_remaining: f32,
    pub guard_break_remaining: f32,
    pub guard_break_immunity_remaining: f32,
    pub guard_regen_delay_remaining: f32,
    pub invulnerable_remaining: f32,
    pub invulnerable_permanent: bool,
}

impl ActorState {
    pub fn new(spec: Arc<CombatSpec>) -> Self {
        let mut resources = BTreeMap::new();
        for r in &spec.resources {
            let v = r.initial.unwrap_or(r.max).clamp(r.min, r.max);
            resources.insert(r.id.clone(), v);
        }
        let mut hurtbox_enabled = BTreeMap::new();
        for hb in &spec.hurtboxes {
            hurtbox_enabled.insert(hb.id.clone(), hb.enabled);
        }
        Self {
            spec,
            phase: None,
            combat_channels: None,
            hurtbox_channel_overrides: BTreeMap::new(),
            resources,
            hurtbox_enabled,
            hitbox_disabled: BTreeSet::new(),
            counters: HitCounters::default(),
            ledger: BTreeMap::new(),
            explicit: BTreeMap::new(),
            prev_hitbox_shapes: BTreeMap::new(),
            prev_action_id: None,
            prev_action_elapsed: 0.0,
            prev_action_ended: false,
            guard_enabled: false,
            hitstun_remaining: 0.0,
            blockstun_remaining: 0.0,
            hitstop_remaining: 0.0,
            guard_break_remaining: 0.0,
            guard_break_immunity_remaining: 0.0,
            guard_regen_delay_remaining: 0.0,
            invulnerable_remaining: 0.0,
            invulnerable_permanent: false,
        }
    }

    pub fn defense_state(&self) -> DefenseState {
        if self.guard_break_remaining > 0.0 {
            DefenseState::GuardBroken
        } else if self.hitstun_remaining > 0.0 {
            DefenseState::HitStun
        } else if self.blockstun_remaining > 0.0 {
            DefenseState::BlockStun
        } else if self.guard_enabled {
            DefenseState::Guarding
        } else {
            DefenseState::None
        }
    }

    pub fn is_invulnerable(&self) -> bool {
        self.invulnerable_permanent || self.invulnerable_remaining > 0.0
    }

    /// 清命中台账、显式激活与扫掠缓存（新攻击实例）。
    pub fn reset_attack_instance(&mut self) {
        self.ledger.clear();
        self.explicit.clear();
        self.prev_hitbox_shapes.clear();
    }

    /// 只清命中台账（保留显式激活与扫掠缓存）。
    pub fn clear_ledger(&mut self) {
        self.ledger.clear();
    }

    /// 每帧开头：计时器递减到 0。
    pub fn tick_timers(&mut self, dt: f32) {
        let dt = dt.max(0.0);
        fn dec(v: &mut f32, dt: f32) {
            *v = (*v - dt).max(0.0);
        }
        dec(&mut self.hitstun_remaining, dt);
        dec(&mut self.blockstun_remaining, dt);
        dec(&mut self.hitstop_remaining, dt);
        dec(&mut self.guard_break_remaining, dt);
        dec(&mut self.guard_break_immunity_remaining, dt);
        dec(&mut self.guard_regen_delay_remaining, dt);
        if !self.invulnerable_permanent {
            dec(&mut self.invulnerable_remaining, dt);
        }
        dec(&mut self.counters.combo_timer, dt);
    }

    /// 每帧开头：资源恢复（防御条在 regen 延迟内暂停；不刷事件）。
    pub fn regenerate(&mut self, dt: f32) {
        let dt = dt.max(0.0);
        let guard_res = self.spec.guard.as_ref().map(|g| g.resource.clone());
        for def in &self.spec.resources {
            if def.regen_per_sec <= 0.0 {
                continue;
            }
            if let Some(res) = &guard_res {
                if *res == def.id && self.guard_regen_delay_remaining > 0.0 {
                    continue;
                }
            }
            if let Some(v) = self.resources.get_mut(&def.id) {
                *v = (*v + def.regen_per_sec * dt).clamp(def.min, def.max);
            }
        }
    }

    pub fn has_guard(&self) -> bool {
        self.spec.guard.is_some()
    }

    pub fn snapshot_state(&self) -> CombatState {
        CombatState {
            template_id: self.spec.id.clone(),
            phase: self.phase.clone(),
            defense: self.defense_state(),
            guard_enabled: self.guard_enabled,
            resources: self.resources.clone(),
            hurtbox_enabled: self.hurtbox_enabled.clone(),
            hitbox_disabled: self.hitbox_disabled.clone(),
            hitstun_remaining: self.hitstun_remaining,
            blockstun_remaining: self.blockstun_remaining,
            hitstop_remaining: self.hitstop_remaining,
            guard_break_remaining: self.guard_break_remaining,
            guard_break_immunity_remaining: self.guard_break_immunity_remaining,
            guard_regen_delay_remaining: self.guard_regen_delay_remaining,
            invulnerable_remaining: self.invulnerable_remaining,
            invulnerable_permanent: self.invulnerable_permanent,
            combat_channels: self.combat_channels.clone(),
            explicit_active: self.explicit.keys().cloned().collect(),
            counters: self.counters.clone(),
        }
    }
}
