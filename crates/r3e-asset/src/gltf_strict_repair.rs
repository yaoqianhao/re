//! 阶段 A/D：严格校验失败的"可修复"预处理。
//!
//! gltf-json 1.4 不接受两类合法扩展，需要在字节层面修复后走无校验解析：
//!   - A: KHR_animation_pointer 的 target 用 extensions.pointer 取代 node/path
//!   - D: EXT_texture_webp 的 image 放在扩展里，标准 texture.source 缺失
//!
//! 支持文本 glTF 与 GLB（修复 JSON chunk 后重组，同步 header/chunk 长度）。

use serde_json::Value;

/// 对资产 JSON 施加修复 f；返回 Some(新字节) 表示有改动。
fn map_json(bytes: &[u8], f: impl FnOnce(&mut Value) -> usize) -> Result<Option<Vec<u8>>, String> {
    // GLB：header(12) + JSON chunk + BIN chunk；只改第一个 JSON chunk。
    if bytes.len() >= 20 && &bytes[0..4] == b"glTF" {
        let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let json_type = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
        let end = 20usize.saturating_add(json_len).min(bytes.len());
        if json_type != 0x4E4F534A || end < 20 {
            return Ok(None);
        }
        let mut root = serde_json::from_slice::<Value>(&bytes[20..end])
            .map_err(|e| format!("解析 GLB JSON chunk 失败: {e}"))?;
        if f(&mut root) == 0 {
            return Ok(None);
        }
        let fixed =
            serde_json::to_vec(&root).map_err(|e| format!("序列化修复后的 glTF 失败: {e}"))?;
        let pad = (4 - fixed.len() % 4) % 4;
        let chunk_len = fixed.len() + pad;
        let total = 12usize + chunk_len + (bytes.len() - end);
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&bytes[0..8]);
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(chunk_len as u32).to_le_bytes());
        out.extend_from_slice(&json_type.to_le_bytes());
        out.extend_from_slice(&fixed);
        out.extend(std::iter::repeat(b' ').take(pad));
        out.extend_from_slice(&bytes[end..]);
        return Ok(Some(out));
    }
    // 文本 glTF
    let mut root =
        serde_json::from_slice::<Value>(bytes).map_err(|e| format!("解析 glTF JSON 失败: {e}"))?;
    if f(&mut root) == 0 {
        return Ok(None);
    }
    serde_json::to_vec(&root)
        .map(Some)
        .map_err(|e| format!("序列化修复后的 glTF 失败: {e}"))
}

/// 剔除 KHR_animation_pointer 通道。本引擎不实现材质/可见性动画，
/// 且 gltf-json 的 Target.node 必需 + Property 仅四值，无法反序列化。
fn repair_pointer_targets(root: &mut Value) -> usize {
    let Some(animations) = root.get_mut("animations").and_then(|v| v.as_array_mut()) else {
        return 0;
    };
    let mut removed = 0usize;
    for anim in animations.iter_mut() {
        let Some(channels) = anim.get_mut("channels").and_then(|v| v.as_array_mut()) else {
            continue;
        };
        channels.retain(|channel| {
            let target = channel.get("target");
            let is_pointer = target
                .and_then(|t| t.get("path"))
                .and_then(|v| v.as_str())
                .map(|s| s == "pointer")
                .unwrap_or(false);
            let has_ext = target
                .and_then(|t| t.get("extensions"))
                .and_then(|v| v.get("KHR_animation_pointer"))
                .and_then(|v| v.get("pointer"))
                .is_some();
            let drop = is_pointer || has_ext;
            if drop {
                removed += 1;
            }
            !drop
        });
    }
    if removed > 0 {
        log::info!("glTF: 剔除 {removed} 个 KHR_animation_pointer 通道（本引擎不支持该动画类型）");
    }
    removed
}

/// 把 EXT_texture_webp 的 source 提升为标准 texture.source。
/// image.mimeType 已是 image/webp，image::load_from_memory 会自动识别解码。
fn repair_webp_sources(root: &mut Value) -> usize {
    let Some(textures) = root.get_mut("textures").and_then(|v| v.as_array_mut()) else {
        return 0;
    };
    let mut fixed = 0usize;
    for tex in textures.iter_mut() {
        if tex.get("source").is_some() {
            continue; // 已有标准 source，不动
        }
        let webp_source = tex
            .get("extensions")
            .and_then(|e| e.get("EXT_texture_webp"))
            .and_then(|w| w.get("source"))
            .and_then(|s| s.as_u64());
        if let (Some(src), Some(obj)) = (webp_source, tex.as_object_mut()) {
            obj.insert("source".into(), Value::Number(src.into()));
            fixed += 1;
        }
    }
    if fixed > 0 {
        log::info!("glTF: 提升 {fixed} 个 EXT_texture_webp source 为标准 texture.source");
    }
    fixed
}

/// 严格校验失败后的回退加载：按错误类型施加对应修复，再无校验解析。
pub(crate) fn load_after_strict_failure(
    path: &std::path::Path,
    strict_err: &str,
) -> Result<gltf::Gltf, String> {
    let recoverable = strict_err.contains("Unsupported extension")
        || strict_err.contains("missing field `node`")
        || strict_err.contains("Missing data");
    if !recoverable {
        return Err(format!("glTF 解析失败: {strict_err}"));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("读取 glTF 文件失败: {e}"))?;
    let bytes = if strict_err.contains("missing field `node`") {
        map_json(&bytes, repair_pointer_targets)?.unwrap_or(bytes)
    } else if strict_err.contains("EXT_texture_webp") || strict_err.contains("image/webp") {
        map_json(&bytes, repair_webp_sources)?.unwrap_or(bytes)
    } else {
        bytes
    };
    log::warn!("glTF: 严格校验失败（可回退），跳过校验并手动解析: {strict_err}");
    gltf::Gltf::from_slice_without_validation(&bytes)
        .map_err(|e| format!("glTF 解析失败（无校验回退）: {e}"))
}
