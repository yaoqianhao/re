//! 动作运动模板（`MotionSpec`）的数据结构、默认值与校验。
//!
//! JSON 解析与频道名 → 掩码编译在 [`crate::json`]；本文件只保留冻结字段与语义约束。

use std::collections::BTreeMap;
use std::fmt;

use glam::Vec3;
use r3e_core::{ChannelMask, CharacterAttributes, CharacterSpec};
use serde::{Deserialize, Serialize};

use crate::error::MotionSpecError;

/// 模板支持的变体集合（C4 路线：当前仅 generic）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MotionVariant {
    #[default]
    Generic,
    Flight,
    Hover,
}

/// 写回模式（P2 §8.1）：Script = 脚本侧自行写节点；Host = 宿主装配层代写。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WritebackMode {
    #[default]
    Script,
    Host,
}

/// 档位（Walk / Run / Sprint / None）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MoveTier {
    #[default]
    Walk,
    Run,
    Sprint,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TierSpeeds {
    #[serde(default = "default_walk")]
    pub walk: f32,
    #[serde(default = "default_run")]
    pub run: f32,
    #[serde(default = "default_sprint")]
    pub sprint: f32,
}

impl Default for TierSpeeds {
    fn default() -> Self {
        Self {
            walk: default_walk(),
            run: default_run(),
            sprint: default_sprint(),
        }
    }
}

fn default_walk() -> f32 {
    1.5
}
fn default_run() -> f32 {
    3.0
}
fn default_sprint() -> f32 {
    4.5
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JumpSpec {
    #[serde(default = "default_jump_height")]
    pub height: f32,
    #[serde(default = "default_gravity")]
    pub gravity: f32,
    #[serde(default = "default_air_control")]
    pub air_control: f32,
    #[serde(default = "default_terminal")]
    pub terminal_speed: f32,
}

impl Default for JumpSpec {
    fn default() -> Self {
        Self {
            height: default_jump_height(),
            gravity: default_gravity(),
            air_control: default_air_control(),
            terminal_speed: default_terminal(),
        }
    }
}

fn default_jump_height() -> f32 {
    0.9
}
fn default_gravity() -> f32 {
    -20.0
}
fn default_air_control() -> f32 {
    0.5
}
fn default_terminal() -> f32 {
    -60.0
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnockbackSpec {
    #[serde(default = "default_decay")]
    pub decay: f32,
    #[serde(default = "default_kb_max")]
    pub max_speed: f32,
}

impl Default for KnockbackSpec {
    fn default() -> Self {
        Self {
            decay: default_decay(),
            max_speed: default_kb_max(),
        }
    }
}

fn default_decay() -> f32 {
    4.0
}
fn default_kb_max() -> f32 {
    12.0
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AttributePolicy {
    #[default]
    Default,
    Ignore,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MotionSpace {
    #[default]
    EntityForward,
    EntityWorld,
    RootLocal,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CancelPolicy {
    #[default]
    Freeze,
    Complete,
    Decay,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Ease {
    #[default]
    Linear,
    InQuad,
    OutQuad,
    InOutQuad,
    InCubic,
    OutCubic,
    InOutCubic,
    Smoothstep,
}

impl Ease {
    pub fn eval(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Linear => t,
            Ease::InQuad => t * t,
            Ease::OutQuad => 1.0 - (1.0 - t) * (1.0 - t),
            Ease::InOutQuad => {
                if t < 0.5 {
                    2.0 * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(2) * 0.5
                }
            }
            Ease::InCubic => t * t * t,
            Ease::OutCubic => 1.0 - (1.0 - t).powi(3),
            Ease::InOutCubic => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) * 0.5
                }
            }
            Ease::Smoothstep => t * t * (3.0 - 2.0 * t),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MotionDrive {
    #[default]
    None,
    Velocity {
        speed: f32,
        ramp: f32,
    },
    Curve {
        #[serde(default)]
        space: MotionSpace,
        duration: f32,
        samples: Vec<(f32, Vec3)>,
    },
    Distance {
        total: Vec3,
        duration: f32,
        #[serde(default)]
        ease: Ease,
    },
    Impulse {
        delta: Vec3,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct MotionProfile {
    pub drive: MotionDrive,
    pub base_speed: Option<f32>,
    pub lock_facing: bool,
    pub gravity_scale: f32,
    pub cancel_policy: CancelPolicy,
    pub rule: Option<RuleOverride>,
    pub attribute_scale: AttributePolicy,
}

fn one() -> f32 {
    1.0
}

impl Default for MotionProfile {
    fn default() -> Self {
        Self {
            drive: MotionDrive::None,
            base_speed: None,
            lock_facing: false,
            gravity_scale: 1.0,
            cancel_policy: CancelPolicy::Freeze,
            rule: None,
            attribute_scale: AttributePolicy::Default,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttributeModel {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "one")]
    pub accel_from_strength_mass: f32,
    #[serde(default)]
    pub decel_from_mass: f32,
    #[serde(default)]
    pub jump_from_strength: f32,
    #[serde(default)]
    pub jump_from_mass: f32,
    #[serde(default = "one")]
    pub knockback_from_mass: f32,
    #[serde(default = "one")]
    pub outgoing_from_strength: f32,
    /// 动画速率属性开关（与运动模板属性开关 `enabled` 独立；默认 false）。
    #[serde(default)]
    pub anim_rate_enabled: bool,
    /// 动画速率力量指数：`anim_rate_scale *= strength^k`（默认 0.0 = 不吃属性）。
    #[serde(default)]
    pub anim_rate_from_strength: f32,
    /// 动画速率质量指数：`anim_rate_scale *= mass^-k`（默认 0.0 = 不吃属性）。
    #[serde(default)]
    pub anim_rate_from_mass: f32,
    #[serde(default = "default_min_scale")]
    pub min_scale: f32,
    #[serde(default = "default_max_scale")]
    pub max_scale: f32,
    #[serde(default)]
    pub speed_cap_scaled: bool,
}

fn default_min_scale() -> f32 {
    0.25
}
fn default_max_scale() -> f32 {
    4.0
}

impl Default for AttributeModel {
    fn default() -> Self {
        Self {
            enabled: false,
            accel_from_strength_mass: 1.0,
            decel_from_mass: 0.0,
            jump_from_strength: 0.0,
            jump_from_mass: 0.0,
            knockback_from_mass: 1.0,
            outgoing_from_strength: 1.0,
            anim_rate_enabled: false,
            anim_rate_from_strength: 0.0,
            anim_rate_from_mass: 0.0,
            min_scale: 0.25,
            max_scale: 4.0,
            speed_cap_scaled: false,
        }
    }
}

impl AttributeModel {
    /// 生效夹紧范围：系数一律落在 `[0.25, 4.0]`（且 `min <= max`）。
    pub fn bounds(&self) -> (f32, f32) {
        let lo = self.min_scale.clamp(0.25, 4.0);
        let hi = self.max_scale.clamp(lo, 4.0);
        (lo, hi)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct CollisionFilter {
    #[serde(default)]
    pub pass_all: bool,
    #[serde(default)]
    pub collide_tags: Vec<String>,
    #[serde(default)]
    pub pass_tags: Vec<String>,
    #[serde(default)]
    pub sense_tags: Vec<String>,
    #[serde(default)]
    pub ignore_sensors: bool,
}

impl CollisionFilter {
    /// 返回标签归一化后的副本（去空白、去重、保序）。
    pub fn normalized(&self) -> Self {
        Self {
            pass_all: self.pass_all,
            collide_tags: normalize_tags(&self.collide_tags),
            pass_tags: normalize_tags(&self.pass_tags),
            sense_tags: normalize_tags(&self.sense_tags),
            ignore_sensors: self.ignore_sensors,
        }
    }
}

pub fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in tags {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if !out.iter().any(|x| x == t) {
            out.push(t.to_string());
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VelocityPolicy {
    #[default]
    Clip,
    Preserve,
    Zero,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RotationPolicy {
    #[default]
    Off,
    Resolve,
    Preserve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OverlapResolve {
    #[default]
    DepenetrateThenAllowExit,
    DepenetrateOnly,
    AllowExitOnly,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MotionRule {
    pub filter: CollisionFilter,
    pub channels: Option<ChannelMask>,
    pub velocity_on_block: VelocityPolicy,
    pub gravity_scale: f32,
    pub ignore_attributes: bool,
    pub keep_action_progress_on_block: bool,
    pub rotation: RotationPolicy,
    pub overlap_resolve: OverlapResolve,
}

impl Default for MotionRule {
    fn default() -> Self {
        Self {
            filter: CollisionFilter::default(),
            channels: None,
            velocity_on_block: VelocityPolicy::Clip,
            gravity_scale: 1.0,
            ignore_attributes: false,
            keep_action_progress_on_block: false,
            rotation: RotationPolicy::Off,
            overlap_resolve: OverlapResolve::DepenetrateThenAllowExit,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum RuleSelector {
    CharacterId(String),
    Tag(String),
    ActionId(String),
}

impl Default for RuleSelector {
    fn default() -> Self {
        Self::CharacterId(String::new())
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RuleOverride {
    pub id: String,
    pub apply_to: RuleSelector,
    pub filter: Option<CollisionFilter>,
    pub channels: Option<Option<ChannelMask>>,
    pub velocity_on_block: Option<VelocityPolicy>,
    pub gravity_scale: Option<f32>,
    pub ignore_attributes: Option<bool>,
    pub keep_action_progress_on_block: Option<bool>,
    pub rotation: Option<RotationPolicy>,
    pub overlap_resolve: Option<OverlapResolve>,
}

impl MotionRule {
    /// 用覆盖层更新本规则（`filter` 整体替换，`channels` 为 `Some(Some(mask))` 覆盖 /
    /// `Some(None)` 清除覆盖 / `None` 不动）。
    pub fn apply_override(&mut self, o: &RuleOverride) {
        if let Some(f) = &o.filter {
            self.filter = f.normalized();
        }
        if let Some(ch) = o.channels {
            self.channels = ch;
        }
        if let Some(v) = o.velocity_on_block {
            self.velocity_on_block = v;
        }
        if let Some(v) = o.gravity_scale {
            self.gravity_scale = v.max(0.0);
        }
        if let Some(v) = o.ignore_attributes {
            self.ignore_attributes = v;
        }
        if let Some(v) = o.keep_action_progress_on_block {
            self.keep_action_progress_on_block = v;
        }
        if let Some(v) = o.rotation {
            self.rotation = v;
        }
        if let Some(v) = o.overlap_resolve {
            self.overlap_resolve = v;
        }
    }
}

/// notify 键 `"<clip>|<name>"`：newtype 保证序列化成 JSON 对象键时是字符串。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NotifyKey(pub String);

impl NotifyKey {
    pub fn new(clip: &str, name: &str) -> Self {
        Self(format!("{clip}|{name}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn parts(&self) -> Option<(&str, &str)> {
        let (clip, name) = self.0.split_once('|')?;
        if clip.is_empty() || name.is_empty() {
            return None;
        }
        Some((clip, name))
    }

    /// 接受 `"clip|name"` 字符串或 `(clip, name)` 元组（便于单测构造）。
    pub fn from_pair(clip: &str, name: &str) -> Self {
        Self(format!("{clip}|{name}"))
    }
}

impl fmt::Display for NotifyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for NotifyKey {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

impl From<String> for NotifyKey {
    fn from(s: String) -> Self {
        Self(s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CueKind {
    #[default]
    Accel,
    Force,
    Impulse,
    AddDisplacement,
    SetGravityScale,
    AddRotation,
    Spin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CueRepeat {
    #[default]
    Once,
    EveryLoop,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NotifyCue {
    pub id: String,
    pub kind: CueKind,
    pub space: MotionSpace,
    pub vector: Vec3,
    pub angular: Vec3,
    pub duration: f32,
    pub scale: f32,
    pub use_strength: bool,
    pub use_mass: bool,
    pub max_speed: Option<f32>,
    pub repeat: CueRepeat,
    pub rule: Option<RuleOverride>,
    pub apply_point: Option<Vec3>,
}

impl Default for NotifyCue {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: CueKind::Accel,
            space: MotionSpace::EntityForward,
            vector: Vec3::ZERO,
            angular: Vec3::ZERO,
            duration: 1.0,
            scale: 1.0,
            use_strength: true,
            use_mass: false,
            max_speed: None,
            repeat: CueRepeat::Once,
            rule: None,
            apply_point: None,
        }
    }
}

fn default_rotation_lever_gain() -> f32 {
    1.0
}
fn default_angular_damping() -> f32 {
    4.0
}
fn default_inertia_scale() -> f32 {
    1.0
}
fn default_max_angular_speed() -> f32 {
    6.0
}
fn default_max_tilt_deg() -> f32 {
    25.0
}
fn default_max_contacts() -> usize {
    4
}

pub use crate::spec_skeleton::{
    BoneContactSpec, SkeletalContactResponse, SkeletalContactSpec, SkeletonSpec, MAX_SKELETAL_BONES,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RotationSpec {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_rotation_lever_gain")]
    pub contact_lever_gain: f32,
    #[serde(default)]
    pub yaw_glance_factor: f32,
    #[serde(default)]
    pub offcenter_spin_gain: f32,
    #[serde(default)]
    pub slope_tilt_align: f32,
    #[serde(default)]
    pub upright_restore_rate: f32,
    #[serde(default = "default_angular_damping")]
    pub angular_damping: f32,
    #[serde(default = "default_inertia_scale")]
    pub inertia_scale: f32,
    #[serde(default = "default_max_angular_speed")]
    pub max_angular_speed: f32,
    #[serde(default = "default_max_tilt_deg")]
    pub max_tilt_deg: f32,
    #[serde(default = "default_max_contacts")]
    pub max_contacts: usize,
}

impl Default for RotationSpec {
    fn default() -> Self {
        Self {
            enabled: false,
            contact_lever_gain: 1.0,
            yaw_glance_factor: 0.0,
            offcenter_spin_gain: 0.0,
            slope_tilt_align: 0.0,
            upright_restore_rate: 0.0,
            angular_damping: 4.0,
            inertia_scale: 1.0,
            max_angular_speed: 6.0,
            max_tilt_deg: 25.0,
            max_contacts: 4,
        }
    }
}

/// 模板配置（契约 §3.1 冻结字段）。
#[derive(Debug, Clone, PartialEq)]
pub struct MotionSpec {
    pub schema_version: u32,
    pub id: String,
    pub character: CharacterSpec,
    pub move_speed_cap: f32,
    pub tiers: TierSpeeds,
    pub accel: f32,
    pub decel: f32,
    pub turn_rate_deg: f32,
    pub jump: JumpSpec,
    pub knockback: KnockbackSpec,
    pub actions: BTreeMap<String, MotionProfile>,
    pub attributes: CharacterAttributes,
    pub attribute_model: AttributeModel,
    pub base_channels: Vec<String>,
    /// 模板中出现的全部命名频道（解析时收集）：运行期据此重建与解析时同一 bit 空间的
    /// 频道注册表，把字符串形式的 `base_channels` 编译为掩码。
    pub channel_names: Vec<String>,
    pub default_rule: MotionRule,
    pub character_rules: Vec<RuleOverride>,
    pub notify_cues: BTreeMap<NotifyKey, Vec<NotifyCue>>,
    pub rotation: RotationSpec,
    /// 骨骼姿态/接触扩展（C15；缺省关闭，不改变既有模板行为）。
    pub skeleton: SkeletonSpec,
}

impl Default for MotionSpec {
    fn default() -> Self {
        Self {
            schema_version: 1,
            id: "default".to_string(),
            character: CharacterSpec::default(),
            move_speed_cap: 4.5,
            tiers: TierSpeeds::default(),
            accel: 20.0,
            decel: 30.0,
            turn_rate_deg: 720.0,
            jump: JumpSpec::default(),
            knockback: KnockbackSpec::default(),
            actions: BTreeMap::new(),
            attributes: CharacterAttributes::default(),
            attribute_model: AttributeModel::default(),
            base_channels: r3e_core::default_channels(),
            channel_names: Vec::new(),
            default_rule: MotionRule::default(),
            character_rules: Vec::new(),
            notify_cues: BTreeMap::new(),
            rotation: RotationSpec::default(),
            skeleton: SkeletonSpec::default(),
        }
    }
}

impl MotionSpec {
    /// 当前支持的变体列表（仅 generic；Flight/Hover 属后续路线）。
    pub fn variants() -> Vec<MotionVariant> {
        vec![MotionVariant::Generic]
    }

    /// 从 JSON 解析（频道注册表按模板内出现过的频道名自动构建）。
    pub fn from_json_str(s: &str) -> Result<Self, MotionSpecError> {
        crate::json::parse_spec(s, None)
    }

    /// 从 JSON 解析并按给定频道注册表编译频道名（装配层与场景共用 bit 空间）。
    pub fn from_json_str_with_registry(
        s: &str,
        registry: &r3e_core::ChannelRegistry,
    ) -> Result<Self, MotionSpecError> {
        crate::json::parse_spec(s, Some(registry))
    }
}
