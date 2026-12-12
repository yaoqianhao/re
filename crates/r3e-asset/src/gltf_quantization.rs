//! KHR_mesh_quantization 解码（阶段 D1 / B0）。
//!
//! gltf 1.4 的 `reader.read_positions()` / `read_tex_coords()` / `read_joints()`
//! 都按「F32 VEC3 = 12 字节」的元素大小去迭代 accessor。遇到量化属性
//! （`UNSIGNED_SHORT` VEC3 = 6 字节）时，`gltf::accessor::util::Iter::new` 里的
//! `assert_eq!` 直接 panic —— 一个合法资产能让整个进程消失。
//!
//! 这里直接从 bufferView 读原始字节，按规范反归一化：
//!   - BYTE   → max(raw / 127.0, -1.0)
//!   - SHORT  → max(raw / 32767.0, -1.0)
//!   - UBYTE  → raw / 255.0
//!   - USHORT → raw / 65535.0
//!
//! 触发条件照参考实现 `glTF-Sample-Renderer/source/gltf/accessor.js::dequantize`
//! 的口径：**只有 `accessor.normalized == true` 才归一化**，否则整数原样转 float。
//! POSITION 就是后者 —— 量化位置靠节点缩放还原到真实尺寸，这是
//! `KHR_mesh_quantization` 的正规定义，擅自除以 65535 会把模型缩成一粒沙。

use gltf::accessor::{DataType, Dimensions};
use gltf::mesh::Semantic;

/// 读取 POSITION。量化整数按「原样转 float」处理，缩放交给节点矩阵。
pub(crate) fn read_positions(
    primitive: &gltf::mesh::Primitive<'_>,
    buffers: &[Vec<u8>],
) -> Option<Vec<[f32; 3]>> {
    let accessor = primitive.get(&Semantic::Positions)?;
    Some(
        read_components(&accessor, buffers)
            .iter()
            .map(|v| [v[0], v[1], v[2]])
            .collect(),
    )
}

/// 读取 TEXCOORD_`set`。`normalized` 时按规范归一化到 `[0,1]`。
///
/// B3 把它参数化：`TEXCOORD_1` 与 `TEXCOORD_0` 共用同一条反量化路径
/// （量化资产里第二套 UV 同样是 `UNSIGNED_SHORT` + 缩放）。
pub(crate) fn read_tex_coords(
    primitive: &gltf::mesh::Primitive<'_>,
    buffers: &[Vec<u8>],
    set: u32,
) -> Option<Vec<[f32; 2]>> {
    let accessor = primitive.get(&Semantic::TexCoords(set))?;
    Some(
        read_components(&accessor, buffers)
            .iter()
            .map(|v| [v[0], v[1]])
            .collect(),
    )
}

/// 读取 `COLOR_0`（B3）。
///
/// 整数分量一律按规范归一化：glTF 要求 `COLOR_0` 的 `u8`/`u16` 必须带
/// `normalized: true`，但确有导出器漏写这个标志 —— 那时若照搬原值，
/// 0..255 会把整片顶点当成「白得发亮」，颜色差异全被冲掉。
/// 所以这里对整数类型强制除以类型满量程，与 `read_colors` 的参考实现
/// （`accessor.js::dequantize` 对 COLOR 的固定口径）一致。
pub(crate) fn read_colors(
    primitive: &gltf::mesh::Primitive<'_>,
    buffers: &[Vec<u8>],
) -> Option<Vec<[f32; 4]>> {
    let accessor = primitive.get(&Semantic::Colors(0))?;
    let raw = read_components(&accessor, buffers);
    // `read_components` 只在 `normalized` 为真时归一化，漏写标志时仍是 0..满量程。
    let scale = match (accessor.data_type(), accessor.normalized()) {
        (DataType::U8, false) => 1.0 / 255.0,
        (DataType::U16, false) => 1.0 / 65535.0,
        _ => 1.0,
    };
    let dims = accessor.dimensions();
    Some(
        raw.iter()
            .map(|v| {
                // VEC3 的 alpha 按规范补 1.0（`COLOR_0` 的 A 缺省是完全不透明）。
                let a = if dims == Dimensions::Vec3 {
                    1.0
                } else {
                    v[3] * scale
                };
                [
                    (v[0] * scale).clamp(0.0, 1.0),
                    (v[1] * scale).clamp(0.0, 1.0),
                    (v[2] * scale).clamp(0.0, 1.0),
                    a.clamp(0.0, 1.0),
                ]
            })
            .collect(),
    )
}

/// 读取 JOINTS_0。关节下标是整数，不做归一化。
pub(crate) fn read_joints(
    primitive: &gltf::mesh::Primitive<'_>,
    buffers: &[Vec<u8>],
) -> Option<Vec<[u16; 4]>> {
    let accessor = primitive.get(&Semantic::Joints(0))?;
    let raw = read_components(&accessor, buffers);
    let out = raw
        .iter()
        .map(|v| {
            [
                clamp_u16(v[0]),
                clamp_u16(v[1]),
                clamp_u16(v[2]),
                clamp_u16(v[3]),
            ]
        })
        .collect();
    Some(out)
}

/// 读取 WEIGHTS_0。量化权重按 `normalized` 反归一化到 `[0,1]`。
pub(crate) fn read_weights(
    primitive: &gltf::mesh::Primitive<'_>,
    buffers: &[Vec<u8>],
) -> Option<Vec<[f32; 4]>> {
    let accessor = primitive.get(&Semantic::Weights(0))?;
    Some(read_components(&accessor, buffers))
}

/// 读取 NORMAL：F32 直接解码，量化整数按 `normalized` 反归一化。
/// 完全自包含（不经 gltf crate 的 reader），避免其对定点类型 debug_assert 崩溃。
pub(crate) fn read_normals(
    primitive: &gltf::mesh::Primitive<'_>,
    buffers: &[Vec<u8>],
    mesh_name: &str,
    prim_index: usize,
) -> Option<Vec<[f32; 3]>> {
    let accessor = primitive.get(&Semantic::Normals)?;
    let quantized = accessor.data_type() != DataType::F32;
    let out: Vec<[f32; 3]> = read_components(&accessor, buffers)
        .iter()
        .map(|v| [v[0], v[1], v[2]])
        .collect();
    if quantized && !out.is_empty() {
        log::debug!(
            "glTF: 网格 {mesh_name} 第 {prim_index} 个 primitive 的 NORMAL 已按 KHR_mesh_quantization 解码"
        );
    }
    Some(out)
}

/// 读取一个任意 accessor 的 VEC3（morph target 的增量、以及各类属性都用它）。
///
/// 供 morph target 这类「accessor 直接挂在结构上、不经 primitive reader」的路径使用。
pub(crate) fn read_vec3_of(accessor: &gltf::Accessor<'_>, buffers: &[Vec<u8>]) -> Vec<[f32; 3]> {
    read_components(accessor, buffers)
        .iter()
        .map(|v| [v[0], v[1], v[2]])
        .collect()
}

fn clamp_u16(v: f32) -> u16 {
    if !v.is_finite() || v <= 0.0 {
        0
    } else if v >= u16::MAX as f32 {
        u16::MAX
    } else {
        v as u16
    }
}

/// 把 accessor 读成 `[f32; 4]`（缺的分量填 0）。读不出时返回空表。
///
/// B8：`gltf_splat` 复用这份解码读 `KHR_gaussian_splatting:` 前缀的属性 ——
/// 那些语义在 `gltf` crate 里没有枚举值（`Semantic::checked` 判成 `Invalid`），
/// 而且分量类型可以是 snorm8/16、unorm8/16，reader 按 f32 宽度迭代会崩。所以
/// 只把可见性放宽到 crate 内，签名与行为一个字都没改。
pub(crate) fn read_components(accessor: &gltf::Accessor<'_>, buffers: &[Vec<u8>]) -> Vec<[f32; 4]> {
    let Some(view) = accessor.view() else {
        return Vec::new();
    };
    let Some(buf) = buffers.get(view.buffer().index()) else {
        return Vec::new();
    };
    let dtype = accessor.data_type();
    let comp_bytes = match dtype {
        DataType::I8 | DataType::U8 => 1,
        DataType::I16 | DataType::U16 => 2,
        DataType::F32 | DataType::U32 => 4,
    };
    let dims = match accessor.dimensions() {
        Dimensions::Scalar => 1,
        Dimensions::Vec2 => 2,
        Dimensions::Vec3 => 3,
        Dimensions::Vec4 | Dimensions::Mat2 => 4,
        Dimensions::Mat3 => 9,
        Dimensions::Mat4 => 16,
    };
    let stride = view.stride().unwrap_or(comp_bytes * dims);
    let base = view.offset() + accessor.offset();
    let normalized = accessor.normalized();
    let mut out = Vec::with_capacity(accessor.count());
    for i in 0..accessor.count() {
        let off = base + i * stride;
        if off + comp_bytes * dims > buf.len() {
            break;
        }
        let mut v = [0.0f32; 4];
        for (c, slot) in v.iter_mut().enumerate().take(dims.min(4)) {
            let p = off + c * comp_bytes;
            let raw = match dtype {
                DataType::I8 => i8::from_le_bytes([buf[p]]) as f64,
                DataType::U8 => buf[p] as f64,
                DataType::I16 => i16::from_le_bytes([buf[p], buf[p + 1]]) as f64,
                DataType::U16 => u16::from_le_bytes([buf[p], buf[p + 1]]) as f64,
                DataType::F32 => {
                    f32::from_le_bytes([buf[p], buf[p + 1], buf[p + 2], buf[p + 3]]) as f64
                }
                DataType::U32 => {
                    u32::from_le_bytes([buf[p], buf[p + 1], buf[p + 2], buf[p + 3]]) as f64
                }
            };
            *slot = if normalized {
                denormalize(raw, dtype) as f32
            } else {
                raw as f32
            };
        }
        out.push(v);
    }
    out
}

fn denormalize(raw: f64, dtype: DataType) -> f64 {
    match dtype {
        DataType::I8 => (raw / 127.0).max(-1.0),
        DataType::I16 => (raw / 32767.0).max(-1.0),
        DataType::U8 => raw / 255.0,
        DataType::U16 => raw / 65535.0,
        _ => raw,
    }
}
