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

/// 让 KHR_animation_pointer 通道可被 gltf-json 反序列化。
///
/// gltf-json 的 `Target.node` 必需、`Property` 仅四值，"pointer" 通道无法解析。
/// 这里给这类通道补 `node:0 / path:"translation"` 占位，**保留扩展字段**——
/// 导入器靠 `target.extension_value("KHR_animation_pointer")` 识别真实意图，
/// 从 sampler 的 accessor 直接读 RGBA 关键帧（见 gltf_anim::import_color_tracks）。
fn repair_pointer_targets(root: &mut Value) -> usize {
    let Some(animations) = root.get_mut("animations").and_then(|v| v.as_array_mut()) else {
        return 0;
    };
    let mut repaired = 0usize;
    for anim in animations.iter_mut() {
        let Some(channels) = anim.get_mut("channels").and_then(|v| v.as_array_mut()) else {
            continue;
        };
        for channel in channels.iter_mut() {
            let Some(target) = channel.get_mut("target").and_then(|v| v.as_object_mut()) else {
                continue;
            };
            let is_pointer = target
                .get("path")
                .and_then(|v| v.as_str())
                .map(|s| s == "pointer")
                .unwrap_or(false);
            let has_ext = target
                .get("extensions")
                .and_then(|v| v.get("KHR_animation_pointer"))
                .and_then(|v| v.get("pointer"))
                .is_some();
            if !is_pointer && !has_ext {
                continue;
            }
            // 取出 pointer 字符串，编码进 extras（gltf runtime 可从 Channel::extras 读）。
            let pointer = target
                .get("extensions")
                .and_then(|v| v.get("KHR_animation_pointer"))
                .and_then(|v| v.get("pointer"))
                .and_then(|v| v.as_str())
                .unwrap_or("/materials/0/pbrMetallicRoughness/baseColorFactor")
                .to_string();
            // 占位字段：path 改成合法四值之一，node 补 0；扩展保留（未认识不报错）。
            target.insert("path".into(), Value::String("translation".into()));
            if !target.contains_key("node") {
                target.insert("node".into(), Value::from(0u64));
            }
            // extras 写提示，导入器据此走颜色轨道解析而非 TRS。
            let extras = channel
                .as_object_mut()
                .unwrap()
                .entry("extras")
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            if let Some(obj) = extras.as_object_mut() {
                obj.insert("_r3e_color_pointer".into(), Value::String(pointer));
            }
            repaired += 1;
        }
    }
    if repaired > 0 {
        log::info!(
            "glTF: 保留 {repaired} 个 KHR_animation_pointer 通道（改为占位 TRS，扩展字段保留）"
        );
    }
    repaired
}

/// 把「只放在扩展里」的贴图 source 提升为标准 `texture.source`。
///
/// 两种合法写法会让 gltf-json 严格校验报 `textures[N].source: Missing data`：
/// - `EXT_texture_webp`：`image.mimeType` 已是 `image/webp`，`image` crate 直接解码；
/// - `KHR_texture_basisu`：KTX2 码流本仓还解不了，但提升之后 `texture.source()`
///   能正常返回，走 `decode_image` 失败返回 `None`（**贴图缺失**），
///   而不是 `Texture::source` 内部 `Option::unwrap` 崩掉整个进程。
///
/// 不提升的后果是确定的：`gltf-1.4.1/src/texture.rs:177` panic，任何带 KTX2
/// 贴图的资产都能让引擎直接死。
fn repair_texture_sources(root: &mut Value) -> usize {
    /// 扩展名 → 该扩展里放 source 的字段名（目前两种扩展同名）。
    const EXT_SOURCE_KEYS: [&str; 2] = ["EXT_texture_webp", "KHR_texture_basisu"];
    let Some(textures) = root.get_mut("textures").and_then(|v| v.as_array_mut()) else {
        return 0;
    };
    let mut fixed = 0usize;
    for tex in textures.iter_mut() {
        if tex.get("source").is_some() {
            continue; // 已有标准 source，不动
        }
        let promoted = EXT_SOURCE_KEYS.iter().find_map(|ext| {
            tex.get("extensions")
                .and_then(|e| e.get(*ext))
                .and_then(|w| w.get("source"))
                .and_then(|s| s.as_u64())
        });
        if let (Some(src), Some(obj)) = (promoted, tex.as_object_mut()) {
            obj.insert("source".into(), Value::Number(src.into()));
            fixed += 1;
        }
    }
    if fixed > 0 {
        log::info!("glTF: 提升 {fixed} 个扩展贴图 source 为标准 texture.source");
    }
    fixed
}

/// 把 JSON 对象里的 `null` 成员递归删掉（数组元素里的 null 不删，避免下标错位）。
///
/// 部分导出器会把可选集合写成 `"animations": null`、`"extensions": null`，而
/// glTF 规范用「字段缺省」表达可选集合，gltf-json 收到 `null` 会报
/// `invalid type: null, expected a sequence/map`。删除 null 成员等价于缺省，
/// 不改变任何有效数据。
fn repair_null_fields(root: &mut Value) -> usize {
    match root {
        Value::Object(map) => {
            let null_keys: Vec<String> = map
                .iter()
                .filter(|(_, value)| value.is_null())
                .map(|(key, _)| key.clone())
                .collect();
            let mut repaired = null_keys.len();
            for key in null_keys {
                map.remove(&key);
            }
            for value in map.values_mut() {
                repaired += repair_null_fields(value);
            }
            repaired
        }
        Value::Array(items) => items.iter_mut().map(repair_null_fields).sum(),
        _ => 0,
    }
}

/// 严格校验失败后的回退加载：按错误类型施加对应修复，再无校验解析。
pub(crate) fn load_after_strict_failure(
    path: &std::path::Path,
    strict_err: &str,
) -> Result<gltf::Gltf, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读取 glTF 文件失败: {e}"))?;
    open_after_strict_failure(bytes, path, strict_err)
}

/// 同上，但字节已经捧在手里。
///
/// **为什么需要这一版**：meshopt 展开出来的 glTF 只存在于内存里（fallback 缓冲是解压
/// 结果，带 `r3e-meshopt:<下标>` 虚拟 uri，不落盘），没法交给按路径读取的版本；
/// 而它同样可能撞 `extensionsRequired` 白名单（`KHR_mesh_quantization` 本仓支持、
/// gltf-json 没登记），所以必须复用同一套修复流程，不能另起一条捷径。
pub(crate) fn open_after_strict_failure(
    mut bytes: Vec<u8>,
    path: &std::path::Path,
    strict_err: &str,
) -> Result<gltf::Gltf, String> {
    let recoverable = strict_err.contains("Unsupported extension")
        || strict_err.contains("missing field `node`")
        // B8：`KHR_gaussian_splatting:ROTATION` 这类**带前缀的扩展属性语义**在
        // gltf-json 的 `Semantic` 枚举里没有对应值，`Semantic::checked` 判成
        // `Checked::Invalid`，严格校验于是报
        // `attributes["<invalid semantic name>"]: Invalid value`。
        // 这不是数据坏了，而是「crate 不认识这个名字」—— 本仓正是要自己读它们
        // （见 `gltf_splat`），所以按可回退处理。
        // 判据收得尽量窄：只认这一句，别的 `Invalid value`（真正的坏数据）照旧拒绝。
        || strict_err.contains("invalid semantic name")
        || strict_err.contains("Missing data")
        // 导出器把可选集合写成 null（如顶层 `"animations": null`）时 gltf-json 报
        // `invalid type: null, expected a sequence/map`；字段缺省即语义等价。
        || strict_err.contains("invalid type: null")
        || strict_err.contains("invalid value: null");
    if !recoverable {
        return Err(format!("glTF 解析失败: {strict_err}"));
    }
    // 两次修复互相独立、都幂等：先补 animation pointer 的占位 target，
    // 再（无论哪种错误类型）尝试把扩展里的贴图 source 提升为标准字段。
    // 后者必须在「Unsupported extension / Missing data」两类下都跑 ——
    // 不跑就是 `Texture::source` 的 unwrap panic。
    if strict_err.contains("missing field `node`") {
        if let Some(fixed) = map_json(&bytes, repair_pointer_targets)? {
            bytes = fixed;
        }
    }
    if let Some(fixed) = map_json(&bytes, repair_texture_sources)? {
        bytes = fixed;
    }
    if let Some(fixed) = map_json(&bytes, repair_null_fields)? {
        bytes = fixed;
    }
    log::warn!(
        "glTF: {} 严格校验失败（可回退），跳过校验并手动解析: {strict_err}",
        path.display()
    );
    gltf::Gltf::from_slice_without_validation(&bytes)
        .map_err(|e| format!("glTF 解析失败（无校验回退）: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn null_collections_are_removed_recursively() {
        let mut root: Value = serde_json::from_slice(
            br#"{"asset":{"version":"2.0"},"animations":null,"materials":[{"name":"m","extensions":null}]}"#,
        )
        .unwrap();
        assert_eq!(repair_null_fields(&mut root), 2);
        assert!(root.get("animations").is_none());
        assert_eq!(root["materials"].as_array().unwrap().len(), 1);
        assert!(root["materials"][0].get("extensions").is_none());
    }

    #[test]
    fn null_type_error_falls_back_and_loads() {
        let bytes = br#"{"asset":{"version":"2.0"},"animations":null}"#.to_vec();
        let gltf = open_after_strict_failure(
            bytes,
            Path::new("null_animations.gltf"),
            "invalid type: null, expected a sequence",
        )
        .expect("null 集合应走可回退修复");
        assert!(gltf.document.animations().next().is_none());
    }
}
