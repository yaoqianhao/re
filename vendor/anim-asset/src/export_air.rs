//! 导出：`AnimDocument` -> `.air.bin` / `.air.json`。

use std::path::{Path, PathBuf};

use r3e_anim_core::compile::CompileOptions;
use r3e_anim_core::doc::{AnimDocument, ClipId};

use crate::compile::{compile, compile_blended};
use crate::snapshot::AssetSnapshot;
use crate::{AirDoc, AssetError};

/// 导出结果。
#[derive(Debug)]
pub struct ExportedAir {
    /// 写出的文件与字节数。
    pub paths: Vec<(PathBuf, u64)>,
    /// 编译出的 AIR（写盘后回读校验由 `export_core` 完成）。
    pub air: AirDoc,
}

/// 编译并落盘；`format` 是 `bin` / `json` / `both`。
pub fn export_air(
    doc: &AnimDocument,
    snapshot: &AssetSnapshot,
    options: &CompileOptions,
    out_dir: &Path,
    stem: &str,
    format: &str,
) -> Result<ExportedAir, AssetError> {
    if !matches!(format, "bin" | "json" | "both") {
        return Err(AssetError::Export(format!(
            "format 只能是 bin / json / both，收到 `{format}`"
        )));
    }
    let air = compile(doc, snapshot, options)?;
    write_export(air, out_dir, stem, format)
}

/// 混合导出参数。
#[derive(Debug, Clone, Copy)]
pub struct BlendExportOptions {
    pub base: ClipId,
    pub layer: ClipId,
    pub weight: f32,
    pub additive: bool,
}

/// 编译 base+layer 的混合结果并落盘（混合层烘焙导出）。
pub fn export_blended_air(
    doc: &AnimDocument,
    snapshot: &AssetSnapshot,
    options: &CompileOptions,
    out_dir: &Path,
    stem: &str,
    format: &str,
    blend: BlendExportOptions,
) -> Result<ExportedAir, AssetError> {
    let air = compile_blended(
        doc,
        snapshot,
        options,
        blend.base,
        blend.layer,
        blend.weight,
        blend.additive,
    )?;
    write_export(air, out_dir, stem, format)
}

fn write_export(
    air: AirDoc,
    out_dir: &Path,
    stem: &str,
    format: &str,
) -> Result<ExportedAir, AssetError> {
    if !matches!(format, "bin" | "json" | "both") {
        return Err(AssetError::Export(format!(
            "format 只能是 bin / json / both，收到 `{format}`"
        )));
    }
    std::fs::create_dir_all(out_dir)
        .map_err(|err| AssetError::Export(format!("创建输出目录失败: {err}")))?;
    let bin = (format != "json").then(|| out_dir.join(format!("{stem}.air.bin")));
    let json = (format != "bin").then(|| out_dir.join(format!("{stem}.air.json")));
    let exported = r3e_air::write_air_doc(&air, format, bin.as_deref(), json.as_deref())
        .map_err(AssetError::Export)?;

    Ok(ExportedAir {
        paths: exported,
        air,
    })
}
