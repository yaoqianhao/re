//! 矩阵与四元数的纯函数内核 —— `math/*` 里「几何那一半」。
//!
//! 从 `ops_math.rs` 拆出来：那边留下「按签名泛化的逐分量运算 + 操作分派」，
//! 这边是**真正需要算法**的部分（行列式、高斯-约当求逆、四元数旋转与插值、
//! 矩阵转四元数）。边界按**签名形状**划：逐分量运算对所有 `floatN` / `floatNxN`
//! 一视同仁，而这里只认 `float4`（四元数）与 `float2x2` / `float3x3` / `float4x4`。
//!
//! 约定与 [`Value`] 一致：矩阵**列主序**（`a[col * n + row]`），四元数
//! `[x, y, z, w]`，右手系。数值失败返回 `None`，由调用方走规范的 `err` 流。

use super::ops_math::{get, one, scalar, Sockets};
use super::value::{TypeSig, Value};

pub(super) fn determinant(a: &[f64], n: usize) -> f64 {
    match n {
        2 => a[0] * a[3] - a[2] * a[1],
        3 => {
            a[0] * (a[4] * a[8] - a[7] * a[5]) - a[3] * (a[1] * a[8] - a[7] * a[2])
                + a[6] * (a[1] * a[5] - a[4] * a[2])
        }
        _ => {
            // 4x4 按第一列展开，避免再写 24 项硬编码。
            let mut det = 0.0;
            for row in 0..4 {
                let minor = minor3(a, 4, row, 0);
                det += if row % 2 == 0 { 1.0 } else { -1.0 } * a[row] * determinant(&minor, 3);
            }
            det
        }
    }
}

fn minor3(a: &[f64], n: usize, skip_row: usize, skip_col: usize) -> Vec<f64> {
    let mut out = Vec::with_capacity(9);
    for col in 0..n {
        if col == skip_col {
            continue;
        }
        for row in 0..n {
            if row == skip_row {
                continue;
            }
            out.push(a[col * n + row]);
        }
    }
    out
}

/// 高斯-约当求逆（列主序），奇异返回 `None`。
pub(super) fn inverse(a: &[f64], n: usize) -> Option<Vec<f64>> {
    let w = 2 * n;
    // 增广矩阵按**行主序**摆：左半原矩阵，右半单位阵。
    let mut r = vec![0.0; n * w];
    for col in 0..n {
        for row in 0..n {
            r[row * w + col] = a[col * n + row];
        }
        r[col * w + n + col] = 1.0;
    }
    for i in 0..n {
        let mut pivot = i;
        for k in i + 1..n {
            if r[k * w + i].abs() > r[pivot * w + i].abs() {
                pivot = k;
            }
        }
        if r[pivot * w + i].abs() < 1e-12 {
            return None;
        }
        if pivot != i {
            for col in 0..w {
                r.swap(i * w + col, pivot * w + col);
            }
        }
        let d = r[i * w + i];
        for col in 0..w {
            r[i * w + col] /= d;
        }
        for k in 0..n {
            if k == i {
                continue;
            }
            let factor = r[k * w + i];
            if factor == 0.0 {
                continue;
            }
            for col in 0..w {
                r[k * w + col] -= factor * r[i * w + col];
            }
        }
    }
    let mut out = vec![0.0; n * n];
    for col in 0..n {
        for row in 0..n {
            out[col * n + row] = r[row * w + n + col];
        }
    }
    Some(out)
}

pub(super) fn quat_rotate(q: &[f64], v: [f64; 3]) -> [f64; 3] {
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let t = [
        2.0 * (y * v[2] - z * v[1]),
        2.0 * (z * v[0] - x * v[2]),
        2.0 * (x * v[1] - y * v[0]),
    ];
    [
        v[0] + w * t[0] + (y * t[2] - z * t[1]),
        v[1] + w * t[1] + (z * t[0] - x * t[2]),
        v[2] + w * t[2] + (x * t[1] - y * t[0]),
    ]
}

pub(super) fn quat_op(op: &str, inputs: &Sockets) -> Option<Sockets> {
    match op {
        "math/quatFromAxisAngle" => {
            let axis = get(inputs, "axis")?.floats()?.to_vec();
            let ang = scalar(inputs, "angle")?;
            if axis.len() != 3 {
                return None;
            }
            let len = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
            if len < 1e-12 {
                return one(Value::Float4([0.0, 0.0, 0.0, 1.0]));
            }
            let (s, c) = (ang * 0.5).sin_cos();
            one(Value::Float4([
                axis[0] / len * s,
                axis[1] / len * s,
                axis[2] / len * s,
                c,
            ]))
        }
        "math/quatConjugate" => {
            let q = get(inputs, "a")?.floats()?.to_vec();
            if q.len() != 4 {
                return None;
            }
            one(Value::Float4([-q[0], -q[1], -q[2], q[3]]))
        }
        "math/quatMul" => {
            let a = get(inputs, "a")?.floats()?.to_vec();
            let b = get(inputs, "b")?.floats()?.to_vec();
            if a.len() != 4 || b.len() != 4 {
                return None;
            }
            let (ax, ay, az, aw) = (a[0], a[1], a[2], a[3]);
            let (bx, by, bz, bw) = (b[0], b[1], b[2], b[3]);
            one(Value::Float4([
                aw * bx + ax * bw + ay * bz - az * by,
                aw * by - ax * bz + ay * bw + az * bx,
                aw * bz + ax * by - ay * bx + az * bw,
                aw * bw - ax * bx - ay * by - az * bz,
            ]))
        }
        "math/quatSlerp" => {
            let a = get(inputs, "a")?.floats()?.to_vec();
            let b = get(inputs, "b")?.floats()?.to_vec();
            let t = scalar(inputs, "c")?;
            if a.len() != 4 || b.len() != 4 {
                return None;
            }
            one(Value::Float4(quat_slerp(&a, &b, t)))
        }
        "math/quatAngleBetween" => {
            let a = get(inputs, "a")?.floats()?.to_vec();
            let b = get(inputs, "b")?.floats()?.to_vec();
            if a.len() != 4 || b.len() != 4 {
                return None;
            }
            let d = (a.iter().zip(&b).map(|(x, y)| x * y).sum::<f64>()).abs();
            one(Value::Float(2.0 * d.clamp(-1.0, 1.0).acos()))
        }
        "math/quatToAxisAngle" => {
            let q = get(inputs, "a")?.floats()?.to_vec();
            if q.len() != 4 {
                return None;
            }
            let (v, w) = ([q[0], q[1], q[2]], q[3]);
            let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            let ang = 2.0 * w.clamp(-1.0, 1.0).acos();
            let mut m = Sockets::new();
            m.insert(
                "axis".into(),
                Value::Float3(if len < 1e-12 {
                    [0.0, 1.0, 0.0]
                } else {
                    [v[0] / len, v[1] / len, v[2] / len]
                }),
            );
            m.insert("angle".into(), Value::Float(ang));
            Some(m)
        }
        "math/quatFromDirections" => {
            let a = get(inputs, "a")?.floats()?.to_vec();
            let b = get(inputs, "b")?.floats()?.to_vec();
            if a.len() != 3 || b.len() != 3 {
                return None;
            }
            one(Value::Float4(quat_between(&a, &b)))
        }
        "math/quatFromUpForward" => {
            let up = get(inputs, "up")?.floats()?.to_vec();
            let fwd = get(inputs, "forward")?.floats()?.to_vec();
            if up.len() != 3 || fwd.len() != 3 {
                return None;
            }
            // 右手系：z = up × forward 归一化，再按 (x=right, y=up) 组装。
            let z = cross3(&up, &fwd);
            let z = norm3(z)?;
            let x = norm3(cross3(&up, &z))?;
            let y = cross3(&z, &x);
            one(Value::Float4(mat3_to_quat([x, y, z])))
        }
        "math/matCompose" => {
            let t = get(inputs, "translation")?.floats()?.to_vec();
            let r = get(inputs, "rotation")?.floats()?.to_vec();
            let s = get(inputs, "scale")?.floats()?.to_vec();
            if t.len() != 3 || r.len() != 4 || s.len() != 3 {
                return None;
            }
            let m = glam::Mat4::from_scale_rotation_translation(
                glam::Vec3::new(s[0] as f32, s[1] as f32, s[2] as f32),
                glam::Quat::from_xyzw(r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32),
                glam::Vec3::new(t[0] as f32, t[1] as f32, t[2] as f32),
            );
            let arr: Vec<f64> = m.to_cols_array().iter().map(|x| *x as f64).collect();
            one(Value::from_floats(TypeSig::Float4x4, arr)?)
        }
        "math/matDecompose" => {
            let a = get(inputs, "a")?.floats()?.to_vec();
            if a.len() != 16 {
                return None;
            }
            let m = glam::Mat4::from_cols_array(&{
                let mut arr = [0.0f32; 16];
                for (i, v) in a.iter().enumerate() {
                    arr[i] = *v as f32;
                }
                arr
            });
            let (scale, rot, trans) = m.to_scale_rotation_translation();
            let mut outm = Sockets::new();
            outm.insert(
                "translation".into(),
                Value::Float3([trans.x as f64, trans.y as f64, trans.z as f64]),
            );
            outm.insert(
                "rotation".into(),
                Value::Float4([rot.x as f64, rot.y as f64, rot.z as f64, rot.w as f64]),
            );
            outm.insert(
                "scale".into(),
                Value::Float3([scale.x as f64, scale.y as f64, scale.z as f64]),
            );
            Some(outm)
        }
        "math/quatFromAngles" => {
            let (x, y, z) = (
                scalar(inputs, "x")?,
                scalar(inputs, "y")?,
                scalar(inputs, "z")?,
            );
            let q = glam::Quat::from_euler(glam::EulerRot::YXZ, y as f32, x as f32, z as f32);
            one(Value::Float4([
                q.x as f64, q.y as f64, q.z as f64, q.w as f64,
            ]))
        }
        _ => None,
    }
}

fn quat_slerp(a: &[f64], b: &[f64], t: f64) -> [f64; 4] {
    let d = a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    let (b, d) = if d < 0.0 {
        ([-b[0], -b[1], -b[2], -b[3]], -d)
    } else {
        ([b[0], b[1], b[2], b[3]], d)
    };
    if d > 0.9995 {
        let r = [
            a[0] + t * (b[0] - a[0]),
            a[1] + t * (b[1] - a[1]),
            a[2] + t * (b[2] - a[2]),
            a[3] + t * (b[3] - a[3]),
        ];
        let len = (r.iter().map(|x| x * x).sum::<f64>()).sqrt();
        return if len < 1e-12 {
            [0.0, 0.0, 0.0, 1.0]
        } else {
            [r[0] / len, r[1] / len, r[2] / len, r[3] / len]
        };
    }
    let theta = d.clamp(-1.0, 1.0).acos();
    let s = theta.sin();
    let (w1, w2) = (((1.0 - t) * theta).sin() / s, (t * theta).sin() / s);
    [
        a[0] * w1 + b[0] * w2,
        a[1] * w1 + b[1] * w2,
        a[2] * w1 + b[2] * w2,
        a[3] * w1 + b[3] * w2,
    ]
}

fn cross3(a: &[f64], b: &[f64]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm3(v: [f64; 3]) -> Option<[f64; 3]> {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len < 1e-12 {
        return None;
    }
    Some([v[0] / len, v[1] / len, v[2] / len])
}

fn quat_between(a: &[f64], b: &[f64]) -> [f64; 4] {
    let d: f64 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    if d > 1.0 - 1e-9 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    if d < -1.0 + 1e-9 {
        // 反向：绕任一垂直轴转 180°。
        let axis = if a[0].abs() < 0.9 {
            cross3(a, &[1.0, 0.0, 0.0])
        } else {
            cross3(a, &[0.0, 1.0, 0.0])
        };
        let n = norm3(axis).unwrap_or([0.0, 1.0, 0.0]);
        return [n[0], n[1], n[2], 0.0];
    }
    let c = cross3(a, b);
    let w = 1.0 + d;
    let len = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2] + w * w).sqrt();
    [c[0] / len, c[1] / len, c[2] / len, w / len]
}

fn mat3_to_quat(cols: [[f64; 3]; 3]) -> [f64; 4] {
    let m = [
        [cols[0][0], cols[1][0], cols[2][0]],
        [cols[0][1], cols[1][1], cols[2][1]],
        [cols[0][2], cols[1][2], cols[2][2]],
    ];
    let (m00, m11, m22) = (m[0][0], m[1][1], m[2][2]);
    let tr = m00 + m11 + m22;
    let (x, y, z, w);
    if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        w = 0.25 * s;
        x = (m[2][1] - m[1][2]) / s;
        y = (m[0][2] - m[2][0]) / s;
        z = (m[1][0] - m[0][1]) / s;
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        w = (m[2][1] - m[1][2]) / s;
        x = 0.25 * s;
        y = (m[0][1] + m[1][0]) / s;
        z = (m[0][2] + m[2][0]) / s;
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        w = (m[0][2] - m[2][0]) / s;
        x = (m[0][1] + m[1][0]) / s;
        y = 0.25 * s;
        z = (m[1][2] + m[2][1]) / s;
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        w = (m[1][0] - m[0][1]) / s;
        x = (m[0][2] + m[2][0]) / s;
        y = (m[1][2] + m[2][1]) / s;
        z = 0.25 * s;
    }
    [x, y, z, w]
}
