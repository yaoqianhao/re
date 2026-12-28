//! 独立脚本阅读解析器（r3e-reader）：只读、离线地解读引擎启动时加载的场景 JSON
//! 与配套 Rhai 脚本（含同目录 import 模块），输出中文报告与稳定 JSON。
//!
//! * 场景解析/校验走 `r3e-doc`（与编辑器/CI 同一入口与 Issue 码）；
//! * Rhai 语法校验/函数清单走 `rhai` 公共 API（`Engine::compile` / `AST::iter_functions()`），
//!   不启用 `internals` 特性；调用点与字面量由自研词法扫描器提取；
//! * 引擎命令识别直接查 `r3e-core::cmd_spec`；
//! * 不依赖 `r3e-runtime` / `r3e-script`，不执行脚本，不写任何文件。

mod air_model;
mod commands;
mod model;
mod overview;
mod refs;
mod report_json;
mod report_text;
mod rhai_model;
mod rhai_scan;
mod scene_model;
mod startup;

pub use air_model::is_air_path;
pub use model::*;
pub use report_json::render_json;
pub use report_text::render_text;

use std::path::{Path, PathBuf};

use overview::build_overview;
use refs::{analyze_refs, RefsInput};
use startup::{display_path, resolve_inputs};

/// 场景 JSON 的配套 Rhai 脚本（同目录同名 `<stem>.rhai`，去掉 `.r3e.json` / `.json`）。
///
/// 相对场景路径先按当前目录判断，不存在时再按 `root` 解析；脚本必须真实存在才返回。
/// GUI 用它把「选定场景后只能加载场景配套脚本」与引擎/启动器口径对齐。
pub fn companion_script_for_scene(scene: &Path, root: Option<&Path>) -> Option<PathBuf> {
    let resolved = if scene.is_file() {
        scene.to_path_buf()
    } else if let Some(root) = root {
        let joined = root.join(scene);
        if joined.is_file() {
            joined
        } else {
            scene.to_path_buf()
        }
    } else {
        scene.to_path_buf()
    };
    startup::companion_script_for(&resolved)
}

/// 解读入口：永不 panic，问题以诊断形式返回。
pub fn analyze(options: &Options) -> Analysis {
    let resolved = resolve_inputs(options);
    let mut inputs = InputsSummary {
        root: resolved.root.to_string_lossy().replace('\\', "/"),
        ..InputsSummary::default()
    };
    let mut diagnostics: Vec<Diagnostic> = Vec::new();

    let mut scene_summary = None;
    if let Some(scene_path) = &resolved.scene {
        let display = display_path(&resolved.root, scene_path);
        inputs.scene = Some(display.clone());
        let (summary, mut diags) = scene_model::analyze_scene(scene_path, &display);
        scene_summary = summary;
        diagnostics.append(&mut diags);
    }

    let mut script_summary = None;
    let mut extras = rhai_model::ScriptExtras::default();
    let mut script_display = String::from("<script>");
    if let Some(script_path) = &resolved.script {
        let display = display_path(&resolved.root, script_path);
        inputs.script = Some(display.clone());
        inputs.companion = resolved.companion;
        script_display = display;
        let outcome = rhai_model::analyze_script(script_path, &resolved.root);
        extras = outcome.extras;
        if let Some(summary) = &outcome.summary {
            inputs.modules = summary
                .files
                .iter()
                .skip(1)
                .map(|file| file.path.clone())
                .collect();
        }
        script_summary = outcome.summary;
        diagnostics.extend(outcome.diagnostics);
    }

    let mut air_summary = None;
    if let Some(air_path) = &resolved.air {
        let display = display_path(&resolved.root, air_path);
        inputs.air = Some(display.clone());
        let (summary, mut air_diags) = air_model::analyze_air(air_path, &display);
        air_summary = summary;
        diagnostics.append(&mut air_diags);
    }

    let (refs, ref_diags) = analyze_refs(RefsInput {
        root: &resolved.root,
        scene: scene_summary.as_ref(),
        scene_path: resolved.scene.as_deref(),
        script: script_summary.as_mut(),
        script_display: &script_display,
        extras: &extras,
        no_refs: options.no_refs,
    });
    diagnostics.extend(ref_diags);

    let overview = build_overview(
        &resolved.root,
        &inputs,
        scene_summary.as_ref(),
        script_summary.as_ref(),
        &refs,
        &diagnostics,
    );

    Analysis {
        schema: SCHEMA.to_owned(),
        inputs,
        scene: scene_summary,
        script: script_summary,
        air: air_summary,
        refs,
        overview,
        diagnostics,
    }
}
