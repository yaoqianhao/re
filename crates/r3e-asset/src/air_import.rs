//! AIR / AIRB 读取层：把插件落盘的中间格式读回 `AssetEntry`。
//!
//! # 权威定义
//!
//! 格式不由引擎定义，而由 ai-ide 的 `asset3d` 插件定义：
//!
//! * `D:\ai_ide\plugins\asset3d\src\air.rs` —— AIR v1（`.air.json`）；
//! * `D:\ai_ide\plugins\asset3d\src\air_bin.rs` —— AIRB 容器 v1（`.air.bin`）。
//!
//! 本模块**只读**，字段逐条镜像那两份结构。`tests/fixtures/air/` 里放的是插件真实
//! 导出的样本，`air_json_real_fixture` / `airb_real_fixture` 两个用例把两边口径锁在
//! 一起：插件字段一旦改名或增删，测试立刻红，不会出现「插件悄悄改了、引擎还在读旧布局」。
//!
//! # 校验口径
//!
//! * magic（`AIRB`）、`format`（`air` / `airb`）、`air_version`、`airb_version`
//!   全部硬校验，不认识就报错，绝不「猜着读」；
//! * 必填字段缺失交给 `serde` 报 `missing field`，统一转成
//!   [`AirLoadError::MetaJson`]；**只有插件自己也标了 `default` 的诊断性字段**
//!   （`issues` / `mime_type` / 可选引用）才允许缺省；
//! * 几何不变量（数组长度一致、索引不越界、材质分区不越界、骨骼槽位合法）
//!   在解析完成后统一校验，失败即 [`AirLoadError::Invalid`]。
//!
//! # 与既有导入器的关系
//!
//! 输出同样是 `AssetEntry`，渲染 / 物理 / 脚本拿到的结构与 `.fbx` / `.glb` 完全一致
//! （顶点已是世界空间、右手系 +Y up、UV 左上原点、CCW），因此不需要任何格式分支。

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use r3e_core::anim::{AnimClip, AnimKey, AnimTrack};
use r3e_core::mesh::TextureImage;
use r3e_core::skin::{SkinData, SkinJoint};
use r3e_core::{AssetId, Mat4, Quat, Vec3};

use crate::importer::AssetImporter;
use crate::{
    decode_image_bytes, AssetEntry, AssetError, AssetMeta, GarmentGroup, MaterialInfo,
    MaterialPart, MeshAsset, NodeAsset, PhysicsCollider, SoftChain, TextureInfo,
};

// ---------------------------------------------------------------------------
// 格式常量（与插件 `air.rs` / `air_bin.rs` 逐字对应）
// ---------------------------------------------------------------------------

/// AIR JSON 的 `format` 标记。
pub const AIR_FORMAT_TAG: &str = "air";
/// AIR 结构版本（插件 `air::AIR_VERSION`）。
pub const AIR_VERSION: u32 = 2;
/// AIRB 的 `format` 标记（meta 内的双保险）。
pub const AIRB_FORMAT_TAG: &str = "airb";
/// AIRB 容器 magic（插件 `air_bin::MAGIC`）。
pub const AIRB_MAGIC: [u8; 4] = *b"AIRB";
/// AIRB 容器版本（插件 `air_bin::VERSION`）。
pub const AIRB_VERSION: u32 = 1;
/// AIRB 头部长度：magic(4) + version(4) + meta_len(4) + blob_len(8)。
pub const AIRB_HEADER_LEN: usize = 20;

// 数据结构定义拆到 air_types.rs，pub use 保持调用方路径不变。
#[path = "air_types.rs"]
mod air_types;
pub use air_types::*;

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

/// 解析 `.air.json` 文本。
pub fn parse_json_doc(bytes: &[u8]) -> Result<AirDoc, AirLoadError> {
    if bytes.is_empty() {
        return Err(AirLoadError::Empty);
    }
    let doc: AirDoc =
        serde_json::from_slice(bytes).map_err(|err| AirLoadError::MetaJson(format!("{err}")))?;
    check_header(&doc)?;
    validate_doc(&doc)?;
    Ok(doc)
}

/// 解析 `.air.bin`（AIRB v1）：
/// magic + version + meta_len + blob_len 头，随后是 meta JSON 与平铺几何块。
pub fn parse_airb(bytes: &[u8]) -> Result<AirDoc, AirLoadError> {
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

    check_header(&meta.air)?;
    validate_doc(&meta.air)?;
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
pub fn validate_doc(doc: &AirDoc) -> Result<(), AirLoadError> {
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

// ---------------------------------------------------------------------------
// 转换：AIR → AssetEntry
// ---------------------------------------------------------------------------

/// 把已解析的 AIR 文档转成引擎的 [`AssetEntry`]。`base_dir` 用于外部贴图
/// （`data_base64` 缺失且 `source_path` 是相对路径）的回查找，`None` 表示不碰文件系统。
pub fn to_asset_entry(
    doc: &AirDoc,
    id: AssetId,
    source_path: &str,
    base_dir: Option<&Path>,
) -> AssetEntry {
    let textures = convert_textures(doc, base_dir);
    let materials = convert_materials(doc, &textures);
    let meshes = convert_meshes(doc);
    let nodes = convert_nodes(doc);
    let skins = convert_skins(doc, &nodes);
    let animations = convert_animations(doc, &nodes);
    let morph_animations = convert_morph_animations(doc);
    let soft_chains = convert_soft_chains(doc);
    let colliders = convert_colliders(doc);
    let garment_groups = convert_garment_groups(doc);
    let meta = convert_meta(doc);

    if !doc.issues.is_empty() {
        for issue in &doc.issues {
            log::warn!("AIR `{source_path}` 导入期问题：{issue}");
        }
    }

    AssetEntry {
        id,
        source_path: source_path.to_string(),
        meshes,
        materials,
        textures,
        nodes,
        lights: Vec::new(),
        cameras: Vec::new(),
        material_variants: Vec::new(),
        animations,
        morph_animations,
        color_animations: Vec::new(),
        uv_animations: Vec::new(),
        visibility_animations: Vec::new(),
        intensity_animations: Vec::new(),
        soft_chains,
        colliders,
        garment_groups,
        meta,
        skins,
        extensions: crate::AssetExtensions::default(),
    }
}

fn convert_soft_chains(doc: &AirDoc) -> Vec<SoftChain> {
    doc.soft_chains
        .iter()
        .map(|chain| SoftChain {
            wearable: chain.wearable.clone(),
            group: chain.group,
            segments: chain.segments,
            bones: chain.bones.clone(),
            stiffness: chain.stiffness,
            damping: chain.damping,
            gravity: chain.gravity,
            collider_groups: chain.collider_groups.clone(),
        })
        .collect()
}

fn convert_colliders(doc: &AirDoc) -> Vec<PhysicsCollider> {
    doc.colliders
        .iter()
        .map(|collider| PhysicsCollider {
            bone: collider.bone,
            shape: collider.shape.clone(),
            radius: collider.radius,
            tail: collider.tail,
            group: collider.group.clone(),
        })
        .collect()
}

fn convert_garment_groups(doc: &AirDoc) -> Vec<GarmentGroup> {
    doc.garment_groups
        .iter()
        .map(|group| GarmentGroup {
            name: group.name.clone(),
            materials: group.materials.clone(),
            default_worn: group.default_worn,
            category: group.category.clone(),
        })
        .collect()
}

fn convert_meta(doc: &AirDoc) -> Option<AssetMeta> {
    doc.meta.as_ref().map(|meta| AssetMeta {
        generator: meta.generator.clone(),
        source_hash: meta.source_hash.clone(),
        morph_calibration: meta.morph_calibration.clone(),
        notes: meta.notes.clone(),
    })
}

fn convert_morph_animations(doc: &AirDoc) -> Vec<r3e_core::MorphClip> {
    doc.morph_animations
        .iter()
        .map(|clip| r3e_core::MorphClip {
            name: clip.name.clone(),
            duration: clip.duration,
            tracks: clip
                .tracks
                .iter()
                .map(|track| r3e_core::MorphTrack {
                    mesh: track.mesh,
                    target: track.target,
                    times: track.times.clone(),
                    weights: track.weights.clone(),
                    step: track.interpolation.eq_ignore_ascii_case("step"),
                })
                .collect(),
        })
        .collect()
}

fn convert_textures(doc: &AirDoc, base_dir: Option<&Path>) -> Vec<TextureInfo> {
    let mut out = Vec::with_capacity(doc.textures.len());
    for texture in &doc.textures {
        // 1) 随 AIR 内嵌的 base64 优先；2) 否则按 source_path 去源文件旁找。
        let embedded_bytes = texture
            .data_base64
            .as_deref()
            .and_then(|encoded| decode_base64(encoded).ok());
        let mut image: Option<Arc<TextureImage>> = embedded_bytes
            .as_deref()
            .and_then(|bytes| decode_image_bytes(bytes, Some(&texture.name)));
        if image.is_none() {
            if let (Some(dir), Some(relative)) = (base_dir, texture.source_path.as_deref()) {
                let candidate = resolve_relative(dir, relative);
                if candidate.is_file() {
                    match std::fs::read(&candidate) {
                        Ok(bytes) => {
                            image = decode_image_bytes(&bytes, Some(&texture.name));
                        }
                        Err(err) => {
                            log::debug!("AIR: 读外部贴图 `{}` 失败：{err}", candidate.display())
                        }
                    }
                }
            }
        }
        if image.is_none() {
            log::debug!(
                "AIR: 贴图 `{}` 没有可用像素（embedded={}, 携带数据={}），渲染将回退纯色",
                texture.name,
                texture.embedded,
                texture.data_base64.is_some()
            );
        }

        out.push(TextureInfo {
            index: texture.index,
            // AIR 没有 ufbx 意义上的元素 id，用贴图下标充当，跨材质去重语义不变。
            element_id: texture.index,
            slot: texture.slot.clone(),
            filename: texture.name.clone(),
            relative_filename: texture.source_path.clone().unwrap_or_default(),
            absolute_filename: texture
                .source_path
                .as_deref()
                .and_then(|relative| base_dir.map(|dir| resolve_relative(dir, relative)))
                .map(|path| path.display().to_string())
                .unwrap_or_default(),
            embedded: texture.embedded,
            content_bytes: embedded_bytes
                .as_ref()
                .map(|bytes| bytes.len())
                .unwrap_or(texture.bytes as usize),
            has_file: texture.embedded || texture.source_path.is_some(),
            uv_set: "UV0".to_string(),
            image,
        });
    }
    out
}

fn resolve_relative(dir: &Path, relative: &str) -> std::path::PathBuf {
    // `Path::join` 本就「绝对路径直接替换 base」，与原先手写的是否绝对判断等价。
    dir.join(relative.replace('\\', "/"))
}

fn convert_materials(doc: &AirDoc, textures: &[TextureInfo]) -> Vec<MaterialInfo> {
    let mut out = Vec::with_capacity(doc.materials.len());
    for material in &doc.materials {
        let mut info = MaterialInfo {
            // B3：AIR 没有逐贴图 texCoord 通道，也没有 wrapS/wrapT，两项都取缺省。
            uv_set_mask: 0,
            index: material.index,
            name: material.name.clone(),
            base_color: material.base_color,
            emissive_texture: None,
            slot_uv: [r3e_core::UvTransform::IDENTITY; r3e_core::UV_SLOT_COUNT],
            double_sided: material.double_sided,
            // AIR 不携带 alphaMode / KHR_materials_unlit，两项恒 false（零迁移）。
            alpha_blend: false,
            unlit: false,
            metallic: material.metallic,
            roughness: material.roughness,
            base_color_texture: material.base_color_texture,
            normal_texture: material.normal_texture,
            // AIR 无 glTF 标量包装器属性（装配成 1.0）。
            normal_scale: None,
            occlusion_strength: None,
            roughness_texture: material.roughness_texture,
            // AIR 的 roughness_texture 是独立粗糙度图，不按 glTF 合并图解释。
            roughness_is_packed: false,
            occlusion_texture: material.occlusion_texture,
            // 同理：AIR 没有 ORM 合并语义，AO 恒走独立图路径。
            ao_is_packed: false,
            // AIR 格式不携带 alphaMode/alphaCutoff，恒 0 保持旧资产逐像素一致。
            alpha_cutoff: 0.0,
            pbr_extras: r3e_core::scene_material::PbrExtras::default(),
            ext_transmission_texture: None,
            ext_thickness_texture: None,
            ext_anisotropy_texture: None,
            ext_clearcoat_texture: None,
            ext_specular_texture: None,
            ext_specular_color_texture: None,
            ext_sheen_color_texture: None,
            ext_sheen_roughness_texture: None,
            ext_iridescence_texture: None,
            ext_iridescence_thickness_texture: None,
            ext_diffuse_transmission_texture: None,
            ext_diffuse_transmission_color_texture: None,
            ext_retroreflection_texture: None,
            ext_scatter_strength_texture: None,
            ext_multiscatter_color_texture: None,
            ext_clearcoat_roughness_texture: None,
            ext_clearcoat_normal_texture: None,
            // `emissive_factor` / `uv_rotation` / `textures` / `wrap_modes` 取派生的
            // `Default`（零值 / 空表 / 全未声明），与此前逐项写出的常量逐位相同。
            ..Default::default()
        };
        for slot in [
            material.base_color_texture,
            material.normal_texture,
            material.roughness_texture,
            material.occlusion_texture,
        ]
        .into_iter()
        .flatten()
        {
            if let Some(texture) = textures.get(slot as usize) {
                info.textures.push(texture.clone());
            }
        }
        out.push(info);
    }
    out
}

fn convert_meshes(doc: &AirDoc) -> Vec<MeshAsset> {
    let mut out = Vec::with_capacity(doc.meshes.len());
    for (mi, mesh) in doc.meshes.iter().enumerate() {
        // 节点局部矩阵只是元数据（顶点已是世界空间，与 FBX / glTF 一致）：
        // 优先用「反向引用」（node.mesh == mi），退化为按路径匹配，再退化单位阵。
        let owner = doc
            .nodes
            .iter()
            .find(|node| node.mesh == Some(mi as u32))
            .or_else(|| doc.nodes.iter().find(|node| node.path == mesh.node));
        let node_local_matrix = owner
            .map(node_trs)
            .unwrap_or(Mat4::IDENTITY)
            .to_cols_array_2d();

        out.push(MeshAsset {
            name: mesh.name.clone(),
            node_path: mesh.node.clone(),
            positions: mesh.positions.clone(),
            normals: mesh.normals.clone(),
            uvs: mesh.uvs.clone(),
            // B3：AIR 文件格式暂无 TEXCOORD_1 / COLOR_0 通道，空数组即「没有」。
            uvs1: Vec::new(),
            colors: Vec::new(),
            indices: mesh.indices.clone(),
            primitive_mode: 4,
            instance_trs: Vec::new(),
            material_parts: mesh
                .material_parts
                .iter()
                .map(|part| MaterialPart {
                    material_index: part.material,
                    material_name: part.material_name.clone(),
                    triangle_offset: part.triangle_offset,
                    triangle_count: part.triangle_count,
                    variant_materials: Vec::new(),
                })
                .collect(),
            aabb_min: mesh.aabb_min,
            aabb_max: mesh.aabb_max,
            node_local_matrix,
            source_path: doc.source.path.clone(),
            joints: mesh.joints.clone(),
            weights: mesh.weights.clone(),
            skin: mesh.skin,
            // AIR v1 尚未定义形变目标字段：读取侧留空集，等 ai_ide 侧写出后再补。
            morph: doc
                .morph_sets
                .iter()
                .find(|set| set.mesh == mi as u32)
                .map(|set| {
                    r3e_core::morph::MorphSet::new(
                        set.targets
                            .iter()
                            .map(|target| {
                                let mut morph = r3e_core::morph::MorphTarget::new(
                                    target.name.clone(),
                                    target.positions.clone(),
                                );
                                if let Some(normals) = &target.normals {
                                    morph = morph.with_normals(normals.clone());
                                }
                                morph
                            })
                            .collect(),
                    )
                })
                .unwrap_or_default(),
            source_vertex_count: mesh.source_vertex_count as usize,
            source_face_count: mesh.source_face_count as usize,
            source_triangle_count: mesh.source_triangle_count as usize,
        });
    }
    out
}

fn convert_nodes(doc: &AirDoc) -> Vec<NodeAsset> {
    doc.nodes
        .iter()
        .map(|node| NodeAsset {
            index: node.index,
            name: node.name.clone(),
            path: node.path.clone(),
            parent: node.parent,
            position: node.position,
            rotation: node.rotation,
            scale: node.scale,
            mesh: node.mesh,
            // AIR 没有可见性概念（`AssetEntry` 的默认值），一律可见。
            visible: true,
        })
        .collect()
}

/// 节点 TRS 组合成 4x4（列主序）。
fn node_trs(node: &AirNode) -> Mat4 {
    let rotation = sanitized_quat(node.rotation);
    Mat4::from_scale_rotation_translation(
        Vec3::from(node.scale),
        rotation,
        Vec3::from(node.position),
    )
}

fn sanitized_quat(rotation: [f32; 4]) -> Quat {
    let quat = Quat::from_xyzw(rotation[0], rotation[1], rotation[2], rotation[3]);
    if quat.is_finite() && quat.length_squared() > 1e-12 {
        quat.normalize()
    } else {
        Quat::IDENTITY
    }
}

fn convert_skins(doc: &AirDoc, nodes: &[NodeAsset]) -> Vec<SkinData> {
    let mut out = Vec::with_capacity(doc.skins.len());
    for (si, skin) in doc.skins.iter().enumerate() {
        let mut joints = Vec::with_capacity(skin.joints.len());
        for (ji, node_index) in skin.joints.iter().enumerate() {
            // AIR 给的是 world → bind 的逆绑定矩阵，引擎要的是 bind 世界矩阵，
            // 两者互为逆；数值病态时退回单位阵并告警（引擎实际只用静止姿态，不影响求解）。
            // 插件里是列主序平铺的 16 个 f32，`from_cols_array` 正是这个布局。
            let inverse_bind = Mat4::from_cols_array(&skin.inverse_bind_matrices[ji]);
            let bind_world = inverse_bind.inverse();
            let bind_world = if bind_world.is_finite() {
                bind_world
            } else {
                log::warn!(
                    "AIR: 骨骼表 #{si} `{}` 的第 {ji} 个逆绑定矩阵不可逆，bind_world 退化为单位阵",
                    skin.name
                );
                Mat4::IDENTITY
            };
            joints.push(SkinJoint {
                node_index: *node_index,
                path: nodes
                    .get(*node_index as usize)
                    .map(|node| node.path.clone())
                    .unwrap_or_else(|| format!("node{node_index}")),
                bind_world,
            });
        }
        out.push(SkinData {
            name: skin.name.clone(),
            joints,
        });
    }
    out
}

fn convert_animations(doc: &AirDoc, nodes: &[NodeAsset]) -> Vec<AnimClip> {
    let mut out = Vec::with_capacity(doc.animations.len());
    for anim in &doc.animations {
        // node → (translation, rotation, scale) 三条轨道分组
        let mut grouped: BTreeMap<u32, AnimTracks> = BTreeMap::new();
        for track in &anim.tracks {
            let entry = grouped.entry(track.node).or_default();
            match track.property.as_str() {
                "translation" => entry.translation = Some(track),
                "rotation" => entry.rotation = Some(track),
                "scale" => entry.scale = Some(track),
                // validate_doc 已挡掉未知属性，这里只是防御。
                other => log::debug!("AIR: 动画轨道属性 `{other}` 已被校验阶段拒绝"),
            }
        }

        let mut tracks = Vec::with_capacity(grouped.len());
        for (node_index, group) in grouped {
            let bind = nodes.get(node_index as usize);
            let default_position = bind.map(|n| n.position).unwrap_or([0.0; 3]);
            let default_rotation = bind.map(|n| n.rotation).unwrap_or([0.0, 0.0, 0.0, 1.0]);
            let default_scale = bind.map(|n| n.scale).unwrap_or([1.0; 3]);

            // 时间轴取三条轨道的并集：任一属性缺关键帧时用绑定姿态补齐，避免抖动。
            let mut times: Vec<f32> = Vec::new();
            for track in [group.translation, group.rotation, group.scale]
                .into_iter()
                .flatten()
            {
                times.extend(track.times.iter().copied().filter(|t| t.is_finite()));
            }
            times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            times.dedup_by(|a, b| (*a - *b).abs() <= 1e-6);

            let mut keys = Vec::with_capacity(times.len());
            for time in times {
                let position = group
                    .translation
                    .and_then(|track| sample_vec3(track, time))
                    .unwrap_or(default_position);
                let rotation = group
                    .rotation
                    .and_then(|track| sample_quat(track, time))
                    .map(|q| [q.x, q.y, q.z, q.w])
                    .unwrap_or(default_rotation);
                let scale = group
                    .scale
                    .and_then(|track| sample_vec3(track, time))
                    .unwrap_or(default_scale);
                keys.push(AnimKey {
                    time,
                    position: Vec3::from(position),
                    rotation: sanitized_quat(rotation),
                    scale: Vec3::from(scale),
                });
            }

            tracks.push(AnimTrack {
                node_path: bind.map(|n| n.path.clone()).unwrap_or_default(),
                node_index,
                keys,
                step: false,
            });
        }

        out.push(AnimClip {
            name: anim.name.clone(),
            duration: anim.duration,
            tracks,
        });
    }
    out
}

#[derive(Default, Clone, Copy)]
struct AnimTracks<'a> {
    translation: Option<&'a AirTrack>,
    rotation: Option<&'a AirTrack>,
    scale: Option<&'a AirTrack>,
}

/// 定位 `time` 落在哪两个关键帧之间，返回 `(左, 右, 插值权重)`。
fn bracket(times: &[f32], time: f32) -> Option<(usize, usize, f32)> {
    if times.is_empty() {
        return None;
    }
    let last = times.len() - 1;
    if time <= times[0] {
        return Some((0, 0, 0.0));
    }
    if time >= times[last] {
        return Some((last, last, 0.0));
    }
    let mut lo = 0usize;
    let mut hi = last;
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if times[mid] <= time {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let span = times[hi] - times[lo];
    let weight = if span > 1e-6 {
        ((time - times[lo]) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some((lo, hi, weight))
}

fn sample_vec3(track: &AirTrack, time: f32) -> Option<[f32; 3]> {
    let (lo, hi, weight) = bracket(&track.times, time)?;
    let a = track.values.get(lo)?;
    let b = track.values.get(hi)?;
    Some([
        a[0] * (1.0 - weight) + b[0] * weight,
        a[1] * (1.0 - weight) + b[1] * weight,
        a[2] * (1.0 - weight) + b[2] * weight,
    ])
}

fn sample_quat(track: &AirTrack, time: f32) -> Option<Quat> {
    let (lo, hi, weight) = bracket(&track.times, time)?;
    let a = track.values.get(lo)?;
    let b = track.values.get(hi)?;
    let qa = Quat::from_xyzw(a[0], a[1], a[2], a[3]);
    let qb = Quat::from_xyzw(b[0], b[1], b[2], b[3]);
    if !qa.is_finite() || !qb.is_finite() {
        return None;
    }
    let qa = if qa.length_squared() > 1e-12 {
        qa.normalize()
    } else {
        Quat::IDENTITY
    };
    let qb = if qb.length_squared() > 1e-12 {
        qb.normalize()
    } else {
        Quat::IDENTITY
    };
    Some(qa.slerp(qb, weight))
}

// ---------------------------------------------------------------------------
// 贴图 base64
// ---------------------------------------------------------------------------

/// 标准 base64 解码（含 URL-safe 与缺省 padding 容错）。
///
/// 不引第三方 crate：AIR 的贴图块是标准 base64，这点代码足够，且避免给
/// `r3e-asset` 再加一个只为解码贴图的依赖。
pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for ch in input.bytes() {
        let value = match ch {
            b'A'..=b'Z' => ch - b'A',
            b'a'..=b'z' => ch - b'a' + 26,
            b'0'..=b'9' => ch - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b'\n' | b'\r' | b'\t' | b' ' => continue,
            other => return Err(format!("base64 出现非法字符 0x{other:02x}")),
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 导入器 / 文件入口
// ---------------------------------------------------------------------------

/// 按内容读取一份 AIR 文件（`.air.json` 或 `.air.bin`，不看扩展名）。
pub fn load_air_file(path: &Path) -> Result<AssetEntry, AssetError> {
    let display = path.display().to_string();
    let bytes = std::fs::read(path).map_err(|err| AssetError::Load {
        path: display.clone(),
        message: format!("读取失败：{err}"),
    })?;
    let doc = parse_bytes(&bytes).map_err(|err| err.into_asset_error(path))?;
    Ok(to_asset_entry(
        &doc,
        AssetId::from_path(&display),
        &display,
        path.parent(),
    ))
}

/// 从内存字节读一份 AIR（测试与插件回传场景用）。
pub fn load_air_bytes(
    bytes: &[u8],
    id: AssetId,
    source_path: &str,
    base_dir: Option<&Path>,
) -> Result<AssetEntry, AirLoadError> {
    let doc = parse_bytes(bytes)?;
    Ok(to_asset_entry(&doc, id, source_path, base_dir))
}

/// 便捷别名：`load_air_file` 的短名。
pub fn import_air(path: &Path) -> Result<AssetEntry, AssetError> {
    load_air_file(path)
}

/// AIR 导入器：让 `.air` / `.airb` 这类「已经改好名」的文件也能走
/// [`crate::ImporterRegistry`] 的统一分派。
///
/// 注意：插件默认导出的是 `.air.json` / `.air.bin`，扩展名分别是 `json` / `bin`，
/// 靠扩展名无法分派——那两个必须走 [`crate::AssetLibrary::load_air`]（按内容嗅探）。
#[derive(Debug, Default, Clone, Copy)]
pub struct AirImporter;

impl AssetImporter for AirImporter {
    fn name(&self) -> &'static str {
        "air"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["air", "airb"]
    }

    fn import(&self, path: &Path) -> Result<AssetEntry, AssetError> {
        load_air_file(path)
    }
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
#[path = "air_import_tests.rs"]
mod tests;
