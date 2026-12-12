//! `math/*` 与 `type/*`、`ref/*` 操作的求值（纯函数，不改图状态）。
//!
//! 规范里数学操作按 `floatN` / `floatNxN` 泛化：同一个 `math/add` 对
//! `float`、`float2`…`float3x3` 都是逐分量相加，所以这里的实现也是
//! 「先按签名取分量，再逐分量算，最后按同一签名装回」。这比给每种类型
//! 写一遍短，也避免了两套实现漂移（引擎里踩过这个坑）。
//!
//! 矩阵一律列主序，与 [`super::value::Value`] 的存储、`glam` 的 `to_cols_array` 一致。
//!
//! 求值失败（类型不匹配、除零以外的非法输入）返回 `None`；调用方按规范的
//! `err` 流处理，而不是把 NaN 悄悄灌进场景。

use std::collections::BTreeMap;

use super::ops_geom::{determinant, inverse, quat_op, quat_rotate};
use super::value::{TypeSig, Value};

pub type Sockets = BTreeMap<String, Value>;

pub(super) fn get<'a>(s: &'a Sockets, name: &str) -> Option<&'a Value> {
    s.get(name)
}

pub(super) fn scalar(s: &Sockets, name: &str) -> Option<f64> {
    get(s, name).and_then(|v| v.as_f64())
}

pub(super) fn floats<'a>(s: &'a Sockets, name: &str) -> Option<&'a [f64]> {
    get(s, name).and_then(|v| v.floats())
}

/// 逐分量一元运算，签名不变。
fn unary(v: &Value, f: impl Fn(f64) -> f64) -> Value {
    let Some(xs) = v.floats() else {
        return v.clone();
    };
    let out: Vec<f64> = xs.iter().map(|&x| f(x)).collect();
    Value::from_floats(v.sig(), out).unwrap_or_else(|| v.clone())
}

/// 逐分量二元运算，两边签名必须相同。
fn zip_f(a: &Value, b: &Value, f: impl Fn(f64, f64) -> f64) -> Option<Value> {
    if a.sig() != b.sig() || !a.sig().is_float_family() {
        return None;
    }
    let (xs, ys) = (a.floats()?, b.floats()?);
    let out: Vec<f64> = xs.iter().zip(ys).map(|(&x, &y)| f(x, y)).collect();
    Value::from_floats(a.sig(), out)
}

/// 方阵边长（`float2x2` → 2，`float` → 1）。
fn mat_n(sig: TypeSig) -> Option<usize> {
    match sig {
        TypeSig::Float2x2 => Some(2),
        TypeSig::Float3x3 => Some(3),
        TypeSig::Float4x4 => Some(4),
        _ => None,
    }
}

/// 求值一个操作。返回该节点**全部输出值插座**的值；`None` 表示这个操作
/// 不存在于本表（交由调用方按「未支持操作 = no-op」处理）。
pub fn eval(op: &str, inputs: &Sockets) -> Option<Sockets> {
    let mut out = Sockets::new();

    // ---- 常量 ----
    match op {
        "math/E" => return one(Value::Float(std::f64::consts::E)),
        "math/Pi" => return one(Value::Float(std::f64::consts::PI)),
        "math/Tau" => return one(Value::Float(std::f64::consts::TAU)),
        "math/Inf" => return one(Value::Float(f64::INFINITY)),
        "math/NaN" => return one(Value::Float(f64::NAN)),
        _ => {}
    }

    // ---- 算术 ----
    match op {
        "math/add" | "math/sub" | "math/mul" | "math/div" | "math/rem" | "math/min"
        | "math/max" | "math/pow" => {
            let (a, b) = (get(inputs, "a")?, get(inputs, "b")?);
            let v = match op {
                "math/add" => zip_f(a, b, |x, y| x + y),
                "math/sub" => zip_f(a, b, |x, y| x - y),
                "math/mul" => zip_f(a, b, |x, y| x * y),
                "math/div" => zip_f(a, b, |x, y| x / y),
                "math/rem" => zip_f(a, b, |x, y| x % y),
                "math/min" => zip_f(a, b, f64::min),
                "math/max" => zip_f(a, b, f64::max),
                _ => zip_f(a, b, f64::powf),
            }?;
            out.insert("value".into(), v);
            return Some(out);
        }
        "math/neg" => {
            out.insert("value".into(), unary(get(inputs, "a")?, |x| -x));
            return Some(out);
        }
        "math/abs" => return unary_out(inputs, "a", f64::abs),
        "math/sign" => {
            return unary_out(inputs, "a", |x| {
                if x > 0.0 {
                    1.0
                } else if x < 0.0 {
                    -1.0
                } else {
                    x
                }
            })
        }
        "math/floor" => return unary_out(inputs, "a", f64::floor),
        "math/ceil" => return unary_out(inputs, "a", f64::ceil),
        "math/round" => return unary_out(inputs, "a", f64::round),
        "math/trunc" => return unary_out(inputs, "a", f64::trunc),
        "math/fract" => return unary_out(inputs, "a", |x| x - x.trunc()),
        "math/saturate" => return unary_out(inputs, "a", |x| x.clamp(0.0, 1.0)),
        "math/sqrt" => return unary_out(inputs, "a", f64::sqrt),
        "math/cbrt" => return unary_out(inputs, "a", f64::cbrt),
        "math/exp" => return unary_out(inputs, "a", f64::exp),
        "math/log" => return unary_out(inputs, "a", f64::ln),
        "math/log2" => return unary_out(inputs, "a", f64::log2),
        "math/log10" => return unary_out(inputs, "a", f64::log10),
        "math/sin" => return unary_out(inputs, "a", f64::sin),
        "math/cos" => return unary_out(inputs, "a", f64::cos),
        "math/tan" => return unary_out(inputs, "a", f64::tan),
        "math/asin" => return unary_out(inputs, "a", f64::asin),
        "math/acos" => return unary_out(inputs, "a", f64::acos),
        "math/atan" => return unary_out(inputs, "a", f64::atan),
        "math/deg" => return unary_out(inputs, "a", f64::to_degrees),
        "math/rad" => return unary_out(inputs, "a", f64::to_radians),
        "math/atan2" => {
            let v = zip_f(get(inputs, "a")?, get(inputs, "b")?, f64::atan2)?;
            return one(v);
        }
        "math/clamp" => {
            let (a, b, c) = (get(inputs, "a")?, get(inputs, "b")?, get(inputs, "c")?);
            let (xs, los, his) = (a.floats()?, b.floats()?, c.floats()?);
            if xs.len() != los.len() || xs.len() != his.len() {
                return None;
            }
            let v: Vec<f64> = xs
                .iter()
                .zip(los)
                .zip(his)
                .map(|((&x, &lo), &hi)| x.clamp(lo, hi))
                .collect();
            return one(Value::from_floats(a.sig(), v)?);
        }
        "math/mix" => {
            let (a, b, c) = (get(inputs, "a")?, get(inputs, "b")?, get(inputs, "c")?);
            let (xs, ys, ts) = (a.floats()?, b.floats()?, c.floats()?);
            if xs.len() != ys.len() || xs.len() != ts.len() {
                return None;
            }
            let v: Vec<f64> = xs
                .iter()
                .zip(ys)
                .zip(ts)
                .map(|((&x, &y), &t)| x * (1.0 - t) + y * t)
                .collect();
            return one(Value::from_floats(a.sig(), v)?);
        }
        "math/smoothStep" => {
            let (a, b, c) = (get(inputs, "a")?, get(inputs, "b")?, get(inputs, "c")?);
            let (los, his, xs) = (a.floats()?, b.floats()?, c.floats()?);
            if los.len() != his.len() || los.len() != xs.len() {
                return None;
            }
            let v: Vec<f64> = xs
                .iter()
                .zip(los)
                .zip(his)
                .map(|((&x, &lo), &hi)| {
                    if (hi - lo).abs() < f64::EPSILON {
                        0.0
                    } else {
                        let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
                        t * t * (3.0 - 2.0 * t)
                    }
                })
                .collect();
            return one(Value::from_floats(a.sig(), v)?);
        }
        _ => {}
    }

    // ---- 比较 ----
    match op {
        "math/eq" | "math/lt" | "math/le" | "math/gt" | "math/ge" => {
            let (a, b) = (get(inputs, "a")?, get(inputs, "b")?);
            let same_sig = if op == "math/eq" {
                a.sig() == b.sig()
            } else {
                a.sig() == TypeSig::Float && b.sig() == TypeSig::Float
            };
            if !same_sig {
                return None;
            }
            let v = match (a.floats(), b.floats()) {
                (Some(xs), Some(ys)) => {
                    let mut ok = true;
                    let mut any = false;
                    for (&x, &y) in xs.iter().zip(ys) {
                        let r = match op {
                            "math/eq" => (x - y).abs() <= f64::EPSILON * x.abs().max(1.0),
                            "math/lt" => x < y,
                            "math/le" => x <= y,
                            "math/gt" => x > y,
                            _ => x >= y,
                        };
                        if op == "math/eq" {
                            ok &= r;
                        } else {
                            any = r;
                        }
                    }
                    if op == "math/eq" {
                        ok
                    } else {
                        any
                    }
                }
                _ => return None,
            };
            return one(Value::Bool(v));
        }
        "math/isNaN" => return one(Value::Bool(scalar(inputs, "a")?.is_nan())),
        "math/isInf" => return one(Value::Bool(scalar(inputs, "a")?.is_infinite())),
        "math/not" => {
            let v = match get(inputs, "a")? {
                Value::Int(i) => Value::Int(!i),
                Value::Bool(b) => Value::Bool(!b),
                _ => return None,
            };
            return one(v);
        }
        "math/and" | "math/or" | "math/xor" | "math/lsl" | "math/asr" => {
            let a = match get(inputs, "a")? {
                Value::Int(i) => *i,
                Value::Bool(b) => *b as i32,
                _ => return None,
            };
            let b = match get(inputs, "b")? {
                Value::Int(i) => *i,
                Value::Bool(x) => *x as i32,
                _ => return None,
            };
            let v = match op {
                "math/and" => a & b,
                "math/or" => a | b,
                "math/xor" => a ^ b,
                "math/lsl" => ((a as u32) << (b as u32 & 31)) as i32,
                _ => a >> (b as u32 & 31),
            };
            return one(Value::Int(v));
        }
        "math/clz" | "math/ctz" | "math/popcnt" => {
            let a = match get(inputs, "a")? {
                Value::Int(i) => *i as u32,
                _ => return None,
            };
            let v = match op {
                "math/clz" => a.leading_zeros() as i32,
                "math/ctz" => a.trailing_zeros() as i32,
                _ => a.count_ones() as i32,
            };
            return one(Value::Int(v));
        }
        "ref/eq" => {
            let a = get(inputs, "a")?.as_ref()?;
            let b = get(inputs, "b")?.as_ref()?;
            return one(Value::Bool(a == b));
        }
        _ => {}
    }

    // ---- 向量 / 矩阵 / 四元数 ----
    if let Some(v) = vector_op(op, inputs) {
        return Some(v);
    }

    // ---- 类型转换 ----
    match op {
        "type/boolToInt" => {
            let b = get(inputs, "a")?.as_bool()?;
            return one(Value::Int(b as i32));
        }
        "type/boolToFloat" => {
            let b = get(inputs, "a")?.as_bool()?;
            return one(Value::Float(if b { 1.0 } else { 0.0 }));
        }
        "type/intToBool" => {
            let i = match get(inputs, "a")? {
                Value::Int(i) => *i,
                _ => return None,
            };
            return one(Value::Bool(i != 0));
        }
        "type/intToFloat" => {
            let i = match get(inputs, "a")? {
                Value::Int(i) => *i,
                _ => return None,
            };
            return one(Value::Float(i as f64));
        }
        "type/floatToBool" => {
            let f = scalar(inputs, "a")?;
            return one(Value::Bool(!f.is_nan() && f != 0.0));
        }
        "type/floatToInt" => {
            let f = scalar(inputs, "a")?;
            // 规范：NaN / 超过 i32 范围时取 0（不是饱和），避免不同实现给出不同结果。
            let i = if f.is_nan() || f < i32::MIN as f64 || f > i32::MAX as f64 {
                0
            } else {
                f as i32
            };
            return one(Value::Int(i));
        }
        _ => {}
    }

    combine_extract(op, inputs)
}

pub(super) fn one(v: Value) -> Option<Sockets> {
    let mut m = Sockets::new();
    m.insert("value".into(), v);
    Some(m)
}

fn unary_out(inputs: &Sockets, name: &str, f: impl Fn(f64) -> f64 + Copy) -> Option<Sockets> {
    let v = get(inputs, name)?;
    one(unary(v, f))
}

/// 向量 / 矩阵 / 四元数分族。
fn vector_op(op: &str, inputs: &Sockets) -> Option<Sockets> {
    match op {
        "math/dot" => {
            let (a, b) = (floats(inputs, "a")?, floats(inputs, "b")?);
            if a.len() != b.len() {
                return None;
            }
            let s: f64 = a.iter().zip(b).map(|(x, y)| x * y).sum();
            return one(Value::Float(s));
        }
        "math/length" => {
            let a = floats(inputs, "a")?;
            return one(Value::Float(a.iter().map(|x| x * x).sum::<f64>().sqrt()));
        }
        "math/normalize" => {
            let v = get(inputs, "a")?;
            let a = v.floats()?;
            let len = a.iter().map(|x| x * x).sum::<f64>().sqrt();
            let ok = len.is_finite() && len > 1e-12;
            let mut m = Sockets::new();
            m.insert(
                "value".into(),
                if ok {
                    Value::from_floats(v.sig(), a.iter().map(|x| x / len).collect())?
                } else {
                    v.clone()
                },
            );
            m.insert("isValid".into(), Value::Bool(ok));
            return Some(m);
        }
        "math/cross" => {
            let a = floats(inputs, "a")?;
            let b = floats(inputs, "b")?;
            if a.len() != 3 || b.len() != 3 {
                return None;
            }
            return one(Value::Float3([
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]));
        }
        "math/transform" => {
            let (v, m) = (get(inputs, "a")?, get(inputs, "b")?);
            let n = mat_n(m.sig())?;
            let xs = v.floats()?;
            if xs.len() != n {
                return None;
            }
            let mm = m.floats()?;
            let mut outv = vec![0.0; n];
            // 列主序：out[i] = Σ_j m[j*n + i] * v[j]
            for i in 0..n {
                outv[i] = (0..n).map(|j| mm[j * n + i] * xs[j]).sum();
            }
            return one(Value::from_floats(v.sig(), outv)?);
        }
        "math/matMul" => {
            let (a, b) = (get(inputs, "a")?, get(inputs, "b")?);
            let n = mat_n(a.sig())?;
            if b.sig() != a.sig() {
                return None;
            }
            let (x, y) = (a.floats()?, b.floats()?);
            let mut m = vec![0.0; n * n];
            for col in 0..n {
                for row in 0..n {
                    m[col * n + row] = (0..n).map(|k| x[k * n + row] * y[col * n + k]).sum();
                }
            }
            return one(Value::from_floats(a.sig(), m)?);
        }
        "math/transpose" => {
            let v = get(inputs, "a")?;
            let n = mat_n(v.sig())?;
            let a = v.floats()?;
            let mut m = vec![0.0; n * n];
            for col in 0..n {
                for row in 0..n {
                    m[row * n + col] = a[col * n + row];
                }
            }
            return one(Value::from_floats(v.sig(), m)?);
        }
        "math/determinant" => {
            let v = get(inputs, "a")?;
            let n = mat_n(v.sig())?;
            return one(Value::Float(determinant(v.floats()?, n)));
        }
        "math/inverse" => {
            let v = get(inputs, "a")?;
            let n = mat_n(v.sig())?;
            let inv = inverse(v.floats()?, n);
            let mut m = Sockets::new();
            m.insert("isValid".into(), Value::Bool(inv.is_some()));
            m.insert(
                "value".into(),
                match inv {
                    Some(data) => Value::from_floats(v.sig(), data)?,
                    None => v.clone(),
                },
            );
            return Some(m);
        }
        "math/rotate2D" => {
            let a = get(inputs, "a")?;
            let ang = scalar(inputs, "angle")?;
            let xs = a.floats()?;
            if xs.len() != 2 {
                return None;
            }
            let (s, c) = ang.sin_cos();
            return one(Value::Float2([
                c * xs[0] - s * xs[1],
                s * xs[0] + c * xs[1],
            ]));
        }
        "math/rotate3D" => {
            let a = get(inputs, "a")?;
            let q = get(inputs, "rotation")?.floats()?.to_vec();
            if q.len() != 4 {
                return None;
            }
            let xs = a.floats()?;
            if xs.len() != 3 {
                return None;
            }
            let r = quat_rotate(&q, [xs[0], xs[1], xs[2]]);
            return one(Value::Float3(r));
        }
        "math/slerp" => {
            let a = get(inputs, "a")?.floats()?.to_vec();
            let b = get(inputs, "b")?.floats()?.to_vec();
            let t = scalar(inputs, "c")?;
            if a.len() != 2 || b.len() != 2 {
                return None;
            }
            let dot = a[0] * b[0] + a[1] * b[1];
            let (la, lb) = (
                (a[0] * a[0] + a[1] * a[1]).sqrt(),
                (b[0] * b[0] + b[1] * b[1]).sqrt(),
            );
            if la < 1e-12 || lb < 1e-12 {
                return one(Value::Float2([b[0], b[1]]));
            }
            let ang = (dot / (la * lb)).clamp(-1.0, 1.0).acos();
            let out = if ang < 1e-6 {
                [b[0], b[1]]
            } else {
                let s = ang.sin();
                let (w1, w2) = (((1.0 - t) * ang).sin() / s, (t * ang).sin() / s);
                [a[0] * w1 + b[0] * w2, a[1] * w1 + b[1] * w2]
            };
            return one(Value::Float2(out));
        }
        _ => {}
    }
    quat_op(op, inputs)
}

/// `math/combine*` / `math/extract*`：签名是固定的，单独处理。
pub fn combine_extract(op: &str, inputs: &Sockets) -> Option<Sockets> {
    let names = [
        "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p",
    ];
    if let Some(rest) = op.strip_prefix("math/combine") {
        let (sig, count) = match rest {
            "2" => (TypeSig::Float2, 2),
            "3" => (TypeSig::Float3, 3),
            "4" => (TypeSig::Float4, 4),
            "2x2" => (TypeSig::Float2x2, 4),
            "3x3" => (TypeSig::Float3x3, 9),
            "4x4" => (TypeSig::Float4x4, 16),
            _ => return None,
        };
        let mut vals = Vec::with_capacity(count);
        for name in names.iter().take(count) {
            vals.push(scalar(inputs, name)?);
        }
        return one(Value::from_floats(sig, vals)?);
    }
    if let Some(rest) = op.strip_prefix("math/extract") {
        let (from, count) = match rest {
            "2" => (TypeSig::Float2, 2),
            "3" => (TypeSig::Float3, 3),
            "4" => (TypeSig::Float4, 4),
            "2x2" => (TypeSig::Float2x2, 4),
            "3x3" => (TypeSig::Float3x3, 9),
            "4x4" => (TypeSig::Float4x4, 16),
            _ => return None,
        };
        if get(inputs, "a")?.sig() != from {
            return None;
        }
        let xs = get(inputs, "a")?.floats()?;
        let mut m = Sockets::new();
        for (i, x) in xs.iter().take(count).enumerate() {
            m.insert(i.to_string(), Value::Float(*x));
        }
        return Some(m);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(pairs: &[(&str, Value)]) -> Sockets {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn add_is_elementwise_and_keeps_signature() {
        let out = eval(
            "math/add",
            &s(&[
                ("a", Value::Float3([1.0, 2.0, 3.0])),
                ("b", Value::Float3([4.0, 5.0, 6.0])),
            ]),
        )
        .unwrap();
        assert_eq!(out["value"], Value::Float3([5.0, 7.0, 9.0]));
    }

    #[test]
    fn mismatched_signatures_are_rejected() {
        assert!(eval(
            "math/add",
            &s(&[("a", Value::Float(1.0)), ("b", Value::Float2([1.0, 2.0]))])
        )
        .is_none());
    }

    #[test]
    fn matrix_inverse_round_trips() {
        let m = Value::Float3x3([2.0, 0.0, 0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 5.0]);
        let inv = eval("math/inverse", &s(&[("a", m.clone())])).unwrap();
        assert_eq!(inv["isValid"], Value::Bool(true));
        let back = eval("math/matMul", &s(&[("a", m), ("b", inv["value"].clone())])).unwrap();
        let c = back["value"].floats().unwrap();
        assert!((c[0] - 1.0).abs() < 1e-9 && (c[4] - 1.0).abs() < 1e-9);
        assert!(c[1].abs() < 1e-9 && c[3].abs() < 1e-9);
    }

    #[test]
    fn singular_matrix_reports_invalid() {
        let m = Value::Float2x2([1.0, 2.0, 2.0, 4.0]);
        let inv = eval("math/inverse", &s(&[("a", m)])).unwrap();
        assert_eq!(inv["isValid"], Value::Bool(false));
    }

    #[test]
    fn float_to_int_maps_nan_to_zero() {
        let out = eval("type/floatToInt", &s(&[("a", Value::Float(f64::NAN))])).unwrap();
        assert_eq!(out["value"], Value::Int(0));
    }

    #[test]
    fn quat_axis_angle_rotates_x_to_y() {
        let q = eval(
            "math/quatFromAxisAngle",
            &s(&[
                ("axis", Value::Float3([0.0, 0.0, 1.0])),
                ("angle", Value::Float(std::f64::consts::FRAC_PI_2)),
            ]),
        )
        .unwrap()["value"]
            .clone();
        let r = eval(
            "math/rotate3D",
            &s(&[("a", Value::Float3([1.0, 0.0, 0.0])), ("rotation", q)]),
        )
        .unwrap()["value"]
            .clone();
        match r {
            Value::Float3(v) => {
                assert!((v[0]).abs() < 1e-9, "{v:?}");
                assert!((v[1] - 1.0).abs() < 1e-9, "{v:?}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn combine_and_extract_are_inverse() {
        let c = combine_extract(
            "math/combine3",
            &s(&[
                ("a", Value::Float(1.0)),
                ("b", Value::Float(2.0)),
                ("c", Value::Float(3.0)),
            ]),
        )
        .unwrap();
        let e = combine_extract("math/extract3", &s(&[("a", c["value"].clone())])).unwrap();
        assert_eq!(e["1"], Value::Float(2.0));
    }

    #[test]
    fn unknown_op_returns_none() {
        assert!(eval("math/doesNotExist", &Sockets::new()).is_none());
    }
}
