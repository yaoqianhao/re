//! AIR 采样与展示用到的小工具（四元数归一 / slerp / 字节格式化）。

/// 把字节数格式化成人类可读文本。
pub(crate) fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

/// 四元数归一化（FBX/GLB 都可能给出未归一化的旋转）。
pub(crate) fn normalize_quat(q: [f32; 4]) -> [f32; 4] {
    let len2 = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if len2 > 1e-20 && len2.is_finite() {
        let inv = 1.0 / len2.sqrt();
        [q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// 四元数球面插值（最短路径），`t` 已由调用方夹在 `0..=1`。
///
/// 骨骼动画的关键帧旋转必须走 slerp：对四元数直接线性插值在夹角大时会让
/// 中间帧的角速度明显变慢（nlerp 只是把结果投影回球面，误差仍在），
/// 逐帧烘焙的 30fps 数据看不出来，旋转很快的动作就会「卡一下」。
pub(crate) fn slerp_quat(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let a = normalize_quat(a);
    let mut b = normalize_quat(b);
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    // q 与 -q 表示同一旋转，取夹角较小的那半边，否则会绕远路转一整圈。
    if dot < 0.0 {
        b = [-b[0], -b[1], -b[2], -b[3]];
        dot = -dot;
    }
    dot = dot.min(1.0);
    // 夹角极小（sin θ ≈ 0）时 slerp 退化为 0/0，直接线性插值再归一化。
    if dot > 0.9995 {
        return normalize_quat([
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
            a[3] + (b[3] - a[3]) * t,
        ]);
    }
    let theta = dot.acos();
    let sin_theta = theta.sin();
    let wa = ((1.0 - t) * theta).sin() / sin_theta;
    let wb = (t * theta).sin() / sin_theta;
    [
        a[0] * wa + b[0] * wb,
        a[1] * wa + b[1] * wb,
        a[2] * wa + b[2] * wb,
        a[3] * wa + b[3] * wb,
    ]
}
