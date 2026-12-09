//! KHR_mesh_quantization 解码（阶段 D1）。
//!
//! gltf 1.4 的 `reader.read_normals()` 只接受 F32 VEC3（12 字节），
//! 对 `normalized: true` 的 BYTE/SHORT 法定点属性会 debug_assert 崩溃。
//! 这里直接从 bufferView 读整数并按 glTF 规范反归一化：
//!   - BYTE   → max(raw / 127.0, -1.0)
//!   - SHORT  → max(raw / 32767.0, -1.0)
//!   - UBYTE  → raw / 255.0
//!   - USHORT → raw / 65535.0

use gltf::accessor::DataType;
use gltf::mesh::Semantic;

/// 读取 NORMAL：F32 直接解码，量化整数按 KHR_mesh_quantization 反归一化。
/// 完全自包含（不经 gltf crate 的 reader），避免其对定点类型 debug_assert 崩溃。
pub(crate) fn read_normals(
    primitive: &gltf::mesh::Primitive<'_>,
    buffers: &[Vec<u8>],
    mesh_name: &str,
    prim_index: usize,
) -> Option<Vec<[f32; 3]>> {
    let accessor = primitive.get(&Semantic::Normals)?;
    let quantized = accessor.data_type() != DataType::F32;
    let out = read_normals_raw(accessor, buffers);
    if quantized && !out.is_empty() {
        log::debug!(
            "glTF: 网格 {mesh_name} 第 {prim_index} 个 primitive 的 NORMAL 已按 KHR_mesh_quantization 解码"
        );
    }
    Some(out)
}

/// 读取 NORMAL 的原始字节并转为 f32。
fn read_normals_raw(accessor: gltf::Accessor<'_>, buffers: &[Vec<u8>]) -> Vec<[f32; 3]> {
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
    let stride = view.stride().unwrap_or(comp_bytes * 3);
    let base = view.offset() + accessor.offset();
    let mut out = Vec::with_capacity(accessor.count());
    for i in 0..accessor.count() {
        let off = base + i * stride;
        if off + comp_bytes * 3 > buf.len() {
            break;
        }
        let v: [f32; 3] = std::array::from_fn(|c| {
            let p = off + c * comp_bytes;
            let raw: f64 = match dtype {
                DataType::I8 => i8::from_le_bytes([buf[p]]) as f64,
                DataType::U8 => buf[p] as f64,
                DataType::I16 => i16::from_le_bytes(buf[p..p + 2].try_into().unwrap()) as f64,
                DataType::U16 => u16::from_le_bytes(buf[p..p + 2].try_into().unwrap()) as f64,
                DataType::F32 => f32::from_le_bytes(buf[p..p + 4].try_into().unwrap()) as f64,
                DataType::U32 => u32::from_le_bytes(buf[p..p + 4].try_into().unwrap()) as f64,
            };
            normalize(raw, dtype) as f32
        });
        out.push(v);
    }
    out
}

fn normalize(raw: f64, dtype: DataType) -> f64 {
    match dtype {
        DataType::I8 => (raw / 127.0).max(-1.0),
        DataType::I16 => (raw / 32767.0).max(-1.0),
        DataType::U8 => raw / 255.0,
        DataType::U16 => raw / 65535.0,
        _ => raw,
    }
}
