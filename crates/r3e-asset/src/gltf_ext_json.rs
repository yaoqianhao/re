//! 原始 glTF JSON 文档：给「gltf crate 表达不了」的扩展用。
//!
//! `gltf` 1.4 的强类型模型会把不认识的扩展整段跳过、把 `componentType: 5130`
//! 读成 `Checked::Invalid`（`accessor.data_type()` 一调就 panic），
//! `KHR_interactivity` / `KHR_physics_rigid_bodies` / `KHR_implicit_shapes` 更是连
//! 类型都没有。这些数据只能从**原始 JSON** 取。
//!
//! 这里刻意只做一件事：把 `.gltf` / `.glb` 的文档 JSON 取出来。解析仍交给各扩展
//! 自己的模块，避免这个文件变成「又一个 glTF 解析器」。
//!
//! GLB 的块布局（规范 §Binary glTF Layout）：12 字节头（magic/version/length）+
//! 若干块（u32 长度、u32 类型、数据）；类型 `0x4E4F534A`（"JSON"）是文档块，
//! 按规范**必须**是第一个块。这里不信任声明长度，按实际字节数夹一遍，
//! 截断的下载文件只会得到 `None`，不会把越界当成数据。

use std::path::Path;

use serde_json::Value;

const GLB_MAGIC: &[u8; 4] = b"glTF";
const CHUNK_JSON: u32 = 0x4E4F_534A;

/// 读一个 glTF / GLB 文件的文档 JSON。读不到或格式不对返回 `None`。
pub(crate) fn load(path: &Path) -> Option<Value> {
    let bytes = std::fs::read(path).ok()?;
    parse(&bytes)
}

/// 从字节解析文档 JSON（`.gltf` 直接解析；`.glb` 取 JSON 块）。
pub(crate) fn parse(bytes: &[u8]) -> Option<Value> {
    if bytes.len() >= 12 && &bytes[..4] == GLB_MAGIC {
        let mut off = 12usize;
        while off + 8 <= bytes.len() {
            let len = u32::from_le_bytes(bytes[off..off + 4].try_into().ok()?) as usize;
            let kind = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().ok()?);
            let start = off + 8;
            let end = start.checked_add(len)?.min(bytes.len());
            if kind == CHUNK_JSON {
                // 文档块按规范用空格补齐到 4 字节；serde 容忍尾部空白，不用裁。
                return serde_json::from_slice(&bytes[start..end]).ok();
            }
            off = start + len;
        }
        return None;
    }
    serde_json::from_slice(bytes).ok()
}

/// 取顶层 `extensions[<name>]`。
pub(crate) fn root_extension<'a>(doc: &'a Value, name: &str) -> Option<&'a Value> {
    doc.get("extensions")?.get(name)
}

/// 顶层数组（缺省按空数组处理）。
pub(crate) fn array<'a>(doc: &'a Value, key: &str) -> &'a [Value] {
    doc.get(key)
        .and_then(|v| v.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[])
}

/// 取对象里的 `f32`（JSON number → f32），缺省给 `default`。
pub(crate) fn f32_or(obj: &Value, key: &str, default: f32) -> f32 {
    obj.get(key)
        .and_then(|v| v.as_f64())
        .map(|v| v as f32)
        .unwrap_or(default)
}

/// 取对象里的 `f64`（JSON number），缺省给 `default`。
pub(crate) fn f64_or(obj: &Value, key: &str, default: f64) -> f64 {
    obj.get(key).and_then(|v| v.as_f64()).unwrap_or(default)
}

/// 取 `number[3]`，长度不符给 `default`。
pub(crate) fn vec3_or(obj: &Value, key: &str, default: [f32; 3]) -> [f32; 3] {
    obj.get(key)
        .and_then(|v| v.as_array())
        .filter(|a| a.len() == 3)
        .map(|a| {
            let mut out = default;
            for (i, v) in a.iter().enumerate() {
                out[i] = v.as_f64().unwrap_or(default[i] as f64) as f32;
            }
            out
        })
        .unwrap_or(default)
}

/// 取 `number[4]`，长度不符给 `default`。
pub(crate) fn vec4_or(obj: &Value, key: &str, default: [f32; 4]) -> [f32; 4] {
    obj.get(key)
        .and_then(|v| v.as_array())
        .filter(|a| a.len() == 4)
        .map(|a| {
            let mut out = default;
            for (i, v) in a.iter().enumerate() {
                out[i] = v.as_f64().unwrap_or(default[i] as f64) as f32;
            }
            out
        })
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_gltf() {
        let doc = parse(br#"{"asset":{"version":"2.0"}}"#).unwrap();
        assert_eq!(doc["asset"]["version"], "2.0");
    }

    #[test]
    fn parses_glb_json_chunk() {
        let json = br#"{"asset":{"version":"2.0"}}"#;
        let mut glb = Vec::new();
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&0u32.to_le_bytes());
        glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
        glb.extend_from_slice(&CHUNK_JSON.to_le_bytes());
        glb.extend_from_slice(json);
        let doc = parse(&glb).unwrap();
        assert_eq!(doc["asset"]["version"], "2.0");
    }

    #[test]
    fn truncated_glb_returns_none() {
        let mut glb = Vec::new();
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&10_000u32.to_le_bytes());
        glb.extend_from_slice(&400u32.to_le_bytes());
        glb.extend_from_slice(&CHUNK_JSON.to_le_bytes());
        glb.extend_from_slice(br#"{"asset""#);
        assert!(parse(&glb).is_none());
    }

    #[test]
    fn vec3_defaults_on_wrong_length() {
        let v = serde_json::json!({ "a": [1, 2] });
        assert_eq!(vec3_or(&v, "a", [7.0; 3]), [7.0; 3]);
        let v = serde_json::json!({ "a": [1, 2, 3] });
        assert_eq!(vec3_or(&v, "a", [7.0; 3]), [1.0, 2.0, 3.0]);
    }
}
