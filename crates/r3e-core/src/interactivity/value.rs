//! 行为图的值模型：`KHR_interactivity` 的 socket 类型与运行时值。
//!
//! 规范把值类型固定成十种签名（`bool` / `float` / `float2` / `float3` / `float4` /
//! `float2x2` / `float3x3` / `float4x4` / `int` / `ref`），并且给了每种类型的
//! **默认值**（浮点类是 NaN，布尔 false，整数 0，引用 null）。
//!
//! 三处容易做错、这里刻意钉住的点：
//!
//! * 矩阵按**列主序**存（`[c0r0, c0r1, c1r0, c1r1, …]`），与 `glam::Mat4::to_cols_array` 同序，
//!   所以和引擎的矩阵互转不需要转置；
//! * `float` 在 VM 内部保留 `f64` —— 规范写的是 IEEE-754 双精度，图里做坐标运算
//!   （例如把节点位置累加）用 `f32` 攒误差会让「同一个图跑两次」出现可见偏移；
//! * `ref` 是**不透明**的：只有同类型、同下标才算相等（`ref/eq`），不能跨类型比较。

use std::fmt;

/// 值签名。下标即 `Graph::types` 里的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypeSig {
    Bool,
    Float,
    Float2,
    Float3,
    Float4,
    Float2x2,
    Float3x3,
    Float4x4,
    Int,
    Ref,
}

impl TypeSig {
    /// 从 `types[].signature` 解析。未知签名返回 `None`（图里用它表示自定义类型）。
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "bool" => Self::Bool,
            "float" => Self::Float,
            "float2" => Self::Float2,
            "float3" => Self::Float3,
            "float4" => Self::Float4,
            "float2x2" => Self::Float2x2,
            "float3x3" => Self::Float3x3,
            "float4x4" => Self::Float4x4,
            "int" => Self::Int,
            "ref" => Self::Ref,
            _ => return None,
        })
    }

    /// 该类型在 JSON 的 `value` 数组里占几个元素。
    pub fn arity(self) -> usize {
        match self {
            Self::Bool | Self::Float | Self::Int | Self::Ref => 1,
            Self::Float2 => 2,
            Self::Float3 => 3,
            Self::Float4 => 4,
            Self::Float2x2 => 4,
            Self::Float3x3 => 9,
            Self::Float4x4 => 16,
        }
    }

    /// 规范的 type-default（NaN / false / 0 / null）。
    pub fn default_value(self) -> Value {
        match self {
            Self::Bool => Value::Bool(false),
            Self::Int => Value::Int(0),
            Self::Ref => Value::Ref(RefValue::Null),
            Self::Float => Value::Float(f64::NAN),
            other => {
                let n = other.arity();
                Value::from_floats(other, vec![f64::NAN; n]).unwrap_or(Value::Float(f64::NAN))
            }
        }
    }

    /// 是否为浮点族（标量 / 向量 / 矩阵）——数学操作按这个判分组。
    pub fn is_float_family(self) -> bool {
        matches!(
            self,
            Self::Float
                | Self::Float2
                | Self::Float3
                | Self::Float4
                | Self::Float2x2
                | Self::Float3x3
                | Self::Float4x4
        )
    }

    /// 该类型的分量个数（标量 1，矩阵 N×N）。
    pub fn component_count(self) -> usize {
        self.arity()
    }
}

/// 一个引用值。规范里它是**不透明**的，只用于 `ref/eq` 与作为 `pointer` 参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefValue {
    Null,
    Node(u32),
    Animation(u32),
    Scene(u32),
    Material(u32),
    Camera(u32),
    /// 图内事件（`event/send` / `event/receive` 的 `event` 插座）。
    Event(u32),
    /// `flow/setDelay` 产生的延迟句柄。
    Delay(u64),
}

impl RefValue {
    /// 从 JSON Pointer 字符串解析（仅静态可解析的根数组，不含 `{}` / `[]` 模板）。
    pub fn from_pointer(ptr: &str) -> Self {
        // 规范用的是 RFC 6901 指针，必须以 `/` 开头；`nodes/1` 这种相对写法不是指针。
        let Some(stripped) = ptr.strip_prefix('/') else {
            return Self::Null;
        };
        let mut it = stripped.split('/');
        let (Some(head), Some(idx)) = (it.next(), it.next()) else {
            return Self::Null;
        };
        let Ok(i) = idx.parse::<u32>() else {
            return Self::Null;
        };
        match head {
            "nodes" => Self::Node(i),
            "animations" => Self::Animation(i),
            "scenes" => Self::Scene(i),
            "materials" => Self::Material(i),
            "cameras" => Self::Camera(i),
            _ => Self::Null,
        }
    }
}

/// 运行时值。
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Float(f64),
    Float2([f64; 2]),
    Float3([f64; 3]),
    Float4([f64; 4]),
    Float2x2([f64; 4]),
    Float3x3([f64; 9]),
    Float4x4([f64; 16]),
    Int(i32),
    Ref(RefValue),
}

impl Value {
    /// 值所属签名。`Ref(Null)` 仍算 `Ref` —— 类型不因取值而变。
    pub fn sig(&self) -> TypeSig {
        match self {
            Self::Bool(_) => TypeSig::Bool,
            Self::Float(_) => TypeSig::Float,
            Self::Float2(_) => TypeSig::Float2,
            Self::Float3(_) => TypeSig::Float3,
            Self::Float4(_) => TypeSig::Float4,
            Self::Float2x2(_) => TypeSig::Float2x2,
            Self::Float3x3(_) => TypeSig::Float3x3,
            Self::Float4x4(_) => TypeSig::Float4x4,
            Self::Int(_) => TypeSig::Int,
            Self::Ref(_) => TypeSig::Ref,
        }
    }

    /// 按分量读成 `f64` 数组。非浮点族返回 `None`。
    pub fn floats(&self) -> Option<&[f64]> {
        Some(match self {
            Self::Float(v) => std::slice::from_ref(v),
            Self::Float2(v) => v,
            Self::Float3(v) => v,
            Self::Float4(v) => v,
            Self::Float2x2(v) => v,
            Self::Float3x3(v) => v,
            Self::Float4x4(v) => v,
            _ => return None,
        })
    }

    /// 用一串分量造浮点族值。数量与签名不匹配返回 `None`。
    pub fn from_floats(sig: TypeSig, vals: Vec<f64>) -> Option<Self> {
        if vals.len() != sig.arity() {
            return None;
        }
        Some(match sig {
            TypeSig::Float => Self::Float(vals[0]),
            TypeSig::Float2 => Self::Float2([vals[0], vals[1]]),
            TypeSig::Float3 => Self::Float3([vals[0], vals[1], vals[2]]),
            TypeSig::Float4 => Self::Float4([vals[0], vals[1], vals[2], vals[3]]),
            TypeSig::Float2x2 => Self::Float2x2([vals[0], vals[1], vals[2], vals[3]]),
            TypeSig::Float3x3 => Self::Float3x3([
                vals[0], vals[1], vals[2], vals[3], vals[4], vals[5], vals[6], vals[7], vals[8],
            ]),
            TypeSig::Float4x4 => {
                let mut m = [0.0; 16];
                m.copy_from_slice(&vals);
                Self::Float4x4(m)
            }
            _ => return None,
        })
    }

    /// 标量取值：`float` / `int` / `bool`（true=1）以外的类型返回 `None`。
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(v) => Some(*v),
            Self::Int(v) => Some(*v as f64),
            Self::Bool(v) => Some(if *v { 1.0 } else { 0.0 }),
            _ => None,
        }
    }

    /// 作为 `` 的下标来源（`flow/switch` 的 selection、`variable/*` 的索引）。
    pub fn as_index(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(*v as i64),
            Self::Float(v) if v.is_finite() => Some(*v as i64),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            Self::Int(v) => Some(*v != 0),
            Self::Float(v) => Some(!v.is_nan() && *v != 0.0),
            _ => None,
        }
    }

    pub fn as_ref(&self) -> Option<RefValue> {
        match self {
            Self::Ref(v) => Some(*v),
            _ => None,
        }
    }

    /// 从 JSON 的 `value` 数组 + 类型造值。长度不符 / 元素类型不符返回 `None`。
    pub fn from_json(sig: TypeSig, json: &serde_json::Value) -> Option<Self> {
        let arr = json.as_array()?;
        if arr.len() != sig.arity() {
            return None;
        }
        match sig {
            TypeSig::Bool => arr[0].as_bool().map(Self::Bool),
            TypeSig::Int => {
                let n = arr[0].as_f64()?;
                let i = n as i32;
                // 「必须能被 i32 精确表示」—— `as` 会静默截断，这里显式挡掉。
                if !n.is_finite() || i as f64 != n {
                    return None;
                }
                Some(Self::Int(i))
            }
            TypeSig::Ref => {
                let s = arr[0].as_str()?;
                Some(Self::Ref(RefValue::from_pointer(s)))
            }
            other => {
                let mut vals = Vec::with_capacity(arr.len());
                for e in arr {
                    vals.push(e.as_f64()?);
                }
                Self::from_floats(other, vals)
            }
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bool(v) => write!(f, "{v}"),
            Self::Int(v) => write!(f, "{v}"),
            Self::Float(v) => write!(f, "{v}"),
            Self::Float2(v) => write!(f, "({}, {})", v[0], v[1]),
            Self::Float3(v) => write!(f, "({}, {}, {})", v[0], v[1], v[2]),
            Self::Float4(v) => write!(f, "({}, {}, {}, {})", v[0], v[1], v[2], v[3]),
            Self::Float2x2(_) | Self::Float3x3(_) | Self::Float4x4(_) => {
                write!(f, "{:?}", self.floats().unwrap_or(&[]))
            }
            Self::Ref(RefValue::Null) => write!(f, "null"),
            Self::Ref(r) => write!(f, "{r:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_follow_spec_table() {
        assert_eq!(TypeSig::Bool.default_value(), Value::Bool(false));
        assert_eq!(TypeSig::Int.default_value(), Value::Int(0));
        assert_eq!(TypeSig::Ref.default_value(), Value::Ref(RefValue::Null));
        match TypeSig::Float3.default_value() {
            Value::Float3(v) => assert!(v.iter().all(|x| x.is_nan())),
            other => panic!("期望 NaN 向量，得到 {other:?}"),
        }
    }

    #[test]
    fn int_from_json_rejects_non_integral_and_overflow() {
        let ok = serde_json::json!([7]);
        assert_eq!(Value::from_json(TypeSig::Int, &ok), Some(Value::Int(7)));
        assert!(Value::from_json(TypeSig::Int, &serde_json::json!([1.5])).is_none());
        assert!(Value::from_json(TypeSig::Int, &serde_json::json!([1e12])).is_none());
    }

    #[test]
    fn matrices_round_trip_in_column_major() {
        let m = serde_json::json!([1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let v = Value::from_json(TypeSig::Float3x3, &m).unwrap();
        assert_eq!(v.floats().unwrap()[1], 2.0);
        assert_eq!(v.floats().unwrap()[8], 9.0);
    }

    #[test]
    fn ref_parses_only_known_root_arrays() {
        assert_eq!(RefValue::from_pointer("/nodes/3"), RefValue::Node(3));
        assert_eq!(
            RefValue::from_pointer("/animations/0"),
            RefValue::Animation(0)
        );
        assert_eq!(RefValue::from_pointer("/materials/blend"), RefValue::Null);
        assert_eq!(RefValue::from_pointer("nodes/1"), RefValue::Null);
    }
}
