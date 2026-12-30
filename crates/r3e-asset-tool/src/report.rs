//! asset3d 面板的只读投影：把 `AssetEntry` 折成概览 / 材质 / 贴图 / 动画 / 骨架 / 问题六块数据。
//!
//! 与 `asset3d/src/ui.rs` 的 `aiide.view/1` 同口径，但直接是 Rust 结构，供 egui 面板消费，
//! 并可由「导出报告」落成 JSON。

use std::path::Path;

use r3e_asset::AssetEntry;
use serde_json::{json, Value};

/// 概览统计。
pub fn overview(entry: &AssetEntry, path: &Path, bytes: u64) -> Value {
    let (skinned, joints) = entry.skin_stats();
    json!({
        "path": path.display().to_string(),
        "container": path.extension().and_then(|ext| ext.to_str()).unwrap_or("?"),
        "bytes": bytes,
        "meshes": entry.meshes.len(),
        "vertices": entry.vertex_total(),
        "triangles": entry.triangle_total(),
        "materials": entry.materials.len(),
        "textures": entry.textures.len(),
        "nodes": entry.nodes.len(),
        "animations": entry.animations.len(),
        "skinned_meshes": skinned,
        "joints": joints,
        "colliders": entry.colliders.len(),
        "soft_chains": entry.soft_chains.len(),
    })
}

/// 材质表（每行一条）。
pub fn materials(entry: &AssetEntry) -> Vec<Value> {
    entry
        .materials
        .iter()
        .map(|material| {
            let mut textures = Vec::new();
            if let Some(index) = material.base_color_texture {
                textures.push(format!("base#{index}"));
            }
            if let Some(index) = material.normal_texture {
                textures.push(format!("normal#{index}"));
            }
            if let Some(index) = material.roughness_texture {
                textures.push(format!("rough#{index}"));
            }
            if let Some(index) = material.occlusion_texture {
                textures.push(format!("ao#{index}"));
            }
            json!({
                "index": material.index,
                "name": material.name,
                "base_color": material.base_color,
                "metallic": material.metallic,
                "roughness": material.roughness,
                "emissive": material.emissive_factor,
                "double_sided": material.double_sided,
                "alpha_blend": material.alpha_blend,
                "unlit": material.unlit,
                "textures": textures,
            })
        })
        .collect()
}

/// 贴图表（每行一条）。
pub fn textures(entry: &AssetEntry) -> Vec<Value> {
    entry
        .textures
        .iter()
        .map(|texture| {
            json!({
                "index": texture.index,
                "filename": texture.filename,
                "slot": texture.slot,
                "embedded": texture.embedded,
                "has_file": texture.has_file,
                "bytes": texture.content_bytes,
                "uv_set": texture.uv_set,
            })
        })
        .collect()
}

/// 动画表（每行一条）。
pub fn animations(entry: &AssetEntry) -> Vec<Value> {
    entry
        .animations
        .iter()
        .map(|clip| {
            json!({
                "name": clip.name,
                "duration": clip.duration,
                "tracks": clip.tracks.len(),
            })
        })
        .collect()
}

/// 骨架摘要。
pub fn rig(entry: &AssetEntry) -> Value {
    let (skinned, joints) = entry.skin_stats();
    json!({
        "skins": entry.skins.len(),
        "skinned_meshes": skinned,
        "joints": joints,
        "morph_targets": entry
            .meshes
            .iter()
            .map(|mesh| mesh.morph.targets.len())
            .sum::<usize>(),
    })
}

/// 问题清单：复用引擎资产审计（`audit_entry`），面板与报告共用。
pub fn problems(entry: &AssetEntry) -> Vec<String> {
    r3e_asset::audit_entry(entry)
}

/// 一份可落盘的完整 JSON 报告。
pub fn build_report(entry: &AssetEntry, path: &Path, bytes: u64) -> Value {
    json!({
        "overview": overview(entry, path, bytes),
        "materials": materials(entry),
        "textures": textures(entry),
        "animations": animations(entry),
        "rig": rig(entry),
        "problems": problems(entry),
    })
}

/// 概览文本（`--smoke` 命令行 / 状态栏用）。
pub fn summary_text(entry: &AssetEntry, path: &Path) -> String {
    format!(
        "{}: {} 网格 / {} 顶点 / {} 三角面 / {} 材质 / {} 贴图 / {} 动画 / {} 节点",
        path.display(),
        entry.meshes.len(),
        entry.vertex_total(),
        entry.triangle_total(),
        entry.materials.len(),
        entry.textures.len(),
        entry.animations.len(),
        entry.nodes.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_box_imports_and_reports() {
        let model = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../glTF-Sample-Assets/Models/Box/glTF-Binary/Box.glb");
        if !model.is_file() {
            return; // 外部样例仓不在时跳过（CI 可能未带 glTF-Sample-Assets）。
        }
        let entry = r3e_asset::ImporterRegistry::with_builtin()
            .import(&model)
            .expect("import Box.glb");
        assert!(!entry.meshes.is_empty());
        let report = build_report(&entry, &model, 0);
        assert!(report["overview"]["vertices"].as_u64().unwrap_or(0) > 0);
        assert!(summary_text(&entry, &model).contains("Box.glb"));
    }
}
