//! 阶段 A：严格校验失败的"可修复"预处理。
//!
//! gltf-json 1.4 的 `animation.channel.target` 把 `node` 定为必需字段，
//! `path` 也只接受四个标准值。KHR_animation_pointer 扩展定义了新寻址方式：
//! target 用 `extensions.KHR_animation_pointer.pointer` 指向任意 JSON 路径
//! （材质参数 / 节点可见性 / 贴图变换），不带 node、path 为 "pointer"。
//! serde 反序列化报 `missing field node`；即便补 node，Checked<Property>
//! 对 "pointer" 仍是 Invalid，访问 target.property().unwrap() 会 panic。
//!
//! 这里**剔除这些 pointer 通道**，保留其余标准动画与全部几何/材质。本引擎
//! 不实现 animation_pointer（材质/可见性动画），剔除后资产可导入、静态画面
//! 正确；该动画类型属于后续能力。

use serde_json::Value;

/// 若资产含 KHR_animation_pointer 通道，剔除后返回新字节；无则 None。
/// 同时支持文本 glTF 与 GLB（修复其 JSON chunk 后原样拼回 BIN chunk）。
pub(crate) fn repair_pointer_targets(bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    if bytes.len() >= 20 && &bytes[0..4] == b"glTF" {
        let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let json_type = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
        let end = 20usize.saturating_add(json_len).min(bytes.len());
        if json_type == 0x4E4F534A && end >= 20 {
            if let Some(fixed_json) = repair_json_chunk(&bytes[20..end])? {
                let pad = (4 - fixed_json.len() % 4) % 4;
                let chunk_len = fixed_json.len() + pad;
                let mut out = Vec::with_capacity(bytes.len() + chunk_len);
                // GLB header 的 total length（offset 8）必须同步更新，
                // 否则 gltf crate 按旧长度读会报 "could not completely read the object"。
                let total_after = 12usize + chunk_len + (bytes.len() - end);
                out.extend_from_slice(&bytes[0..8]);
                out.extend_from_slice(&(total_after as u32).to_le_bytes());
                out.extend_from_slice(&(chunk_len as u32).to_le_bytes());
                out.extend_from_slice(&json_type.to_le_bytes());
                out.extend_from_slice(&fixed_json);
                out.extend(std::iter::repeat(b' ').take(pad));
                out.extend_from_slice(&bytes[end..]);
                return Ok(Some(out));
            }
        }
        return Ok(None);
    }
    repair_json_chunk(bytes)
}

/// 剔除 JSON 中的 pointer 通道；无剔除返回 None。
fn repair_json_chunk(bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let Ok(mut root) = serde_json::from_slice::<Value>(bytes) else {
        return Ok(None);
    };
    let Some(animations) = root.get_mut("animations").and_then(|v| v.as_array_mut()) else {
        return Ok(None);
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
            let has_ext_pointer = target
                .and_then(|t| t.get("extensions"))
                .and_then(|v| v.get("KHR_animation_pointer"))
                .and_then(|v| v.get("pointer"))
                .is_some();
            let drop = is_pointer || has_ext_pointer;
            if drop {
                removed += 1;
            }
            !drop
        });
    }
    if removed == 0 {
        return Ok(None);
    }
    log::info!("glTF: 剔除 {removed} 个 KHR_animation_pointer 通道（本引擎不支持该动画类型）");
    serde_json::to_vec(&root)
        .map(Some)
        .map_err(|e| format!("序列化修复后的 glTF 失败: {e}"))
}

/// 严格校验失败后的回退加载：先判断是否可恢复，必要时修复字节，再无校验解析。
/// 返回 Err(String) 直接作为资产导入错误。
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
        repair_pointer_targets(&bytes)?.unwrap_or(bytes)
    } else {
        bytes
    };
    log::warn!("glTF: 严格校验失败（可回退），跳过校验并手动解析: {strict_err}");
    gltf::Gltf::from_slice_without_validation(&bytes)
        .map_err(|e| format!("glTF 解析失败（无校验回退）: {e}"))
}
