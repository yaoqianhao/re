//! 攻击受击判定能力面（Hitbox / Hurtbox）：脚本与宿主侧看到的 `combat_*` 接口。
//!
//! 与 [`ActionMotionHost`](super::action_motion::ActionMotionHost) 同一套路：
//! `r3e-core` 只声明诉求 / 应答 / 默认方法与扁平 DTO，真实现落在 `r3e-runtime`
//! 的 `combat_host` 适配器（模板扫描、快照收集、帧末自动结算在那一侧），
//! `r3e-script` 不依赖 `r3e-combat`。
//!
//! 硬约束：
//! * DTO 只用 `f64` / `[f64; N]` / `bool` / `u32` / `u64` / `String` / 固定结构，
//!   不出现 `glam` / `Rc` / `serde_json::Value`；
//! * 默认实现与空实现永不 panic：未注入时全部查询返回空 / `false` / 零统计。

use std::any::Any;

/// 脚本 / 宿主对战斗判定运行时的全部诉求。
#[derive(Debug)]
pub enum CombatReq<'a> {
    /// 按模板 id 绑定 actor（重复绑定重建运行态）。
    Bind { actor: &'a str, template: &'a str },
    /// 丢弃绑定。
    Unbind { actor: &'a str },
    /// actor 战斗频道覆盖；`None` 或空数组 = 清除覆盖恢复继承。
    SetChannels {
        actor: &'a str,
        channels: Option<&'a [String]>,
    },
    /// 按 hurtbox 覆盖频道；`None` / 空 = 恢复继承。
    SetHurtboxChannels {
        actor: &'a str,
        hurtbox: &'a str,
        channels: Option<&'a [String]>,
    },
    /// 开关某受击部位。
    SetHurtboxEnabled {
        actor: &'a str,
        hurtbox: &'a str,
        enabled: bool,
    },
    /// 开启 / 关闭防御（Guarding）。
    SetGuard { actor: &'a str, enabled: bool },
    /// 无敌帧：`enabled && duration <= 0` 为常驻。
    SetInvulnerable {
        actor: &'a str,
        enabled: bool,
        duration: f64,
    },
    /// 切换 Boss 阶段（`None` = 清除阶段）。
    SetPhase {
        actor: &'a str,
        phase: Option<&'a str>,
    },
    /// 显式开启攻击窗。
    Activate {
        actor: &'a str,
        hitbox: &'a str,
        attack_id: Option<&'a str>,
    },
    /// 显式关闭攻击窗。
    Deactivate { actor: &'a str, hitbox: &'a str },
    /// 清命中台账（允许同动作再次命中）。
    ResetHits { actor: &'a str },
    /// 清累计计数。
    ResetCounters { actor: &'a str },
    /// 设置资源值（夹紧 `[min,max]`）。
    SetResource {
        actor: &'a str,
        resource: &'a str,
        value: f64,
    },
    /// 增减资源。
    AddResource {
        actor: &'a str,
        resource: &'a str,
        delta: f64,
    },
    /// 恢复资源到 initial。
    ResetResource { actor: &'a str, resource: &'a str },
    /// 显式同帧结算（带帧号去重）。
    ResolveFrame { dt: f64 },
    /// 最近一次结算事件缓存。
    Events,
    /// 只读状态查询。
    State { actor: &'a str },
    /// 累计统计查询。
    Counters { actor: &'a str },
    /// 全局统计。
    Stats,
    /// 调试体积快照（`None` = 全部 actor）。
    DebugBoxes { actor: Option<&'a str> },
    /// 清运行态（场景重载）。
    Clear,
}

/// 诉求的应答。
#[derive(Debug, Clone, PartialEq)]
pub enum CombatRsp {
    /// 成功 / 失败。
    Bool(bool),
    /// 事件列表。
    Events(Vec<CombatEventDto>),
    /// 状态查询。
    State(Box<CombatStateDto>),
    /// 累计计数查询。
    Counters(Box<HitCountersDto>),
    /// 全局统计。
    Stats(CombatStatsDto),
    /// 调试体积列表。
    DebugBoxes(Vec<CombatVolumeDto>),
    /// 无返回。
    Unit,
}

/// 命中 / 格挡 / 资源 / 通知事件 DTO（扁平，脚本映射成 Rhai Map，键集合固定齐全）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CombatEventDto {
    /// `"hit"` / `"block"` / `"resource"` / `"notice"`。
    pub kind: String,
    pub seq: u64,
    pub frame: u64,
    pub attacker: String,
    pub target: String,
    pub attack_id: String,
    pub hitbox_id: String,
    pub hurtbox_id: String,
    pub group: String,
    pub point: [f64; 3],
    pub normal: [f64; 3],
    pub damage_type: String,
    pub element: Option<String>,
    pub base_damage: f64,
    pub hurtbox_multiplier: f64,
    pub hitzone_multiplier: f64,
    pub affinity_multiplier: f64,
    pub outgoing_scale: f64,
    pub raw_damage: f64,
    pub absorbed_damage: f64,
    pub damage: f64,
    pub combo_damage_scale: f64,
    pub combo_hitstun_scale: f64,
    pub hitstun: f64,
    pub hitstop: f64,
    pub knockback_speed: f64,
    pub target_defense_after: String,
    // block 专属（其余 kind 为零值）
    pub chip_damage: f64,
    pub guard_damage: f64,
    pub guard_before: f64,
    pub guard_after: f64,
    pub guard_broken: bool,
    pub combo_guard_scale: f64,
    pub combo_blockstun_scale: f64,
    pub blockstun: f64,
    pub target_blocked_total: u32,
    pub hit_index: u32,
    pub target_received_total: u32,
    pub target_combo_hits: u32,
    pub swept: bool,
    pub tags: Vec<String>,
    pub payload: Option<String>,
    // resource 专属
    pub actor: String,
    pub resource: String,
    pub before: f64,
    pub after: f64,
    pub delta: f64,
    pub depleted: bool,
    pub source: String,
    pub hit_seq: Option<u64>,
    pub link: Option<String>,
    // notice 专属
    pub notice_kind: String,
    pub notice_id: String,
    pub notice_active: bool,
}

/// 累计统计 DTO。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HitCountersDto {
    pub received_total: u32,
    pub dealt_total: u32,
    pub received_by_hurtbox: Vec<(String, u32)>,
    pub received_by_tag: Vec<(String, u32)>,
    pub received_by_damage_type: Vec<(String, u32)>,
    pub received_by_attacker: Vec<(String, u32)>,
    pub combo_hits: u32,
    pub combo_timer: f64,
    pub last_hit_frame: Option<u64>,
    pub blocked_total: u32,
    pub blocked_by_hurtbox: Vec<(String, u32)>,
    pub guard_breaks: u32,
}

/// 只读状态 DTO。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CombatStateDto {
    pub actor: String,
    pub template_id: String,
    pub phase: Option<String>,
    pub defense: String,
    pub guard_enabled: bool,
    pub resources: Vec<(String, f64)>,
    pub hurtbox_enabled: Vec<(String, bool)>,
    pub hitbox_disabled: Vec<String>,
    pub hitstun_remaining: f64,
    pub blockstun_remaining: f64,
    pub hitstop_remaining: f64,
    pub guard_break_remaining: f64,
    pub guard_break_immunity_remaining: f64,
    pub guard_regen_delay_remaining: f64,
    pub invulnerable_remaining: f64,
    pub invulnerable_permanent: bool,
    pub combat_channels: Option<Vec<String>>,
    pub explicit_active: Vec<String>,
    pub counters: Box<HitCountersDto>,
}

/// 全局统计 DTO。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CombatStatsDto {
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

/// 调试体积 DTO（世界空间；脚本可据此画框）。
#[derive(Debug, Clone, PartialEq)]
pub struct CombatVolumeDto {
    /// `"hitbox"` / `"hurtbox"`。
    pub kind: String,
    pub actor: String,
    pub id: String,
    pub active: bool,
    pub attach: String,
    pub attach_source: String,
    pub phase: Option<String>,
    /// `"sphere"` / `"capsule"` / `"box"`。
    pub shape: String,
    pub center: [f64; 3],
    /// 胶囊端点（其他形状为零）。
    pub a: [f64; 3],
    pub b: [f64; 3],
    pub radius: f64,
    /// 盒半长（其他形状为零）。
    pub half_extents: [f64; 3],
    /// 体积朝向四元数 `[x, y, z, w]`（盒为三轴朝向；球/胶囊为单位四元数）。
    pub rotation: [f64; 4],
}

impl Default for CombatVolumeDto {
    fn default() -> Self {
        Self {
            kind: String::new(),
            actor: String::new(),
            id: String::new(),
            active: false,
            attach: String::new(),
            attach_source: String::new(),
            phase: None,
            shape: String::new(),
            center: [0.0; 3],
            a: [0.0; 3],
            b: [0.0; 3],
            radius: 0.0,
            half_extents: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
        }
    }
}

/// 脚本与宿主侧看到的战斗判定能力面。
pub trait CombatHost {
    /// 函数式适配器入口。
    fn execute(&self, req: CombatReq<'_>) -> CombatRsp;

    /// 让装配层能从 trait 背后取回自己的实现体。
    fn as_any(&self) -> &dyn Any;

    /// 按模板绑定 actor（幂等重建）。
    fn bind(&self, actor: &str, template: &str) -> bool {
        matches!(
            self.execute(CombatReq::Bind { actor, template }),
            CombatRsp::Bool(true)
        )
    }

    /// 丢弃绑定。
    fn unbind(&self, actor: &str) -> bool {
        matches!(
            self.execute(CombatReq::Unbind { actor }),
            CombatRsp::Bool(true)
        )
    }

    /// 覆盖 actor 战斗频道；`None` 或空 = 恢复继承。
    fn set_channels(&self, actor: &str, channels: Option<&[String]>) -> bool {
        matches!(
            self.execute(CombatReq::SetChannels { actor, channels }),
            CombatRsp::Bool(true)
        )
    }

    /// 覆盖单个 hurtbox 的频道；`None` 或空 = 恢复继承。
    fn set_hurtbox_channels(
        &self,
        actor: &str,
        hurtbox: &str,
        channels: Option<&[String]>,
    ) -> bool {
        matches!(
            self.execute(CombatReq::SetHurtboxChannels {
                actor,
                hurtbox,
                channels
            }),
            CombatRsp::Bool(true)
        )
    }

    /// 开关某受击部位。
    fn set_hurtbox_enabled(&self, actor: &str, hurtbox: &str, enabled: bool) -> bool {
        matches!(
            self.execute(CombatReq::SetHurtboxEnabled {
                actor,
                hurtbox,
                enabled
            }),
            CombatRsp::Bool(true)
        )
    }

    /// 开启 / 关闭防御。
    fn set_guard(&self, actor: &str, enabled: bool) -> bool {
        matches!(
            self.execute(CombatReq::SetGuard { actor, enabled }),
            CombatRsp::Bool(true)
        )
    }

    /// 无敌帧。
    fn set_invulnerable(&self, actor: &str, enabled: bool, duration: f64) -> bool {
        matches!(
            self.execute(CombatReq::SetInvulnerable {
                actor,
                enabled,
                duration
            }),
            CombatRsp::Bool(true)
        )
    }

    /// 切换 Boss 阶段（`None` 或空串 = 清除阶段）。
    fn set_phase(&self, actor: &str, phase: Option<&str>) -> bool {
        matches!(
            self.execute(CombatReq::SetPhase { actor, phase }),
            CombatRsp::Bool(true)
        )
    }

    /// 显式开启攻击窗。
    fn activate(&self, actor: &str, hitbox: &str, attack_id: Option<&str>) -> bool {
        matches!(
            self.execute(CombatReq::Activate {
                actor,
                hitbox,
                attack_id
            }),
            CombatRsp::Bool(true)
        )
    }

    /// 显式关闭攻击窗。
    fn deactivate(&self, actor: &str, hitbox: &str) -> bool {
        matches!(
            self.execute(CombatReq::Deactivate { actor, hitbox }),
            CombatRsp::Bool(true)
        )
    }

    /// 清命中台账。
    fn reset_hits(&self, actor: &str) -> bool {
        matches!(
            self.execute(CombatReq::ResetHits { actor }),
            CombatRsp::Bool(true)
        )
    }

    /// 清累计计数。
    fn reset_counters(&self, actor: &str) -> bool {
        matches!(
            self.execute(CombatReq::ResetCounters { actor }),
            CombatRsp::Bool(true)
        )
    }

    /// 设置资源值。
    fn set_resource(&self, actor: &str, resource: &str, value: f64) -> bool {
        matches!(
            self.execute(CombatReq::SetResource {
                actor,
                resource,
                value
            }),
            CombatRsp::Bool(true)
        )
    }

    /// 增减资源。
    fn add_resource(&self, actor: &str, resource: &str, delta: f64) -> bool {
        matches!(
            self.execute(CombatReq::AddResource {
                actor,
                resource,
                delta
            }),
            CombatRsp::Bool(true)
        )
    }

    /// 恢复资源到 initial。
    fn reset_resource(&self, actor: &str, resource: &str) -> bool {
        matches!(
            self.execute(CombatReq::ResetResource { actor, resource }),
            CombatRsp::Bool(true)
        )
    }

    /// 显式同帧结算并返回事件。
    fn resolve_frame(&self, dt: f64) -> Vec<CombatEventDto> {
        match self.execute(CombatReq::ResolveFrame { dt }) {
            CombatRsp::Events(e) => e,
            _ => Vec::new(),
        }
    }

    /// 最近一次结算事件。
    fn events(&self) -> Vec<CombatEventDto> {
        match self.execute(CombatReq::Events) {
            CombatRsp::Events(e) => e,
            _ => Vec::new(),
        }
    }

    /// 只读状态。
    fn state(&self, actor: &str) -> Option<CombatStateDto> {
        match self.execute(CombatReq::State { actor }) {
            CombatRsp::State(s) => Some(*s),
            _ => None,
        }
    }

    /// 读取资源当前值（未绑定 / 未知返回 0）。
    fn resource(&self, actor: &str, resource: &str) -> f64 {
        self.state(actor)
            .and_then(|s| {
                s.resources
                    .iter()
                    .find(|(id, _)| id == resource)
                    .map(|(_, v)| *v)
            })
            .unwrap_or(0.0)
    }

    /// 累计统计。
    fn counters(&self, actor: &str) -> Option<HitCountersDto> {
        match self.execute(CombatReq::Counters { actor }) {
            CombatRsp::Counters(c) => Some(*c),
            _ => None,
        }
    }

    /// 全局统计。
    fn stats(&self) -> CombatStatsDto {
        match self.execute(CombatReq::Stats) {
            CombatRsp::Stats(s) => s,
            _ => CombatStatsDto::default(),
        }
    }

    /// 调试体积快照。
    fn debug_boxes(&self, actor: Option<&str>) -> Vec<CombatVolumeDto> {
        match self.execute(CombatReq::DebugBoxes { actor }) {
            CombatRsp::DebugBoxes(v) => v,
            _ => Vec::new(),
        }
    }

    /// 清运行态（场景重载）。
    fn clear(&self) -> bool {
        matches!(self.execute(CombatReq::Clear), CombatRsp::Bool(true))
    }

    /// 帧末自动结算钩子（runtime 宿主实现；默认空实现不做事）。
    fn frame_end(&self, _dt: f64) {}
}
