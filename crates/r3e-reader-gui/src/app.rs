//! 主窗口：顶部输入条 / 左侧导航 / 四个页签（报告、诊断、源码、JSON）/ 底部状态栏。
//! 所有分析都调用 `r3e_reader::analyze`，GUI 只负责状态与展示。

use std::path::{Path, PathBuf};
use std::time::Instant;

use eframe::egui::{self, Color32, RichText};
use r3e_reader::{
    analyze, companion_script_for_scene, is_air_path, render_json, render_text, Analysis, Options,
};

use crate::filepick::{FilePicker, PickKind};
use crate::ui_common::{
    detect_project_root, file_label, path_text, read_source_text, same_file, DiagFilter, Tab,
};

#[derive(Debug, Clone, Default)]
pub struct InitialInputs {
    pub root: Option<PathBuf>,
    pub scene: Option<PathBuf>,
    pub script: Option<PathBuf>,
    pub air: Option<PathBuf>,
}

pub struct ReaderApp {
    root_text: String,
    scene_text: String,
    script_text: String,
    air_text: String,
    scene_only: bool,
    script_only: bool,
    no_refs: bool,
    strict: bool,
    pending_analyze: bool,
    analysis: Option<Analysis>,
    report_text: String,
    json_text: String,
    elapsed_ms: u128,
    tab: Tab,
    diag_filter: DiagFilter,
    selected_diag: Option<usize>,
    report_filter: String,
    source_path: String,
    source_text: String,
    focus_line: Option<usize>,
    scroll_line: Option<usize>,
    picker: FilePicker,
    /// 最近一次选择/拖入/忽略文件的反馈文字（显示在底部状态栏）。
    notice: String,
}

impl ReaderApp {
    pub fn new(init: InitialInputs) -> Self {
        Self {
            root_text: path_text(init.root.as_deref()),
            scene_text: path_text(init.scene.as_deref()),
            script_text: path_text(init.script.as_deref()),
            air_text: path_text(init.air.as_deref()),
            scene_only: false,
            script_only: false,
            no_refs: false,
            strict: false,
            pending_analyze: true,
            analysis: None,
            report_text: String::new(),
            json_text: String::new(),
            elapsed_ms: 0,
            tab: Tab::Report,
            diag_filter: DiagFilter::All,
            selected_diag: None,
            report_filter: String::new(),
            source_path: String::new(),
            source_text: String::new(),
            focus_line: None,
            scroll_line: None,
            picker: FilePicker::default(),
            notice: String::new(),
        }
    }

    /// 从界面字段构造分析选项（空串表示按引擎默认/自动探测）。
    fn options(&self) -> Options {
        let non_empty = |text: &str| {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(PathBuf::from(trimmed))
            }
        };
        Options {
            root: non_empty(&self.root_text),
            scene: non_empty(&self.scene_text),
            script: non_empty(&self.script_text),
            air: non_empty(&self.air_text),
            scene_only: self.scene_only,
            script_only: self.script_only,
            no_refs: self.no_refs,
            strict: self.strict,
        }
    }

    /// 当前场景字段对应的配套 Rhai（同目录同名 `<stem>.rhai`，且必须存在）。
    /// 场景字段为空时返回 `None`（此时允许自由选择脚本或走默认 `scripts/main.rhai`）。
    fn scene_companion(&self) -> Option<PathBuf> {
        let text = self.scene_text.trim();
        if text.is_empty() {
            return None;
        }
        let typed_root = self.root_text.trim();
        let root = if typed_root.is_empty() {
            self.analysis
                .as_ref()
                .map(|a| PathBuf::from(&a.inputs.root))
        } else {
            Some(PathBuf::from(typed_root))
        };
        companion_script_for_scene(Path::new(text), root.as_deref())
    }

    /// 已选场景时把脚本字段同步为场景配套脚本（没有配套则清空，不回落默认脚本）。
    fn sync_script_to_scene(&mut self) -> Option<PathBuf> {
        if self.scene_text.trim().is_empty() {
            return None;
        }
        match self.scene_companion() {
            Some(path) => {
                self.script_text = path.display().to_string();
                Some(path)
            }
            None => {
                self.script_text.clear();
                None
            }
        }
    }

    /// 选中/拖入一个场景 JSON：脚本锁定为该场景同目录配套 `.rhai`，取消「仅脚本」，
    /// 并按场景所在目录重新探测项目根。
    fn set_scene_path(&mut self, path: &Path) {
        self.scene_text = path.display().to_string();
        self.script_only = false;
        if let Some(root) = detect_project_root(path) {
            self.root_text = root.display().to_string();
        }
        let companion = self.sync_script_to_scene();
        self.notice = match companion {
            Some(script) => format!(
                "已选择场景：{}（配套脚本：{}）",
                file_label(path),
                file_label(&script)
            ),
            None => format!(
                "已选择场景：{}（无同名 .rhai 配套脚本，不加载脚本）",
                file_label(path)
            ),
        };
        self.pending_analyze = true;
        self.tab = Tab::Report;
    }
    /// 选中/拖入一个脚本：若已选场景，只接受该场景的配套 `.rhai`；返回是否被采纳。
    fn set_script_path(&mut self, path: &Path) -> bool {
        if !self.scene_text.trim().is_empty() {
            let allowed = self.scene_companion();
            let matches = allowed
                .as_deref()
                .map(|a| same_file(a, path))
                .unwrap_or(false);
            if !matches {
                self.notice = match allowed {
                    Some(a) => format!("当前场景只允许加载配套脚本：{}", a.display()),
                    None => "当前场景没有同名 .rhai 配套脚本，不能加载其他脚本".to_owned(),
                };
                return false;
            }
        }
        self.script_text = path.display().to_string();
        self.scene_only = false;
        if let Some(root) = detect_project_root(path) {
            self.root_text = root.display().to_string();
        }
        self.notice = format!("已选择脚本：{}", file_label(path));
        self.pending_analyze = true;
        true
    }

    /// 文件选择弹窗选中文件后的统一入口。
    fn apply_picked(&mut self, kind: PickKind, path: &Path) -> bool {
        match kind {
            PickKind::Scene => {
                self.set_scene_path(path);
                true
            }
            PickKind::Script => self.set_script_path(path),
            PickKind::Air => {
                air_ui::set_air_path(self, path);
                true
            }
        }
    }
    /// 拖入单个文件：`.air.bin`/`.air.json` 填 AIR，`.json` 填场景，`.rhai` 填脚本（受场景配套限制）。
    fn apply_dropped(&mut self, path: &Path) -> bool {
        if is_air_path(path) {
            air_ui::set_air_path(self, path);
            return true;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            self.notice = format!("忽略不支持的文件：{}", file_label(path));
            return false;
        };
        match ext.to_ascii_lowercase().as_str() {
            "json" => {
                self.set_scene_path(path);
                true
            }
            "rhai" => self.set_script_path(path),
            _ => {
                self.notice = format!("忽略不支持的文件：{}", file_label(path));
                false
            }
        }
    }
    fn run_analysis(&mut self) {
        // 已选场景时，解析前再次对齐脚本：只解析该场景的配套 .rhai（避免手工改路径绕过限制）。
        self.sync_script_to_scene();
        let started = Instant::now();
        let analysis = analyze(&self.options());
        self.report_text = render_text(&analysis);
        self.json_text = render_json(&analysis);
        self.elapsed_ms = started.elapsed().as_millis();
        self.selected_diag = None;
        self.focus_line = None;
        self.scroll_line = None;
        // 源码页默认展示主脚本。
        if let Some(script) = analysis.inputs.script.clone() {
            let root = PathBuf::from(&analysis.inputs.root);
            let path = root.join(&script);
            self.source_text = read_source_text(&path);
            self.source_path = script;
        } else {
            self.source_path.clear();
            self.source_text.clear();
        }
        self.analysis = Some(analysis);
        self.pending_analyze = false;
    }
    fn filtered_diag_indices(&self) -> Vec<usize> {
        let Some(analysis) = &self.analysis else {
            return Vec::new();
        };
        analysis
            .diagnostics
            .iter()
            .enumerate()
            .filter(|(_, diag)| self.diag_filter.accepts(diag))
            .map(|(i, _)| i)
            .collect()
    }

    /// 点击诊断：定位到对应文件与行号并切到源码页。
    fn on_diag_selected(&mut self, idx: usize) {
        let Some(analysis) = &self.analysis else {
            return;
        };
        let Some(diag) = analysis.diagnostics.get(idx).cloned() else {
            return;
        };
        let root = PathBuf::from(&analysis.inputs.root);
        let candidate = if Path::new(&diag.path).is_absolute() {
            PathBuf::from(&diag.path)
        } else {
            root.join(&diag.path)
        };
        let read_path = if candidate.is_file() {
            candidate
        } else {
            PathBuf::from(&diag.path)
        };
        self.source_text = read_source_text(&read_path);
        self.source_path = if read_path.is_file() {
            diag.path.clone()
        } else {
            format!("{}（无法定位源码文件）", diag.path)
        };
        self.focus_line = diag.line;
        self.scroll_line = diag.line;
        self.selected_diag = Some(idx);
        self.tab = Tab::Source;
    }

    fn handle_dropped(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        // 一次拖入多个文件时先场景后脚本，避免顺序颠倒导致后处理的场景清掉脚本。
        if let Some(air) = air_ui::first_air_drop(&dropped) {
            self.apply_dropped(air);
            return;
        }
        let mut scene: Option<&PathBuf> = None;
        let mut script: Option<&PathBuf> = None;
        let mut ignored = 0usize;
        for path in &dropped {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase());
            match ext.as_deref() {
                Some("json") if scene.is_none() => scene = Some(path),
                Some("rhai") if script.is_none() => script = Some(path),
                _ => ignored += 1,
            }
        }
        let scene_ok = scene.is_some_and(|path| self.apply_dropped(path));
        let script_ok = script.is_some_and(|path| self.apply_dropped(path));
        if let (true, true, Some(scene), Some(script)) = (scene_ok, script_ok, scene, script) {
            self.notice = format!(
                "已拖入场景 {} 与脚本 {}",
                file_label(scene),
                file_label(script)
            );
        } else if scene.is_none() && script.is_none() && ignored > 0 {
            self.notice = format!(
                "忽略了 {ignored} 个不支持的文件（仅支持 .json / .rhai / .air.bin / .air.json）"
            );
        }
    }

    fn show_top(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("reader_top").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("项目根");
                ui.add(
                    egui::TextEdit::singleline(&mut self.root_text)
                        .hint_text("留空自动探测含 assets/ 的目录")
                        .desired_width(260.0),
                );
                if ui.button("解析 (F5)").clicked() {
                    self.pending_analyze = true;
                }
                if let Some(analysis) = &self.analysis {
                    let errors = analysis.count_severity("error");
                    let warns = analysis.count_severity("warn");
                    let infos = analysis.count_severity("info");
                    ui.colored_label(Color32::from_gray(160), format!("{} ms", self.elapsed_ms));
                    ui.label(format!("error {errors}"));
                    ui.colored_label(Color32::from_rgb(240, 190, 80), format!("warn {warns}"));
                    ui.colored_label(Color32::from_rgb(120, 190, 240), format!("info {infos}"));
                }
            });
            ui.horizontal(|ui| {
                ui.label("场景");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.scene_text)
                            .hint_text("留空 → assets/scene.json")
                            .desired_width(420.0),
                    )
                    .changed()
                {
                    self.pending_analyze = true;
                }
                if ui.button("选择…").clicked() {
                    self.open_picker(PickKind::Scene);
                }
            });
            air_ui::input_row(ui, self);
            ui.horizontal(|ui| {
                ui.label("脚本");
                let scene_locked = !self.scene_text.trim().is_empty();
                ui.add_enabled(
                    !scene_locked,
                    egui::TextEdit::singleline(&mut self.script_text)
                        .hint_text("留空 → 场景同名 .rhai（伴生）或 scripts/main.rhai")
                        .desired_width(420.0),
                );
                if ui.button("选择…").clicked() {
                    self.open_picker(PickKind::Script);
                }
                if scene_locked {
                    ui.colored_label(
                        Color32::from_gray(150),
                        "（已选场景：只能加载该场景的配套 .rhai；清空场景可自由选择脚本）",
                    );
                }
            });
            ui.horizontal_wrapped(|ui| {
                let mut changed = false;
                changed |= ui
                    .checkbox(&mut self.scene_only, "仅场景")
                    .on_hover_text("不读脚本，只看场景 JSON")
                    .changed();
                changed |= ui
                    .checkbox(&mut self.script_only, "仅脚本")
                    .on_hover_text("不读场景，只看脚本与 import 模块")
                    .changed();
                changed |= ui
                    .checkbox(&mut self.no_refs, "不做外部引用解析")
                    .on_hover_text("不检查模板/资源文件是否存在，只读输入文件本身")
                    .changed();
                changed |= ui
                    .checkbox(&mut self.strict, "严格模式")
                    .on_hover_text("出现 warn 也视为失败（状态栏标红）")
                    .changed();
                if self.scene_only && self.script_only {
                    ui.colored_label(Color32::from_rgb(240, 90, 90), "仅场景与仅脚本不能同时勾选");
                }
                if changed {
                    self.pending_analyze = true;
                }
                ui.colored_label(
                    Color32::from_gray(140),
                    "支持把 .json / .rhai / .air.bin / .air.json 文件直接拖进窗口",
                );
            });
            ui.add_space(4.0);
        });
    }

    fn open_picker(&mut self, kind: PickKind) {
        // 已选场景时，脚本选择按钮只允许选择该场景的配套 .rhai（受限单文件弹窗）。
        if kind == PickKind::Script && !self.scene_text.trim().is_empty() {
            match self.scene_companion() {
                Some(allowed) => {
                    self.picker.open_only(PickKind::Script, &allowed);
                }
                None => {
                    self.notice = "当前场景没有同名 .rhai 配套脚本，选择按钮只允许该场景的配套脚本"
                        .to_owned();
                }
            }
            return;
        }
        let root = self
            .analysis
            .as_ref()
            .map(|a| PathBuf::from(&a.inputs.root))
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| PathBuf::from("."));
        // 优先定位到当前已填路径所在目录；否则默认落在 <root>/scenes（仓库里场景都在这），
        // 避免每次都从 assets/ 的默认 scene.json 开始翻。
        let typed = match kind {
            PickKind::Scene => self.scene_text.trim().to_owned(),
            PickKind::Script => self.script_text.trim().to_owned(),
            PickKind::Air => self.air_text.trim().to_owned(),
        };
        let dir = if typed.is_empty() {
            let scenes = root.join("scenes");
            if scenes.is_dir() {
                scenes
            } else {
                root.clone()
            }
        } else {
            let path = PathBuf::from(&typed);
            let joined = if path.is_absolute() || path.exists() {
                path
            } else {
                root.join(path)
            };
            joined
                .parent()
                .map(Path::to_path_buf)
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| root.clone())
        };
        self.picker.open(kind, &dir);
    }

    fn show_left(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("reader_nav")
            .resizable(true)
            .default_size(210.0)
            .min_size(150.0)
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.heading("导航");
                for tab in Tab::ALL {
                    let label = match tab {
                        Tab::Diagnostics => {
                            let count = self
                                .analysis
                                .as_ref()
                                .map(|a| a.diagnostics.len())
                                .unwrap_or(0);
                            format!("{}（{}）", tab.label(), count)
                        }
                        _ => tab.label().to_owned(),
                    };
                    if ui.selectable_label(self.tab == tab, label).clicked() {
                        self.tab = tab;
                    }
                }
                ui.separator();
                if let Some(analysis) = &self.analysis {
                    ui.label("概览");
                    if let Some(scene) = &analysis.scene {
                        ui.label(format!("场景: {}", scene.name));
                        ui.label(format!(
                            "物件: {}（资产 {}）",
                            scene.objects.len(),
                            scene.assets.len()
                        ));
                    }
                    if let Some(script) = &analysis.script {
                        ui.label(format!("函数: {}", script.functions.len()));
                        ui.label(format!("模块: {}", script.imports.len()));
                        ui.label(format!("调用点: {}", script.calls.len()));
                        ui.label(format!("引擎命令: {}", script.summary.engine_calls));
                    }
                    if let Some(air) = &analysis.air {
                        air_ui::overview_labels(ui, air);
                    }
                    ui.separator();
                    let errors = analysis.count_severity("error");
                    let warns = analysis.count_severity("warn");
                    if errors > 0 {
                        ui.colored_label(Color32::from_rgb(240, 90, 90), format!("error {errors}"));
                    }
                    if warns > 0 {
                        ui.colored_label(Color32::from_rgb(240, 190, 80), format!("warn {warns}"));
                    }
                } else {
                    ui.label("尚未解析");
                }
                ui.separator();
                ui.colored_label(
                    Color32::from_gray(140),
                    "提示：点击「诊断」条目可跳到对应源码行。",
                );
            });
    }

    fn show_status(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("reader_status").show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(analysis) = &self.analysis {
                    let errors = analysis.count_severity("error");
                    let warns = analysis.count_severity("warn");
                    let infos = analysis.count_severity("info");
                    let strict_fail = analysis.failed(self.strict);
                    let status = if strict_fail { "失败" } else { "通过" };
                    let color = if strict_fail {
                        Color32::from_rgb(240, 90, 90)
                    } else {
                        Color32::from_rgb(110, 200, 120)
                    };
                    ui.colored_label(color, format!("状态: {status}"));
                    ui.label(format!(
                        "error={errors} warn={warns} info={infos}  耗时 {} ms",
                        self.elapsed_ms
                    ));
                    if let Some(scene) = &analysis.inputs.scene {
                        ui.separator();
                        ui.label(format!("场景: {scene}"));
                    }
                    if let Some(script) = &analysis.inputs.script {
                        ui.separator();
                        ui.label(format!("脚本: {script}"));
                    }
                    air_ui::status_label(ui, analysis.inputs.air.as_deref());
                    if !self.notice.is_empty() {
                        ui.separator();
                        ui.colored_label(Color32::from_rgb(120, 190, 240), &self.notice);
                    }
                } else {
                    ui.label("尚未解析");
                }
            });
        });
    }

    fn show_center(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                for tab in Tab::ALL {
                    if ui.selectable_label(self.tab == tab, tab.label()).clicked() {
                        self.tab = tab;
                    }
                }
                ui.separator();
                match self.tab {
                    Tab::Report => {
                        ui.label("过滤");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.report_filter)
                                .hint_text("按关键字筛报告行")
                                .desired_width(180.0),
                        );
                        if ui.button("复制报告").clicked() {
                            ui.ctx().copy_text(self.report_text.clone());
                        }
                    }
                    Tab::Json => {
                        if ui.button("复制 JSON").clicked() {
                            ui.ctx().copy_text(self.json_text.clone());
                        }
                    }
                    Tab::Source => {
                        if ui.button("回到主脚本").clicked() {
                            self.reload_main_source();
                        }
                    }
                    Tab::Diagnostics => {}
                }
            });
            ui.separator();
            match self.tab {
                Tab::Report => self.show_report(ui),
                Tab::Diagnostics => self.show_diagnostics(ui),
                Tab::Source => self.show_source(ui),
                Tab::Json => self.show_json(ui),
            }
        });
    }

    fn reload_main_source(&mut self) {
        let Some(analysis) = &self.analysis else {
            return;
        };
        if let Some(script) = &analysis.inputs.script {
            let root = PathBuf::from(&analysis.inputs.root);
            self.source_text = read_source_text(&root.join(script));
            self.source_path = script.clone();
            self.focus_line = None;
            self.scroll_line = None;
        }
    }

    fn show_report(&mut self, ui: &mut egui::Ui) {
        let filter = self.report_filter.trim().to_lowercase();
        let text = if filter.is_empty() {
            self.report_text.clone()
        } else {
            self.report_text
                .lines()
                .filter(|line| line.to_lowercase().contains(&filter))
                .collect::<Vec<_>>()
                .join("\n")
        };
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(text).monospace()).selectable(true));
            });
    }

    fn show_diagnostics(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("级别");
            for filter in DiagFilter::ALL {
                if ui
                    .selectable_label(self.diag_filter == filter, filter.label())
                    .clicked()
                {
                    self.diag_filter = filter;
                }
            }
            if let Some(analysis) = &self.analysis {
                let shown = self.filtered_diag_indices().len();
                ui.colored_label(
                    Color32::from_gray(150),
                    format!("显示 {shown} / 共 {}", analysis.diagnostics.len()),
                );
            }
        });
        ui.separator();
        let indices = self.filtered_diag_indices();
        if indices.is_empty() {
            ui.label("（无诊断）");
            return;
        }
        let mut clicked: Option<usize> = None;
        let selected = self.selected_diag;
        if let Some(analysis) = &self.analysis {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for idx in indices {
                        let diag = &analysis.diagnostics[idx];
                        let color = match diag.severity.as_str() {
                            "error" => Color32::from_rgb(240, 90, 90),
                            "warn" => Color32::from_rgb(240, 190, 80),
                            _ => Color32::from_rgb(120, 190, 240),
                        };
                        let line = diag.line.map(|l| format!(":{l}")).unwrap_or_default();
                        let header =
                            format!("[{}] {}  {}{}", diag.severity, diag.code, diag.path, line);
                        ui.horizontal_wrapped(|ui| {
                            let resp = ui.selectable_label(
                                selected == Some(idx),
                                RichText::new(header).monospace().color(color),
                            );
                            if resp.clicked() {
                                clicked = Some(idx);
                            }
                            ui.label(&diag.message);
                        });
                        if let Some(hint) = &diag.hint {
                            ui.horizontal(|ui| {
                                ui.add_space(16.0);
                                ui.colored_label(Color32::from_gray(150), format!("建议: {hint}"));
                            });
                        }
                        ui.separator();
                    }
                });
        }
        if let Some(idx) = clicked {
            self.on_diag_selected(idx);
        }
    }

    fn show_source(&mut self, ui: &mut egui::Ui) {
        if self.source_text.is_empty() {
            ui.label("（没有可显示的源码；先解析脚本，或在诊断页点击一条诊断）");
            return;
        }
        let line_count = self.source_text.lines().count();
        ui.horizontal(|ui| {
            ui.label(RichText::new(&self.source_path).monospace().strong());
            ui.colored_label(
                Color32::from_gray(150),
                format!(
                    "{} 行{}",
                    line_count,
                    match self.focus_line {
                        Some(line) => format!(" · 定位到 L{line}"),
                        None => String::new(),
                    }
                ),
            );
        });
        let target = self.scroll_line.take();
        let focus = self.focus_line;
        let lines: Vec<String> = self.source_text.lines().map(str::to_owned).collect();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (i, line) in lines.iter().enumerate() {
                    let no = i + 1;
                    let mut rich = RichText::new(format!("{no:>5}  {line}")).monospace();
                    if focus == Some(no) {
                        rich = rich.background_color(Color32::from_rgb(55, 75, 30));
                    }
                    let resp = ui.add(egui::Label::new(rich).selectable(true));
                    if target == Some(no) {
                        resp.scroll_to_me(Some(egui::Align::Center));
                    }
                }
            });
    }

    fn show_json(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(RichText::new(&self.json_text).monospace()).selectable(true),
                );
            });
    }
}

impl eframe::App for ReaderApp {
    fn logic(&mut self, _context: &egui::Context, _frame: &mut eframe::Frame) {}

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_dropped(&ctx);
        if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            self.pending_analyze = true;
        }
        if self.pending_analyze {
            self.run_analysis();
        }
        self.show_top(ui);
        self.show_status(ui);
        self.show_left(ui);
        self.show_center(ui);
        if let Some((kind, path)) = self.picker.show(&ctx) {
            self.apply_picked(kind, &path);
        }
        if self.pending_analyze {
            ctx.request_repaint();
        }
    }
}

mod air_ui;
#[cfg(test)]
mod tests;
