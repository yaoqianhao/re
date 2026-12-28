//! 运行时冻结数据类型（P1 契约 §3.2）与动作/提示/碰撞报告结构。

use glam::{Quat, Vec3};
use r3e_core::{ChannelMask, CharacterAttributes};
use r3e_physics::port::MAX_CONTACTS;

use crate::spec::{
    AttributePolicy, CancelPolicy, CueKind, MotionDrive, MotionRule, MotionSpace, MoveTier,
    NotifyKey, RuleOverride, WritebackMode,
};

/// 每帧消费者：动画层判定触发的 notify 事件。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MotionNotify {
    pub clip: String,
    pub frame: u32,
    pub name: String,
    pub payload: Option<String>,
}

impl MotionNotify {
    pub fn key(&self) -> NotifyKey {
        NotifyKey::new(&self.clip, &self.name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActionRequest {
    pub id: String,
    pub dir_hint: Vec3,
    pub speed_scale: f32,
}

impl Default for ActionRequest {
    fn default() -> Self {
        Self {
            id: String::new(),
            dir_hint: Vec3::ZERO,
            speed_scale: 1.0,
        }
    }
}

impl ActionRequest {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MotionCommand {
    pub wish_dir: Vec3,
    pub tier: MoveTier,
    pub tier_speed: Option<f32>,
    pub jump: bool,
    pub action: Option<ActionRequest>,
    pub cancel_action: bool,
    pub face_target_deg: Option<f32>,
    pub face_target_x: Option<f32>,
    pub face_target_z: Option<f32>,
    pub external_delta: Vec3,
    pub notifies: Vec<MotionNotify>,
    pub clip_base_speed: Option<f32>,
    pub channels: Option<ChannelMask>,
    pub dt: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JumpPhase {
    #[default]
    Grounded,
    Ascent,
    Apex,
    Fall,
    Land,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct JumpState {
    pub phase: JumpPhase,
    pub takeoff_y: f32,
    pub configured_height: f32,
    pub current_height: f32,
    pub max_height: f32,
    pub apex_speed: Option<f32>,
    pub air_time: f32,
    pub land_speed: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ActionReport {
    pub id: String,
    pub elapsed: f32,
    pub duration: f32,
    pub finished: bool,
    pub cancelled: bool,
}

/// 当前正在执行的动作快照（存在 `MotionState.action`）。
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveAction {
    pub id: String,
    pub elapsed: f32,
    pub duration: f32,
    pub drive: MotionDrive,
    pub cancel_policy: CancelPolicy,
    pub speed_scale: f32,
    pub base_speed: Option<f32>,
    pub gravity_scale: f32,
    pub lock_facing: bool,
    pub attribute_scale: AttributePolicy,
    pub action_yaw_rad: f32,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ActiveCue {
    pub id: String,
    pub kind: CueKind,
    pub space: MotionSpace,
    pub vector: Vec3,
    pub angular: Vec3,
    pub remaining: f32,
    pub duration: f32,
    pub scale: f32,
    pub use_strength: bool,
    pub use_mass: bool,
    pub max_speed: Option<f32>,
    pub rule: Option<RuleOverride>,
    pub apply_point: Option<Vec3>,
    pub action_generation: u64,
    pub ignore_attributes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AttributesEff {
    pub accel_scale: f32,
    pub knockback_scale: f32,
    pub outgoing_scale: f32,
    /// 跳跃初速度系数（起跳高度按 `jump_scale²` 缩放）。
    pub jump_scale: f32,
    /// 动画速率系数（`anim_rate_hint` 与片段播放速率均乘该系数）。
    pub anim_rate_scale: f32,
}

impl AttributesEff {
    pub fn one() -> Self {
        Self {
            accel_scale: 1.0,
            knockback_scale: 1.0,
            outgoing_scale: 1.0,
            jump_scale: 1.0,
            anim_rate_scale: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContactKind {
    Ground,
    Wall,
    Ceiling,
    Obstacle,
    #[default]
    Slope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpinSource {
    #[default]
    None,
    ContactLever,
    SlopeAlign,
    ImpulseOffCenter,
    Scripted,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ContactInfo {
    pub point: Vec3,
    pub normal: Vec3,
    pub kind: ContactKind,
    pub body: u64,
    pub node: u64,
    pub penetration: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct SensorRef {
    pub node: u64,
    pub body: u64,
}

/// 骨骼接触记录（C15）：某根骨骼上的探针球与阻挡物的接触。
#[derive(Debug, Clone, PartialEq)]
pub struct SkeletalContactInfo {
    /// 配置的骨骼名（BoneContactSpec.bone）。
    pub bone: String,
    /// 接触点世界坐标（探针球表面/障碍表面折中）。
    pub point: Vec3,
    /// 把探针球推离障碍的方向（单位向量；无穿透信息时可能为零）。
    pub normal: Vec3,
    /// 穿透深度（米，>= 0；无穿透能力时 0）。
    pub penetration: f32,
    /// 接触类别（与移动接触同一分类口径）。
    pub kind: ContactKind,
    /// 障碍刚体句柄。
    pub body: u64,
    /// 障碍场景节点 id。
    pub node: u64,
}

/// 骨骼接触身份键（用于进出事件比较与稳定排序）。
pub fn skeletal_contact_key(c: &SkeletalContactInfo) -> (&str, u64, u64) {
    (c.bone.as_str(), c.node, c.body)
}

/// 单帧上报的骨骼接触上限。
pub const MAX_REPORTED_SKELETAL_CONTACTS: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub enum MotionEvent {
    Takeoff,
    Apex,
    Land,
    Blocked,
    ActionStart,
    ActionEnd,
    ActionCancelled,
    NotifyCue {
        cue_id: String,
    },
    CueExpired {
        cue_id: String,
    },
    SpinClamped,
    SensorEnter {
        node: u64,
        body: u64,
    },
    SensorExit {
        node: u64,
        body: u64,
    },
    /// 骨骼探针开始接触障碍（C15；`bone` 为配置名）。
    BoneContact {
        bone: String,
        node: u64,
        body: u64,
    },
    /// 骨骼探针离开障碍。
    BoneContactEnd {
        bone: String,
        node: u64,
        body: u64,
    },
    Depenetrated {
        distance: f32,
    },
    OverlapStuck,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CollisionReport {
    pub requested_delta: Vec3,
    pub applied_delta: Vec3,
    pub residual: Vec3,
    pub slide_delta: Vec3,
    pub external_clipped: Vec3,
    pub blocked: bool,
    pub step_up: f32,
    pub contacts: Vec<ContactInfo>,
    pub rotation_delta: Vec3,
    pub lever_arm: Vec3,
    pub spin_source: SpinSource,
    pub overlapped: bool,
    pub depenetrated: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MotionStats {
    pub steps: u64,
    pub blocked: u64,
    pub step_ups: u64,
    pub jumps: u64,
    pub action_cancels: u64,
    pub cues_applied: u64,
    pub cues_rejected: u64,
    pub spin_events: u64,
    pub depenetrations: u64,
    pub overlap_stuck_frames: u64,
    pub filter_fallbacks: u64,
    pub channel_switches: u64,
    /// 骨骼接触进入事件累计数（C15）。
    pub skeletal_contacts: u64,
    /// 骨骼接触触发推根修正的帧数。
    pub skeletal_corrections: u64,
    /// 配置的骨骼在姿态快照中缺失的探针次数。
    pub skeletal_missing_bones: u64,
    /// 物理驱动姿态下跳过推根修正的次数（只报告）。
    pub skeletal_physics_skips: u64,
}

/// 供 `map_to_state` / 脚本读取的状态摘要（轻量快照）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MotionStateSummary {
    pub feet: Vec3,
    pub facing_deg: f32,
    pub speed: f32,
    pub desired_speed: f32,
    pub vertical_speed: f32,
    pub grounded: bool,
    pub active_action: Option<String>,
    pub active_channels: ChannelMask,
    pub view_channels: ChannelMask,
    pub writeback_mode: WritebackMode,
    pub attributes: CharacterAttributes,
    pub attributes_eff: AttributesEff,
}

/// 运行时唯一真值状态。
#[derive(Debug, Clone, PartialEq)]
pub struct MotionState {
    pub feet: Vec3,
    pub facing_deg: f32,
    pub orientation: Quat,
    pub angular_velocity: Vec3,
    pub velocity_xz: Vec3,
    pub speed: f32,
    pub desired_speed: f32,
    pub vertical_speed: f32,
    pub move_dir: Vec3,
    pub wish_dir: Vec3,
    pub grounded: bool,
    pub ground_normal: Vec3,
    pub jump: JumpState,
    pub action: Option<ActiveAction>,
    pub collision: CollisionReport,
    pub sensors: Vec<SensorRef>,
    pub active_channels: ChannelMask,
    pub view_channels: ChannelMask,
    pub channel_changed: bool,
    pub rotation_delta: Vec3,
    pub events: Vec<MotionEvent>,
    pub anim_rate_hint: f32,
    pub writeback_mode: WritebackMode,
    pub rule: MotionRule,
    pub active_cues: Vec<ActiveCue>,
    pub attributes: CharacterAttributes,
    pub attributes_eff: AttributesEff,
    pub external_pending: Vec3,
    pub knockback_velocity: Vec3,
    pub base_channels: ChannelMask,
    pub state: MotionStateSummary,
    /// 当前骨骼接触集合（按 `(bone, node, body)` 稳定排序；C15）。
    pub skeletal_contacts: Vec<SkeletalContactInfo>,
    /// 最近一帧骨骼接触推根修正量（世界空间位移；只报告/未启用为零）。
    pub skeletal_correction: Vec3,
}

impl MotionState {
    pub fn initial(feet: Vec3, facing_deg: f32, base_channels: ChannelMask) -> Self {
        let facing = if facing_deg.is_finite() {
            crate::wrap_deg(facing_deg)
        } else {
            0.0
        };
        Self {
            feet,
            facing_deg: facing,
            orientation: Quat::from_rotation_y(facing.to_radians()),
            angular_velocity: Vec3::ZERO,
            velocity_xz: Vec3::ZERO,
            speed: 0.0,
            desired_speed: 0.0,
            vertical_speed: 0.0,
            move_dir: Vec3::ZERO,
            wish_dir: Vec3::ZERO,
            grounded: false,
            ground_normal: Vec3::Y,
            jump: JumpState::default(),
            action: None,
            collision: CollisionReport::default(),
            sensors: Vec::new(),
            active_channels: base_channels,
            view_channels: base_channels,
            channel_changed: false,
            rotation_delta: Vec3::ZERO,
            events: Vec::new(),
            anim_rate_hint: 0.0,
            writeback_mode: WritebackMode::Script,
            rule: MotionRule::default(),
            active_cues: Vec::new(),
            attributes: CharacterAttributes::default(),
            attributes_eff: AttributesEff::one(),
            external_pending: Vec3::ZERO,
            knockback_velocity: Vec3::ZERO,
            base_channels,
            state: MotionStateSummary::default(),
            skeletal_contacts: Vec::new(),
            skeletal_correction: Vec3::ZERO,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MotionOutput {
    pub feet: Vec3,
    pub facing_deg: f32,
    pub orientation: Quat,
    pub angular_velocity: Vec3,
    pub velocity_xz: Vec3,
    pub speed: f32,
    pub desired_speed: f32,
    pub vertical_speed: f32,
    pub move_dir: Vec3,
    pub wish_dir: Vec3,
    pub grounded: bool,
    pub ground_normal: Vec3,
    pub jump: JumpState,
    pub action: Option<ActionReport>,
    pub collision: CollisionReport,
    pub sensors: Vec<SensorRef>,
    pub active_channels: ChannelMask,
    pub view_channels: ChannelMask,
    pub channel_changed: bool,
    pub rotation_delta: Vec3,
    pub state: MotionStateSummary,
    pub events: Vec<MotionEvent>,
    pub anim_rate_hint: f32,
    pub writeback_mode: WritebackMode,
    pub rule: MotionRule,
    pub attributes_eff: AttributesEff,
    /// 当前骨骼接触集合（C15）。
    pub skeletal_contacts: Vec<SkeletalContactInfo>,
    /// 本帧骨骼接触推根修正量（未触发为零）。
    pub skeletal_correction: Vec3,
}

/// 保留给物理端口接触上限的公开常量（C12=A）。
pub const MAX_REPORTED_CONTACTS: usize = MAX_CONTACTS;
