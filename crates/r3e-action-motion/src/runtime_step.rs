//! `MotionRuntime::step` 编排（契约 §4.4 / §8.2 固定顺序）。

use glam::Vec3;
use r3e_core::{ChannelMask, SkeletonPosePort};
use r3e_physics::port::{PhysicsQueryPort, QueryFilter};

use crate::attrs::{self, AttrScales};
use crate::cues::{self, CueAccum};
use crate::overlap;
use crate::runtime::{MotionRuntime, MAX_FRAME_DT};
use crate::runtime_pre::clamp_wish_dir;
use crate::spec::{AttributePolicy, MotionRule};
use crate::types::{ActionReport, CollisionReport, MotionCommand, MotionEvent, MotionOutput};
use crate::{clamp_len, horizontal};

/// 前置阶段产物，交给 `runtime_finish` 做求解器结算与收尾。
pub(crate) struct Frame {
    pub dt: f32,
    pub old_feet: Vec3,
    pub prev_grounded: bool,
    pub prev_vy: f32,
    pub events: Vec<MotionEvent>,
    pub action_report: Option<ActionReport>,
    pub action_started: bool,
    pub accum: CueAccum,
    pub rule: MotionRule,
    pub active_channels: ChannelMask,
    pub view_channels: ChannelMask,
    pub channel_changed: bool,
    pub scales: AttrScales,
    pub acting: bool,
    pub action_finished_now: bool,
    pub desired_speed: f32,
    pub internal: Vec3,
    pub extra: Vec3,
    pub requested_delta: Vec3,
    pub ext_requested: Vec3,
    pub qfilter: QueryFilter,
    pub filter_supported: bool,
    pub collision: CollisionReport,
    pub overlapped_now: bool,
    pub escape_dir: Vec3,
    pub stuck_triggered: bool,
}

impl MotionRuntime {
    /// 单帧推进（顺序见契约 §4.4 / §8.2）。
    ///
    /// 不传姿态端口；模板启用 `skeleton.contacts` 时等同于空端口（无接触）。
    pub fn step(&mut self, cmd: &MotionCommand, port: &dyn PhysicsQueryPort) -> MotionOutput {
        self.step_with_pose(cmd, port, None)
    }

    /// 带骨骼姿态端口推进（C15）：用于骨骼级接触/未来骨骼约束与物理模拟。
    ///
    /// 协议：
    /// * 模板 `skeleton.contacts.enabled=false` 时不查询端口，行为与 [`Self::step`] 相同；
    /// * 启用时按 `self.actor_id` 查快照，骨骼接触解析发生在运动学求解前，最多延后 1 帧；
    /// * `PoseSource::Physics` 的姿态只报告接触、不改根位移（避免与物理解算器双写）。
    pub fn step_with_pose(
        &mut self,
        cmd: &MotionCommand,
        port: &dyn PhysicsQueryPort,
        pose: Option<&dyn SkeletonPosePort>,
    ) -> MotionOutput {
        if !cmd.dt.is_finite() || cmd.dt <= 0.0 {
            return self.snapshot_no_step();
        }
        let dt = cmd.dt.min(MAX_FRAME_DT);
        self.stats.steps += 1;

        let mut events: Vec<MotionEvent> = Vec::new();
        let old_feet = self.char_state.feet;
        let prev_grounded = self.state.grounded;
        let prev_vy = self.char_state.velocity_y;
        let old_base = self.base_channels;
        let old_active = self.state.active_channels;
        let old_view = self.state.view_channels;

        // ① 基础频道命令
        if let Some(ch) = cmd.channels {
            if ch != self.base_channels {
                self.base_channels = ch;
            }
        }

        // ② 动作请求 / 取消 / 抢占
        let begun = self.begin_action(cmd, &mut events);

        // ③ notify 消费（同帧积分前）
        let mut instant_rules = Vec::new();
        let accum = self.consume_notifies_into(cmd, dt, &mut events, &mut instant_rules);

        // ④ 规则分层 + 频道求值
        let rule = self.merge_rule(&instant_rules);
        let active_channels = rule.channels.unwrap_or(self.base_channels);
        let view_channels = self.view_override.unwrap_or(active_channels);
        let channel_changed = active_channels != old_active
            || self.base_channels != old_base
            || view_channels != old_view;
        if channel_changed {
            self.stats.channel_switches += 1;
        }

        // ⑤ 属性系数
        let disabled_by_action = rule.ignore_attributes
            || self
                .state
                .action
                .as_ref()
                .map(|a| a.attribute_scale == AttributePolicy::Ignore)
                .unwrap_or(false)
            || self.state.active_cues.iter().any(|c| c.ignore_attributes);
        let scales = attrs::compute(
            &self.spec.attribute_model,
            &self.state.attributes,
            disabled_by_action,
        );
        let eff = scales.eff;
        self.state.attributes_eff = eff;

        // ⑥ 窗口 cue 效果（本帧 dt）与到期
        let mut accum = accum;
        cues::collect_window_effects(
            &mut self.state.active_cues,
            dt,
            self.state.facing_deg,
            &self.spec.attribute_model,
            &self.state.attributes,
            &eff,
            scales.enabled,
            &mut accum,
            &mut events,
        );

        // ⑦ 朝向追踪
        self.state.wish_dir = clamp_wish_dir(cmd.wish_dir);
        self.apply_facing(cmd, dt, accum.spin_lock);

        // ⑧ 动作驱动采样 / 行走速度收敛
        let acting = self.state.action.is_some();
        let (desired_speed, action_delta, action_finished_now) = if acting {
            let (delta, finished) = self.advance_action_drive(dt);
            (horizontal(delta).length() / dt, delta, finished)
        } else {
            let ds = self.advance_walk_velocity(cmd, dt, prev_grounded, &scales, eff);
            (ds, Vec3::ZERO, false)
        };

        // cue 速度激励 + 竖直激励
        let cue_dv_total = accum.accel_dv + accum.impulse_dv;
        let cue_dv_h = horizontal(cue_dv_total);
        let mut total_vel = if acting {
            horizontal(action_delta) / dt + cue_dv_h
        } else {
            self.state.velocity_xz + cue_dv_h
        };
        if let Some(ms) = accum.max_speed {
            total_vel = clamp_len(total_vel, ms.max(0.0));
        }
        self.state.velocity_xz = total_vel;
        if cue_dv_total.y != 0.0 {
            self.char_state.velocity_y += cue_dv_total.y;
            if self.char_state.velocity_y > 0.0 {
                self.char_state.grounded = false;
            }
        }

        // ⑨ 位移请求（内部 + 外力 / 击退 / 位移 cue / 取消策略残留）
        let knock_scale = if scales.enabled {
            eff.knockback_scale
        } else {
            1.0
        };
        self.state.knockback_velocity *= (-self.spec.knockback.decay.max(0.0) * dt).exp();
        self.state.knockback_velocity =
            clamp_len(self.state.knockback_velocity, self.spec.knockback.max_speed);
        let ext_raw = self.state.external_pending + crate::finite_or_zero(cmd.external_delta);
        self.state.external_pending = Vec3::ZERO;
        let ext_requested = ext_raw * knock_scale
            + self.state.knockback_velocity * (dt * knock_scale)
            + accum.displacement;
        let extra_disp = ext_requested + begun.cancel_extra;
        let mut internal = if acting {
            action_delta + cue_dv_h * dt
        } else {
            self.state.velocity_xz * dt
        };
        let mut extra = extra_disp;
        if self.overlapped {
            if rule.overlap_resolve == crate::spec::OverlapResolve::DepenetrateOnly {
                internal = Vec3::ZERO;
                extra = Vec3::ZERO;
            } else {
                internal = overlap::restrict_escape(internal, self.escape_dir);
                extra = overlap::restrict_escape(extra, self.escape_dir);
            }
        }
        let requested_delta = internal + extra;
        let qfilter = QueryFilter {
            active_channels,
            pass_all: rule.filter.pass_all,
            collide_tags: rule.filter.collide_tags.clone(),
            pass_tags: rule.filter.pass_tags.clone(),
            sense_tags: rule.filter.sense_tags.clone(),
            ignore_sensors: rule.filter.ignore_sensors,
        };
        let filter_supported = port.supports_filter(&qfilter);
        if !filter_supported {
            self.stats.filter_fallbacks += 1;
        }

        // ⑩ 过滤 / 频道变化 → 重叠检测与有界去穿
        let mut collision = CollisionReport::default();
        let mut overlapped_now = self.overlapped;
        let mut escape_dir = self.escape_dir;
        let mut stuck_triggered = false;
        if filter_supported {
            if let Some(prev) = &self.prev_query_filter {
                if *prev != qfilter {
                    let (ov, dir) = overlap::resolve_on_filter_change(
                        &mut self.char_state.feet,
                        &self.config,
                        &qfilter,
                        port,
                        rule.overlap_resolve,
                        &mut self.stats,
                        &mut events,
                        &mut collision,
                    );
                    overlapped_now = ov;
                    escape_dir = dir;
                    stuck_triggered = ov;
                }
            }
        }
        self.state.feet = self.char_state.feet;

        let frame = Frame {
            dt,
            old_feet,
            prev_grounded,
            prev_vy,
            events,
            action_report: begun.action_report,
            action_started: begun.action_started,
            accum,
            rule,
            active_channels,
            view_channels,
            channel_changed,
            scales,
            acting,
            action_finished_now,
            desired_speed,
            internal,
            extra,
            requested_delta,
            ext_requested,
            qfilter,
            filter_supported,
            collision,
            overlapped_now,
            escape_dir,
            stuck_triggered,
        };
        self.finish_frame(cmd, port, pose, frame)
    }
}
