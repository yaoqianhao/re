//! 缓动与伪随机：`vm` 用的纯函数，无状态、无 IO、可单测。
//!
//! 单独成文件而不是留在 `vm.rs`：这三个函数是**可确定性**的唯一来源
//! （回放金标要求同图同时刻同结果），放在一起便于整体审阅与替换。

use super::value::Value;

/// 确定性伪随机：同一个图、同一时刻跑两次必须给同一个数（回放金标依赖这一点）。
pub(super) fn pseudo_random(node: usize, time: f64) -> f64 {
    let mut x = (node as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ time.to_bits();
    x ^= x >> 33;
    x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x ^= x >> 33;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// 三次贝塞尔缓动（与 CSS `cubic-bezier(p1, p2)` 同口径），`t` 为归一化时间。
pub(super) fn bezier(t: f64, p1: [f64; 2], p2: [f64; 2]) -> f64 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let bez = |a: f64, b: f64, s: f64| {
        let u = 1.0 - s;
        3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
    };
    // 以 x 求 s：二分足够（8 次迭代误差 < 1e-3，动画肉眼不可见）。
    let (mut lo, mut hi) = (0.0, 1.0);
    let mut s = t;
    for _ in 0..12 {
        let x = bez(p1[0], p2[0], s);
        if (x - t).abs() < 1e-4 {
            break;
        }
        if x < t {
            lo = s;
        } else {
            hi = s;
        }
        s = (lo + hi) * 0.5;
    }
    bez(p1[1], p2[1], s)
}

pub(super) fn lerp_value(a: &Value, b: &Value, t: f64) -> Value {
    match (a.floats(), b.floats()) {
        (Some(x), Some(y)) if a.sig() == b.sig() => {
            let out: Vec<f64> = x.iter().zip(y).map(|(&p, &q)| p + (q - p) * t).collect();
            Value::from_floats(a.sig(), out).unwrap_or_else(|| b.clone())
        }
        _ => {
            if t >= 1.0 {
                b.clone()
            } else {
                a.clone()
            }
        }
    }
}
