//! 战斗判定层 `r3e-combat`：Hitbox / Hurtbox 数据层与纯 CPU 判定核心（方案 H0/H1）。
//!
//! # 边界
//!
//! - 只依赖 `r3e-core`（`ChannelMask`/`ChannelRegistry` 与 `PoseSnapshot`）+ glam/serde/schemars；
//!   不依赖 motion / physics / render / runtime / script。
//! - 战斗体积**不进入物理世界**，不阻挡移动；不写 Scene / StateHash。
//! - 引擎只产出确定性事件（命中、格挡、资源变化、通知）与通用数值原语（耐久资源、
//!   累计计数、硬直/顿帧计时、防御状态、连段修正、Boss 阶段切换）；HP/死亡/表现归脚本。
//!
//! # 模块
//!
//! - [`schema`]：模板 JSON 结构（`CombatSpec` 及 hitbox/hurtbox/resource/response/guard/phase）；
//! - [`validate`]：加载期校验（未知字段、范围、引用、上限、阶段声明）；
//! - [`shape`]：形状变换、AABB、保守扫掠与解析窄相；
//! - [`state`]：运行态、每帧输入快照、事件与统计；
//! - [`world`]：`CombatWorld`（绑定/命令/查询、时间窗激活、频道解析、过滤、聚合、稳定排序）；
//! - [`resolve`]：逐条命中/格挡结算（因子分解、防御条/破防、硬直/顿帧、连段修正、计数）。
//!
//! # Boss 多阶段
//!
//! hitbox / hurtbox 可声明 `phase`，仅在 actor 当前阶段匹配时生效/存在；未声明 phase 的体积
//! 任意阶段常驻。`CombatWorld::set_phase(actor, Some("p2"))` 切换阶段会清命中台账与显式
//! 激活并发出 `phase_changed` 通知，资源/防御条/计时器/累计计数保留。

pub mod fx_combo;
pub mod resolve;
mod resolve_frame;
pub mod schema;
pub mod shape;
pub mod state;
pub mod validate;
pub mod world;

pub use fx_combo::{ComboFxCue, ElementFxDef, ElementFxTable, FxReactionDef, FxSide};
pub use schema::{
    CameraShakeDef, CombatShapeDef, CombatSpec, ComboScalingDef, DurabilityDef, FxProfileDef,
    GuardDef, HitboxDef, HurtboxDef, ResourceDef, ResponseDef, ResponseOverride, RumbleDef, SfxDef,
    VfxDef,
};
pub use shape::{Aabb, CombatShape, WorldShape};
pub use state::{
    ActionSnapshot, ActorSnapshot, BlockEvent, CombatEvent, CombatNotice, CombatState, CombatStats,
    DebugVolume, DefenseState, HitCounters, HitEvent, ResourceEvent, RootPose,
};
pub use validate::CombatError;
pub use world::CombatWorld;
