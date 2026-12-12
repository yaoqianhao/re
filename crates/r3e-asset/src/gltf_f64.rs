//! `KHR_accessor_float64`：双精度 accessor 的读取与窄化。
//!
//! 规范把 float64 定义为「在所有原本允许 float32 accessor 的场合都可以用」，
//! `componentType = 5130`，且必须写进 `extensionsRequired`（不认识它的实现没法正确解析）。
//!
//! 两个现实约束决定了这里的做法：
//!
//! 1. **`gltf` crate 表达不了它**：`gltf-json` 的 `Checked<GenericComponentType>`
//!    只认 5120…5126，5130 会落成 `Invalid`，随后 `accessor.data_type()` 内部
//!    `unwrap` 直接 panic。所以索引、偏移、维数全部自己从原始 JSON 读
//!    （[`super::gltf_ext_json`]），数据从 bufferView 原字节读。
//! 2. **引擎管线是 f32**：顶点、动画轨道、骨骼矩阵全是 `f32`。这里在**导入出口**
//!    窄化一次，并把「窄化丢了精度」的个数记下来（[`Float64Accessors::narrowed_lossy`]），
//!    由调用方决定告警还是拒绝。真要在渲染里保住 f64 精度，得先有相机相对渲染，
//!    那是另一件事 —— 这里不假装做到。
//!
//! 覆盖范围：网格属性（POSITION / NORMAL / TEXCOORD / JOINTS / WEIGHTS / TANGENT）、
//! morph 目标增量、动画输入/输出、逆绑定矩阵。未覆盖：`sparse` 的 float64 accessor
//! （样本与常见导出器都不产生，遇到时按空数据跳过并告警）。

use std::cell::RefCell;
use std::collections::BTreeMap;

use serde_json::Value;

use super::gltf_ext_json::{array, f64_or};

/// float64 accessor 的原始布局。
#[derive(Debug, Clone, PartialEq)]
pub struct Float64Accessor {
    pub view: usize,
    /// bufferView 所属 buffer 下标。
    pub buffer: usize,
    /// bufferView 的 byteOffset（解析时就摊平，读取端不用再拿文档）。
    pub view_offset: usize,
    pub byte_offset: usize,
    pub count: usize,
    /// 分量个数（VEC3 → 3，MAT4 → 16）。
    pub dims: usize,
    /// bufferView 里显式声明的步长（缺省 = 8 × dims）。
    pub stride: Option<usize>,
    /// 是否带 sparse（本实现不读，只记录）。
    pub sparse: bool,
}

/// 一张资产里全部 float64 accessor，带**窄化结果缓存**。
///
/// 缓存放在 `RefCell` 里而不是 `&mut self`：属性读取发生在 `gltf` crate 的
/// reader 闭包里（`Fn`，只能拿 `&self`），为了统计精度损失把整条调用链改成
/// `&mut` 不值得。缓存按 accessor 下标存，同一份数据只解一次。
#[derive(Debug, Default)]
pub struct Float64Accessors {
    map: BTreeMap<usize, Float64Accessor>,
    cache: RefCell<BTreeMap<usize, std::sync::Arc<Vec<[f32; 4]>>>>,
    stats: RefCell<NarrowStats>,
}

impl Clone for Float64Accessors {
    fn clone(&self) -> Self {
        Self {
            map: self.map.clone(),
            cache: RefCell::new(self.cache.borrow().clone()),
            stats: RefCell::new(*self.stats.borrow()),
        }
    }
}

/// 窄化统计。
#[derive(Debug, Clone, Copy, Default)]
pub struct NarrowStats {
    /// 丢过精度的分量个数。
    pub lossy_components: usize,
    /// 读到过的最大绝对值（诊断：>1e7 说明资产大概在做地理坐标）。
    pub max_abs: f64,
}

fn type_dims(t: &str) -> Option<usize> {
    Some(match t {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" => 4,
        "MAT2" => 4,
        "MAT3" => 9,
        "MAT4" => 16,
        _ => return None,
    })
}

impl Float64Accessors {
    /// 扫描文档里的 `componentType: 5130` accessor。
    pub fn parse(doc: &Value) -> Self {
        let mut map = BTreeMap::new();
        for (i, a) in array(doc, "accessors").iter().enumerate() {
            if a.get("componentType").and_then(|v| v.as_u64()) != Some(5130) {
                continue;
            }
            let Some(dims) = a.get("type").and_then(|v| v.as_str()).and_then(type_dims) else {
                continue;
            };
            let Some(view) = a
                .get("bufferView")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
            else {
                // 没有 bufferView 的 accessor 全 0；f64 下也一样，交给读取端补 0。
                continue;
            };
            map.insert(
                i,
                Float64Accessor {
                    view,
                    buffer: 0,
                    view_offset: 0,
                    byte_offset: a.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
                    count: a.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
                    dims,
                    stride: None,
                    sparse: a.get("sparse").is_some(),
                },
            );
        }
        // 步长在 bufferView 上；二次遍历补上。
        let views = array(doc, "bufferViews");
        for spec in map.values_mut() {
            if let Some(v) = views.get(spec.view) {
                spec.stride = v
                    .get("byteStride")
                    .and_then(|s| s.as_u64())
                    .map(|s| s as usize);
                spec.buffer = v.get("buffer").and_then(|b| b.as_u64()).unwrap_or(0) as usize;
                spec.view_offset = f64_or(v, "byteOffset", 0.0) as usize;
            }
        }
        Self {
            map,
            cache: RefCell::new(BTreeMap::new()),
            stats: RefCell::new(NarrowStats::default()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn contains(&self, accessor: usize) -> bool {
        self.map.contains_key(&accessor)
    }

    /// 窄化丢精度的分量个数。
    pub fn narrowed_lossy(&self) -> usize {
        self.stats.borrow().lossy_components
    }

    /// 窄化统计快照。
    pub fn stats(&self) -> NarrowStats {
        *self.stats.borrow()
    }

    /// 读成 `[f64; 4]`（超过 4 个分量的矩阵只读前 4 个 —— 调用方本就只取 VEC3/VEC4）。
    pub fn read(&self, index: usize, buffers: &[Vec<u8>]) -> Vec<[f64; 4]> {
        let Some(spec) = self.map.get(&index).cloned() else {
            return Vec::new();
        };
        if spec.sparse {
            log::warn!("glTF: float64 accessor {index} 带 sparse，本实现未读，按空处理");
            return Vec::new();
        }
        let Some(bytes) = buffers.get(spec.buffer) else {
            return Vec::new();
        };
        let stride = spec.stride.unwrap_or(spec.dims * 8);
        let base = spec.view_offset + spec.byte_offset;
        let mut out = Vec::with_capacity(spec.count);
        let mut max_abs = self.stats.borrow().max_abs;
        for i in 0..spec.count {
            let off = base + i * stride;
            if off + spec.dims * 8 > bytes.len() {
                break;
            }
            let mut v = [0.0f64; 4];
            for (c, slot) in v.iter_mut().enumerate().take(spec.dims.min(4)) {
                let p = off + c * 8;
                let raw = f64::from_le_bytes([
                    bytes[p],
                    bytes[p + 1],
                    bytes[p + 2],
                    bytes[p + 3],
                    bytes[p + 4],
                    bytes[p + 5],
                    bytes[p + 6],
                    bytes[p + 7],
                ]);
                *slot = raw;
                max_abs = max_abs.max(raw.abs());
            }
            out.push(v);
        }
        self.stats.borrow_mut().max_abs = max_abs;
        out
    }

    /// 读成 `[f32; 4]`（带缓存），同时统计窄化损失。
    pub fn read_f32(&self, index: usize, buffers: &[Vec<u8>]) -> std::sync::Arc<Vec<[f32; 4]>> {
        if let Some(hit) = self.cache.borrow().get(&index) {
            return hit.clone();
        }
        let raw = self.read(index, buffers);
        let mut lossy = 0usize;
        let out: Vec<[f32; 4]> = raw
            .iter()
            .map(|v| {
                let mut w = [0.0f32; 4];
                for (i, x) in v.iter().enumerate() {
                    w[i] = *x as f32;
                    if (w[i] as f64 - *x).abs() > 0.0 && x.is_finite() {
                        lossy += 1;
                    }
                }
                w
            })
            .collect();
        self.stats.borrow_mut().lossy_components += lossy;
        let arc = std::sync::Arc::new(out);
        self.cache.borrow_mut().insert(index, arc.clone());
        arc
    }

    /// 读标量序列（如动画时间轴）。
    pub fn read_scalars(&self, index: usize, buffers: &[Vec<u8>]) -> Vec<f32> {
        self.read_f32(index, buffers).iter().map(|v| v[0]).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc_with_f64() -> Value {
        serde_json::json!({
            "accessors": [
                { "componentType": 5130, "type": "VEC3", "count": 3, "bufferView": 0 },
                { "componentType": 5126, "type": "VEC3", "count": 3, "bufferView": 0 }
            ],
            "bufferViews": [
                { "buffer": 0, "byteOffset": 0, "byteLength": 72 }
            ]
        })
    }

    fn bytes_of(values: &[[f64; 3]]) -> Vec<u8> {
        let mut b = Vec::new();
        for v in values {
            for c in v {
                b.extend_from_slice(&c.to_le_bytes());
            }
        }
        b
    }

    #[test]
    fn detects_only_float64_accessors() {
        let doc = doc_with_f64();
        let f = Float64Accessors::parse(&doc);
        assert_eq!(f.len(), 1);
        assert!(f.contains(0));
        assert!(!f.contains(1));
    }

    #[test]
    fn reads_f64_and_narrows() {
        let doc = doc_with_f64();
        let f = Float64Accessors::parse(&doc);
        let buffers = vec![bytes_of(&[
            [1.0, 2.0, 3.0],
            [4.0, 5.0, 6.0],
            [7.0, 8.0, 9.0],
        ])];
        let v = f.read(0, &buffers);
        assert_eq!(v[1], [4.0, 5.0, 6.0, 0.0]);
        let w = f.read_f32(0, &buffers);
        assert_eq!(w[2], [7.0, 8.0, 9.0, 0.0]);
    }

    #[test]
    fn lossy_narrowing_is_counted() {
        let doc = doc_with_f64();
        let f = Float64Accessors::parse(&doc);
        // 0.1 在 f32 里不能精确表示 —— 必须有损失计数。
        let buffers = vec![bytes_of(&[
            [0.1, 2.0, 3.0],
            [4.0, 5.0, 6.0],
            [7.0, 8.0, 9.0],
        ])];
        let _ = f.read_f32(0, &buffers);
        assert!(f.narrowed_lossy() >= 1, "0.1 应当记一次精度损失");
        assert!((f.stats().max_abs - 9.0).abs() < 1e-12);
    }

    #[test]
    fn truncated_buffer_stops_cleanly() {
        let doc = doc_with_f64();
        let f = Float64Accessors::parse(&doc);
        let buffers = vec![bytes_of(&[[1.0, 2.0, 3.0]])];
        assert_eq!(f.read(0, &buffers).len(), 1);
    }
}
