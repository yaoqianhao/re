//! `MotionRuntime` 公共面（构造 / 查询 / 控制接口）与逐帧推进入口。
//!
//! 逐帧算法按契约 §4.4 固定顺序拆在：
//! - [`runtime_step`]：本帧编排（频道、动作、notify、规则、属性、朝向、请求、重叠）；
//! - `runtime_pre`：前置阶段辅助（动作开始/取消、规则分层、速度与请求组装）；
//! - `runtime_finish`：求解器结算、碰撞报告、传感器、旋转、跳跃、输出。

use std::collections::{BTreeMap, BTreeSet};

use glam::Vec3;
use r3e_character::{CharacterConfig, CharacterState, MovementMode, MAX_DT};
use r3e_core::{ChannelMask, ChannelRegistry, CharacterAttributes};
use r3e_physics::port::QueryFilter;

use crate::error::MotionSpecError;
use crate::spec::{MotionSpec, RuleOverride, RuleSelector, WritebackMode};
use crate::types::{
    ActionReport, ActionRequest, ActiveAction, CollisionReport, JumpState, MotionEvent,
    MotionOutput, MotionState, MotionStateSummary, MotionStats,
};
use crate::{horizontal, wrap_deg, yaw_quat};

/// 运行时内部状态（不进入场景/StateHash）。
pub struct MotionRuntime {
    pub(crate) spec: MotionSpec,
    pub(crate) state: MotionState,
    pub(crate) stats: MotionStats,
    pub(crate) char_state: CharacterState,
    pub(crate) config: CharacterConfig,
    pub(crate) base_channels: ChannelMask,
    pub(crate) view_override: Option<ChannelMask>,
    pub(crate) rule_override: Option<RuleOverride>,
    pub(crate) actor_id: String,
    pub(crate) actor_tags: Vec<String>,
    pub(crate) queued_action: Option<ActionRequest>,
    pub(crate) cancel_requested: bool,
    pub(crate) action_generation: u64,
    pub(crate) cue_once_seen: BTreeSet<(String, u64)>,
    pub(crate) cue_loop_last_frame: BTreeMap<(String, u64), u32>,
    pub(crate) prev_query_filter: Option<QueryFilter>,
    pub(crate) prev_blocked: bool,
    pub(crate) overlapped: bool,
    pub(crate) escape_dir: Vec3,
    pub(crate) tilt_pitch: f32,
    pub(crate) tilt_roll: f32,
}

pub(crate) fn spec_registry(spec: &MotionSpec) -> ChannelRegistry {
    let names: Vec<&str> = if spec.channel_names.is_empty() {
        spec.base_channels.iter().map(|s| s.as_str()).collect()
    } else {
        spec.channel_names.iter().map(|s| s.as_str()).collect()
    };
    ChannelRegistry::from_names(names).unwrap_or_default()
}

pub(crate) fn base_mask(spec: &MotionSpec) -> ChannelMask {
    let reg = spec_registry(spec);
    ChannelMask::from_names(&spec.base_channels, &reg).unwrap_or(ChannelMask::DEFAULT)
}

pub(crate) fn selector_matches(
    sel: &RuleSelector,
    actor_id: &str,
    tags: &[String],
    action: Option<&str>,
) -> bool {
    match sel {
        RuleSelector::CharacterId(s) => !s.is_empty() && s == actor_id,
        RuleSelector::Tag(t) => tags.iter().any(|x| x == t),
        RuleSelector::ActionId(a) => action == Some(a.as_str()),
    }
}

pub(crate) fn cancel_policy_extra(prev: &ActiveAction) -> Vec3 {
    match prev.cancel_policy {
        crate::spec::CancelPolicy::Freeze => Vec3::ZERO,
        crate::spec::CancelPolicy::Complete => crate::action::remaining_drive(prev, prev.elapsed),
        crate::spec::CancelPolicy::Decay => {
            crate::action::remaining_drive(prev, prev.elapsed) * 0.5
        }
    }
}

pub(crate) fn summary_from(state: &MotionState) -> MotionStateSummary {
    MotionStateSummary {
        feet: state.feet,
        facing_deg: state.facing_deg,
        speed: state.speed,
        desired_speed: state.desired_speed,
        vertical_speed: state.vertical_speed,
        grounded: state.grounded,
        active_action: state.action.as_ref().map(|a| a.id.clone()),
        active_channels: state.active_channels,
        view_channels: state.view_channels,
        writeback_mode: state.writeback_mode,
        attributes: state.attributes.clone(),
        attributes_eff: state.attributes_eff,
    }
}

pub(crate) fn jump_base_speed(spec: &MotionSpec) -> f32 {
    (2.0 * spec.jump.gravity.abs() * spec.jump.height).sqrt()
}

impl MotionRuntime {
    pub fn new(spec: MotionSpec, feet: Vec3, facing_deg: f32) -> Result<Self, MotionSpecError> {
        spec.validate()?;
        if !feet.is_finite() {
            return Err(MotionSpecError::Validation(vec![
                "feet must be finite".to_string()
            ]));
        }
        let facing = if facing_deg.is_finite() {
            wrap_deg(facing_deg)
        } else {
            0.0
        };
        let base = base_mask(&spec);
        let mut config = CharacterConfig {
            radius: spec.character.radius,
            height: spec.character.height,
            max_slope_deg: spec.character.slope_limit_deg,
            step_height: spec.character.step_height,
            snap_distance: spec.character.snap_distance,
            max_penetration: spec.character.max_penetration,
            skin_width: 0.0,
            move_speed: spec.move_speed_cap.max(1e-6),
            jump_speed: jump_base_speed(&spec),
            gravity: spec.jump.gravity,
            ..CharacterConfig::default()
        };
        config.movement_mode = MovementMode::Walking;
        config.mode_transition = 0.0;
        let attributes = if spec.attributes != CharacterAttributes::default() {
            spec.attributes.clone()
        } else {
            spec.character.base_attributes.clone()
        };
        let mut state = MotionState::initial(feet, facing, base);
        state.attributes = attributes;
        state.base_channels = base;
        state.state = summary_from(&state);
        Ok(Self {
            spec,
            state,
            stats: MotionStats::default(),
            char_state: CharacterState::new(feet),
            config,
            base_channels: base,
            view_override: None,
            rule_override: None,
            actor_id: String::new(),
            actor_tags: Vec::new(),
            queued_action: None,
            cancel_requested: false,
            action_generation: 0,
            cue_once_seen: BTreeSet::new(),
            cue_loop_last_frame: BTreeMap::new(),
            prev_query_filter: None,
            prev_blocked: false,
            overlapped: false,
            escape_dir: Vec3::ZERO,
            tilt_pitch: 0.0,
            tilt_roll: 0.0,
        })
    }

    pub fn spec(&self) -> &MotionSpec {
        &self.spec
    }

    pub fn state(&self) -> &MotionState {
        &self.state
    }

    pub fn stats(&self) -> &MotionStats {
        &self.stats
    }

    /// 传送（直接落位）：清空速度/动作/cue/姿态残留，保留统计与频道设置。
    pub fn teleport(&mut self, feet: Vec3, facing_deg: f32) {
        if !feet.is_finite() {
            return;
        }
        let facing = if facing_deg.is_finite() {
            wrap_deg(facing_deg)
        } else {
            self.state.facing_deg
        };
        self.char_state.teleport(feet);
        self.state.feet = feet;
        self.state.facing_deg = facing;
        self.state.orientation = yaw_quat(facing);
        self.state.angular_velocity = Vec3::ZERO;
        self.state.velocity_xz = Vec3::ZERO;
        self.state.speed = 0.0;
        self.state.desired_speed = 0.0;
        self.state.vertical_speed = 0.0;
        self.state.move_dir = Vec3::ZERO;
        self.state.wish_dir = Vec3::ZERO;
        self.state.grounded = false;
        self.state.ground_normal = Vec3::ZERO;
        self.state.jump = JumpState::default();
        self.state.action = None;
        self.state.active_cues.clear();
        self.state.rotation_delta = Vec3::ZERO;
        self.state.external_pending = Vec3::ZERO;
        self.state.knockback_velocity = Vec3::ZERO;
        self.state.skeletal_contacts.clear();
        self.state.skeletal_correction = Vec3::ZERO;
        self.overlapped = false;
        self.escape_dir = Vec3::ZERO;
        self.tilt_pitch = 0.0;
        self.tilt_roll = 0.0;
        self.state.state = summary_from(&self.state);
    }

    /// 运行期覆盖基础属性（非法输入忽略）。
    pub fn set_attributes(&mut self, attributes: CharacterAttributes) {
        if attributes.validate().is_ok() {
            self.state.attributes = attributes;
        }
    }

    pub fn set_rule_override(&mut self, rule: Option<RuleOverride>) {
        self.rule_override = rule;
    }

    pub fn request_action(&mut self, req: ActionRequest) -> bool {
        if !self.spec.actions.contains_key(&req.id) || !req.dir_hint.is_finite() {
            return false;
        }
        if !(req.speed_scale.is_finite() && req.speed_scale >= 0.0) {
            return false;
        }
        self.queued_action = Some(req);
        true
    }

    pub fn cancel_action(&mut self) -> bool {
        if self.state.action.is_some() || self.queued_action.is_some() {
            self.queued_action = None;
            self.cancel_requested = true;
            true
        } else {
            false
        }
    }

    pub fn push_external(&mut self, delta: Vec3) -> bool {
        if !delta.is_finite() {
            return false;
        }
        self.state.external_pending += delta;
        true
    }

    /// 独立设置光学可见性频道（`None` = 跟随生效碰撞频道；§6.5）。
    pub fn set_view_channels(&mut self, channels: Option<ChannelMask>) {
        self.view_override = channels;
    }

    /// 设置角色基础频道（持久；等价 `MotionCommand.channels`）。
    pub fn set_base_channels(&mut self, channels: ChannelMask) {
        self.base_channels = channels;
    }

    pub fn set_writeback_mode(&mut self, mode: WritebackMode) {
        self.state.writeback_mode = mode;
    }

    /// 角色身份/标签（供 `character_rules` 匹配 `CharacterId` / `Tag`）。
    pub fn set_character_identity(&mut self, id: impl Into<String>, tags: Vec<String>) {
        self.actor_id = id.into();
        self.actor_tags = tags;
    }

    pub(crate) fn snapshot_no_step(&self) -> MotionOutput {
        let mut state = self.state.clone();
        state.events.clear();
        state.rotation_delta = Vec3::ZERO;
        state.channel_changed = false;
        state.collision = CollisionReport::default();
        let state_summary = summary_from(&state);
        MotionOutput {
            feet: state.feet,
            facing_deg: state.facing_deg,
            orientation: state.orientation,
            angular_velocity: state.angular_velocity,
            velocity_xz: state.velocity_xz,
            speed: state.speed,
            desired_speed: state.desired_speed,
            vertical_speed: state.vertical_speed,
            move_dir: state.move_dir,
            wish_dir: state.wish_dir,
            grounded: state.grounded,
            ground_normal: state.ground_normal,
            jump: state.jump.clone(),
            action: None,
            collision: state.collision.clone(),
            sensors: state.sensors.clone(),
            active_channels: state.active_channels,
            view_channels: state.view_channels,
            channel_changed: false,
            rotation_delta: Vec3::ZERO,
            state: state_summary,
            events: Vec::new(),
            anim_rate_hint: state.anim_rate_hint,
            writeback_mode: state.writeback_mode,
            rule: state.rule.clone(),
            attributes_eff: state.attributes_eff,
            skeletal_contacts: state.skeletal_contacts.clone(),
            skeletal_correction: state.skeletal_correction,
        }
    }

    pub(crate) fn build_output(
        &self,
        action_report: Option<ActionReport>,
        events: Vec<MotionEvent>,
    ) -> MotionOutput {
        MotionOutput {
            feet: self.state.feet,
            facing_deg: self.state.facing_deg,
            orientation: self.state.orientation,
            angular_velocity: self.state.angular_velocity,
            velocity_xz: self.state.velocity_xz,
            speed: self.state.speed,
            desired_speed: self.state.desired_speed,
            vertical_speed: self.state.vertical_speed,
            move_dir: self.state.move_dir,
            wish_dir: self.state.wish_dir,
            grounded: self.state.grounded,
            ground_normal: self.state.ground_normal,
            jump: self.state.jump.clone(),
            action: action_report,
            collision: self.state.collision.clone(),
            sensors: self.state.sensors.clone(),
            active_channels: self.state.active_channels,
            view_channels: self.state.view_channels,
            channel_changed: self.state.channel_changed,
            rotation_delta: self.state.rotation_delta,
            state: self.state.state.clone(),
            events,
            anim_rate_hint: self.state.anim_rate_hint,
            writeback_mode: self.state.writeback_mode,
            rule: self.state.rule.clone(),
            attributes_eff: self.state.attributes_eff,
            skeletal_contacts: self.state.skeletal_contacts.clone(),
            skeletal_correction: self.state.skeletal_correction,
        }
    }
}

pub(crate) fn horizontal_move_dir(velocity_xz: Vec3, applied_delta: Vec3) -> Vec3 {
    let speed = velocity_xz.length();
    if speed > 1e-8 {
        velocity_xz.normalize()
    } else {
        horizontal(applied_delta).normalize_or_zero()
    }
}

pub(crate) const MAX_FRAME_DT: f32 = MAX_DT;
