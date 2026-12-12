//! `KHR_draco_mesh_compression` 解码（纯 Rust，阶段 D3）。
//!
//! Draco 把顶点数据搬进一个独立的 bufferView，同时把 accessor 的
//! `bufferView` 清空（规范要求 accessor 只留 `count` / `type` / `componentType`
//! 作为声明）。于是 `gltf` crate 的 reader 读不到任何字节，
//! [`crate::gltf_import`] 会报「没有可用的顶点或索引」并跳过整个 primitive
//! —— 这正是 16 个 Draco 样例此前全部加载失败的原因。
//!
//! 这里用 `draco-oxide`（Draco 位流 2.2 的纯 Rust 实现）解出
//! (points, faces)，再按 glTF 的 `attributes` 名字表把 Draco 属性 id
//! 映射回 `POSITION` / `NORMAL` / `TEXCOORD_0` / `JOINTS_0` / `WEIGHTS_0`。
//!
//! ## 顶点数口径
//!
//! Draco 会为了「每个角都有独立属性」把点拆开，解出来的点数**不必**等于
//! 未压缩资产的 accessor `count`（实测 16 个样例里 7 个不一致，三角数则
//! 16/16 完全一致）。因此这里以 Draco 的点数为准重建顶点数组，
//! 不引用 accessor 的 `count` —— 与 three.js / Babylon 的 draco 加载器一致。

use draco_oxide_core::types::AttributeValueIdx;

/// 一个 primitive 解码后的结果，字段语义与 `gltf` reader 的输出同构。
pub(crate) struct DracoPrimitive {
    pub positions: Vec<[f32; 3]>,
    pub normals: Option<Vec<[f32; 3]>>,
    pub uvs: Option<Vec<[f32; 2]>>,
    /// B3：第二套 UV / 顶点色（Draco 流里同名属性存在时才有）。
    pub uvs1: Option<Vec<[f32; 2]>>,
    pub colors: Option<Vec<[f32; 4]>>,
    pub joints: Option<Vec<[u16; 4]>>,
    pub weights: Option<Vec<[f32; 4]>>,
    pub indices: Vec<u32>,
}

/// 取 primitive 的 `KHR_draco_mesh_compression` 扩展对象。
fn extension<'a>(
    primitive: &'a gltf::Primitive<'a>,
) -> Option<&'a serde_json::Map<String, serde_json::Value>> {
    primitive
        .extensions()
        .and_then(|e| e.get("KHR_draco_mesh_compression"))
        .and_then(|v| v.as_object())
}

/// 该 primitive 是否由 Draco 压缩。
pub(crate) fn is_draco(primitive: &gltf::Primitive<'_>) -> bool {
    extension(primitive).is_some()
}

/// 按组件类型与分量数把属性展开成 per-point 的 f32 值。
///
/// `normalized` 为 true 时按 glTF 规则把 UNORM 整数归一化到 [0,1]
/// （`WEIGHTS_0` 用 U8/U16 存储时就是这个情形）。
fn expand_f32(
    attr: &draco_oxide_core::attribute::Attribute,
    comps: usize,
    normalized: bool,
) -> Result<Vec<f32>, String> {
    let map: Option<&[AttributeValueIdx]> = attr.point_map_as_slice();
    let points = attr.len();
    let bytes = attr.get_data_as_bytes();
    let ct = attr.get_component_type();
    let csize = ct.size();
    let stride = comps * csize;
    if stride == 0 {
        return Err("属性分量数为 0".to_string());
    }
    if bytes.len() < attr.num_unique_values() * stride {
        return Err(format!(
            "属性缓冲区过短：{} < {}×{}",
            bytes.len(),
            attr.num_unique_values(),
            stride
        ));
    }
    let mut out = Vec::with_capacity(points * comps);
    for p in 0..points {
        let vi = match map {
            Some(m) => usize::from(m[p]),
            None => p,
        };
        let base = vi * stride;
        for c in 0..comps {
            let o = base + c * csize;
            let v = match ct {
                draco_oxide_core::attribute::ComponentDataType::F32 => {
                    f32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]])
                }
                draco_oxide_core::attribute::ComponentDataType::U8 => {
                    let raw = bytes[o] as f32;
                    if normalized {
                        raw / 255.0
                    } else {
                        raw
                    }
                }
                draco_oxide_core::attribute::ComponentDataType::I8 => {
                    let raw = bytes[o] as i8 as f32;
                    if normalized {
                        (raw / 127.0).max(-1.0)
                    } else {
                        raw
                    }
                }
                draco_oxide_core::attribute::ComponentDataType::U16 => {
                    let raw = u16::from_le_bytes([bytes[o], bytes[o + 1]]) as f32;
                    if normalized {
                        raw / 65535.0
                    } else {
                        raw
                    }
                }
                draco_oxide_core::attribute::ComponentDataType::I16 => {
                    let raw = i16::from_le_bytes([bytes[o], bytes[o + 1]]) as f32;
                    if normalized {
                        (raw / 32767.0).max(-1.0)
                    } else {
                        raw
                    }
                }
                draco_oxide_core::attribute::ComponentDataType::U32 => {
                    let raw =
                        u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
                    raw as f32
                }
                draco_oxide_core::attribute::ComponentDataType::I32 => {
                    i32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]) as f32
                }
                other => return Err(format!("不支持的属性组件类型 {other:?}")),
            };
            out.push(v);
        }
    }
    Ok(out)
}

/// 按 glTF 属性名找到对应的 Draco 属性。
fn attr_by_name<'a>(
    mesh: &'a draco_oxide_core::mesh::Mesh,
    ids: &serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Option<&'a draco_oxide_core::attribute::Attribute> {
    let id = ids.get(name)?.as_u64()? as usize;
    mesh.get_attributes()
        .iter()
        .find(|a| a.get_id().as_usize() == id)
}

/// 解码一个 Draco primitive。
///
/// `buffers` 与 `gltf_import` 的同一份：`bufferView.buffer` 是它的下标。
pub(crate) fn decode(
    document: &gltf::Document,
    primitive: &gltf::Primitive<'_>,
    buffers: &[Vec<u8>],
    label: &str,
) -> Result<DracoPrimitive, String> {
    let ext = extension(primitive).ok_or_else(|| "缺少 draco 扩展".to_string())?;
    let bv_index = ext
        .get("bufferView")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "draco 扩展缺 bufferView".to_string())? as usize;
    let ids = ext
        .get("attributes")
        .and_then(|v| v.as_object())
        .ok_or_else(|| "draco 扩展缺 attributes".to_string())?;

    let root = document.as_json();
    let bv = root
        .buffer_views
        .get(bv_index)
        .ok_or_else(|| format!("bufferView #{bv_index} 不存在"))?;
    let buffer = buffers
        .get(bv.buffer.value())
        .ok_or_else(|| format!("buffer #{} 未加载", bv.buffer.value()))?;
    let start = bv.byte_offset.map(|o| o.0 as usize).unwrap_or(0);
    let end = start + bv.byte_length.0 as usize;
    if end > buffer.len() {
        return Err(format!(
            "bufferView #{bv_index} 越界：{end} > {}",
            buffer.len()
        ));
    }
    let stream = &buffer[start..end];

    let mesh = draco_oxide_decoder::decode_mesh(stream)
        .map_err(|e| format!("Draco 解码失败（{label}）：{e}"))?;
    let faces = mesh.get_faces();
    if faces.is_empty() {
        return Err(format!("Draco 流没有任何面（{label}）"));
    }

    let pos_attr = attr_by_name(&mesh, ids, "POSITION")
        .ok_or_else(|| format!("Draco 流缺 POSITION（{label}）"))?;
    let positions = expand_f32(pos_attr, 3, false)?;
    let count = positions.len() / 3;
    if count == 0 {
        return Err(format!("Draco 流 POSITION 为空（{label}）"));
    }
    let positions = positions
        .chunks_exact(3)
        .map(|c| [c[0], c[1], c[2]])
        .collect::<Vec<_>>();

    let normals = attr_by_name(&mesh, ids, "NORMAL")
        .map(|a| expand_f32(a, 3, false))
        .transpose()?
        .map(|v| {
            v.chunks_exact(3)
                .map(|c| [c[0], c[1], c[2]])
                .collect::<Vec<_>>()
        })
        .filter(|v| v.len() == count);

    let uvs = attr_by_name(&mesh, ids, "TEXCOORD_0")
        .map(|a| expand_f32(a, 2, false))
        .transpose()?
        .map(|v| v.chunks_exact(2).map(|c| [c[0], c[1]]).collect::<Vec<_>>())
        .filter(|v| v.len() == count);

    // B3：Draco 流里的属性名与 glTF 语义同名，第二套 UV / 顶点色照此取。
    let uvs1 = attr_by_name(&mesh, ids, "TEXCOORD_1")
        .map(|a| expand_f32(a, 2, false))
        .transpose()?
        .map(|v| v.chunks_exact(2).map(|c| [c[0], c[1]]).collect::<Vec<_>>())
        .filter(|v| v.len() == count);

    let colors = attr_by_name(&mesh, ids, "COLOR_0")
        .map(|a| {
            let comps = a.get_num_components().min(4);
            // 归一化交给 Draco：UNORM 编码的颜色按满量程展开，
            // 与 `gltf_quantization::read_colors` 的强制归一化同口径。
            expand_f32(a, comps, true).map(|v| {
                v.chunks_exact(comps)
                    .map(|c| {
                        let mut out = [1.0f32, 1.0, 1.0, 1.0];
                        for (k, slot) in out.iter_mut().enumerate().take(comps) {
                            *slot = c[k];
                        }
                        out
                    })
                    .collect::<Vec<_>>()
            })
        })
        .transpose()?
        .filter(|v| v.len() == count);

    let joints = attr_by_name(&mesh, ids, "JOINTS_0")
        .map(|a| {
            let comps = a.get_num_components().min(4);
            expand_f32(a, comps, false).map(|v| {
                v.chunks_exact(comps)
                    .map(|c| {
                        let mut j = [0u16; 4];
                        for (k, out) in j.iter_mut().enumerate().take(comps) {
                            *out = c[k].max(0.0) as u16;
                        }
                        j
                    })
                    .collect::<Vec<_>>()
            })
        })
        .transpose()?
        .filter(|v| v.len() == count);

    let weights = attr_by_name(&mesh, ids, "WEIGHTS_0")
        .map(|a| {
            let comps = a.get_num_components().min(4);
            expand_f32(a, comps, true).map(|v| {
                v.chunks_exact(comps)
                    .map(|c| {
                        let mut w = [0.0f32; 4];
                        for (k, out) in w.iter_mut().enumerate() {
                            if k < comps {
                                *out = c[k];
                            }
                        }
                        w
                    })
                    .collect::<Vec<_>>()
            })
        })
        .transpose()?
        .filter(|v| v.len() == count);

    let mut indices = Vec::with_capacity(faces.len() * 3);
    for f in faces {
        for p in f {
            let idx = usize::from(*p);
            if idx >= count {
                return Err(format!("Draco 面索引越界：{idx} ≥ {count}（{label}）"));
            }
            indices.push(idx as u32);
        }
    }

    Ok(DracoPrimitive {
        positions,
        normals,
        uvs,
        uvs1,
        colors,
        joints,
        weights,
        indices,
    })
}
