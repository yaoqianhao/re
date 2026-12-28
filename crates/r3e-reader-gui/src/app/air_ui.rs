//! AIR 输入行、拖放识别与概览/状态展示（从 app.rs 抽出以控制单文件行数）。

use std::path::{Path, PathBuf};

use eframe::egui;
use r3e_reader::AirSummary;

use super::{detect_project_root, file_label, PickKind, ReaderApp, Tab};

/// 选中/拖入一个 AIR 资产：独立解读 AIR（清空场景/脚本字段）。
pub(super) fn set_air_path(app: &mut ReaderApp, path: &Path) {
    app.air_text = path.display().to_string();
    app.scene_text.clear();
    app.script_text.clear();
    app.scene_only = false;
    app.script_only = false;
    if let Some(root) = detect_project_root(path) {
        app.root_text = root.display().to_string();
    }
    app.notice = format!("已选择 AIR：{}", file_label(path));
    app.pending_analyze = true;
    app.tab = Tab::Report;
}

/// 顶部 AIR 输入行。
pub(super) fn input_row(ui: &mut egui::Ui, app: &mut ReaderApp) {
    ui.horizontal(|ui| {
        ui.label("AIR ");
        if ui
            .add(
                egui::TextEdit::singleline(&mut app.air_text)
                    .hint_text("留空不解析；选 AIR 文件后独立解读（清空场景/脚本）")
                    .desired_width(420.0),
            )
            .changed()
        {
            app.pending_analyze = true;
        }
        if ui.button("选择…").clicked() {
            app.open_picker(PickKind::Air);
        }
    });
}

/// 拖放列表中的首个 AIR 文件。
pub(super) fn first_air_drop(dropped: &[PathBuf]) -> Option<&PathBuf> {
    dropped.iter().find(|path| r3e_reader::is_air_path(path))
}

/// 左侧概览中的 AIR 统计。
pub(super) fn overview_labels(ui: &mut egui::Ui, air: &AirSummary) {
    ui.label(format!("AIR: {}", air.format));
    ui.label(format!(
        "动画: {}（notify {}）",
        air.stats.animations, air.notify_total
    ));
    ui.label(format!(
        "网格: {} / 材质: {}",
        air.stats.meshes, air.stats.materials
    ));
}

/// 底部状态栏 AIR 输入路径。
pub(super) fn status_label(ui: &mut egui::Ui, air: Option<&str>) {
    if let Some(air) = air {
        ui.separator();
        ui.label(format!("AIR: {air}"));
    }
}
