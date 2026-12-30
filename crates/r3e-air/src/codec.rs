//! AIR / AIRB 解析与几何一致性校验（全引擎唯一实现）。

use crate::*;

/// AIR JSON 的 `format` 标记。
pub const AIR_FORMAT_TAG: &str = "air";
/// AIRB 的 `format` 标记（meta 内的双保险）。
pub const AIRB_FORMAT_TAG: &str = "airb";
/// AIRB 容器 magic（插件 `air_bin::MAGIC`）。
pub const AIRB_MAGIC: [u8; 4] = *b"AIRB";
/// AIRB 容器版本（插件 `air_bin::VERSION`）。
pub const AIRB_VERSION: u32 = 1;
/// AIRB 头部长度：magic(4) + version(4) + meta_len(4) + blob_len(8)。
pub const AIRB_HEADER_LEN: usize = 20;

/// 每个元素的字节数（与 AIRB blob 布局一一对应）。
pub const ELEM_POSITION: usize = 12;
pub const ELEM_NORMAL: usize = 12;
pub const ELEM_UV: usize = 8;
pub const ELEM_INDEX: usize = 4;
pub const ELEM_JOINT: usize = 8;
pub const ELEM_WEIGHT: usize = 16;

// ---------------------------------------------------------------------------
// 解析入口
// ---------------------------------------------------------------------------

/// 数据是否以 AIRB magic 开头。
pub fn looks_like_airb(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && bytes[..4] == AIRB_MAGIC
}

/// 数据是否像一个 JSON 对象（跳过 UTF-8 BOM 与空白）。
pub fn looks_like_air_json(bytes: &[u8]) -> bool {
    let mut rest = bytes;
    if rest.starts_with(&[0xEF, 0xBB, 0xBF]) {
        rest = &rest[3..];
    }
    rest.iter()
        .find(|b| !b.is_ascii_whitespace())
        .map(|b| *b == b'{')
        .unwrap_or(false)
}

/// 按内容（而不是扩展名）判定格式并解析：先看 magic，再看 JSON 首字符。
///
/// 之所以不看扩展名：`.air.json` 的扩展名是 `json`、`.air.bin` 是 `bin`，
/// 靠名字分派既不可靠也容易被改名绕过。
pub fn parse_bytes(bytes: &[u8]) -> Result<AirDoc, AirLoadError> {
    if bytes.is_empty() {
        return Err(AirLoadError::Empty);
    }
    if looks_like_airb(bytes) {
        parse_airb(bytes)
    } else if looks_like_air_json(bytes) {
        parse_json_doc(bytes)
    } else {
        Err(AirLoadError::UnknownFormat)
    }
}

/// 解析 `.air.json` 文本（严格：头 + 几何校验）。
pub fn parse_json_doc(bytes: &[u8]) -> Result<AirDoc, AirLoadError> {
    let mut doc = decode_json_doc(bytes)?;
    check_header(&doc)?;
    validate_doc(&mut doc)?;
    Ok(doc)
}

/// 宽容解码 `.air.json`：只反序列化，不跑头/几何校验（给阅读器等诊断工具用）。
pub fn decode_json_doc(bytes: &[u8]) -> Result<AirDoc, AirLoadError> {
    if bytes.is_empty() {
        return Err(AirLoadError::Empty);
    }
    serde_json::from_slice(bytes).map_err(|err| AirLoadError::MetaJson(format!("{err}")))
}

/// 解析 `.air.bin`（AIRB v1，严格：容器 + 头 + 几何校验）。
pub fn parse_airb(bytes: &[u8]) -> Result<AirDoc, AirLoadError> {
    let mut doc = decode_airb(bytes)?;
    check_header(&doc)?;
    validate_doc(&mut doc)?;
    Ok(doc)
}

/// 宽容解码 `.air.bin`（AIRB v1）：
/// magic + version + meta_len + blob_len 头，随后是 meta JSON 与平铺几何块。
/// 只校验容器与 span 边界，不跑头/几何校验。
pub fn decode_airb(bytes: &[u8]) -> Result<AirDoc, AirLoadError> {
    if bytes.is_empty() {
        return Err(AirLoadError::Empty);
    }
    if bytes.len() < AIRB_HEADER_LEN {
        return Err(AirLoadError::Truncated {
            needed: AIRB_HEADER_LEN,
            available: bytes.len(),
        });
    }
    if bytes[..4] != AIRB_MAGIC {
        let mut found = [0u8; 4];
        found.copy_from_slice(&bytes[..4]);
        return Err(AirLoadError::BadMagic { found });
    }

    let version = u32::from_le_bytes(read4(bytes, 4));
    if version != AIRB_VERSION {
        return Err(AirLoadError::UnsupportedVersion {
            kind: "AIRB 容器",
            found: version,
            supported: AIRB_VERSION,
        });
    }
    let meta_len = u32::from_le_bytes(read4(bytes, 8)) as usize;
    let blob_len = u64::from_le_bytes(read8(bytes, 12));

    let meta_end = AIRB_HEADER_LEN
        .checked_add(meta_len)
        .ok_or(AirLoadError::Truncated {
            needed: usize::MAX,
            available: bytes.len(),
        })?;
    let blob_start = meta_end;
    let needed = blob_start
        .checked_add(usize::try_from(blob_len).unwrap_or(usize::MAX))
        .ok_or(AirLoadError::Truncated {
            needed: usize::MAX,
            available: bytes.len(),
        })?;
    if needed > bytes.len() {
        return Err(AirLoadError::Truncated {
            needed,
            available: bytes.len(),
        });
    }

    let mut meta: AirbMeta = serde_json::from_slice(&bytes[AIRB_HEADER_LEN..meta_end])
        .map_err(|err| AirLoadError::MetaJson(format!("{err}")))?;

    if meta.format != AIRB_FORMAT_TAG {
        return Err(AirLoadError::Invalid(format!(
            "AIRB meta 的 format 应为 \"airb\"，实际 \"{}\"",
            meta.format
        )));
    }
    if meta.airb_version != AIRB_VERSION {
        return Err(AirLoadError::UnsupportedVersion {
            kind: "AIRB meta",
            found: meta.airb_version,
            supported: AIRB_VERSION,
        });
    }
    if meta.blob_bytes != blob_len {
        return Err(AirLoadError::BlobLengthMismatch {
            header: blob_len,
            meta: meta.blob_bytes,
        });
    }
    if meta.meshes.len() != meta.air.meshes.len() {
        return Err(AirLoadError::SpanCountMismatch {
            spans: meta.meshes.len(),
            meshes: meta.air.meshes.len(),
        });
    }

    let blob = &bytes[blob_start..needed];
    for (mesh_index, spans) in meta.meshes.iter().enumerate() {
        let mesh = &mut meta.air.meshes[mesh_index];
        fill_f32x3(
            blob,
            mesh_index,
            "positions",
            spans.positions,
            ELEM_POSITION,
            &mut mesh.positions,
        )?;
        fill_f32x3(
            blob,
            mesh_index,
            "normals",
            spans.normals,
            ELEM_NORMAL,
            &mut mesh.normals,
        )?;
        fill_f32x2(blob, mesh_index, "uvs", spans.uvs, &mut mesh.uvs)?;
        fill_u32(
            blob,
            mesh_index,
            "indices",
            spans.indices,
            &mut mesh.indices,
        )?;
        fill_u16x4(blob, mesh_index, "joints", spans.joints, &mut mesh.joints)?;
        fill_f32x4(
            blob,
            mesh_index,
            "weights",
            spans.weights,
            &mut mesh.weights,
        )?;
    }

    Ok(meta.air)
}

fn read4(bytes: &[u8], at: usize) -> [u8; 4] {
    let mut out = [0u8; 4];
    out.copy_from_slice(&bytes[at..at + 4]);
    out
}
fn read8(bytes: &[u8], at: usize) -> [u8; 8] {
    let mut out = [0u8; 8];
    out.copy_from_slice(&bytes[at..at + 8]);
    out
}

/// 取 blob 内一段连续字节；越界时报出「本段需要读到第几字节」，便于定位截断点。
fn section<'a>(
    blob: &'a [u8],
    mesh: usize,
    name: &'static str,
    span: Span,
    elem_size: usize,
) -> Result<&'a [u8], AirLoadError> {
    if span.count == 0 {
        return Ok(&[]);
    }
    let start = span.offset as usize;
    let len =
        (span.count as usize)
            .checked_mul(elem_size)
            .ok_or(AirLoadError::SpanOutOfBounds {
                mesh,
                section: name,
                needed: usize::MAX,
                blob_len: blob.len(),
            })?;
    let end = start
        .checked_add(len)
        .ok_or(AirLoadError::SpanOutOfBounds {
            mesh,
            section: name,
            needed: usize::MAX,
            blob_len: blob.len(),
        })?;
    if end > blob.len() {
        return Err(AirLoadError::SpanOutOfBounds {
            mesh,
            section: name,
            needed: end,
            blob_len: blob.len(),
        });
    }
    Ok(&blob[start..end])
}

fn fill_f32x3(
    blob: &[u8],
    mesh: usize,
    name: &'static str,
    span: Span,
    elem_size: usize,
    out: &mut Vec<[f32; 3]>,
) -> Result<(), AirLoadError> {
    debug_assert_eq!(elem_size, ELEM_POSITION, "vec3 的磁盘宽度必须是 12 字节");
    let bytes = section(blob, mesh, name, span, elem_size)?;
    out.clear();
    out.reserve(bytes.len() / ELEM_POSITION);
    for chunk in bytes.chunks_exact(ELEM_POSITION) {
        out.push([
            f32::from_le_bytes(read4(chunk, 0)),
            f32::from_le_bytes(read4(chunk, 4)),
            f32::from_le_bytes(read4(chunk, 8)),
        ]);
    }
    Ok(())
}

fn fill_f32x2(
    blob: &[u8],
    mesh: usize,
    name: &'static str,
    span: Span,
    out: &mut Vec<[f32; 2]>,
) -> Result<(), AirLoadError> {
    let bytes = section(blob, mesh, name, span, ELEM_UV)?;
    out.clear();
    out.reserve(bytes.len() / ELEM_UV);
    for chunk in bytes.chunks_exact(ELEM_UV) {
        out.push([
            f32::from_le_bytes(read4(chunk, 0)),
            f32::from_le_bytes(read4(chunk, 4)),
        ]);
    }
    Ok(())
}

fn fill_f32x4(
    blob: &[u8],
    mesh: usize,
    name: &'static str,
    span: Span,
    out: &mut Vec<[f32; 4]>,
) -> Result<(), AirLoadError> {
    let bytes = section(blob, mesh, name, span, ELEM_WEIGHT)?;
    out.clear();
    out.reserve(bytes.len() / ELEM_WEIGHT);
    for chunk in bytes.chunks_exact(ELEM_WEIGHT) {
        out.push([
            f32::from_le_bytes(read4(chunk, 0)),
            f32::from_le_bytes(read4(chunk, 4)),
            f32::from_le_bytes(read4(chunk, 8)),
            f32::from_le_bytes(read4(chunk, 12)),
        ]);
    }
    Ok(())
}

fn fill_u32(
    blob: &[u8],
    mesh: usize,
    name: &'static str,
    span: Span,
    out: &mut Vec<u32>,
) -> Result<(), AirLoadError> {
    let bytes = section(blob, mesh, name, span, ELEM_INDEX)?;
    out.clear();
    out.reserve(bytes.len() / ELEM_INDEX);
    for chunk in bytes.chunks_exact(ELEM_INDEX) {
        out.push(u32::from_le_bytes(read4(chunk, 0)));
    }
    Ok(())
}

fn fill_u16x4(
    blob: &[u8],
    mesh: usize,
    name: &'static str,
    span: Span,
    out: &mut Vec<[u16; 4]>,
) -> Result<(), AirLoadError> {
    let bytes = section(blob, mesh, name, span, ELEM_JOINT)?;
    out.clear();
    out.reserve(bytes.len() / ELEM_JOINT);
    for chunk in bytes.chunks_exact(ELEM_JOINT) {
        let mut slot = [0u16; 4];
        for (k, item) in slot.iter_mut().enumerate() {
            *item = u16::from_le_bytes([chunk[k * 2], chunk[k * 2 + 1]]);
        }
        out.push(slot);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 校验
// ---------------------------------------------------------------------------

/// 头部与版本校验：`format` / `air_version` 不符一律拒绝。
pub fn check_header(doc: &AirDoc) -> Result<(), AirLoadError> {
    if doc.format != AIR_FORMAT_TAG {
        return Err(AirLoadError::Invalid(format!(
            "AIR 的 format 应为 \"air\"，实际 \"{}\"",
            doc.format
        )));
    }
    if doc.air_version == 0 || doc.air_version > AIR_VERSION {
        return Err(AirLoadError::UnsupportedVersion {
            kind: "AIR",
            found: doc.air_version,
            supported: AIR_VERSION,
        });
    }
    Ok(())
}

/// 几何与引用一致性校验：宁可拒绝，也不把坏数据塞给渲染链。
pub fn validate_doc(doc: &mut AirDoc) -> Result<(), AirLoadError> {
    for (mi, mesh) in doc.meshes.iter().enumerate() {
        let vcount = mesh.positions.len();
        if !mesh.normals.is_empty() && mesh.normals.len() != vcount {
            return Err(AirLoadError::Invalid(format!(
                "mesh #{mi} `{}` 的 normals 有 {} 个，positions 有 {vcount} 个（必须等长）",
                mesh.name,
                mesh.normals.len()
            )));
        }
        if !mesh.uvs.is_empty() && mesh.uvs.len() != vcount {
            return Err(AirLoadError::Invalid(format!(
                "mesh #{mi} `{}` 的 uvs 有 {} 个，positions 有 {vcount} 个（必须为空或等长）",
                mesh.name,
                mesh.uvs.len()
            )));
        }
        if mesh.indices.len() % 3 != 0 {
            return Err(AirLoadError::Invalid(format!(
                "mesh #{mi} `{}` 的索引数 {} 不是 3 的倍数（文件可能被截断）",
                mesh.name,
                mesh.indices.len()
            )));
        }
        if let Some(max) = mesh.indices.iter().copied().max() {
            if max as usize >= vcount {
                return Err(AirLoadError::Invalid(format!(
                    "mesh #{mi} `{}` 索引越界：最大索引 {max} ≥ 顶点数 {vcount}",
                    mesh.name
                )));
            }
        }
        if !mesh.joints.is_empty() && mesh.joints.len() != vcount {
            return Err(AirLoadError::Invalid(format!(
                "mesh #{mi} `{}` 的 joints 有 {} 个，positions 有 {vcount} 个（必须等长）",
                mesh.name,
                mesh.joints.len()
            )));
        }
        if !mesh.weights.is_empty() && mesh.weights.len() != mesh.joints.len() {
            return Err(AirLoadError::Invalid(format!(
                "mesh #{mi} `{}` 的 weights 有 {} 个，joints 有 {} 个（必须等长）",
                mesh.name,
                mesh.weights.len(),
                mesh.joints.len()
            )));
        }

        let triangles = (mesh.indices.len() / 3) as u32;
        for (pi, part) in mesh.material_parts.iter().enumerate() {
            if let Some(material) = part.material {
                if material as usize >= doc.materials.len() {
                    return Err(AirLoadError::Invalid(format!(
                        "mesh #{mi} `{}` 的分区 #{pi} 引用材质 {material}，但只有 {} 个材质",
                        mesh.name,
                        doc.materials.len()
                    )));
                }
            }
            let end = part.triangle_offset.saturating_add(part.triangle_count);
            if end > triangles {
                return Err(AirLoadError::Invalid(format!(
                    "mesh #{mi} `{}` 的分区 #{pi} 覆盖三角形 {}..{end}，超过总数 {triangles}",
                    mesh.name, part.triangle_offset
                )));
            }
        }

        if let Some(skin) = mesh.skin {
            let Some(bind) = doc.skins.get(skin as usize) else {
                return Err(AirLoadError::Invalid(format!(
                    "mesh #{mi} `{}` 引用骨骼表 {skin}，但只有 {} 个骨骼表",
                    mesh.name,
                    doc.skins.len()
                )));
            };
            let slots = bind.joints.len();
            if !mesh.joints.is_empty() {
                for (vi, slot) in mesh.joints.iter().enumerate() {
                    for joint in slot {
                        if *joint as usize >= slots {
                            return Err(AirLoadError::Invalid(format!(
                                "mesh #{mi} `{}` 顶点 {vi} 的关节槽位 {joint} 超过骨骼表 {skin} 的关节数 {slots}",
                                mesh.name
                            )));
                        }
                    }
                }
            }
        }
    }

    for (ti, texture) in doc.textures.iter().enumerate() {
        if texture.index != ti as u32 {
            return Err(AirLoadError::Invalid(format!(
                "贴图表第 {ti} 项的 index 是 {}（必须等于自身下标）",
                texture.index
            )));
        }
    }

    for (mi, material) in doc.materials.iter().enumerate() {
        if let Some(texture) = material.base_color_texture {
            if texture as usize >= doc.textures.len() {
                return Err(AirLoadError::Invalid(format!(
                    "材质 #{mi} `{}` 引用贴图 {texture}，但只有 {} 张贴图",
                    material.name,
                    doc.textures.len()
                )));
            }
        }
    }

    for (si, skin) in doc.skins.iter().enumerate() {
        if skin.joints.len() != skin.inverse_bind_matrices.len() {
            return Err(AirLoadError::Invalid(format!(
                "骨骼表 #{si} `{}` 的关节数 {} 与逆绑定矩阵数 {} 不一致",
                skin.name,
                skin.joints.len(),
                skin.inverse_bind_matrices.len()
            )));
        }
        for joint in &skin.joints {
            if *joint as usize >= doc.nodes.len() {
                return Err(AirLoadError::Invalid(format!(
                    "骨骼表 #{si} `{}` 引用节点 {joint}，但只有 {} 个节点",
                    skin.name,
                    doc.nodes.len()
                )));
            }
        }
    }

    for (ai, anim) in doc.animations.iter().enumerate() {
        if !anim.duration.is_finite() || anim.duration < 0.0 {
            return Err(AirLoadError::Invalid(format!(
                "动画 #{ai} `{}` 的时长 {} 非法",
                anim.name, anim.duration
            )));
        }
        for (ti, track) in anim.tracks.iter().enumerate() {
            if track.node as usize >= doc.nodes.len() {
                return Err(AirLoadError::Invalid(format!(
                    "动画 #{ai} `{}` 的轨道 #{ti} 引用节点 {}，但只有 {} 个节点",
                    anim.name,
                    track.node,
                    doc.nodes.len()
                )));
            }
            if track.times.len() != track.values.len() {
                return Err(AirLoadError::Invalid(format!(
                    "动画 #{ai} `{}` 的轨道 #{ti} 时间点数 {} 与值数 {} 不一致",
                    anim.name,
                    track.times.len(),
                    track.values.len()
                )));
            }
            if !matches!(
                track.property.as_str(),
                "translation" | "rotation" | "scale"
            ) {
                return Err(AirLoadError::Invalid(format!(
                    "动画 #{ai} `{}` 的轨道 #{ti} 属性 \"{}\" 不受支持（只认 translation / rotation / scale）",
                    anim.name, track.property
                )));
            }
        }
    }
    Ok(())
}
