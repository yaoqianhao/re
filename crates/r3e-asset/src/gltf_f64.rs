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
    /// 基础数据的 bufferView；`None` = accessor 没写 `bufferView`（基础值全 0）。
    pub view: Option<usize>,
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
    /// 稀疏覆盖块（`sparse`，规范 §3.6.2.3）；`None` = 没有。
    pub sparse: Option<Float64Sparse>,
}

/// float64 accessor 的 `sparse` 块（三组下标都已经摊平成绝对字节偏移）。
#[derive(Debug, Clone, PartialEq)]
pub struct Float64Sparse {
    pub count: usize,
    /// 索引所在 buffer 与首元素偏移、步长（步长按 componentType 推）。
    pub index_buffer: usize,
    pub index_offset: usize,
    pub index_stride: usize,
    /// 索引的字节宽度（1 / 2 / 4），由 `componentType` 决定。
    pub index_width: usize,
    /// 覆盖值所在 buffer 与首元素偏移、步长（缺省 8 × dims）。
    pub value_buffer: usize,
    pub value_offset: usize,
    pub value_stride: usize,
}

/// 一个 bufferView 的（buffer, byteOffset, byteStride）。
fn view_layout(views: &[Value], index: usize) -> (usize, usize, Option<usize>) {
    let Some(v) = views.get(index) else {
        return (0, 0, None);
    };
    (
        v.get("buffer").and_then(|b| b.as_u64()).unwrap_or(0) as usize,
        f64_or(v, "byteOffset", 0.0) as usize,
        v.get("byteStride")
            .and_then(|s| s.as_u64())
            .map(|s| s as usize),
    )
}

/// `sparse` 的索引类型字节数（只允许 5121 / 5123 / 5125）。
fn index_bytes(component: u64) -> usize {
    match component {
        5121 => 1,
        5123 => 2,
        _ => 4,
    }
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
        let views = array(doc, "bufferViews");
        let mut map = BTreeMap::new();
        for (i, a) in array(doc, "accessors").iter().enumerate() {
            if a.get("componentType").and_then(|v| v.as_u64()) != Some(5130) {
                continue;
            }
            let Some(dims) = a.get("type").and_then(|v| v.as_str()).and_then(type_dims) else {
                continue;
            };
            let view = a
                .get("bufferView")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            // 规范允许「没有 bufferView + 带 sparse」：基础值全 0，数据全在 sparse 里。
            let sparse = parse_sparse(a, views, dims);
            if view.is_none() && sparse.is_none() {
                // 既没有基础数据也没有 sparse：非法 accessor，交给读取端当空数据。
                continue;
            }
            let (buffer, view_offset, stride) = match view {
                Some(v) => view_layout(views, v),
                None => (0, 0, None),
            };
            map.insert(
                i,
                Float64Accessor {
                    view,
                    buffer,
                    view_offset,
                    byte_offset: a.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
                    count: a.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
                    dims,
                    stride,
                    sparse,
                },
            );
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
        let mut out: Vec<[f64; 4]> = Vec::with_capacity(spec.count);
        if spec.view.is_some() {
            let Some(bytes) = buffers.get(spec.buffer) else {
                return Vec::new();
            };
            let stride = spec.stride.unwrap_or(spec.dims * 8);
            let base = spec.view_offset + spec.byte_offset;
            let mut max_abs = self.stats.borrow().max_abs;
            for i in 0..spec.count {
                let off = base + i * stride;
                if off + spec.dims * 8 > bytes.len() {
                    break;
                }
                let (v, abs) = read_element(bytes, off, spec.dims);
                max_abs = max_abs.max(abs);
                out.push(v);
            }
            self.stats.borrow_mut().max_abs = max_abs;
        }
        if let Some(sparse) = &spec.sparse {
            // `sparse` 的下标作用在**完整长度**上，基础数据短了要先补齐（缺的按 0）。
            out.resize(spec.count, [0.0f64; 4]);
            let mut max_abs = self.stats.borrow().max_abs;
            overlay_sparse(&mut out, sparse, spec.dims, buffers, &mut max_abs);
            self.stats.borrow_mut().max_abs = max_abs;
        }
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

/// 读一个 f64 元素，同时返回本次读到的最大绝对值（供窄化统计）。
fn read_element(bytes: &[u8], off: usize, dims: usize) -> ([f64; 4], f64) {
    let mut v = [0.0f64; 4];
    let mut max_abs = 0.0f64;
    for (c, slot) in v.iter_mut().enumerate().take(dims.min(4)) {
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
    (v, max_abs)
}

/// 把 `sparse` 的覆盖值叠到基础数组上（索引或字节不够时跳过该条目，不 panic）。
fn overlay_sparse(
    out: &mut [[f64; 4]],
    sparse: &Float64Sparse,
    dims: usize,
    buffers: &[Vec<u8>],
    max_abs: &mut f64,
) {
    let Some(index_buf) = buffers.get(sparse.index_buffer) else {
        return;
    };
    let Some(value_buf) = buffers.get(sparse.value_buffer) else {
        return;
    };
    for k in 0..sparse.count {
        let p = sparse.index_offset + k * sparse.index_stride;
        let index = match sparse.index_width {
            1 => index_buf.get(p).map(|v| *v as usize),
            2 => index_buf
                .get(p..p + 2)
                .map(|v| u16::from_le_bytes([v[0], v[1]]) as usize),
            _ => index_buf
                .get(p..p + 4)
                .map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]) as usize),
        };
        let Some(index) = index else { break };
        let off = sparse.value_offset + k * sparse.value_stride;
        if off + dims * 8 > value_buf.len() {
            break;
        }
        let (v, abs) = read_element(value_buf, off, dims);
        *max_abs = max_abs.max(abs);
        if let Some(slot) = out.get_mut(index) {
            *slot = v;
        }
    }
}

/// 解析 accessor 的 `sparse` 块（三组下标摊平成绝对字节偏移）。
fn parse_sparse(a: &Value, views: &[Value], dims: usize) -> Option<Float64Sparse> {
    let s = a.get("sparse")?;
    let indices = s.get("indices")?;
    let values = s.get("values")?;
    let index_view = indices.get("bufferView")?.as_u64()? as usize;
    let value_view = values.get("bufferView")?.as_u64()? as usize;
    let (index_buffer, index_view_offset, index_view_stride) = view_layout(views, index_view);
    let (value_buffer, value_view_offset, value_view_stride) = view_layout(views, value_view);
    let index_width = index_bytes(
        indices
            .get("componentType")
            .and_then(|v| v.as_u64())
            .unwrap_or(5125),
    );
    Some(Float64Sparse {
        count: s.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
        index_buffer,
        index_offset: index_view_offset
            + indices
                .get("byteOffset")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize,
        index_stride: index_view_stride.unwrap_or(index_width),
        index_width,
        value_buffer,
        value_offset: value_view_offset
            + values
                .get("byteOffset")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize,
        value_stride: value_view_stride.unwrap_or(dims * 8),
    })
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

    /// `sparse`-only 的 f64 accessor：没有 `bufferView`，数据全在 sparse 里。
    ///
    /// 旧实现把这种 accessor 直接跳过（`parse` 里 `continue`），并且在 `read` 里
    /// 对带 sparse 的 accessor 打一条 warn 后按空返回 —— 判据必须能看见「非空且
    /// 逐值正确」，否则「没报错」与「修对了」分不开。
    #[test]
    fn sparse_only_f64_accessor_is_overlaid() {
        let doc = serde_json::json!({
            "accessors": [
                {
                    "componentType": 5130, "type": "VEC3", "count": 4,
                    "sparse": {
                        "count": 2,
                        "indices": { "bufferView": 0, "byteOffset": 0, "componentType": 5123 },
                        "values": { "bufferView": 1, "byteOffset": 0 }
                    }
                }
            ],
            "bufferViews": [
                { "buffer": 0, "byteOffset": 0, "byteLength": 4 },
                { "buffer": 0, "byteOffset": 8, "byteLength": 48 }
            ]
        });
        let f = Float64Accessors::parse(&doc);
        assert!(f.contains(0), "sparse-only 的 f64 accessor 必须被认出来");
        let mut bytes = Vec::new();
        // 两个 u16 下标：1 与 3（bufferView 0，4 字节）。
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&3u16.to_le_bytes());
        while bytes.len() < 8 {
            bytes.push(0);
        }
        // 两个 VEC3 覆盖值（bufferView 1 从第 8 字节起）。
        for v in [[1.5f64, 2.5, 3.5], [-4.0, 5.0, -6.0]] {
            for c in v {
                bytes.extend_from_slice(&c.to_le_bytes());
            }
        }
        let out = f.read(0, &[bytes]);
        assert_eq!(out.len(), 4, "长度必须是 accessor.count（基础值补 0）");
        assert_eq!(out[0], [0.0, 0.0, 0.0, 0.0], "未被覆盖的顶点保持 0");
        assert_eq!(out[1], [1.5, 2.5, 3.5, 0.0]);
        assert_eq!(out[2], [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(out[3], [-4.0, 5.0, -6.0, 0.0]);
    }
}
