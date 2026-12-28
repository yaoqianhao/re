//! AIR 资产阅读解析（`.air.bin` / `.air.json`）：只读、离线，不依赖 `r3e-asset`/`r3e-runtime`。
//!
//! * AIRB v1：20 字节头（`AIRB` + version u32 + meta_len u32 + blob_len u64）+ JSON 元数据 + 二进制 blob；
//! * AIR JSON：顶层即 AIR 文档；
//! * 几何数组在 AIRB meta 里是 `{offset,count}` span（真实数据在 blob），JSON 里是数组，二者都做兼容；
//! * 通知兼容 `animations[].notifies[]`（asset3d / anim-editor）与顶层 `notifies[]`。

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

use crate::model::{
    AirAnimationSummary, AirMaterialSummary, AirMeshSummary, AirMotionSummary, AirNodeSummary,
    AirNotifySummary, AirSkinSummary, AirSourceSummary, AirStatsSummary, AirSummary,
    AirTextureSummary, AirUnitsSummary, Diagnostic,
};
use crate::scene_model::{bool_field, f32_field, str_field};

const AIRB_HEADER_LEN: usize = 20;
const AIRB_VERSION: u32 = 1;

/// 是否为 AIR 输入路径（按文件名后缀判断，供 CLI/GUI 分派）。
pub fn is_air_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".air.bin") || lower.ends_with(".air.json")
}

#[allow(clippy::result_large_err)]
fn load_air(path: &Path, display: &str) -> Result<(Value, ParsedMeta), Diagnostic> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => {
            return Err(Diagnostic::error(
                "input.io",
                display,
                format!("读取 AIR {} 失败：{err}", path.display()),
            ));
        }
    };
    if bytes.is_empty() {
        return Err(Diagnostic::error(
            "air.empty",
            display,
            "AIR 数据为空（0 字节）",
        ));
    }
    if bytes.starts_with(b"AIRB") {
        if bytes.len() < AIRB_HEADER_LEN {
            return Err(Diagnostic::error(
                "air.truncated",
                display,
                format!(
                    "AIRB 头被截断：需要 {AIRB_HEADER_LEN} 字节，实际只有 {} 字节",
                    bytes.len()
                ),
            ));
        }
        let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        if version != AIRB_VERSION {
            return Err(Diagnostic::error(
                "air.version",
                display,
                format!("AIRB 版本不支持：文件声明 v{version}，本解析器只支持 v{AIRB_VERSION}"),
            ));
        }
        let meta_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        let blob_len = u64::from_le_bytes([
            bytes[12], bytes[13], bytes[14], bytes[15], bytes[16], bytes[17], bytes[18], bytes[19],
        ]);
        let end = AIRB_HEADER_LEN.saturating_add(meta_len);
        if bytes.len() < end {
            return Err(Diagnostic::error(
                "air.truncated",
                display,
                format!(
                    "AIRB 元数据被截断：需要读到第 {end} 字节，实际只有 {} 字节",
                    bytes.len()
                ),
            ));
        }
        let meta: Value = match serde_json::from_slice(&bytes[AIRB_HEADER_LEN..end]) {
            Ok(value) => value,
            Err(err) => {
                return Err(Diagnostic::error(
                    "air.meta_json",
                    display,
                    format!("AIRB 元数据 JSON 解析失败：{err}"),
                ));
            }
        };
        let actual_blob = (bytes.len() - end) as u64;
        return Ok((
            meta,
            ParsedMeta::Airb {
                file_bytes: bytes.len() as u64,
                header_version: version,
                declared_blob: blob_len,
                actual_blob,
            },
        ));
    }
    let text = String::from_utf8_lossy(&bytes);
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if !trimmed.starts_with('{') {
        return Err(Diagnostic::error(
            "air.format",
            display,
            "既不是 AIRB（magic 不符）也不是 AIR JSON（首个非空字符不是 `{`）",
        ));
    }
    let value: Value = match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(value) => value,
        Err(err) => {
            return Err(Diagnostic::error(
                "air.meta_json",
                display,
                format!("AIR JSON 解析失败：{err}"),
            ));
        }
    };
    Ok((
        value,
        ParsedMeta::Json {
            file_bytes: bytes.len() as u64,
        },
    ))
}

enum ParsedMeta {
    Airb {
        file_bytes: u64,
        header_version: u32,
        declared_blob: u64,
        actual_blob: u64,
    },
    Json {
        file_bytes: u64,
    },
}

impl ParsedMeta {
    fn format(&self) -> &'static str {
        match self {
            Self::Airb { .. } => "AIRB",
            Self::Json { .. } => "AIR JSON",
        }
    }

    fn file_bytes(&self) -> u64 {
        match self {
            Self::Airb { file_bytes, .. } | Self::Json { file_bytes } => *file_bytes,
        }
    }
}

/// 解读 AIR 文件；返回（摘要，诊断）。读取/解析失败时摘要为 `None`。
pub fn analyze_air(air_path: &Path, display: &str) -> (Option<AirSummary>, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let (root, meta) = match load_air(air_path, display) {
        Ok(pair) => pair,
        Err(diag) => {
            diags.push(diag);
            return (None, diags);
        }
    };

    let (doc, spans): (&Value, Option<&Vec<Value>>) = match &meta {
        ParsedMeta::Airb {
            header_version,
            declared_blob,
            actual_blob,
            ..
        } => {
            if declared_blob != actual_blob {
                diags.push(Diagnostic::error(
                    "air.blob_mismatch",
                    display,
                    format!("AIRB 头声明 blob 长度 {declared_blob} 与实际 {actual_blob} 不一致"),
                ));
            }
            let Some(air) = root.get("air") else {
                diags.push(Diagnostic::error(
                    "air.meta_json",
                    display,
                    "AIRB 元数据缺少 `air` 字段",
                ));
                return (None, diags);
            };
            if let Some(meta_blob) = root.get("blob_bytes").and_then(Value::as_u64) {
                if meta_blob != *declared_blob {
                    diags.push(Diagnostic::warn(
                        "air.blob_mismatch",
                        display,
                        format!("AIRB 元数据 blob_bytes={meta_blob} 与头部 {declared_blob} 不一致"),
                    ));
                }
            }
            if let Some(found) = root.get("airb_version").and_then(Value::as_u64) {
                if found != *header_version as u64 {
                    diags.push(Diagnostic::warn(
                        "air.version",
                        display,
                        format!("AIRB 元数据 airb_version={found} 与头部 v{header_version} 不一致"),
                    ));
                }
            }
            let spans = root.get("meshes").and_then(Value::as_array);
            (air, spans)
        }
        ParsedMeta::Json { .. } => (&root, None),
    };

    if let Some(format) = str_field(doc, "format") {
        if format != "air" {
            diags.push(Diagnostic::warn(
                "air.format",
                display,
                format!("AIR 文档 format 字段为 {format:?}（期望 \"air\"）"),
            ));
        }
    }
    let air_version = doc
        .get("air_version")
        .and_then(Value::as_u64)
        .map(|v| v as u32);
    if air_version.is_none() {
        diags.push(Diagnostic::error(
            "air.missing_field",
            display,
            "AIR 文档缺少 air_version",
        ));
    }

    let animations = parse_animations(doc, display, &mut diags);
    let nodes = parse_nodes(doc);
    let meshes = parse_meshes(doc, spans, display, &mut diags);
    let materials = parse_materials(doc);
    let textures = parse_textures(doc);
    let skins = parse_skins(doc);
    let motions = parse_motions(doc);

    let mut names = BTreeSet::new();
    let mut notify_total = 0usize;
    for anim in &animations {
        notify_total += anim.notifies.len();
        for notify in &anim.notifies {
            if !notify.name.is_empty() {
                names.insert(notify.name.clone());
            }
        }
    }
    let mut top_dup_seen = BTreeSet::new();
    if let Some(top) = doc.get("notifies").and_then(Value::as_array) {
        for notify in top {
            let clip = str_field(notify, "clip").unwrap_or_default();
            let name = str_field(notify, "name").unwrap_or_default();
            let time = f32_field(notify, "time").unwrap_or(0.0);
            let key = (
                clip.to_ascii_lowercase(),
                (time * 1000.0).round() as i64,
                name.clone(),
            );
            let nested_dup = animations.iter().any(|anim| {
                anim.name.eq_ignore_ascii_case(&clip)
                    && anim
                        .notifies
                        .iter()
                        .any(|n| n.name == name && (n.time - time).abs() < 1e-4)
            });
            if nested_dup || !top_dup_seen.insert(key) {
                continue;
            }
            notify_total += 1;
            if !name.is_empty() {
                names.insert(name);
            }
        }
    }

    let stats_field = doc.get("stats");
    let stats = AirStatsSummary {
        nodes: nodes.len(),
        meshes: meshes.len(),
        vertices: meshes.iter().map(|m| m.vertices).sum(),
        triangles: meshes.iter().map(|m| m.triangles).sum(),
        materials: materials.len(),
        textures: textures.len(),
        skins: skins.len(),
        joints: skins.iter().map(|s| s.joints).sum(),
        animations: animations.len(),
        motions: motions.len(),
        notifies: notify_total,
        morph_sets: array_len(doc, "morph_sets"),
        soft_chains: array_len(doc, "soft_chains"),
        colliders: array_len(doc, "colliders"),
        geometry_bytes: stats_field
            .and_then(|s| s.get("geometry_bytes"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
    };

    let issues: Vec<String> = doc
        .get("issues")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    for issue in &issues {
        diags.push(Diagnostic::warn("air.issue", display, issue.clone()));
    }

    let summary = AirSummary {
        path: display.to_owned(),
        format: meta.format().to_owned(),
        file_bytes: meta.file_bytes(),
        version: match &meta {
            ParsedMeta::Airb { header_version, .. } => Some(*header_version),
            ParsedMeta::Json { .. } => None,
        },
        air_version,
        generator: str_field(doc, "generator"),
        source: doc.get("source").map(|s| AirSourceSummary {
            path: str_field(s, "path").unwrap_or_default(),
            container: str_field(s, "container").unwrap_or_default(),
            bytes: s.get("bytes").and_then(Value::as_u64).unwrap_or(0),
        }),
        units: doc.get("units").map(|u| AirUnitsSummary {
            meters_per_unit: f32_field(u, "meters_per_unit").unwrap_or(1.0),
            up_axis: str_field(u, "up_axis").unwrap_or_default(),
            front_axis: str_field(u, "front_axis").unwrap_or_default(),
            right_axis: str_field(u, "right_axis").unwrap_or_default(),
            uv_origin: str_field(u, "uv_origin").unwrap_or_default(),
            winding: str_field(u, "winding").unwrap_or_default(),
        }),
        blob_bytes: match &meta {
            ParsedMeta::Airb { actual_blob, .. } => Some(*actual_blob),
            ParsedMeta::Json { .. } => None,
        },
        stats,
        nodes,
        meshes,
        materials,
        textures,
        skins,
        animations,
        motions,
        notify_total,
        notify_names: names.into_iter().collect(),
        issues,
    };
    (Some(summary), diags)
}

/// 轻量读取 AIR 内的 notify 事件（供场景资产摘要复用）：返回（条数，事件名去重排序）。
pub(crate) fn read_air_notifies(path: &Path) -> Option<(usize, Vec<String>)> {
    let display = path.file_name()?.to_str()?;
    let (root, meta) = load_air(path, display).ok()?;
    let doc = match meta {
        ParsedMeta::Airb { .. } => root.get("air")?,
        ParsedMeta::Json { .. } => &root,
    };
    let mut names = BTreeSet::new();
    let mut count = 0usize;
    if let Some(animations) = doc.get("animations").and_then(Value::as_array) {
        for anim in animations {
            if let Some(notifies) = anim.get("notifies").and_then(Value::as_array) {
                count += notifies.len();
                for notify in notifies {
                    if let Some(name) = str_field(notify, "name") {
                        names.insert(name);
                    }
                }
            }
        }
    }
    if let Some(notifies) = doc.get("notifies").and_then(Value::as_array) {
        count += notifies.len();
        for notify in notifies {
            if let Some(name) = str_field(notify, "name") {
                names.insert(name);
            }
        }
    }
    Some((count, names.into_iter().collect()))
}

fn parse_animations(
    doc: &Value,
    display: &str,
    diags: &mut Vec<Diagnostic>,
) -> Vec<AirAnimationSummary> {
    let mut out = Vec::new();
    let Some(items) = doc.get("animations").and_then(Value::as_array) else {
        return out;
    };
    let mut seen = BTreeSet::new();
    for item in items {
        let name = str_field(item, "name").unwrap_or_default();
        if !name.is_empty() && !seen.insert(name.clone()) {
            diags.push(Diagnostic::warn(
                "air.animation.duplicate",
                display,
                format!("动画名重复：{name}"),
            ));
        }
        let duration = f32_field(item, "duration").unwrap_or(0.0);
        let tracks = item
            .get("tracks")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let mut notifies = Vec::new();
        if let Some(list) = item.get("notifies").and_then(Value::as_array) {
            for notify in list {
                let notify_name = str_field(notify, "name").unwrap_or_default();
                let time = f32_field(notify, "time").unwrap_or(0.0);
                if notify_name.is_empty() {
                    diags.push(Diagnostic::error(
                        "air.notify.empty_name",
                        display,
                        format!("动画 {name} 存在空 notify 名称"),
                    ));
                }
                if !time.is_finite() || time < -1e-3 || time > duration + 1e-3 {
                    diags.push(Diagnostic::error(
                        "air.notify.out_of_range",
                        display,
                        format!(
                            "动画 {name} 的 notify {notify_name} 时间 {time:.4}s 超出片段时长 {duration:.4}s"
                        ),
                    ));
                }
                let payload = match notify.get("payload") {
                    Some(Value::Null) | None => None,
                    Some(Value::String(text)) => Some(text.clone()),
                    Some(other) => Some(other.to_string()),
                };
                notifies.push(AirNotifySummary {
                    time,
                    end_time: f32_field(notify, "end_time"),
                    name: notify_name,
                    category: str_field(notify, "category").unwrap_or_default(),
                    payload,
                    once_per_loop: bool_field(notify, "once_per_loop").unwrap_or(false),
                });
            }
        }
        out.push(AirAnimationSummary {
            name,
            duration,
            tracks,
            notifies,
        });
    }
    out
}

fn parse_nodes(doc: &Value) -> Vec<AirNodeSummary> {
    doc.get("nodes")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|n| AirNodeSummary {
                    index: n.get("index").and_then(Value::as_u64).unwrap_or(0) as u32,
                    name: str_field(n, "name").unwrap_or_default(),
                    path: str_field(n, "path").unwrap_or_default(),
                    parent: n.get("parent").and_then(Value::as_u64).map(|v| v as u32),
                    mesh: n.get("mesh").and_then(Value::as_u64).map(|v| v as u32),
                    skin: n.get("skin").and_then(Value::as_u64).map(|v| v as u32),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_meshes(
    doc: &Value,
    spans: Option<&Vec<Value>>,
    display: &str,
    diags: &mut Vec<Diagnostic>,
) -> Vec<AirMeshSummary> {
    let mut out = Vec::new();
    let Some(items) = doc.get("meshes").and_then(Value::as_array) else {
        return out;
    };
    if let Some(spans) = spans {
        if spans.len() != items.len() {
            diags.push(Diagnostic::warn(
                "air.span_mismatch",
                display,
                format!(
                    "AIRB meta.meshes 数量 {} 与 air.meshes 数量 {} 不一致",
                    spans.len(),
                    items.len()
                ),
            ));
        }
    }
    for (idx, item) in items.iter().enumerate() {
        let span = spans.and_then(|list| list.get(idx));
        let span_count = |key: &str| -> Option<usize> {
            span.and_then(|s| s.get(key))
                .and_then(|v| v.get("count"))
                .and_then(Value::as_u64)
                .map(|v| v as usize)
        };
        let vertices = span_count("positions")
            .or_else(|| {
                item.get("positions")
                    .and_then(Value::as_array)
                    .map(Vec::len)
            })
            .or_else(|| {
                item.get("source_vertex_count")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize)
            })
            .unwrap_or(0);
        let triangles = span_count("indices")
            .or_else(|| item.get("indices").and_then(Value::as_array).map(Vec::len))
            .map(|n| n / 3)
            .or_else(|| {
                item.get("source_triangle_count")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize)
            })
            .unwrap_or(0);
        out.push(AirMeshSummary {
            name: str_field(item, "name").unwrap_or_default(),
            node: str_field(item, "node").unwrap_or_default(),
            vertices,
            triangles,
            material_parts: item
                .get("material_parts")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0),
            aabb_min: vec3_field(item, "aabb_min").unwrap_or([0.0; 3]),
            aabb_max: vec3_field(item, "aabb_max").unwrap_or([0.0; 3]),
        });
    }
    out
}

fn parse_materials(doc: &Value) -> Vec<AirMaterialSummary> {
    doc.get("materials")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|m| {
                    let base = m.get("base_color").and_then(Value::as_array);
                    AirMaterialSummary {
                        name: str_field(m, "name").unwrap_or_default(),
                        base_color: [
                            base.and_then(|a| a.first())
                                .and_then(Value::as_f64)
                                .unwrap_or(1.0) as f32,
                            base.and_then(|a| a.get(1))
                                .and_then(Value::as_f64)
                                .unwrap_or(1.0) as f32,
                            base.and_then(|a| a.get(2))
                                .and_then(Value::as_f64)
                                .unwrap_or(1.0) as f32,
                            base.and_then(|a| a.get(3))
                                .and_then(Value::as_f64)
                                .unwrap_or(1.0) as f32,
                        ],
                        metallic: f32_field(m, "metallic").unwrap_or(0.0),
                        roughness: f32_field(m, "roughness").unwrap_or(0.5),
                        base_color_texture: m
                            .get("base_color_texture")
                            .and_then(Value::as_u64)
                            .map(|v| v as u32),
                        double_sided: bool_field(m, "double_sided").unwrap_or(false),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_textures(doc: &Value) -> Vec<AirTextureSummary> {
    doc.get("textures")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|t| AirTextureSummary {
                    name: str_field(t, "name").unwrap_or_default(),
                    slot: str_field(t, "slot").unwrap_or_default(),
                    mime_type: str_field(t, "mime_type").unwrap_or_default(),
                    width: t.get("width").and_then(Value::as_u64).map(|v| v as u32),
                    height: t.get("height").and_then(Value::as_u64).map(|v| v as u32),
                    bytes: t.get("bytes").and_then(Value::as_u64).unwrap_or(0),
                    embedded: bool_field(t, "embedded").unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_skins(doc: &Value) -> Vec<AirSkinSummary> {
    doc.get("skins")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|s| AirSkinSummary {
                    name: str_field(s, "name").unwrap_or_default(),
                    joints: s
                        .get("joints")
                        .and_then(Value::as_array)
                        .map(Vec::len)
                        .unwrap_or(0),
                    inverse_bind_matrices: s
                        .get("inverse_bind_matrices")
                        .and_then(Value::as_array)
                        .map(Vec::len)
                        .unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_motions(doc: &Value) -> Vec<AirMotionSummary> {
    doc.get("motions")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|m| AirMotionSummary {
                    clip: str_field(m, "clip").unwrap_or_default(),
                    space: str_field(m, "space").unwrap_or_default(),
                    unit: str_field(m, "unit").unwrap_or_default(),
                    duration: f32_field(m, "duration").unwrap_or(0.0),
                    samples: m
                        .get("samples")
                        .and_then(Value::as_array)
                        .map(Vec::len)
                        .unwrap_or(0),
                    total: f32_field(m, "total"),
                    max_speed: f32_field(m, "max_speed"),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn vec3_field(value: &Value, key: &str) -> Option<[f32; 3]> {
    let arr = value.get(key)?.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    Some([
        arr[0].as_f64()? as f32,
        arr[1].as_f64()? as f32,
        arr[2].as_f64()? as f32,
    ])
}

fn array_len(value: &Value, key: &str) -> usize {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0)
}
