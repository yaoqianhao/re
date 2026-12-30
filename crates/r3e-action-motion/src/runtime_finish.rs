//! `MotionRuntime::step` 收尾阶段：运动学求解、碰撞报告、传感器、旋转、跳跃与输出。

use glam::{Quat, Vec3};
use r3e_character::{CharacterSolver, KinematicSolver};
use r3e_physics::port::{ContactHit, MoveIntent, PhysicsQueryPort};

use crate::overlap;
use crate::rotation;
use crate::runtime::{horizontal_move_dir, jump_base_speed, summary_from, MotionRuntime};
use crate::runtime_step::Frame;
use crate::spec::{RotationPolicy, VelocityPolicy};
use crate::types::{
    ActionReport, ContactInfo, ContactKind, JumpPhase, JumpState, MotionEvent, MotionOutput,
    SensorRef, SpinSource,
};
use crate::{horizontal, wrap_deg, yaw_quat};

fn contact_kind(normal: Vec3, max_slope_cos: f32, started_inside: bool) -> ContactKind {
    if started_inside {
        return ContactKind::Obstacle;
    }
    let n = normal.normalize_or_zero();
    if n == Vec3::ZERO {
        return ContactKind::Wall;
    }
    if n.y >= max_slope_cos {
        ContactKind::Ground
    } else if n.y > 0.0 {
        ContactKind::Slope
    } else if n.y <= -0.3 {
        ContactKind::Ceiling
    } else {
        ContactKind::Wall
    }
}

fn finite_nonneg(v: f32, fallback: f32) -> f32 {
    if v.is_finite() && v >= 0.0 {
        v
    } else {
        fallback
    }
}

impl MotionRuntime {
    pub(crate) fn finish_frame(
        &mut self,
        cmd: &crate::types::MotionCommand,
        port: &dyn PhysicsQueryPort,
        pose: Option<&dyn r3e_core::SkeletonPosePort>,
        mut frame: Frame,
    ) -> MotionOutput {
        let dt = frame.dt;

        // ⑩b 骨骼级接触（C15）：在求解器前解析，推根修正并入外部位移走同一运动学求解。
        self.apply_skeletal_contacts(pose, port, &mut frame);

        // ⑪ 运动学求解器（每帧至多一次 move_horizontal + settle_vertical）
        let action_gravity_scale = self
            .state
            .action
            .as_ref()
            .map(|a| a.gravity_scale)
            .unwrap_or(1.0);
        let gravity_scale = finite_nonneg(frame.rule.gravity_scale, 1.0)
            * finite_nonneg(action_gravity_scale, 1.0)
            * finite_nonneg(frame.accum.gravity_scale, 1.0);
        let gravity_this = (self.spec.jump.gravity * gravity_scale).min(0.0);
        let jump_speed_this = jump_base_speed(&self.spec) * frame.scales.eff.jump_scale;
        let expected_vy = (frame.prev_vy + gravity_this * dt).max(self.spec.jump.terminal_speed);
        let jump_requested = cmd.jump && self.char_state.grounded && frame.filter_supported;

        let outcome: Option<r3e_physics::port::MoveOutcome> = if frame.filter_supported {
            let mut cfg = self.config;
            cfg.gravity = gravity_this;
            cfg.jump_speed = jump_speed_this;
            let intent = if frame.acting {
                MoveIntent {
                    wish_dir: Vec3::ZERO,
                    jump: jump_requested,
                    external: frame.internal + frame.extra,
                    wish_speed: Some(0.0),
                    filter: frame.qfilter.clone(),
                }
            } else {
                let inner_h = horizontal(frame.internal);
                let len = inner_h.length();
                MoveIntent {
                    wish_dir: if len > 1e-8 {
                        inner_h / len
                    } else {
                        Vec3::ZERO
                    },
                    jump: jump_requested,
                    external: frame.extra,
                    wish_speed: Some(len / dt),
                    filter: frame.qfilter.clone(),
                }
            };
            let out = KinematicSolver.step(&cfg, &mut self.char_state, intent, dt, port);
            if out.filter_unsupported {
                self.stats.filter_fallbacks += 1;
            }
            Some(out)
        } else {
            None
        };

        // ⑫ 碰撞结果 / 速度策略
        let new_feet = self.char_state.feet;
        let applied_delta = new_feet - frame.old_feet;
        let residual = frame.requested_delta - applied_delta;
        let max_slope_cos = self.config.max_slope_deg.to_radians().cos();
        let mut contacts: Vec<ContactInfo> = Vec::new();
        let mut blocked = false;
        let mut step_up = 0.0f32;
        if let Some(out) = &outcome {
            blocked = out.blocked && !out.filter_unsupported;
            step_up = out.step_up;
            let n = (out.contact_count as usize).min(crate::types::MAX_REPORTED_CONTACTS);
            for hit in out.contacts.iter().take(n) {
                let hit: &ContactHit = hit;
                contacts.push(ContactInfo {
                    point: hit.point,
                    normal: hit.normal,
                    kind: contact_kind(hit.normal, max_slope_cos, hit.started_inside),
                    body: hit.body,
                    node: hit.node,
                    penetration: 0.0,
                });
            }
        }
        let grounded = if frame.filter_supported {
            self.char_state.grounded
        } else {
            self.state.grounded
        };
        let ground_normal = if grounded {
            self.char_state.ground_normal
        } else {
            Vec3::ZERO
        };
        if self.char_state.velocity_y < self.spec.jump.terminal_speed {
            self.char_state.velocity_y = self.spec.jump.terminal_speed;
        }
        self.state.feet = new_feet;
        self.state.grounded = grounded;
        self.state.ground_normal = ground_normal;
        self.state.vertical_speed = self.char_state.velocity_y;

        if blocked {
            self.stats.blocked += 1;
            match frame.rule.velocity_on_block {
                VelocityPolicy::Clip => {
                    let mut v = self.state.velocity_xz;
                    let mut clipped = false;
                    for c in &contacts {
                        if matches!(c.kind, ContactKind::Ground | ContactKind::Slope) {
                            continue;
                        }
                        let n = horizontal(c.normal).normalize_or_zero();
                        if n != Vec3::ZERO && v.dot(n) < 0.0 {
                            v -= n * v.dot(n);
                            clipped = true;
                        }
                    }
                    if !clipped {
                        v = horizontal(applied_delta) / dt;
                    }
                    self.state.velocity_xz = crate::finite_or_zero(v);
                }
                VelocityPolicy::Preserve => {}
                VelocityPolicy::Zero => self.state.velocity_xz = Vec3::ZERO,
            }
        }
        if step_up > 0.0 {
            self.stats.step_ups += 1;
        }

        // ⑬ 动作结束 / 撞墙打断
        if blocked
            && self.state.action.is_some()
            && !frame.rule.keep_action_progress_on_block
            && frame.filter_supported
        {
            if let Some(act) = self.state.action.take() {
                frame.events.push(MotionEvent::ActionCancelled);
                self.stats.action_cancels += 1;
                frame.action_report = Some(ActionReport {
                    id: act.id,
                    elapsed: act.elapsed,
                    duration: act.duration,
                    finished: true,
                    cancelled: true,
                });
            }
        } else if frame.action_finished_now {
            if let Some(act) = self.state.action.take() {
                frame.events.push(MotionEvent::ActionEnd);
                frame.action_report = Some(ActionReport {
                    id: act.id,
                    elapsed: act.elapsed,
                    duration: act.duration,
                    finished: true,
                    cancelled: false,
                });
            }
        }
        if let Some(act) = &self.state.action {
            if frame.action_report.is_none() || frame.action_started {
                frame.action_report = Some(ActionReport {
                    id: act.id.clone(),
                    elapsed: act.elapsed,
                    duration: act.duration,
                    finished: false,
                    cancelled: false,
                });
            }
        }
        // ⑭ 传感器（每步至多一次；按频道与 filter 过滤；ignore_sensors 视为空集刷新进出）
        if frame.filter_supported && port.port_caps().sensors {
            let capsule = self.config.capsule(self.config.center(new_feet));
            let mut cur: Vec<SensorRef> = if frame.qfilter.ignore_sensors {
                Vec::new()
            } else {
                port.sensor_overlap(&capsule, &frame.qfilter)
                    .into_iter()
                    .map(|h| SensorRef {
                        node: h.node,
                        body: h.body,
                    })
                    .collect()
            };
            cur.sort();
            cur.dedup();
            for s in &cur {
                if !self.state.sensors.contains(s) {
                    frame.events.push(MotionEvent::SensorEnter {
                        node: s.node,
                        body: s.body,
                    });
                }
            }
            for s in &self.state.sensors {
                if !cur.contains(s) {
                    frame.events.push(MotionEvent::SensorExit {
                        node: s.node,
                        body: s.body,
                    });
                }
            }
            self.state.sensors = cur;
        }

        // ⑮ 移动后复查重叠是否解除
        if frame.filter_supported && frame.overlapped_now {
            let still = overlap::still_overlapped(new_feet, &self.config, &frame.qfilter, port);
            if !still {
                frame.overlapped_now = false;
                frame.escape_dir = Vec3::ZERO;
            } else if !frame.stuck_triggered {
                self.stats.overlap_stuck_frames += 1;
            }
        }
        let mut collision = frame.collision;
        collision.overlapped = frame.overlapped_now;
        collision.requested_delta = frame.requested_delta;
        collision.applied_delta = applied_delta;
        collision.residual = residual;
        collision.slide_delta = horizontal(applied_delta);
        let ext_len = frame.ext_requested.length();
        collision.external_clipped = if ext_len > 1e-8 && residual.length() > 1e-8 {
            let r = residual.length().min(ext_len);
            frame.ext_requested * (r / ext_len)
        } else {
            Vec3::ZERO
        };
        collision.blocked = blocked;
        collision.step_up = step_up;
        collision.contacts = contacts;

        // ⑯ 旋转（接触 / 偏心冲量 / 脚本 cue / 斜坡对齐 / 夹紧）
        let rot_spec = &self.spec.rotation;
        let mass_eff = if frame.scales.enabled {
            self.state.attributes.mass.max(1e-6)
        } else {
            1.0
        };
        let mut omega =
            self.state.angular_velocity * (-rot_spec.angular_damping.max(0.0) * dt).exp();
        let mut spin_source = SpinSource::None;
        let mut lever_arm = Vec3::ZERO;
        let contact_ok = rot_spec.enabled
            && frame.rule.rotation == RotationPolicy::Resolve
            && !frame.overlapped_now
            && !collision.contacts.is_empty();
        if contact_ok {
            let v_req = frame.requested_delta / dt;
            let cs = rotation::contact_spin(
                rot_spec,
                &collision.contacts,
                new_feet,
                self.spec.character.height,
                v_req,
                mass_eff,
                self.spec.character.radius,
                rot_spec.max_contacts,
            );
            if cs.nonzero {
                omega += cs.delta_omega;
                lever_arm = cs.lever_arm;
                spin_source = SpinSource::ContactLever;
            }
        }
        if rot_spec.enabled && frame.rule.rotation == RotationPolicy::Resolve {
            for (dv, point) in &frame.accum.pending_impulses {
                if let Some(p) = point {
                    let dw = rotation::impulse_offcenter_spin(
                        rot_spec,
                        *p,
                        *dv,
                        mass_eff,
                        self.spec.character.radius,
                    );
                    if dw.length_squared() > 1e-12 {
                        if lever_arm == Vec3::ZERO {
                            lever_arm = *p;
                        }
                        omega += dw;
                        spin_source = SpinSource::ImpulseOffCenter;
                    }
                }
            }
        }
        if frame.accum.angular_add.length_squared() > 1e-12 {
            omega += frame.accum.angular_add;
            if spin_source == SpinSource::None {
                spin_source = SpinSource::Scripted;
            }
        }
        if spin_source == SpinSource::None
            && (frame.accum.has_scripted_rotation
                || frame.accum.instant_rotation.length_squared() > 1e-12)
        {
            spin_source = SpinSource::Scripted;
        }
        let max_w = rot_spec.max_angular_speed;
        let mag = omega.length();
        if mag > max_w && mag > 0.0 {
            omega *= max_w / mag;
            frame.events.push(MotionEvent::SpinClamped);
            self.stats.spin_events += 1;
        }
        let rotation_delta = omega * dt + frame.accum.instant_rotation;
        let facing = wrap_deg(self.state.facing_deg + rotation_delta.y.to_degrees());
        self.tilt_pitch += rotation_delta.x;
        self.tilt_roll += rotation_delta.z;
        if rot_spec.enabled
            && frame.rule.rotation == RotationPolicy::Resolve
            && rot_spec.slope_tilt_align > 0.0
            && grounded
        {
            let (tp, tr) = rotation::slope_target_tilt(ground_normal);
            let w = rot_spec.slope_tilt_align.clamp(0.0, 1.0);
            self.tilt_pitch += (tp - self.tilt_pitch) * w;
            self.tilt_roll += (tr - self.tilt_roll) * w;
            if (tp != 0.0 || tr != 0.0) && spin_source == SpinSource::None {
                spin_source = SpinSource::SlopeAlign;
            }
        }
        if rot_spec.enabled && rot_spec.upright_restore_rate > 0.0 {
            let step = rot_spec.upright_restore_rate * dt;
            self.tilt_pitch = rotation::approach_zero(self.tilt_pitch, step);
            self.tilt_roll = rotation::approach_zero(self.tilt_roll, step);
        }
        let max_tilt = rot_spec.max_tilt_deg.to_radians();
        self.tilt_pitch = self.tilt_pitch.clamp(-max_tilt, max_tilt);
        self.tilt_roll = self.tilt_roll.clamp(-max_tilt, max_tilt);
        self.state.angular_velocity = omega;
        self.state.facing_deg = facing;
        let tilt_q = Quat::from_rotation_x(self.tilt_pitch) * Quat::from_rotation_z(self.tilt_roll);
        self.state.orientation = (yaw_quat(facing) * tilt_q).normalize();
        self.state.rotation_delta = rotation_delta;
        collision.rotation_delta = rotation_delta;
        collision.lever_arm = lever_arm;
        collision.spin_source = spin_source;

        // ⑰ 跳跃状态机与事件
        let takeoff = jump_requested && frame.prev_grounded && !grounded;
        let mut jump = self.state.jump.clone();
        if takeoff {
            jump = JumpState {
                phase: JumpPhase::Ascent,
                takeoff_y: frame.old_feet.y,
                configured_height: self.spec.jump.height,
                current_height: 0.0,
                max_height: 0.0,
                apex_speed: None,
                air_time: 0.0,
                land_speed: None,
            };
            frame.events.push(MotionEvent::Takeoff);
            self.stats.jumps += 1;
        } else if !grounded {
            if matches!(jump.phase, JumpPhase::Grounded | JumpPhase::Land) {
                jump.phase = JumpPhase::Fall;
                jump.takeoff_y = frame.old_feet.y;
                jump.configured_height = self.spec.jump.height;
                jump.current_height = 0.0;
                jump.max_height = 0.0;
                jump.apex_speed = None;
                jump.land_speed = None;
                jump.air_time = 0.0;
            }
            jump.air_time += dt;
            jump.current_height = (new_feet.y - jump.takeoff_y).max(0.0);
            jump.max_height = jump.max_height.max(jump.current_height);
            let vy = self.state.vertical_speed;
            if jump.phase == JumpPhase::Ascent && vy <= 0.0 {
                jump.phase = JumpPhase::Apex;
                jump.apex_speed = Some(vy);
                frame.events.push(MotionEvent::Apex);
            } else if jump.phase == JumpPhase::Apex && vy < 0.0 {
                jump.phase = JumpPhase::Fall;
            }
        } else if matches!(
            jump.phase,
            JumpPhase::Ascent | JumpPhase::Apex | JumpPhase::Fall
        ) {
            jump.phase = JumpPhase::Land;
            jump.land_speed = Some(expected_vy);
            jump.current_height = 0.0;
            frame.events.push(MotionEvent::Land);
        } else {
            jump.phase = JumpPhase::Grounded;
        }
        self.state.jump = jump;
        if blocked && !self.prev_blocked {
            frame.events.push(MotionEvent::Blocked);
        }

        // ⑱ 状态汇总与输出
        let speed = self.state.velocity_xz.length();
        // 动作驱动位移由模板决定，撞到障碍时速度会被物理裁剪为 0；动画速率若跟着
        // 裁剪后的速度走会把挥砍动画放慢/冻结，而动作时间轴与 hitbox 窗口仍在推进，
        // 导致刀身与判定脱节。动作态改用未裁剪的 desired_speed，行走态仍按实际速度。
        let anim_speed = if self.state.action.is_some() {
            frame.desired_speed.max(0.0)
        } else {
            speed
        };
        let base_speed = self
            .state
            .action
            .as_ref()
            .and_then(|a| a.base_speed)
            .or(cmd.clip_base_speed);
        let anim_rate_hint = match base_speed {
            Some(b) if b.is_finite() && b > 0.0 => {
                anim_speed / b * self.state.attributes_eff.anim_rate_scale
            }
            _ => 0.0,
        };
        self.state.speed = speed;
        self.state.desired_speed = frame.desired_speed.max(0.0);
        self.state.move_dir = horizontal_move_dir(self.state.velocity_xz, applied_delta);
        self.state.active_channels = frame.active_channels;
        self.state.view_channels = frame.view_channels;
        self.state.channel_changed = frame.channel_changed;
        self.state.anim_rate_hint = anim_rate_hint;
        self.state.rule = frame.rule.clone();
        self.state.collision = collision;
        self.state.events = frame.events.clone();
        self.state.state = summary_from(&self.state);
        self.prev_query_filter = Some(frame.qfilter);
        self.overlapped = frame.overlapped_now;
        self.escape_dir = frame.escape_dir;
        self.prev_blocked = blocked;

        self.build_output(frame.action_report, frame.events)
    }

    /// 骨骼接触解析 + 进出事件 + 台账更新 + 推根修正并入 `frame.extra`。
    fn apply_skeletal_contacts(
        &mut self,
        pose: Option<&dyn r3e_core::SkeletonPosePort>,
        port: &dyn PhysicsQueryPort,
        frame: &mut Frame,
    ) {
        let contacts_spec = &self.spec.skeleton.contacts;
        if !contacts_spec.enabled {
            self.state.skeletal_correction = Vec3::ZERO;
            if !self.state.skeletal_contacts.is_empty() {
                let old = std::mem::take(&mut self.state.skeletal_contacts);
                for c in old {
                    frame.events.push(MotionEvent::BoneContactEnd {
                        bone: c.bone,
                        node: c.node,
                        body: c.body,
                    });
                }
            }
            return;
        }
        let max_slope_cos = self.config.max_slope_deg.to_radians().cos();
        let res = if frame.filter_supported {
            crate::skeletal::resolve_with_port(
                contacts_spec,
                pose,
                &self.actor_id,
                &frame.qfilter,
                port,
                max_slope_cos,
            )
        } else {
            crate::skeletal::SkeletalResolution::default()
        };
        self.stats.skeletal_missing_bones += res.missing_bones;
        if res.physics_skipped {
            self.stats.skeletal_physics_skips += 1;
        }
        // 进出事件：以 (bone, node, body) 比较上一帧集合。
        for c in &res.contacts {
            let exists =
                self.state.skeletal_contacts.iter().any(|p| {
                    (p.bone.as_str(), p.node, p.body) == (c.bone.as_str(), c.node, c.body)
                });
            if !exists {
                frame.events.push(MotionEvent::BoneContact {
                    bone: c.bone.clone(),
                    node: c.node,
                    body: c.body,
                });
                self.stats.skeletal_contacts += 1;
            }
        }
        for p in &self.state.skeletal_contacts {
            let exists = res
                .contacts
                .iter()
                .any(|c| (c.bone.as_str(), c.node, c.body) == (p.bone.as_str(), p.node, p.body));
            if !exists {
                frame.events.push(MotionEvent::BoneContactEnd {
                    bone: p.bone.clone(),
                    node: p.node,
                    body: p.body,
                });
            }
        }
        self.state.skeletal_contacts = res.contacts;
        self.state.skeletal_correction = Vec3::ZERO;
        if res.correction != Vec3::ZERO {
            frame.extra += res.correction;
            frame.requested_delta += res.correction;
            frame.ext_requested += res.correction;
            self.state.skeletal_correction = res.correction;
            self.stats.skeletal_corrections += 1;
        }
    }
}
