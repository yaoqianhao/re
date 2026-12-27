//! `MotionRuntime::step` 前置阶段辅助：动作开始/取消、notify 消费、规则分层、
//! 朝向追踪、动作驱动与行走速度收敛。

use glam::Vec3;

use crate::action::{drive_duration, is_endless, resolve_action_yaw, sample_drive};
use crate::attrs::{self, AttrScales};
use crate::cues::{self, CueAccum};
use crate::runtime::{cancel_policy_extra, selector_matches, MotionRuntime};
use crate::spec::{MotionDrive, MotionRule, MoveTier, RuleOverride};
use crate::types::{
    ActionReport, ActiveAction, AttributesEff, MotionCommand, MotionEvent, MotionState,
};
use crate::{delta_deg, finite_or_zero, horizontal, wrap_deg};

pub(crate) struct ActionBegin {
    pub action_report: Option<ActionReport>,
    pub cancel_extra: Vec3,
    pub action_started: bool,
}

impl MotionRuntime {
    /// 动作请求 / 取消 / 抢占（§4.4 第 5 步前置）。
    pub(crate) fn begin_action(
        &mut self,
        cmd: &MotionCommand,
        events: &mut Vec<MotionEvent>,
    ) -> ActionBegin {
        let mut action_report: Option<ActionReport> = None;
        let mut cancel_extra = Vec3::ZERO;
        let req = cmd.action.clone().or_else(|| self.queued_action.take());
        let cancel_now = cmd.cancel_action || self.cancel_requested;
        self.cancel_requested = false;
        let want_start = req.filter(|r| self.spec.actions.contains_key(&r.id));
        if cancel_now && want_start.is_none() {
            if let Some(prev) = self.state.action.take() {
                cancel_extra += cancel_policy_extra(&prev);
                self.state.velocity_xz = Vec3::ZERO;
                events.push(MotionEvent::ActionCancelled);
                self.stats.action_cancels += 1;
                action_report = Some(ActionReport {
                    id: prev.id.clone(),
                    elapsed: prev.elapsed,
                    duration: prev.duration,
                    finished: true,
                    cancelled: true,
                });
            }
        }
        let action_started = want_start.is_some();
        if let Some(r) = want_start {
            if let Some(prev) = self.state.action.take() {
                cancel_extra += cancel_policy_extra(&prev);
                self.state.velocity_xz = Vec3::ZERO;
                events.push(MotionEvent::ActionCancelled);
                self.stats.action_cancels += 1;
            }
            if let Some(profile) = self.spec.actions.get(&r.id).cloned() {
                let yaw = resolve_action_yaw(self.state.facing_deg, r.dir_hint);
                let scale = if r.speed_scale.is_finite() && r.speed_scale >= 0.0 {
                    r.speed_scale
                } else {
                    1.0
                };
                self.state.action = Some(ActiveAction {
                    id: r.id.clone(),
                    elapsed: 0.0,
                    duration: drive_duration(&profile.drive),
                    drive: profile.drive,
                    cancel_policy: profile.cancel_policy,
                    speed_scale: scale,
                    base_speed: profile.base_speed,
                    gravity_scale: profile.gravity_scale,
                    lock_facing: profile.lock_facing,
                    attribute_scale: profile.attribute_scale,
                    action_yaw_rad: yaw.to_radians(),
                    done: false,
                });
                self.action_generation = self.action_generation.wrapping_add(1);
                self.cue_once_seen.clear();
                self.cue_loop_last_frame.clear();
                if profile.lock_facing {
                    self.state.facing_deg = yaw;
                }
                self.state.velocity_xz = Vec3::ZERO;
                events.push(MotionEvent::ActionStart);
            }
        }
        ActionBegin {
            action_report,
            cancel_extra,
            action_started,
        }
    }

    /// 规则分层：default_rule → character_rules → 技能 → notify 窗口 → 运行期覆盖。
    pub(crate) fn merge_rule(&self, instant_rules: &[RuleOverride]) -> MotionRule {
        let mut rule = self.spec.default_rule.clone();
        rule.filter = rule.filter.normalized();
        let action_id = self.state.action.as_ref().map(|a| a.id.clone());
        for ov in &self.spec.character_rules {
            if selector_matches(
                &ov.apply_to,
                &self.actor_id,
                &self.actor_tags,
                action_id.as_deref(),
            ) {
                rule.apply_override(ov);
            }
        }
        if let Some(act) = &self.state.action {
            if let Some(prof) = self.spec.actions.get(&act.id) {
                if let Some(ov) = &prof.rule {
                    rule.apply_override(ov);
                }
            }
        }
        for cue in &self.state.active_cues {
            if let Some(ov) = &cue.rule {
                rule.apply_override(ov);
            }
        }
        for ov in instant_rules {
            rule.apply_override(ov);
        }
        if let Some(ov) = &self.rule_override {
            rule.apply_override(ov);
        }
        rule
    }

    /// 朝向追踪：`face_target_deg` 优先，其次 `face_target_x/z`，最后移动方向。
    pub(crate) fn apply_facing(&mut self, cmd: &MotionCommand, dt: f32, spin_lock: bool) {
        let lock_facing = self
            .state
            .action
            .as_ref()
            .map(|a| a.lock_facing)
            .unwrap_or(false)
            || spin_lock;
        if lock_facing {
            return;
        }
        let target = resolve_face_target(cmd, &self.state);
        if let Some(t) = target {
            let delta = delta_deg(self.state.facing_deg, t);
            let max_turn = (self.spec.turn_rate_deg * dt).max(0.0);
            let turn = delta.clamp(-max_turn, max_turn);
            self.state.facing_deg = wrap_deg(self.state.facing_deg + turn);
        }
    }

    /// 推进当前动作的 elapsed 并返回本帧位移（`action_finished_now` 表示本帧结束）。
    pub(crate) fn advance_action_drive(&mut self, dt: f32) -> (Vec3, bool) {
        let Some(act) = self.state.action.as_mut() else {
            return (Vec3::ZERO, false);
        };
        match &act.drive {
            MotionDrive::None | MotionDrive::Impulse { .. } => {
                let delta = sample_drive(act, 0.0, 0.0);
                act.elapsed = act.duration;
                act.done = true;
                (delta, true)
            }
            _ if is_endless(act) => {
                let t0 = act.elapsed;
                let t1 = t0 + dt;
                let delta = sample_drive(act, t0, t1);
                act.elapsed = t1;
                (delta, false)
            }
            _ => {
                let t0 = act.elapsed;
                let dur = act.duration;
                let t1 = (t0 + dt).min(dur);
                let delta = sample_drive(act, t0, t1);
                act.elapsed = t1;
                if t1 >= dur - 1e-6 {
                    act.done = true;
                    (delta, true)
                } else {
                    (delta, false)
                }
            }
        }
    }

    /// 非动作态：档位目标速度 + accel/decel 收敛，返回 `desired_speed`。
    pub(crate) fn advance_walk_velocity(
        &mut self,
        cmd: &MotionCommand,
        dt: f32,
        prev_grounded: bool,
        scales: &AttrScales,
        eff: AttributesEff,
    ) -> f32 {
        let tier_speed = match cmd.tier {
            MoveTier::Walk => self.spec.tiers.walk,
            MoveTier::Run => self.spec.tiers.run,
            MoveTier::Sprint => self.spec.tiers.sprint,
            MoveTier::None => 0.0,
        };
        let mut base = match cmd.tier_speed {
            Some(v) if v.is_finite() && v >= 0.0 => v,
            _ => tier_speed,
        };
        base = base.min(self.spec.move_speed_cap);
        if self.spec.attribute_model.speed_cap_scaled && scales.enabled {
            base *= eff.accel_scale;
        }
        let wish_mag = self.state.wish_dir.length().min(1.0);
        let air_control = if prev_grounded {
            1.0
        } else {
            self.spec.jump.air_control
        };
        let desired_speed = base * wish_mag * air_control;
        let dir = self.state.wish_dir.normalize_or_zero();
        let target = dir * desired_speed;
        let cur = self.state.velocity_xz;
        let slowing = target.length() <= 1e-6 || target.length() < cur.length();
        let rate = if slowing {
            self.spec.decel * scales.decel_scale
        } else {
            self.spec.accel * eff.accel_scale
        };
        let max_delta = (rate * dt).max(0.0);
        let diff = target - cur;
        if rate <= 0.0 {
            // 不收敛：保持当前速度
        } else if diff.length() <= max_delta {
            self.state.velocity_xz = target;
        } else if diff.length_squared() > 0.0 {
            self.state.velocity_xz = cur + diff.normalize() * max_delta;
        }
        desired_speed
    }

    /// 消费 notify 并把事件写回 `events`（避免调用方借用冲突）。
    pub(crate) fn consume_notifies_into(
        &mut self,
        cmd: &MotionCommand,
        dt: f32,
        events: &mut Vec<MotionEvent>,
        instant_rules: &mut Vec<RuleOverride>,
    ) -> CueAccum {
        let mut accum = CueAccum::default();
        let mut local_events: Vec<MotionEvent> = Vec::new();
        {
            let action_ignores = self
                .state
                .action
                .as_ref()
                .map(|a| a.attribute_scale == crate::spec::AttributePolicy::Ignore)
                .unwrap_or(false);
            let provisional = attrs::compute(
                &self.spec.attribute_model,
                &self.state.attributes,
                action_ignores,
            );
            let mut ctx = cues::CueProcessCtx {
                spec: &self.spec,
                generation: self.action_generation,
                facing_deg: self.state.facing_deg,
                dt,
                model: &self.spec.attribute_model,
                attributes: &self.state.attributes,
                eff: &provisional.eff,
                attrs_enabled: provisional.enabled,
                once_seen: &mut self.cue_once_seen,
                loop_last: &mut self.cue_loop_last_frame,
            };
            cues::consume_notifies(
                &mut ctx,
                &cmd.notifies,
                &mut self.state.active_cues,
                &mut self.stats,
                &mut local_events,
                &mut accum,
                instant_rules,
            );
        }
        events.append(&mut local_events);
        accum
    }
}

fn resolve_face_target(cmd: &MotionCommand, state: &MotionState) -> Option<f32> {
    if let Some(deg) = cmd.face_target_deg {
        if deg.is_finite() {
            return Some(wrap_deg(deg));
        }
    }
    if let (Some(x), Some(z)) = (cmd.face_target_x, cmd.face_target_z) {
        if x.is_finite() && z.is_finite() && (x * x + z * z) > 1e-8 {
            return Some(wrap_deg(x.atan2(z).to_degrees()));
        }
    }
    if state.action.is_none() && state.wish_dir.length_squared() > 1e-8 {
        return Some(wrap_deg(
            state.wish_dir.x.atan2(state.wish_dir.z).to_degrees(),
        ));
    }
    None
}

/// 命令水平期望方向（长度截到 ≤1，保留模拟量）。
pub(crate) fn clamp_wish_dir(wish: Vec3) -> Vec3 {
    let mut w = finite_or_zero(horizontal(wish));
    if w.length() > 1.0 {
        w = w.normalize();
    }
    w
}
