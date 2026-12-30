//! 战斗模板数据模型（`assets/combat/<id>.json`）。
//!
//! 全部结构 `deny_unknown_fields`；新增字段一律可选带默认值，保持旧模板零改动。

use std::collections::BTreeMap;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::fx_combo::{ElementFxDef, FxReactionDef};

/// 战斗体积 JSON 定义。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CombatShapeDef {
    Sphere {
        radius: f32,
    },
    Capsule {
        a: [f32; 3],
        b: [f32; 3],
        radius: f32,
    },
    Box {
        half_extents: [f32; 3],
    },
}

fn default_true() -> bool {
    true
}
fn default_one() -> f32 {
    1.0
}
fn default_max_hits() -> u16 {
    1
}
fn default_attach() -> String {
    "root".to_string()
}
fn default_damage_type() -> String {
    "default".to_string()
}
fn default_hitstop_scope() -> String {
    "target".to_string()
}
fn default_guard_arc() -> f32 {
    60.0
}
fn default_durability_mode() -> String {
    "absorb".to_string()
}
fn default_scale_table() -> Vec<f32> {
    vec![1.0]
}

/// 模板配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CombatSpec {
    pub schema_version: u32,
    pub id: String,
    /// 可选声明的阶段名表（Boss 多阶段）：若不空，hitbox/hurtbox 的 `phase` 必须已声明。
    #[serde(default)]
    pub phases: Vec<String>,
    /// 克制属性表：element → 倍率；hitbox.element 命中时查表，缺省 1.0。
    #[serde(default)]
    pub affinities: BTreeMap<String, f32>,
    /// 连段统计窗口（秒）；0（默认）= 不启用连段，每次命中 combo_hits = 1。
    #[serde(default)]
    pub combo_window_sec: f32,
    /// 连段修正表（按目标 combo_hits 索引；缺省全 [1.0]）。
    #[serde(default)]
    pub combo_scaling: ComboScalingDef,
    /// 战斗响应默认值（hitbox/hurtbox 的 response 逐项覆盖它）。
    #[serde(default)]
    pub response: ResponseDef,
    /// 防御配置（缺省 = 该 actor 无法格挡，所有命中按 clean hit 处理）。
    #[serde(default)]
    pub guard: Option<GuardDef>,
    #[serde(default)]
    pub resources: Vec<ResourceDef>,
    /// 命中表现档表（id → 表现配置）；hitbox.fx 通过 id 引用。
    #[serde(default)]
    pub fx_profiles: BTreeMap<String, FxProfileDef>,
    /// 元素基础特效表：element → hit（攻击方）/ hurt（受击方）默认表现档。
    #[serde(default)]
    pub element_fx: BTreeMap<String, ElementFxDef>,
    /// Hit / Hurt 元素组合反应规则（放大 / 抵消 / 独立反应特效）。
    #[serde(default)]
    pub fx_reactions: Vec<FxReactionDef>,
    #[serde(default)]
    pub hitboxes: Vec<HitboxDef>,
    #[serde(default)]
    pub hurtboxes: Vec<HurtboxDef>,
}

fn default_fx_backend() -> String {
    "cpu".to_string()
}
fn default_vfx_ttl() -> f32 {
    0.22
}
fn default_vfx_max_active() -> u32 {
    4
}
fn default_vfx_scale() -> f32 {
    1.0
}
fn default_sfx_volume() -> f32 {
    1.0
}
fn default_sfx_min_dist() -> f32 {
    1.0
}
fn default_sfx_max_dist() -> f32 {
    30.0
}
fn default_sfx_max_concurrent() -> u32 {
    3
}
fn default_shake_trauma() -> f32 {
    0.3
}
fn default_shake_duration() -> f32 {
    0.18
}
fn default_shake_frequency() -> f32 {
    28.0
}
fn default_rumble_duration_ms() -> u32 {
    120
}

/// 命中表现配置档：四类表现各自可选，至少声明一块（校验期检查）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FxProfileDef {
    #[serde(default)]
    pub vfx: Option<VfxDef>,
    #[serde(default)]
    pub sfx: Option<SfxDef>,
    #[serde(default)]
    pub camera_shake: Option<CameraShakeDef>,
    #[serde(default)]
    pub rumble: Option<RumbleDef>,
}

/// 命中粒子特效（世界坐标直生，不进场景节点）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VfxDef {
    /// 粒子效果资产路径（相对项目根 / 场景目录 / 工作目录均可，运行时按序解析）。
    pub effect: String,
    #[serde(default = "default_fx_backend")]
    pub backend: String,
    /// 实例寿命（秒）：到期即销毁，避免持续发射的循环效果无限累积。
    #[serde(default = "default_vfx_ttl")]
    pub ttl_sec: f32,
    /// 同一效果同时存活上限（LRU 淘汰最旧）。
    #[serde(default = "default_vfx_max_active")]
    pub max_active: u32,
    /// 世界缩放（1.0 = 资产原尺寸）。
    #[serde(default = "default_vfx_scale")]
    pub scale: f32,
    /// 粒子颜色参数入口：RGBA（0..=2，省略/`null` = 沿用粒子资产自带颜色）；
    /// 指定时覆盖粒子 emitter 的初始颜色（配合白色渐变资产即可按元素/反应着色）。
    #[serde(default)]
    pub tint: Option<[f32; 4]>,
}

/// 命中音效（3D 空间化 + key 池循环复用）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SfxDef {
    pub path: String,
    #[serde(default = "default_sfx_volume")]
    pub volume: f32,
    #[serde(default = "default_sfx_min_dist")]
    pub min_dist: f32,
    #[serde(default = "default_sfx_max_dist")]
    pub max_dist: f32,
    /// 同一音效最大并发实例数（key 池大小）。
    #[serde(default = "default_sfx_max_concurrent")]
    pub max_concurrent: u32,
    /// 同档冷却时间（秒），窗内重复触发直接抑制。
    #[serde(default)]
    pub cooldown_sec: f32,
}

/// 镜头震动（确定性伪噪声叠加，按 trauma² 衰减）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraShakeDef {
    #[serde(default = "default_shake_trauma")]
    pub trauma: f32,
    #[serde(default = "default_shake_duration")]
    pub duration: f32,
    #[serde(default = "default_shake_frequency")]
    pub frequency: f32,
    /// 是否沿命中法线方向给主要位移（否则为相机本身上下左右抖）。
    #[serde(default)]
    pub directional: bool,
    /// 附加视野冲击（度，正值拉大 FOV，可负）。
    #[serde(default)]
    pub fov_punch: f32,
}

/// 手柄震动（low = 重锤马达 / high = 高频马达，0..1 归一化）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RumbleDef {
    #[serde(default)]
    pub low: f32,
    #[serde(default)]
    pub high: f32,
    #[serde(default = "default_rumble_duration_ms")]
    pub duration_ms: u32,
}

/// 战斗响应默认值：命中/格挡时的硬直、顿帧、击退建议、削血与防御条削减。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseDef {
    #[serde(default)]
    pub hitstun: f32,
    #[serde(default)]
    pub blockstun: f32,
    #[serde(default)]
    pub hitstop: f32,
    #[serde(default)]
    pub block_hitstop: f32,
    #[serde(default)]
    pub knockback_speed: f32,
    #[serde(default)]
    pub guard_damage: f32,
    #[serde(default)]
    pub chip_ratio: f32,
    #[serde(default = "default_true")]
    pub blockable: bool,
    #[serde(default = "default_hitstop_scope")]
    pub hitstop_scope: String,
}

impl Default for ResponseDef {
    fn default() -> Self {
        Self {
            hitstun: 0.0,
            blockstun: 0.0,
            hitstop: 0.0,
            block_hitstop: 0.0,
            knockback_speed: 0.0,
            guard_damage: 0.0,
            chip_ratio: 0.0,
            blockable: true,
            hitstop_scope: default_hitstop_scope(),
        }
    }
}

/// 逐项覆盖：未写 = 继承 `CombatSpec.response`。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseOverride {
    #[serde(default)]
    pub hitstun: Option<f32>,
    #[serde(default)]
    pub blockstun: Option<f32>,
    #[serde(default)]
    pub hitstop: Option<f32>,
    #[serde(default)]
    pub block_hitstop: Option<f32>,
    #[serde(default)]
    pub knockback_speed: Option<f32>,
    #[serde(default)]
    pub guard_damage: Option<f32>,
    #[serde(default)]
    pub chip_ratio: Option<f32>,
    #[serde(default)]
    pub blockable: Option<bool>,
    #[serde(default)]
    pub hitstop_scope: Option<String>,
}

impl ResponseOverride {
    /// 把已写字段覆盖到基础响应上（`self` 优先）。
    pub fn apply_to(&self, base: &mut ResponseDef) {
        if let Some(v) = self.hitstun {
            base.hitstun = v;
        }
        if let Some(v) = self.blockstun {
            base.blockstun = v;
        }
        if let Some(v) = self.hitstop {
            base.hitstop = v;
        }
        if let Some(v) = self.block_hitstop {
            base.block_hitstop = v;
        }
        if let Some(v) = self.knockback_speed {
            base.knockback_speed = v;
        }
        if let Some(v) = self.guard_damage {
            base.guard_damage = v;
        }
        if let Some(v) = self.chip_ratio {
            base.chip_ratio = v;
        }
        if let Some(v) = self.blockable {
            base.blockable = v;
        }
        if let Some(v) = &self.hitstop_scope {
            base.hitstop_scope = v.clone();
        }
    }
}

/// 防御配置：有 guard 才可格挡；防御条复用 resources[]。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuardDef {
    pub resource: String,
    #[serde(default = "default_true")]
    pub front_only: bool,
    #[serde(default = "default_guard_arc")]
    pub front_arc_deg: f32,
    #[serde(default = "default_one")]
    pub guard_break_stun: f32,
    #[serde(default = "default_true")]
    pub reset_guard_on_break: bool,
    #[serde(default)]
    pub regen_delay_sec: f32,
    #[serde(default)]
    pub guard_break_immunity_sec: f32,
}

/// 连段修正表：索引 = 连段计数；不足取最后一项；缺省 [1.0]。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComboScalingDef {
    #[serde(default = "default_scale_table")]
    pub damage_scales: Vec<f32>,
    #[serde(default = "default_scale_table")]
    pub hitstun_scales: Vec<f32>,
    #[serde(default = "default_scale_table")]
    pub blockstun_scales: Vec<f32>,
    #[serde(default = "default_scale_table")]
    pub guard_damage_scales: Vec<f32>,
}

impl Default for ComboScalingDef {
    fn default() -> Self {
        Self {
            damage_scales: default_scale_table(),
            hitstun_scales: default_scale_table(),
            blockstun_scales: default_scale_table(),
            guard_damage_scales: default_scale_table(),
        }
    }
}

impl ComboScalingDef {
    /// 按 1 起索引查表（越界取末项；空表防御性回退 1.0）。
    pub fn lookup(table: &[f32], idx: u32) -> f32 {
        if table.is_empty() {
            return 1.0;
        }
        let i = (idx.max(1) as usize - 1).min(table.len() - 1);
        table[i]
    }
}

/// 通用资源池（耐久/防御条等）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceDef {
    pub id: String,
    pub max: f32,
    #[serde(default)]
    pub initial: Option<f32>,
    #[serde(default)]
    pub min: f32,
    #[serde(default)]
    pub regen_per_sec: f32,
}

/// 攻击判定体。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HitboxDef {
    pub id: String,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub window: Option<[f32; 2]>,
    #[serde(default = "default_shape")]
    pub shape: CombatShapeDef,
    #[serde(default)]
    pub offset: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    #[serde(default = "default_attach")]
    pub attach: String,
    #[serde(default = "default_true")]
    pub sweep: bool,
    #[serde(default)]
    pub hit_group: Option<String>,
    #[serde(default = "default_max_hits")]
    pub max_hits_per_target: u16,
    #[serde(default)]
    pub rehit_interval: f32,
    #[serde(default)]
    pub channels: Option<Vec<String>>,
    #[serde(default = "default_one")]
    pub base_damage: f32,
    #[serde(default = "default_damage_type")]
    pub damage_type: String,
    #[serde(default)]
    pub element: Option<String>,
    #[serde(default)]
    pub cost: BTreeMap<String, f32>,
    #[serde(default)]
    pub disable_when_depleted: bool,
    #[serde(default)]
    pub response: ResponseOverride,
    #[serde(default)]
    pub cost_on_block: bool,
    #[serde(default)]
    pub ignore_invulnerable: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub payload: Option<String>,
    /// Boss 多阶段：仅当 actor 当前阶段等于该值（或本字段省略）时生效。
    #[serde(default)]
    pub phase: Option<String>,
    /// 触发类型 → fx_profiles 条目 id（hit / block / guard_break / crit）。
    #[serde(default)]
    pub fx: BTreeMap<String, String>,
}

/// 受击判定体。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HurtboxDef {
    pub id: String,
    #[serde(default = "default_shape")]
    pub shape: CombatShapeDef,
    #[serde(default)]
    pub offset: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    #[serde(default = "default_attach")]
    pub attach: String,
    #[serde(default = "default_one")]
    pub multiplier: f32,
    /// 受击方元素属性（用于 hit/hurt 组合特效与反应；省略 / null = 无属性）。
    #[serde(default)]
    pub element: Option<String>,
    #[serde(default)]
    pub hitzones: BTreeMap<String, f32>,
    #[serde(default)]
    pub affinities: Option<BTreeMap<String, f32>>,
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub durability: Option<DurabilityDef>,
    #[serde(default)]
    pub response: ResponseOverride,
    #[serde(default)]
    pub stun_resist: f32,
    #[serde(default)]
    pub hitstop_resist: f32,
    #[serde(default = "default_one")]
    pub guard_damage_taken_scale: f32,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub channels: Option<Vec<String>>,
    /// Boss 多阶段：仅当 actor 当前阶段等于该值（或本字段省略）时存在。
    #[serde(default)]
    pub phase: Option<String>,
}

/// 可选耐久：命中时消耗绑定资源。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DurabilityDef {
    pub resource: String,
    #[serde(default = "default_durability_mode")]
    pub mode: String,
    #[serde(default)]
    pub amount: Option<f32>,
    #[serde(default = "default_true")]
    pub disable_on_depleted: bool,
}

fn default_shape() -> CombatShapeDef {
    CombatShapeDef::Sphere { radius: 0.5 }
}

impl CombatSpec {
    /// 解析 JSON 并做完整校验（加载期一次性失败，报出字段路径）。
    pub fn from_json(text: &str) -> Result<Self, crate::validate::CombatError> {
        let spec: Self = serde_json::from_str(text).map_err(|e| {
            crate::validate::CombatError::new("<json>", format!("JSON 解析失败：{e}"))
        })?;
        spec.validate()?;
        Ok(spec)
    }

    /// 校验模板（不修改自身）。
    pub fn validate(&self) -> Result<(), crate::validate::CombatError> {
        crate::validate::validate_spec(self)
    }

    pub fn hitbox(&self, id: &str) -> Option<&HitboxDef> {
        self.hitboxes.iter().find(|h| h.id == id)
    }

    pub fn hurtbox(&self, id: &str) -> Option<&HurtboxDef> {
        self.hurtboxes.iter().find(|h| h.id == id)
    }

    pub fn resource(&self, id: &str) -> Option<&ResourceDef> {
        self.resources.iter().find(|r| r.id == id)
    }

    /// 查找响应：模板默认 → 目标 hurtbox 覆盖 → 攻击 hitbox 覆盖（后者优先）。
    pub fn resolve_response(&self, hitbox: &HitboxDef, hurtbox: &HurtboxDef) -> ResponseDef {
        let mut resp = self.response.clone();
        hurtbox.response.apply_to(&mut resp);
        hitbox.response.apply_to(&mut resp);
        resp
    }

    /// 某体积的相性倍率表（hurtbox 覆盖优先，否则 actor 级）。
    pub fn affinity_table<'a>(&'a self, hurtbox: &'a HurtboxDef) -> &'a BTreeMap<String, f32> {
        hurtbox.affinities.as_ref().unwrap_or(&self.affinities)
    }
}

/// 默认受击体积中心偏移（供测试/工具引用）。
pub const DEFAULT_OFFSET: Vec3 = Vec3::ZERO;
