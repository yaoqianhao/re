//! 动作驱动曲线采样（Velocity / Curve / Distance / Impulse / None）。

use glam::Vec3;

use crate::spec::{Ease, MotionDrive, MotionSpace};
use crate::types::ActiveAction;
use crate::yaw_quat;

/// 动作总时长（`Velocity{ramp<=0}` / `None` / `Impulse` 返回 0 表示即时/无限占位）。
pub fn drive_duration(drive: &MotionDrive) -> f32 {
    match drive {
        MotionDrive::None | MotionDrive::Impulse { .. } => 0.0,
        MotionDrive::Velocity { ramp, .. } => {
            if *ramp > 0.0 {
                *ramp
            } else {
                0.0
            }
        }
        MotionDrive::Curve { duration, .. } => *duration,
        MotionDrive::Distance { duration, .. } => *duration,
    }
}

/// `Velocity { ramp <= 0 }` 表示恒速不自动结束（直到取消）。
pub fn is_endless(action: &ActiveAction) -> bool {
    matches!(&action.drive, MotionDrive::Velocity { ramp, .. } if *ramp <= 0.0)
}

fn transform_space(space: MotionSpace, action_yaw_rad: f32, v: Vec3) -> Vec3 {
    match space {
        MotionSpace::EntityWorld => v,
        MotionSpace::EntityForward | MotionSpace::RootLocal => {
            let yaw_deg = action_yaw_rad.to_degrees();
            let q = yaw_quat(yaw_deg);
            q * v
        }
    }
}

fn sample_curve(samples: &[(f32, Vec3)], t: f32) -> Vec3 {
    if samples.is_empty() {
        return Vec3::ZERO;
    }
    if t <= samples[0].0 {
        return samples[0].1;
    }
    let last = samples[samples.len() - 1];
    if t >= last.0 {
        return last.1;
    }
    for w in samples.windows(2) {
        let (t0, p0) = w[0];
        let (t1, p1) = w[1];
        if t >= t0 && t <= t1 {
            let span = (t1 - t0).max(1e-6);
            let a = ((t - t0) / span).clamp(0.0, 1.0);
            return p0.lerp(p1, a);
        }
    }
    last.1
}

fn velocity_integral(speed: f32, ramp: f32, t0: f32, t1: f32) -> f32 {
    let integral = |t: f32| -> f32 {
        if ramp > 0.0 {
            let a = (t / ramp).clamp(0.0, 1.0);
            if t <= ramp {
                speed * t * a * 0.5
            } else {
                speed * ramp * 0.5 + speed * (t - ramp)
            }
        } else {
            speed * t
        }
    };
    integral(t1) - integral(t0)
}

/// 采样动作在 `[t0, t1]` 区间的世界空间位移（已乘 `speed_scale`）。
pub fn sample_drive(action: &ActiveAction, t0: f32, t1: f32) -> Vec3 {
    let scale = if action.speed_scale.is_finite() && action.speed_scale >= 0.0 {
        action.speed_scale
    } else {
        1.0
    };
    match &action.drive {
        MotionDrive::None => Vec3::ZERO,
        MotionDrive::Velocity { speed, ramp } => {
            let dist = velocity_integral(*speed, *ramp, t0, t1);
            transform_space(
                MotionSpace::EntityForward,
                action.action_yaw_rad,
                Vec3::new(0.0, 0.0, dist) * scale,
            )
        }
        MotionDrive::Curve {
            space,
            duration: _,
            samples,
        } => {
            let a = sample_curve(samples, t0);
            let b = sample_curve(samples, t1);
            transform_space(*space, action.action_yaw_rad, (b - a) * scale)
        }
        MotionDrive::Distance {
            total,
            duration,
            ease,
        } => {
            let dur = (*duration).max(1e-6);
            let fa = ease_frac(*ease, t0 / dur);
            let fb = ease_frac(*ease, t1 / dur);
            transform_space(
                MotionSpace::EntityForward,
                action.action_yaw_rad,
                *total * (fb - fa) * scale,
            )
        }
        MotionDrive::Impulse { delta } => transform_space(
            MotionSpace::EntityForward,
            action.action_yaw_rad,
            *delta * scale,
        ),
    }
}

fn ease_frac(ease: Ease, t: f32) -> f32 {
    ease.eval(t)
}

/// 剩余位移（用于取消策略 Complete / Decay）。
pub fn remaining_drive(action: &ActiveAction, elapsed: f32) -> Vec3 {
    if is_endless(action) {
        return Vec3::ZERO;
    }
    sample_drive(action, elapsed, action.duration)
}

/// 动作初始 yaw：`dir_hint` 非零优先，否则沿用角色当前 facing。
pub fn resolve_action_yaw(facing_deg: f32, dir_hint: Vec3) -> f32 {
    let hint = Vec3::new(dir_hint.x, 0.0, dir_hint.z);
    if hint.is_finite() && hint.length_squared() > 1e-8 {
        let n = hint.normalize();
        let deg = n.x.atan2(n.z).to_degrees();
        crate::wrap_deg(deg)
    } else {
        crate::wrap_deg(facing_deg)
    }
}
