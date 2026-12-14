//! `KHR_xmp_json_ld`（旧名 `KHR_xmp`）：XMP 元数据包。
//!
//! 这是**唯一一个与渲染完全无关**的扩展：它描述作者、许可、拍摄参数这类信息，
//! 不参与着色、不影响一个像素。样本里 `ScatteringSkull` / `TransmissionTest` /
//! `XmpMetadataRoundedCube` 三份资产带它，此前的行为是整段丢弃。
//!
//! 两份数据：
//!
//! | 数据 | 出处 | 用途 |
//! |---|---|---|
//! | 包表 | 根部 `extensions.KHR_xmp_json_ld.packets[]` | `--dump-asset` 展示、资产信息面板 |
//! | 引用表 | 节点/网格/材质/场景等元素上的 `extensions…packet` | 说明「这条元数据挂在谁身上」 |
//!
//! **摊平口径**：XMP 是 JSON-LD，属性值可以是字符串、`@set`/`@list` 集合、
//! `rdf:Alt` 多语言表。渲染与检索都用不上 RDF 结构，所以统一压成
//! 「键 → 字符串」：集合用 `; ` 连接，多语言表取第一项，`@context` / `@id`
//! 这类结构键直接跳过。原始 JSON 不保留 —— 需要原文的消费方应该自己去读文件，
//! 而不是指望这里缓存一份解析树。

use std::collections::BTreeMap;

use serde_json::Value;

/// 规范名。
pub const EXT_JSON_LD: &str = "KHR_xmp_json_ld";
/// 旧名：结构与 `KHR_xmp_json_ld` 相同（都是 `{ "packets": [...] }`），只是前缀不同。
pub const EXT_LEGACY: &str = "KHR_xmp";

/// 一包 XMP 元数据（摊平后的属性表）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XmpPacket {
    /// 属性名 → 文本值。键保留原名（含 `dc:` / `xmp:` 前缀），排序稳定。
    pub values: BTreeMap<String, String>,
}

impl XmpPacket {
    /// `dc:title`（最常见的展示字段）。没有该字段时返回 `None`。
    pub fn title(&self) -> Option<&str> {
        self.get("dc:title")
    }

    /// 按属性名取值（大小写敏感，与 XMP 一致）。
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }
}

/// 一处「元素 → 包」的引用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmpRef {
    /// 包下标（对应 [`XmpPacket`] 表）。
    pub packet: usize,
    /// 引用方路径，形如 `nodes/3` / `materials/1` / `meshes/0`。
    pub target: String,
}

/// 解析整份 glTF JSON。
///
/// 返回 `(包表, 引用表)`。越界引用与无法摊平的属性**只告警不失败**：
/// 元数据坏掉不该让整份资产导不进来。
pub(crate) fn parse(json: &Value) -> (Vec<XmpPacket>, Vec<XmpRef>) {
    let packets = read_packets(json);
    let refs = read_refs(json, packets.len());
    (packets, refs)
}

fn ext_node(v: &Value) -> Option<&Value> {
    let ext = v.get("extensions")?;
    ext.get(EXT_JSON_LD).or_else(|| ext.get(EXT_LEGACY))
}

fn read_packets(json: &Value) -> Vec<XmpPacket> {
    let Some(list) = json
        .get("extensions")
        .and_then(|e| e.get(EXT_JSON_LD).or_else(|| e.get(EXT_LEGACY)))
        .and_then(|n| n.get("packets"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    list.iter()
        .map(|packet| XmpPacket {
            values: flatten_object(packet),
        })
        .collect()
}

fn flatten_object(v: &Value) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(obj) = v.as_object() else {
        log::warn!("XMP: packet 不是对象，已跳过");
        return out;
    };
    for (key, value) in obj {
        // `@context` / `@id` 是 JSON-LD 结构键，没有展示价值。
        if key.starts_with('@') {
            continue;
        }
        match flatten_value(value) {
            Some(text) => {
                out.insert(key.clone(), text);
            }
            None => log::warn!("XMP: 属性 `{key}` 无法摊平成文本，已跳过"),
        }
    }
    out
}

/// 把一个 JSON-LD 值压成文本。
///
/// - 字符串 / 数字 / 布尔：原样（数字按 JSON 字面量，避免 `1.0` 变成 `1`）；
/// - 数组：逐项摊平后 `; ` 连接；
/// - 对象：优先 `@value`，其次 `@set` / `@list`，再其次 `rdf:_N` 的第一项
///   （`rdf:Alt` 多语言表按插入顺序取第一项）。
fn flatten_value(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().filter_map(flatten_value).collect();
            (!parts.is_empty()).then(|| parts.join("; "))
        }
        Value::Object(map) => {
            if let Some(Value::String(s)) = map.get("@value") {
                return Some(s.clone());
            }
            for key in ["@set", "@list"] {
                if let Some(inner) = map.get(key) {
                    return flatten_value(inner);
                }
            }
            // `rdf:Alt` 形如 `{"@type":"rdf:Alt","rdf:_1":{"@language":…,"@value":…}}`。
            if let Some((_, first)) = map.iter().find(|(k, _)| k.starts_with("rdf:_")) {
                return flatten_value(first);
            }
            None
        }
        Value::Null => None,
    }
}

/// 递归扫整份文档，找出所有带 `packet` 的元素。
///
/// 引用位置不只有顶层数组：官方样例把资产级元数据挂在 `asset.extensions`，
/// 网格级挂在 `meshes[0].extensions`；规范还允许 primitive 级。所以按树走，
/// 路径用 `nodes/0` / `asset` / `meshes/0/primitives/0` 这种形式。
fn read_refs(json: &Value, packet_count: usize) -> Vec<XmpRef> {
    let mut out = Vec::new();
    walk_refs(json, "", packet_count, &mut out);
    out
}

fn walk_refs(value: &Value, path: &str, packet_count: usize, out: &mut Vec<XmpRef>) {
    match value {
        Value::Object(map) => {
            // 元素自身的 `packet` 引用（`extensions` 自己的身体不参与，避免自指）。
            if !path.is_empty() {
                if let Some(packet) = ext_node(value)
                    .and_then(|n| n.get("packet"))
                    .and_then(Value::as_u64)
                {
                    let packet = packet as usize;
                    if packet >= packet_count {
                        log::warn!(
                            "XMP: {path} 引用 packet {packet}，但包表只有 {packet_count} 项，已忽略"
                        );
                    } else {
                        out.push(XmpRef {
                            packet,
                            target: path.to_string(),
                        });
                    }
                }
            }
            for (key, child) in map {
                // `extensions` 里装的是扩展体本身，不是可引用的元素。
                if key == "extensions" {
                    continue;
                }
                let child_path = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}/{key}")
                };
                walk_refs(child, &child_path, packet_count, out);
            }
        }
        Value::Array(items) => {
            for (i, child) in items.iter().enumerate() {
                let child_path = if path.is_empty() {
                    i.to_string()
                } else {
                    format!("{path}/{i}")
                };
                walk_refs(child, &child_path, packet_count, out);
            }
        }
        _ => {}
    }
}
