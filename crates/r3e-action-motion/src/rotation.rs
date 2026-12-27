//! 接触/受击/斜坡 → 姿态旋转（契约 §4.8，默认关）。
//!
//! 碰撞胶囊保持轴对齐 +Y；pitch/roll 只进 `orientation` 状态，不进碰撞几何。

use glam::Vec3;

use crate::spec::RotationSpec;
use crate::types::ContactInfo;

/// 接触旋转结果。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ContactSpin {
    pub delta_omega: Vec3,
    pub lever_arm: Vec3,
    pub nonzero: bool,
}

/// 转动惯量的倒数：`1 / (inertia_scale * mass * radius²)`。
pub fn inv_inertia(rot: &RotationSpec, mass_eff: f32, radius: f32) -> f32 {
    let inertia = rot.inertia_scale * mass_eff.max(1e-6) * radius.max(1e-6) * radius.max(1e-6);
    if inertia.is_finite() && inertia > 0.0 {
        1.0 / inertia
    } else {
        0.0
    }
}

/// 由接触点/法线/请求速度计算角速度冲量（`Δω = gain·I⁻¹·(r×J_n)` + yaw 擦碰项）。
///
/// 只对「朝接触面里钻」（`v_req·n < 0`）的接触生效；地面/坡面接触不产生转体。
#[allow(clippy::too_many_arguments)]
pub fn contact_spin(
    rot: &RotationSpec,
    contacts: &[ContactInfo],
    feet: Vec3,
    height: f32,
    v_req: Vec3,
    mass_eff: f32,
    radius: f32,
    max_contacts: usize,
) -> ContactSpin {
    if max_contacts == 0 || !v_req.is_finite() {
        return ContactSpin::default();
    }
    let com = feet + Vec3::Y * (height * 0.5);
    let inv_i = inv_inertia(rot, mass_eff, radius);
    let mut delta = Vec3::ZERO;
    let mut lever = Vec3::ZERO;
    let mut best_mag = 0.0f32;
    let mut used = 0usize;
    for c in contacts {
        if used >= max_contacts.min(4) {
            break;
        }
        if matches!(
            c.kind,
            crate::types::ContactKind::Ground | crate::types::ContactKind::Slope
        ) {
            continue;
        }
        let n = c.normal.normalize_or_zero();
        if n == Vec3::ZERO {
            continue;
        }
        used += 1;
        let r = c.point - com;
        let vn = v_req.dot(n);
        if vn < 0.0 {
            let j_n = -mass_eff * vn * n;
            let dw = rot.contact_lever_gain * inv_i * r.cross(j_n);
            delta += dw;
            let mag = dw.length();
            if mag > best_mag {
                best_mag = mag;
                lever = r;
            }
        }
        if rot.yaw_glance_factor > 0.0 {
            let v_t = v_req - n * vn;
            let cross_y = r.x * v_t.z - r.z * v_t.x;
            let dy = rot.yaw_glance_factor * cross_y;
            delta.y += dy;
            if dy.abs() > best_mag {
                best_mag = dy.abs();
                lever = r;
            }
        }
    }
    ContactSpin {
        delta_omega: delta,
        lever_arm: lever,
        nonzero: delta.length_squared() > 1e-12,
    }
}

/// 偏心冲量（`apply_point`）产生的角速度：`Δω = offcenter_spin_gain · I⁻¹ · (p × J)`，
/// `J = mass_eff · Δv`。
pub fn impulse_offcenter_spin(
    rot: &RotationSpec,
    apply_point: Vec3,
    dv: Vec3,
    mass_eff: f32,
    radius: f32,
) -> Vec3 {
    if rot.offcenter_spin_gain <= 0.0 || !apply_point.is_finite() || !dv.is_finite() {
        return Vec3::ZERO;
    }
    let inv_i = inv_inertia(rot, mass_eff, radius);
    rot.offcenter_spin_gain * inv_i * apply_point.cross(mass_eff * dv)
}

/// 站坡目标倾角（pitch, roll，弧度）：把上方向对齐 `ground_normal` 所需的最小旋转。
pub fn slope_target_tilt(normal: Vec3) -> (f32, f32) {
    let n = normal.normalize_or_zero();
    if n == Vec3::ZERO || n.y >= 1.0 {
        return (0.0, 0.0);
    }
    let axis = Vec3::Y.cross(n);
    let sin = axis.length();
    if sin <= 1e-8 {
        return (0.0, 0.0);
    }
    let angle = n.y.clamp(-1.0, 1.0).acos();
    let scaled = axis.normalize() * angle;
    (scaled.x, scaled.z)
}

/// 线性趋近 0（回正速率）。
pub fn approach_zero(v: f32, step: f32) -> f32 {
    if step <= 0.0 {
        v
    } else if v.abs() <= step {
        0.0
    } else {
        v - v.signum() * step
    }
}
