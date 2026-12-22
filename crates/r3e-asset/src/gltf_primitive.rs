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
///
/// 引擎侧拓扑固定为 `TriangleList`（三角管线）与 `LineList`（线管线）两种，
/// 所以所有「隐式复用下一个索引」的 GL 模式都要在这里展开：
/// - `TRIANGLE_STRIP` / `TRIANGLE_FAN` → 三角列表；
/// - `LINE_STRIP` → 线段对 `(0,1),(1,2)…`；
/// - `LINE_LOOP` → 线段对 + 末段闭回起点；
/// - `POINTS` / `LINES` / `TRIANGLES` 不变（本就与固定拓扑一一对应）。
pub(crate) fn indices_for_mode(mode: gltf::mesh::Mode, indices: Vec<u32>) -> Vec<u32> {
    match mode {
        gltf::mesh::Mode::Triangles => indices,
        gltf::mesh::Mode::TriangleStrip => r3e_core::air::normalize::triangles_from_strip(&indices),
        gltf::mesh::Mode::TriangleFan => r3e_core::air::normalize::triangles_from_fan(&indices),
        gltf::mesh::Mode::LineStrip => r3e_core::air::normalize::segments_from_strip(&indices),
        gltf::mesh::Mode::LineLoop => r3e_core::air::normalize::segments_from_loop(&indices),
        _ => indices,
    }
}

/// 一个 primitive 解出的原始数组：位置 / 法线 / UV / 第二套 UV / 顶点色 /
/// 关节 / 权重 / 索引。
/// 两个来源（Draco 自解码、`gltf` reader）产出同一组类型，便于统一往下走。
pub(crate) type DecodedPrim = (
    Vec<[f32; 3]>,
    Option<Vec<[f32; 3]>>,
    Option<Vec<[f32; 2]>>,
    Option<Vec<[f32; 2]>>,
    Option<Vec<[f32; 4]>>,
    Option<Vec<[u16; 4]>>,
    Option<Vec<[f32; 4]>>,
    Vec<u32>,
);

/// 一个 primitive 的全部属性，四条解码分流都在这里收口。
///
/// 顺序有讲究（每一层都曾踩过坑）：
///
/// 1. **Draco**：属性字节在独立 bufferView 里，`gltf` reader 一个字节都读不到，
///    成功解出就整段绕过 reader；
/// 2. **float64**：`KHR_mesh_primitive_attribute_float64` 的 accessor 在 gltf crate
///    里是 `Checked::Invalid`，`data_type()` 一调就 panic，必须先判；
/// 3. **量化**：`KHR_mesh_quantization` 的元素宽度不是 F32，reader 的
///    `assert_eq!` 会崩进程，走 [`crate::gltf_quantization`] 的 raw 解码；
/// 4. **reader**：剩下才是标准路径（保留它对 sparse accessor 的展开能力）。
///
/// 解不出可用顶点时返回 `None`（调用方跳过这一段），不返回错误 ——
/// 一个网格里的坏 primitive 不该让整个资产导入失败。
pub(crate) fn decode_primitive<'a, 's, F>(
    document: &gltf::Document,
    primitive: &gltf::mesh::Primitive<'a>,
    reader: &gltf::mesh::Reader<'a, 's, F>,
    buffers: &[Vec<u8>],
    f64: &crate::gltf_f64::Float64Accessors,
    label: &str,
) -> Option<DecodedPrim>
where
    F: Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
{
    if crate::gltf_draco::is_draco(primitive) {
        match crate::gltf_draco::decode(document, primitive, buffers, label) {
            Ok(d) => {
                return Some((
                    d.positions,
                    d.normals,
                    d.uvs,
                    d.uvs1,
                    d.colors,
                    d.joints,
                    d.weights,
                    d.indices,
                ))
            }
            Err(err) => {
                log::warn!("glTF: 网格 `{label}` 的 Draco 解码失败：{err}");
                return None;
            }
        }
    }
    let attrs = read_attributes(primitive, reader, buffers, f64);
    if attrs.positions.is_empty() {
        log::warn!("glTF: 网格 `{label}` 没有 POSITION，已跳过");
        return None;
    }
    Some((
        attrs.positions,
        attrs.normals,
        attrs.uvs,
        attrs.uvs1,
        attrs.colors,
        attrs.joints,
        attrs.weights,
        attrs.indices,
    ))
}

/// 一个形变形状的三组增量：位置 / 法线 / 切线（都按顶点一一对应）。
pub(crate) type MorphShape = (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 3]>);

/// 一个 primitive 的属性流，`KHR_mesh_quantization` 已解码。
pub(crate) struct Attributes {
    pub positions: Vec<[f32; 3]>,
    pub normals: Option<Vec<[f32; 3]>>,
    pub uvs: Option<Vec<[f32; 2]>>,
    /// B3：`TEXCOORD_1`。缺省 `None`，顶点侧填 0。
    pub uvs1: Option<Vec<[f32; 2]>>,
    /// B3：`COLOR_0`，已归一化到 `[0,1]`、VEC3 补 A=1。
    pub colors: Option<Vec<[f32; 4]>>,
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
        crate::gltf_quantization::read_tex_coords(primitive, buffers, 0)
    } else {
        reader
            .read_tex_coords(0)
            .map(|t| t.into_f32().collect::<Vec<_>>())
    };
    // B3：第二套 UV。三条路径与 TEXCOORD_0 一一对应 —— 量化资产把两套 UV
    // 都写成 `UNSIGNED_SHORT` 时，`read_tex_coords` 的 F32 元素宽度断言同样会崩。
    let uvs1: Option<Vec<[f32; 2]>> = if is_f64(&gltf::mesh::Semantic::TexCoords(1)) {
        let idx = accessor_of(&gltf::mesh::Semantic::TexCoords(1)).unwrap_or_default();
        Some(
            f64.read_f32(idx, buffers)
                .iter()
                .map(|v| [v[0], v[1]])
                .collect(),
        )
    } else if is_quantized(&gltf::mesh::Semantic::TexCoords(1)) {
        crate::gltf_quantization::read_tex_coords(primitive, buffers, 1)
    } else {
        reader
            .read_tex_coords(1)
            .map(|t| t.into_f32().collect::<Vec<_>>())
    };
    // B3：`COLOR_0`。整数分量走自建解码（`read_colors` 会强制归一化），
    // float64 走 f64 通道，其余（u8/u16 normalized、f32）走 reader。
    let colors: Option<Vec<[f32; 4]>> = if is_f64(&gltf::mesh::Semantic::Colors(0)) {
        let idx = accessor_of(&gltf::mesh::Semantic::Colors(0)).unwrap_or_default();
        Some(
            f64.read_f32(idx, buffers)
                .iter()
                .map(|v| [v[0], v[1], v[2], 1.0])
                .collect(),
        )
    } else if is_quantized(&gltf::mesh::Semantic::Colors(0)) {
        crate::gltf_quantization::read_colors(primitive, buffers)
    } else {
        reader
            .read_colors(0)
            .map(|c| c.into_rgba_f32().collect::<Vec<_>>())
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
        uvs1,
        colors,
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
        // 逐通道判定（G-14 的剩余面）：只看 POSITION 会让「基形 f32 + NORMAL/TANGENT
        // 量化」的组合落回 reader —— 它对 VEC3 SHORT 仍按 12 字节元素迭代，
        // `accessor::util::Iter::new` 的断言当场 panic。三通道任一非 F32 就整形状
        // 走自写解码（同一个 primitive 的各 target 共用一条路线，避免同通道两种口径）。
        [t.positions(), t.normals(), t.tangents()]
            .into_iter()
            .flatten()
            .any(|a| a.data_type() != gltf::accessor::DataType::F32)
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
