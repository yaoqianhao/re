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

/// 一个形变形状的三组增量：位置 / 法线 / 切线（都按顶点一一对应）。
pub(crate) type MorphShape = (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 3]>);

/// 一个 primitive 的属性流，`KHR_mesh_quantization` 已解码。
pub(crate) struct Attributes {
    pub positions: Vec<[f32; 3]>,
    pub normals: Option<Vec<[f32; 3]>>,
    pub uvs: Option<Vec<[f32; 2]>>,
    pub joints: Option<Vec<[u16; 4]>>,
    pub weights: Option<Vec<[f32; 4]>>,
    pub indices: Vec<u32>,
}

/// 读一个 primitive 的全部属性，**量化感知**。
///
/// gltf 1.4 的 reader 按 F32 的元素大小迭代 accessor：量化属性的元素宽度不是 12 字节，
/// `accessor::util::Iter::new` 里的 `assert_eq!` 会当场 panic（合法资产直接崩进程）。
/// 所以量化属性一律走 `gltf_quantization` 的 raw 解码；非量化仍走 reader ——
/// 保留它对 sparse accessor 的展开能力。
pub(crate) fn read_attributes<'a, 's, F>(
    primitive: &gltf::mesh::Primitive<'a>,
    reader: &gltf::mesh::Reader<'a, 's, F>,
    buffers: &[Vec<u8>],
    f64: &crate::gltf_f64::Float64Accessors,
) -> Attributes
where
    F: Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
{
    // 判断顺序有讲究：**先看 float64**。f64 accessor 在 gltf crate 里是
    // `Checked::Invalid`，`data_type()` 一调就 panic；量化判断必须先避开它们。
    let accessor_of = |sem: &gltf::mesh::Semantic| primitive.get(sem).map(|a| a.index());
    let is_f64 = |sem: &gltf::mesh::Semantic| -> bool {
        accessor_of(sem).map(|i| f64.contains(i)).unwrap_or(false)
    };
    let is_quantized = |sem: &gltf::mesh::Semantic| -> bool {
        match accessor_of(sem) {
            Some(i) if f64.contains(i) => false,
            Some(_) => primitive
                .get(sem)
                .map(|a| a.data_type() != gltf::accessor::DataType::F32)
                .unwrap_or(false),
            None => false,
        }
    };
    let positions: Vec<[f32; 3]> = if is_f64(&gltf::mesh::Semantic::Positions) {
        let idx = accessor_of(&gltf::mesh::Semantic::Positions).unwrap_or_default();
        f64.read_f32(idx, buffers)
            .iter()
            .map(|v| [v[0], v[1], v[2]])
            .collect()
    } else if is_quantized(&gltf::mesh::Semantic::Positions) {
        crate::gltf_quantization::read_positions(primitive, buffers).unwrap_or_default()
    } else {
        reader
            .read_positions()
            .map(|p| p.collect::<Vec<_>>())
            .unwrap_or_default()
    };
    let normals = if is_f64(&gltf::mesh::Semantic::Normals) {
        let idx = accessor_of(&gltf::mesh::Semantic::Normals).unwrap_or_default();
        Some(
            f64.read_f32(idx, buffers)
                .iter()
                .map(|v| [v[0], v[1], v[2]])
                .collect(),
        )
    } else {
        crate::gltf_quantization::read_normals(
            primitive,
            buffers,
            "<primitive>",
            usize::MAX, // 只用于日志，调用方不关心
        )
    };
    let uvs: Option<Vec<[f32; 2]>> = if is_f64(&gltf::mesh::Semantic::TexCoords(0)) {
        let idx = accessor_of(&gltf::mesh::Semantic::TexCoords(0)).unwrap_or_default();
        Some(
            f64.read_f32(idx, buffers)
                .iter()
                .map(|v| [v[0], v[1]])
                .collect(),
        )
    } else if is_quantized(&gltf::mesh::Semantic::TexCoords(0)) {
        crate::gltf_quantization::read_tex_coords(primitive, buffers)
    } else {
        reader
            .read_tex_coords(0)
            .map(|t| t.into_f32().collect::<Vec<_>>())
    };
    let joints: Option<Vec<[u16; 4]>> = if is_quantized(&gltf::mesh::Semantic::Joints(0)) {
        crate::gltf_quantization::read_joints(primitive, buffers)
    } else {
        reader
            .read_joints(0)
            .map(|j| j.into_u16().collect::<Vec<_>>())
    };
    let weights: Option<Vec<[f32; 4]>> = if is_f64(&gltf::mesh::Semantic::Weights(0)) {
        let idx = accessor_of(&gltf::mesh::Semantic::Weights(0)).unwrap_or_default();
        Some(f64.read_f32(idx, buffers).to_vec())
    } else if is_quantized(&gltf::mesh::Semantic::Weights(0)) {
        crate::gltf_quantization::read_weights(primitive, buffers)
    } else {
        reader
            .read_weights(0)
            .map(|w| w.into_f32().collect::<Vec<_>>())
    };
    let indices: Vec<u32> = match reader.read_indices() {
        Some(i) => i.into_u32().collect(),
        None => (0..positions.len() as u32).collect(),
    };
    Attributes {
        positions,
        normals,
        uvs,
        joints,
        weights,
        indices,
    }
}

/// 读 morph target 的位置 / 法线 / 切线增量，量化感知（理由同 `read_attributes`）。
pub(crate) fn read_morph_targets<'a, 's, F>(
    primitive: &gltf::mesh::Primitive<'a>,
    reader: &gltf::mesh::Reader<'a, 's, F>,
    buffers: &[Vec<u8>],
    f64: &crate::gltf_f64::Float64Accessors,
) -> Vec<MorphShape>
where
    F: Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
{
    let any_f64 = primitive.morph_targets().any(|t| {
        t.positions()
            .or_else(|| t.normals())
            .or_else(|| t.tangents())
            .is_some_and(|a| f64.contains(a.index()))
    });
    if any_f64 {
        return primitive
            .morph_targets()
            .map(|t| {
                let read = |a: Option<gltf::Accessor<'_>>| match a {
                    Some(acc) => f64
                        .read_f32(acc.index(), buffers)
                        .iter()
                        .map(|v| [v[0], v[1], v[2]])
                        .collect(),
                    None => Vec::new(),
                };
                (read(t.positions()), read(t.normals()), read(t.tangents()))
            })
            .collect();
    }
    let quantized = primitive.morph_targets().any(|t| {
        t.positions()
            .map(|a| a.data_type() != gltf::accessor::DataType::F32)
            .unwrap_or(false)
    });
    if quantized {
        return primitive
            .morph_targets()
            .map(|t| {
                let read = |a: Option<gltf::Accessor<'_>>| {
                    a.map(|acc| crate::gltf_quantization::read_vec3_of(&acc, buffers))
                        .unwrap_or_default()
                };
                (read(t.positions()), read(t.normals()), read(t.tangents()))
            })
            .collect();
    }
    reader
        .read_morph_targets()
        .map(|(p, n, t)| {
            (
                p.map(|it| it.collect::<Vec<_>>()).unwrap_or_default(),
                n.map(|it| it.collect::<Vec<_>>()).unwrap_or_default(),
                t.map(|it| it.collect::<Vec<_>>()).unwrap_or_default(),
            )
        })
        .collect()
}
