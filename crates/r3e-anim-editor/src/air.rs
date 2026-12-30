//! AIR 导入/导出桥：封装内化的 `vendor/anim-asset`，供 GUI 与 CLI 共用。
//!
//! - 导入：`.air.bin` / `.air.json` / `.glb` → `AnimDocument` + `AssetSnapshot`
//! - 导出：`AnimDocument` + `AssetSnapshot` → `.air.bin` / `.air.json`

use std::path::{Path, PathBuf};

use anim_asset::{export_air, import_air, import_asset, AssetSnapshot, ExportedAir};
use r3e_anim_core::compile::CompileOptions;
use r3e_anim_core::doc::AnimDocument;

/// 一次 AIR 导入的结果。
pub struct AirImport {
    pub doc: AnimDocument,
    pub snapshot: AssetSnapshot,
    pub warnings: Vec<String>,
}

/// 打开工程后的聚合结果（带源资产快照状态）。
pub struct OpenedProject {
    pub doc: AnimDocument,
    pub snapshot: Option<AssetSnapshot>,
    pub source: Option<PathBuf>,
    pub source_status: String,
}

/// 从 AIR / GLB 源资产导入。
pub fn import_air_doc(path: &Path) -> Result<AirImport, String> {
    // 工程里的源路径按「工程目录 + 相对路径」解析；这里统一成绝对路径，
    // 避免相对输入在导出/回写时被重复拼接（与 anim-app 文件选择器给绝对路径一致）。
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let imported = import_asset(&resolved).map_err(|error| error.to_string())?;
    Ok(AirImport {
        doc: imported.doc,
        snapshot: imported.snapshot,
        warnings: imported.warnings,
    })
}

/// 只重建源资产快照（导出前补链用）。
pub fn snapshot_from_source(path: &Path) -> Result<AssetSnapshot, String> {
    let air = import_air(path).map_err(|error| error.to_string())?;
    Ok(AssetSnapshot::from_air(air))
}

/// 打开 `.a3d-anim.json` 并尝试重建源快照；源资产解析失败时退化为纯文档打开。
pub fn open_project(path: &Path) -> Result<OpenedProject, String> {
    match anim_asset::open_project(path) {
        Ok(opened) => {
            let source = opened.source_path.is_file().then_some(opened.source_path);
            Ok(OpenedProject {
                doc: opened.doc,
                snapshot: opened.snapshot,
                source,
                source_status: opened.source_status.describe(),
            })
        }
        Err(error) => {
            let doc =
                r3e_anim_core::io::load(path).map_err(|load| format!("读取工程失败：{load}"))?;
            Ok(OpenedProject {
                snapshot: None,
                source: crate::project::resolve_source(path, &doc.source.path),
                source_status: format!("快照重建失败：{error}"),
                doc,
            })
        }
    }
}

/// 编译并导出 AIR；`format` 为 `bin` / `json` / `both`。
/// 默认 bake_fps 与当前 anim-app 一致：`doc.fps.max(1)`。
pub fn export_doc(
    doc: &AnimDocument,
    snapshot: &AssetSnapshot,
    out_dir: &Path,
    stem: &str,
    format: &str,
) -> Result<ExportedAir, String> {
    export_doc_with_fps(doc, snapshot, out_dir, stem, format, doc.fps.max(1) as f32)
}

/// 指定 bake_fps 的导出入口（CLI `--bake-fps`）。
pub fn export_doc_with_fps(
    doc: &AnimDocument,
    snapshot: &AssetSnapshot,
    out_dir: &Path,
    stem: &str,
    format: &str,
    bake_fps: f32,
) -> Result<ExportedAir, String> {
    let stem = stem.trim();
    if stem.is_empty() {
        return Err("导出文件名不能为空".to_owned());
    }
    if !matches!(format, "bin" | "json" | "both") {
        return Err(format!("format 只能是 bin / json / both，收到 `{format}`"));
    }
    export_air(
        doc,
        snapshot,
        &CompileOptions {
            bake_fps,
            simplify_tolerance: 0.0,
        },
        out_dir,
        stem,
        format,
    )
    .map_err(|error| error.to_string())
}

/// 当前 anim-app 的 GUI 导出 stem：`<源文件 file_stem>.edited`。
pub fn default_stem(doc: &AnimDocument) -> String {
    let path = Path::new(doc.source.path.trim());
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("model");
    format!("{stem}.edited")
}

/// 当前 anim-app 的 GUI 导出目录：优先源资产目录，其次工程目录，最后当前目录。
pub fn default_out_dir(project_path: Option<&Path>, doc: &AnimDocument) -> PathBuf {
    let source = Path::new(doc.source.path.trim());
    if let Some(parent) = source.parent() {
        if !parent.as_os_str().is_empty() {
            return parent.to_path_buf();
        }
    }
    if let Some(parent) = project_path.and_then(|path| path.parent()) {
        if !parent.as_os_str().is_empty() {
            return parent.to_path_buf();
        }
    }
    PathBuf::from(".")
}

/// 当前 anim-cli 的工程 stem：去掉 `.a3d-anim.json` 后缀。
pub fn cli_project_stem(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    if let Some(stem) = name.strip_suffix(".a3d-anim.json") {
        return stem.to_owned();
    }
    if let Some(stem) = name.strip_suffix(".a3d-anim") {
        return stem.to_owned();
    }
    name
}

/// 回写 GLB：`anim_asset::write_glb` 包装。
pub fn writeback_doc(
    doc: &AnimDocument,
    snapshot: &AssetSnapshot,
    source: &Path,
    out: &Path,
    bake_fps: f32,
) -> Result<anim_asset::GlbWriteReport, String> {
    anim_asset::write_glb(
        doc,
        snapshot,
        &CompileOptions {
            bake_fps,
            simplify_tolerance: 0.0,
        },
        source,
        out,
    )
    .map_err(|error| error.to_string())
}

/// 导出结果的一句话摘要。
pub fn describe_export(exported: &ExportedAir) -> String {
    exported
        .paths
        .iter()
        .map(|(path, bytes)| format!("{}（{bytes} B）", path.display()))
        .collect::<Vec<_>>()
        .join("、")
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3e_anim_core::doc::{AnimDocument, SourceRef};

    #[test]
    fn stem_matches_anim_app_edited_suffix() {
        let mut doc = AnimDocument::new(SourceRef {
            path: "hero.air.bin".to_owned(),
            sha256: String::new(),
            container: "air".to_owned(),
        });
        assert_eq!(default_stem(&doc), "hero.air.edited");
        doc.source.path = "walk.glb".to_owned();
        assert_eq!(default_stem(&doc), "walk.edited");
        assert_eq!(
            cli_project_stem(Path::new("out/demo.a3d-anim.json")),
            "demo"
        );
    }

    #[test]
    fn default_out_dir_follows_source_first() {
        let doc = AnimDocument::new(SourceRef {
            path: "models/hero.glb".to_owned(),
            sha256: String::new(),
            container: "glb".to_owned(),
        });
        assert_eq!(
            default_out_dir(Some(Path::new("proj/demo.json")), &doc),
            PathBuf::from("models")
        );
        let inline = AnimDocument::new(SourceRef {
            path: "hero.glb".to_owned(),
            sha256: String::new(),
            container: "glb".to_owned(),
        });
        assert_eq!(
            default_out_dir(Some(Path::new("proj/demo.json")), &inline),
            PathBuf::from("proj")
        );
        assert_eq!(default_out_dir(None, &inline), PathBuf::from("."));
    }
}
