//! 曲线数学：标量插值、三次 Hermite、四元数 slerp 与归一化。
//!
//! 单位约定：时间秒、切线「值 / 秒」，与 AIR 一致；旋转用四元数 `(x, y, z, w)`。

/// 线性插值，`t` 不夹取（调用方负责区间）。
#[must_use]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// 三次 Hermite：`m0` / `m1` 是两端斜率（值/秒），`dt` 是段长（秒）。
#[must_use]
pub fn hermite(v0: f32, v1: f32, m0: f32, m1: f32, dt: f32, t: f32) -> f32 {
    let a = t;
    let a2 = a * a;
    let a3 = a2 * a;
    let h00 = 2.0 * a3 - 3.0 * a2 + 1.0;
    let h10 = a3 - 2.0 * a2 + a;
    let h01 = -2.0 * a3 + 3.0 * a2;
    let h11 = a3 - a2;
    h00 * v0 + h10 * dt * m0 + h01 * v1 + h11 * dt * m1
}

/// 四元数归一化；长度过小时返回单位四元数，避免 NaN 扩散。
#[must_use]
pub fn normalize_quat(q: [f32; 4]) -> [f32; 4] {
    let len_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if len_sq < 1.0e-12 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let inv = 1.0 / len_sq.sqrt();
    [q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv]
}

/// 最短弧 slerp；`t` 不夹取。
#[must_use]
pub fn slerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let mut b = b;
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if dot < 0.0 {
        b = [-b[0], -b[1], -b[2], -b[3]];
        dot = -dot;
    }
    if dot > 0.999_5 {
        return normalize_quat([
            lerp(a[0], b[0], t),
            lerp(a[1], b[1], t),
            lerp(a[2], b[2], t),
            lerp(a[3], b[3], t),
        ]);
    }
    let theta = dot.clamp(-1.0, 1.0).acos();
    let sin_theta = theta.sin();
    let wa = ((1.0 - t) * theta).sin() / sin_theta;
    let wb = (t * theta).sin() / sin_theta;
    normalize_quat([
        a[0] * wa + b[0] * wb,
        a[1] * wa + b[1] * wb,
        a[2] * wa + b[2] * wb,
        a[3] * wa + b[3] * wb,
    ])
}

#[cfg(test)]
mod tests {
    use super::{hermite, normalize_quat, slerp};

    fn quat_from_axis_angle(angle_rad: f32) -> [f32; 4] {
        let half = angle_rad * 0.5;
        [0.0, half.sin(), 0.0, half.cos()]
    }

    #[test]
    fn hermite_hits_both_ends() {
        assert!((hermite(1.0, 5.0, 0.0, 0.0, 2.0, 0.0) - 1.0).abs() < 1e-6);
        assert!((hermite(1.0, 5.0, 0.0, 0.0, 2.0, 1.0) - 5.0).abs() < 1e-6);
    }

    #[test]
    fn hermite_matches_linear_when_slopes_match_secant() {
        // 斜率 2/秒，段长 1 秒，等价于线性。
        for step in 0..=10 {
            let t = step as f32 / 10.0;
            let value = hermite(0.0, 2.0, 2.0, 2.0, 1.0, t);
            assert!((value - 2.0 * t).abs() < 1e-5, "t={t} value={value}");
        }
    }

    #[test]
    fn slerp_midpoint_is_half_angle() {
        let a = quat_from_axis_angle(0.0);
        let b = quat_from_axis_angle(core::f32::consts::FRAC_PI_2);
        let mid = slerp(a, b, 0.5);
        let expected = quat_from_axis_angle(core::f32::consts::FRAC_PI_4);
        for i in 0..4 {
            assert!((mid[i] - expected[i]).abs() < 1e-5, "component {i}");
        }
    }

    #[test]
    fn normalize_handles_degenerate_input() {
        assert_eq!(normalize_quat([0.0, 0.0, 0.0, 0.0]), [0.0, 0.0, 0.0, 1.0]);
        let q = normalize_quat([1.0, 2.0, 3.0, 4.0]);
        let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
        assert!((len - 1.0).abs() < 1e-6);
    }
}
