//! glTF primitive mode 处理（阶段 C）。
//!
//! 把 mode 数值化、按 mode 生成索引流的逻辑从 gltf_import 抽出，
//! 避免该文件继续膨胀过 lint-size（800 行）。

/// glTF mode → 引擎内部数值（与 MeshData::primitive_mode 一致）。
pub(crate) fn mode_byte(mode: gltf::mesh::Mode) -> u8 {
    match mode {
        gltf::mesh::Mode::Points => 0,
        gltf::mesh::Mode::Lines => 1,
        gltf::mesh::Mode::LineLoop => 2,
        gltf::mesh::Mode::LineStrip => 3,
        gltf::mesh::Mode::Triangles => 4,
        gltf::mesh::Mode::TriangleStrip => 5,
        gltf::mesh::Mode::TriangleFan => 6,
    }
}

/// 按 mode 把原始索引流转成渲染用的索引流。
/// 三角形条/扇展开为三角列表；LINE_LOOP 补首尾闭合；其余原样。
pub(crate) fn indices_for_mode(mode: gltf::mesh::Mode, indices: Vec<u32>) -> Vec<u32> {
    match mode {
        gltf::mesh::Mode::Triangles => indices,
        gltf::mesh::Mode::TriangleStrip => r3e_core::air::normalize::triangles_from_strip(&indices),
        gltf::mesh::Mode::TriangleFan => r3e_core::air::normalize::triangles_from_fan(&indices),
        gltf::mesh::Mode::LineLoop => {
            let mut looped = indices;
            if let Some(first) = looped.first().copied() {
                looped.push(first);
            }
            looped
        }
        _ => indices,
    }
}

/// 一个 primitive 解出的原始数组：位置 / 法线 / UV / 关节 / 权重 / 索引。
/// 两个来源（Draco 自解码、`gltf` reader）产出同一组类型，便于统一往下走。
pub(crate) type DecodedPrim = (
    Vec<[f32; 3]>,
    Option<Vec<[f32; 3]>>,
    Option<Vec<[f32; 2]>>,
    Option<Vec<[u16; 4]>>,
    Option<Vec<[f32; 4]>>,
    Vec<u32>,
);
