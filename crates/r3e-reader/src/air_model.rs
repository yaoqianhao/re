//! AIR 资产阅读解析（`.air.bin` / `.air.json`）：只读、离线。
//!
//! 容器解码与 AIR 文档模型统一走引擎 [`r3e_air`]（`inspect_bytes` 宽容检查 +
//! 强类型 [`r3e_air::AirDoc`]），本模块只负责把文档投影成阅读器摘要并产出诊断。

use std::collections::BTreeSet;
use std::path::Path;

use r3e_air::{AirClipNotify, AirLoadError, AirNotify};
use serde_json::Value;

use crate::model::{
    AirAnimationSummary, AirMaterialSummary, AirMeshSummary, AirMotionSummary, AirNodeSummary,
    AirNotifySummary, AirSkinSummary, AirSourceSummary, AirStatsSummary, AirSummary,
    AirTextureSummary, AirUnitsSummary, Diagnostic,
};

/// 是否为 AIR 输入路径（按文件名后缀判断，供 CLI/GUI 分派）。
pub fn is_air_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".air.bin") || lower.ends_with(".air.json")
}

fn map_load_error(err: AirLoadError, display: &str) -> Diagnostic {
    match err {
        AirLoadError::Empty => Diagnostic::error("air.empty", display, err.to_string()),
        AirLoadError::UnknownFormat | AirLoadError::BadMagic { .. } => {
            Diagnostic::error("air.format", display, err.to_string())
        }
        AirLoadError::UnsupportedVersion { .. } => {
            Diagnostic::error("air.version", display, err.to_string())
        }
        AirLoadError::Truncated { .. } => {
            Diagnostic::error("air.truncated", display, err.to_string())
        }
        AirLoadError::MetaJson(_) => Diagnostic::error("air.meta_json", display, err.to_string()),
        other => Diagnostic::error("air.meta_json", display, other.to_string()),
    }
}

/// 解读 AIR 文件；返回（摘要，诊断）。读取/解析失败时摘要为 `None`。
pub fn analyze_air(air_path: &Path, display: &str) -> (Option<AirSummary>, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let bytes = match std::fs::read(air_path) {
        Ok(bytes) => bytes,
        Err(err) => {
            diags.push(Diagnostic::error(
                "input.io",
                display,
                format!("读取 AIR {} 失败：{err}", air_path.display()),
            ));
            return (None, diags);
        }
    };
    let inspected = match r3e_air::inspect_bytes(&bytes) {
        Ok(inspected) => inspected,
        Err(err) => {
            diags.push(map_load_error(err, display));
            return (None, diags);
        }
    };
    let doc = &inspected.doc;
    let meta = &inspected.container;
    let mut spans = None;
    let mut header_version = None;
    let mut actual_blob = None;
    match meta {
        r3e_air::AirContainerInfo::Json { .. } => {}
        r3e_air::AirContainerInfo::Airb {
            header_version: version,
            declared_blob,
            actual_blob: actual,
            meta_blob_bytes,
            meta_airb_version,
            spans: container_spans,
            ..
        } => {
            header_version = Some(*version);
            actual_blob = Some(*actual);
            if declared_blob != actual {
                diags.push(Diagnostic::error(
                    "air.blob_mismatch",
                    display,
                    format!("AIRB 头声明 blob 长度 {declared_blob} 与实际 {actual} 不一致"),
                ));
            }
            if let Some(meta_blob) = meta_blob_bytes {
                if meta_blob != declared_blob {
                    diags.push(Diagnostic::warn(
                        "air.blob_mismatch",
                        display,
                        format!("AIRB 元数据 blob_bytes={meta_blob} 与头部 {declared_blob} 不一致"),
                    ));
                }
            }
            if let Some(found) = meta_airb_version {
                if *found != *version {
                    diags.push(Diagnostic::warn(
                        "air.version",
                        display,
                        format!("AIRB 元数据 airb_version={found} 与头部 v{version} 不一致"),
                    ));
                }
            }
            spans = Some(container_spans.clone());
        }
    }
    if doc.format != "air" {
        diags.push(Diagnostic::warn(
            "air.format",
            display,
            format!("AIR 文档 format 字段为 {:?}（期望 \"air\"）", doc.format),
        ));
    }

    let animations = summarize_animations(doc, display, &mut diags);
    let nodes: Vec<AirNodeSummary> = doc
        .nodes
        .iter()
        .map(|node| AirNodeSummary {
            index: node.index,
            name: node.name.clone(),
            path: node.path.clone(),
            parent: node.parent,
            mesh: node.mesh,
            skin: node.skin,
        })
        .collect();
    let meshes = summarize_meshes(doc, spans.as_deref(), display, &mut diags);
    let materials: Vec<AirMaterialSummary> = doc
        .materials
        .iter()
        .map(|m| AirMaterialSummary {
            name: m.name.clone(),
            base_color: m.base_color,
            metallic: m.metallic,
            roughness: m.roughness,
            base_color_texture: m.base_color_texture,
            double_sided: m.double_sided,
        })
        .collect();
    let textures: Vec<AirTextureSummary> = doc
        .textures
        .iter()
        .map(|t| AirTextureSummary {
            name: t.name.clone(),
            slot: t.slot.clone(),
            mime_type: t.mime_type.clone(),
            width: t.width,
            height: t.height,
            bytes: t.bytes,
            embedded: t.embedded,
        })
        .collect();
    let skins: Vec<AirSkinSummary> = doc
        .skins
        .iter()
        .map(|s| AirSkinSummary {
            name: s.name.clone(),
            joints: s.joints.len(),
            inverse_bind_matrices: s.inverse_bind_matrices.len(),
        })
        .collect();
    let motions: Vec<AirMotionSummary> = doc
        .motions
        .iter()
        .map(|m| AirMotionSummary {
            clip: m.clip.clone(),
            space: m.space.clone(),
            unit: m.unit.clone(),
            duration: m.duration,
            samples: m.samples.len(),
            total: m.total,
            max_speed: m.max_speed,
        })
        .collect();

    let (notify_total, notify_names) = collect_notify_stats(&animations, &doc.notifies);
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
        morph_sets: doc.morph_sets.len(),
        soft_chains: doc.soft_chains.len(),
        colliders: doc.colliders.len(),
        geometry_bytes: doc.stats.geometry_bytes,
    };
    for issue in &doc.issues {
        diags.push(Diagnostic::warn("air.issue", display, issue.clone()));
    }

    let summary = AirSummary {
        path: display.to_owned(),
        format: meta.format().to_owned(),
        file_bytes: meta.file_bytes(),
        version: header_version,
        air_version: Some(doc.air_version),
        generator: Some(doc.generator.clone()),
        source: Some(AirSourceSummary {
            path: doc.source.path.clone(),
            container: doc.source.container.clone(),
            bytes: doc.source.bytes,
        }),
        units: Some(AirUnitsSummary {
            meters_per_unit: doc.units.meters_per_unit,
            up_axis: doc.units.up_axis.clone(),
            front_axis: doc.units.front_axis.clone(),
            right_axis: doc.units.right_axis.clone(),
            uv_origin: doc.units.uv_origin.clone(),
            winding: doc.units.winding.clone(),
        }),
        blob_bytes: actual_blob,
        stats,
        nodes,
        meshes,
        materials,
        textures,
        skins,
        animations,
        motions,
        notify_total,
        notify_names,
        issues: doc.issues.clone(),
    };
    (Some(summary), diags)
}

/// 轻量读取 AIR 内的 notify 事件（供场景资产摘要复用）：返回（条数，事件名去重排序）。
pub(crate) fn read_air_notifies(path: &Path) -> Option<(usize, Vec<String>)> {
    let bytes = std::fs::read(path).ok()?;
    let inspected = r3e_air::inspect_bytes(&bytes).ok()?;
    let doc = &inspected.doc;
    let mut names = BTreeSet::new();
    let mut count = 0usize;
    for anim in &doc.animations {
        count += anim.notifies.len();
        for notify in &anim.notifies {
            if !notify.name.is_empty() {
                names.insert(notify.name.clone());
            }
        }
    }
    count += doc.notifies.len();
    for notify in &doc.notifies {
        if !notify.name.is_empty() {
            names.insert(notify.name.clone());
        }
    }
    Some((count, names.into_iter().collect()))
}

fn summarize_animations(
    doc: &r3e_air::AirDoc,
    display: &str,
    diags: &mut Vec<Diagnostic>,
) -> Vec<AirAnimationSummary> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for anim in &doc.animations {
        if !anim.name.is_empty() && !seen.insert(anim.name.clone()) {
            diags.push(Diagnostic::warn(
                "air.animation.duplicate",
                display,
                format!("动画名重复：{}", anim.name),
            ));
        }
        let mut notifies = Vec::new();
        for notify in &anim.notifies {
            push_notify_diags(&anim.name, anim.duration, notify, display, diags);
            notifies.push(AirNotifySummary {
                time: notify.time,
                end_time: notify.end_time,
                name: notify.name.clone(),
                category: notify.category.clone(),
                payload: payload_text(&notify.payload),
                once_per_loop: notify.once_per_loop,
            });
        }
        out.push(AirAnimationSummary {
            name: anim.name.clone(),
            duration: anim.duration,
            tracks: anim.tracks.len(),
            notifies,
        });
    }
    out
}

fn push_notify_diags(
    anim_name: &str,
    duration: f32,
    notify: &AirNotify,
    display: &str,
    diags: &mut Vec<Diagnostic>,
) {
    if notify.name.is_empty() {
        diags.push(Diagnostic::error(
            "air.notify.empty_name",
            display,
            format!("动画 {anim_name} 存在空 notify 名称"),
        ));
    }
    let time = notify.time;
    if !time.is_finite() || time < -1e-3 || time > duration + 1e-3 {
        diags.push(Diagnostic::error(
            "air.notify.out_of_range",
            display,
            format!(
                "动画 {anim_name} 的 notify {} 时间 {time:.4}s 超出片段时长 {duration:.4}s",
                notify.name
            ),
        ));
    }
}

fn payload_text(payload: &Value) -> Option<String> {
    match payload {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

fn collect_notify_stats(
    animations: &[AirAnimationSummary],
    top: &[AirClipNotify],
) -> (usize, Vec<String>) {
    let mut names = BTreeSet::new();
    let mut total = 0usize;
    for anim in animations {
        total += anim.notifies.len();
        for notify in &anim.notifies {
            if !notify.name.is_empty() {
                names.insert(notify.name.clone());
            }
        }
    }
    let mut top_seen = BTreeSet::new();
    for notify in top {
        let key = (
            notify.clip.to_ascii_lowercase(),
            (notify.time * 1000.0).round() as i64,
            notify.name.clone(),
        );
        let nested_dup = animations.iter().any(|anim| {
            anim.name.eq_ignore_ascii_case(&notify.clip)
                && anim
                    .notifies
                    .iter()
                    .any(|n| n.name == notify.name && (n.time - notify.time).abs() < 1e-4)
        });
        if nested_dup || !top_seen.insert(key) {
            continue;
        }
        total += 1;
        if !notify.name.is_empty() {
            names.insert(notify.name.clone());
        }
    }
    (total, names.into_iter().collect())
}

fn summarize_meshes(
    doc: &r3e_air::AirDoc,
    spans: Option<&[r3e_air::MeshSpans]>,
    display: &str,
    diags: &mut Vec<Diagnostic>,
) -> Vec<AirMeshSummary> {
    let mut out = Vec::new();
    if let Some(spans) = spans {
        if spans.len() != doc.meshes.len() {
            diags.push(Diagnostic::warn(
                "air.span_mismatch",
                display,
                format!(
                    "AIRB meta.meshes 数量 {} 与 air.meshes 数量 {} 不一致",
                    spans.len(),
                    doc.meshes.len()
                ),
            ));
        }
    }
    for (idx, mesh) in doc.meshes.iter().enumerate() {
        let span = spans.and_then(|list| list.get(idx));
        let vertices = span
            .map(|s| s.positions.count as usize)
            .or_else(|| (!mesh.positions.is_empty()).then_some(mesh.positions.len()))
            .unwrap_or(mesh.source_vertex_count as usize);
        let triangles = span
            .map(|s| s.indices.count as usize / 3)
            .or_else(|| (!mesh.indices.is_empty()).then_some(mesh.indices.len() / 3))
            .unwrap_or(mesh.source_triangle_count as usize);
        out.push(AirMeshSummary {
            name: mesh.name.clone(),
            node: mesh.node.clone(),
            vertices,
            triangles,
            material_parts: mesh.material_parts.len(),
            aabb_min: mesh.aabb_min,
            aabb_max: mesh.aabb_max,
        });
    }
    out
}
