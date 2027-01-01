//! 图形化流程装配器（bin `flow-editor`）：eframe/egui 界面，编辑 `*.flow.json`，
//! 一键保存 → 生成脚本/场景 → 静态校验 → 启动引擎。
//!
//! 界面分四块：
//! - 顶部工具栏：流程路径、打开 / 保存 / 生成并校验 / 启动·停止引擎、未保存标记；
//! - 左侧节点列表：添加（五类节点）/ 上移 / 下移 / 删除、点击选中；
//! - 中间流程图：节点框按类型着色，画出 next / 菜单跳转 / 场景返回·下一场景 连线，点击选中；
//! - 右侧属性检查器：流程属性、选中节点各字段、菜单项列表、时间线与校验问题；
//! - 底部状态栏：最近一次操作结果与校验计数。
//!
//! 编辑的产物仍是磁盘上的 `*.flow.json`（唯一真源）：GUI 不持有额外状态，
//! 引擎靠现有 400ms 文件监听热重载脚本/场景，不需要另建数据通道。

use std::path::{Path, PathBuf};
use std::process::Child;

use eframe::egui::{self, Color32};
use r3e_tool_kit::eframe;

use crate::collect_issues;
use crate::engine;
use crate::flow::{self, Flow, FlowNode, MenuItem, NodeKind, DEFAULT_FLOW_REL};
use crate::generate;
use crate::gui_widgets::{
    action_label, combo_ids, draw_flow_canvas, row_f32, row_next, row_text, settings_inspector,
};
use crate::prepare::{self, load_manifest, VideoManifest};

/// 启动参数：`flow-editor [流程.json] [--root DIR]`。
#[derive(Debug, Clone, Default)]
pub struct Startup {
    pub flow_path: Option<PathBuf>,
    pub root: Option<PathBuf>,
}

pub struct FlowApp {
    root: PathBuf,
    flow: Flow,
    path: PathBuf,
    path_text: String,
    selected: usize,
    status: String,
    dirty: bool,
    add_kind: NodeKind,
    issues: Vec<String>,
    timeline: String,
    engine: Option<Child>,
    release: bool,
}

impl FlowApp {
    pub fn new(_cc: &eframe::CreationContext<'_>, startup: Startup) -> Self {
        let root = startup
            .root
            .or_else(|| {
                std::env::current_dir()
                    .ok()
                    .and_then(|d| engine::find_project_root(&d).ok())
            })
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let mut path = startup
            .flow_path
            .unwrap_or_else(|| root.join(DEFAULT_FLOW_REL));
        if !path.is_absolute() {
            let under_root = root.join(&path);
            if under_root.is_file() {
                path = under_root;
            }
        }
        if !path.is_file() {
            let fallback = root.join(DEFAULT_FLOW_REL);
            if fallback.is_file() {
                path = fallback;
            }
        }
        let (flow, status) = match load_lenient(&path) {
            Ok(f) => (f, format!("已载入 {}", path.display())),
            Err(e) => {
                let flow = Flow {
                    name: "opening".to_string(),
                    title: "R3E".to_string(),
                    subtitle: "RUST 3D ENGINE".to_string(),
                    entry: String::new(),
                    nodes: Vec::new(),
                };
                (flow, format!("未载入流程（{e}）；可从「添加节点」开始新建"))
            }
        };
        let mut app = Self {
            root,
            flow,
            path_text: path.display().to_string(),
            path,
            selected: 0,
            status,
            dirty: false,
            add_kind: NodeKind::Menu,
            issues: Vec::new(),
            timeline: String::new(),
            engine: None,
            release: false,
        };
        app.revalidate();
        app
    }

    fn manifests_lenient(&self) -> Vec<VideoManifest> {
        let mut out: Vec<VideoManifest> = Vec::new();
        for node in &self.flow.nodes {
            if node.kind != NodeKind::Video {
                continue;
            }
            let stem = flow::media_stem(&node.source);
            if out.iter().any(|m| m.stem == stem) {
                continue;
            }
            if let Some(m) = load_manifest(&self.root, &stem) {
                out.push(m);
            }
        }
        out
    }

    fn revalidate(&mut self) {
        let manifests = self.manifests_lenient();
        self.issues = collect_issues(&self.root, &self.flow, &manifests);
        let lookup = |node: &flow::FlowNode| {
            let stem = flow::media_stem(&node.source);
            manifests
                .iter()
                .find(|m| m.stem == stem)
                .map(|m| m.duration)
        };
        self.timeline = self.flow.format_timeline(&lookup);
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.revalidate();
    }

    fn open_from_text(&mut self) {
        let mut path = PathBuf::from(self.path_text.trim());
        if !path.is_absolute() && !path.is_file() {
            let under_root = self.root.join(&path);
            if under_root.is_file() {
                path = under_root;
            }
        }
        match load_lenient(&path) {
            Ok(flow) => {
                self.flow = flow;
                self.path = path.clone();
                self.path_text = path.display().to_string();
                self.selected = 0;
                self.dirty = false;
                self.status = format!("已载入 {}", path.display());
                self.revalidate();
            }
            Err(e) => self.status = format!("打开失败: {e}"),
        }
    }

    fn save(&mut self) -> bool {
        match self.flow.to_json_pretty() {
            Ok(text) => {
                if let Some(dir) = self.path.parent() {
                    if let Err(e) = std::fs::create_dir_all(dir) {
                        self.status = format!("创建目录失败: {e}");
                        return false;
                    }
                }
                match std::fs::write(&self.path, text) {
                    Ok(_) => {
                        self.dirty = false;
                        self.status = format!("已保存 {}", self.path.display());
                        self.revalidate();
                        true
                    }
                    Err(e) => {
                        self.status = format!("保存失败: {e}");
                        false
                    }
                }
            }
            Err(e) => {
                self.status = e;
                false
            }
        }
    }

    /// 保存 → 校验 → 准备素材（按需）→ 生成脚本与场景 → 重新校验。
    fn build_and_check(&mut self) -> bool {
        if self.dirty && !self.save() {
            return false;
        }
        if !self.issues.is_empty() {
            self.status = format!(
                "有 {} 项校验问题，先修复再生成（见右侧列表）",
                self.issues.len()
            );
            return false;
        }
        let manifests = match prepare::prepare_flow(&self.root, &self.flow, None, false) {
            Ok(m) => m,
            Err(e) => {
                self.status = format!("素材准备失败: {e}");
                return false;
            }
        };
        match generate::build(&self.root, &self.flow, &manifests) {
            Ok(report) => {
                self.revalidate();
                let tag = |c: bool| if c { "已更新" } else { "无变化" };
                self.status = format!(
                    "生成完成：{}（{}）、{}（{}）；校验 {} 项问题",
                    report.script_path,
                    tag(report.script_changed),
                    report.scene_path,
                    tag(report.scene_changed),
                    self.issues.len()
                );
                self.issues.is_empty()
            }
            Err(e) => {
                self.status = format!("生成失败: {e}");
                false
            }
        }
    }

    fn start_engine(&mut self) {
        if self.engine.is_some() {
            self.status = "引擎已在运行".to_string();
            return;
        }
        if !self.build_and_check() {
            return;
        }
        match engine::spawn_engine(&self.root, &self.flow, None, self.release, false, &[]) {
            Ok(child) => {
                self.status = format!("引擎已启动（pid {}）", child.id());
                self.engine = Some(child);
            }
            Err(e) => self.status = e,
        }
    }

    fn stop_engine(&mut self) {
        if let Some(mut child) = self.engine.take() {
            let _ = child.kill();
            let _ = child.wait();
            self.status = "引擎已停止".to_string();
        }
    }

    fn poll_engine(&mut self) {
        if let Some(child) = self.engine.as_mut() {
            if let Ok(Some(status)) = child.try_wait() {
                self.engine = None;
                self.status = format!("引擎已退出（{status}）");
            }
        }
    }

    // ------------------------------------------------------------ 节点操作

    fn unique_id(&self, base: &str) -> String {
        let mut n = self.flow.nodes.len() + 1;
        loop {
            let id = format!("{base}{n}");
            if self.flow.node(&id).is_none() {
                return id;
            }
            n += 1;
        }
    }

    fn add_node(&mut self) {
        let kind = self.add_kind;
        let id = self.unique_id(kind.as_str());
        let label = format!("{}{}", kind.label(), self.flow.nodes.len() + 1);
        let mut node = FlowNode::new(kind, &id, &label);
        let sel = self.selected.min(self.flow.nodes.len().saturating_sub(1));
        if let Some(prev) = self.flow.nodes.get_mut(sel) {
            if kind == NodeKind::Scene {
                if prev.kind == NodeKind::Scene {
                    prev.next = id.clone();
                } else {
                    node.back = prev.id.clone();
                }
            } else if matches!(prev.kind, NodeKind::Video | NodeKind::Image) && prev.next.is_empty()
            {
                prev.next = id.clone();
            }
        }
        if self.flow.entry.is_empty() {
            self.flow.entry = id.clone();
        }
        self.flow.nodes.push(node);
        self.selected = self.flow.nodes.len() - 1;
        self.status = format!("已添加节点 {id}（{}）", kind.label());
        self.mark_dirty();
    }

    fn delete_selected(&mut self) {
        if self.selected >= self.flow.nodes.len() {
            return;
        }
        let removed = self.flow.nodes.remove(self.selected);
        for node in &mut self.flow.nodes {
            if node.next == removed.id {
                node.next.clear();
            }
            if node.back == removed.id {
                node.back.clear();
            }
            for item in &mut node.items {
                if item.target == removed.id {
                    item.target.clear();
                }
            }
        }
        if self.flow.entry == removed.id {
            self.flow.entry = self
                .flow
                .nodes
                .first()
                .map(|n| n.id.clone())
                .unwrap_or_default();
        }
        self.selected = self.selected.min(self.flow.nodes.len().saturating_sub(1));
        self.status = format!("已删除节点 {}", removed.id);
        self.mark_dirty();
    }

    fn move_selected(&mut self, delta: isize) {
        let len = self.flow.nodes.len();
        if self.selected >= len {
            return;
        }
        let target = self.selected as isize + delta;
        if target < 0 || target >= len as isize {
            return;
        }
        self.flow.nodes.swap(self.selected, target as usize);
        self.selected = target as usize;
        self.mark_dirty();
    }

    // ------------------------------------------------------------ 面板

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("场景流程装配器");
            ui.separator();
            ui.label("流程");
            ui.add(egui::TextEdit::singleline(&mut self.path_text).desired_width(320.0));
            if ui.button("打开").clicked() {
                self.open_from_text();
            }
            if ui.button("保存").clicked() {
                self.save();
            }
            if ui.button("生成并校验").clicked() {
                self.build_and_check();
            }
            ui.separator();
            if ui.button("▶ 启动引擎").clicked() {
                self.start_engine();
            }
            if self.engine.is_some() && ui.button("■ 停止引擎").clicked() {
                self.stop_engine();
            }
            ui.checkbox(&mut self.release, "release");
            ui.separator();
            if self.dirty {
                ui.colored_label(Color32::from_rgb(255, 170, 80), "● 未保存");
            } else {
                ui.weak("已保存");
            }
            if self.issues.is_empty() {
                ui.colored_label(Color32::from_rgb(120, 200, 140), "校验通过");
            } else {
                ui.colored_label(
                    Color32::from_rgb(240, 110, 100),
                    format!("校验问题 {}", self.issues.len()),
                );
            }
        });
    }

    fn nodes_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("flow-nodes")
            .resizable(true)
            .default_size(270.0)
            .show(ui, |ui| {
                ui.heading("节点");
                ui.weak(format!("项目根: {}", self.root.display()));
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(ui.available_height() - 130.0)
                    .show(ui, |ui| {
                        for i in 0..self.flow.nodes.len() {
                            let node = &self.flow.nodes[i];
                            let entry = if node.id == self.flow.entry {
                                "▶ "
                            } else {
                                ""
                            };
                            let text = format!(
                                "{entry}{} · {}  [{}]",
                                node.kind.label(),
                                node.label,
                                node.id
                            );
                            if ui.selectable_label(self.selected == i, text).clicked() {
                                self.selected = i;
                            }
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("上移").clicked() {
                        self.move_selected(-1);
                    }
                    if ui.button("下移").clicked() {
                        self.move_selected(1);
                    }
                    if ui.button("删除").clicked() {
                        self.delete_selected();
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("add-kind")
                        .selected_text(self.add_kind.label())
                        .show_ui(ui, |ui| {
                            for k in NodeKind::ALL {
                                ui.selectable_value(&mut self.add_kind, k, k.label());
                            }
                        });
                    if ui.button("+ 添加节点").clicked() {
                        self.add_node();
                    }
                });
            });
    }

    fn inspector_panel(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        egui::Panel::right("flow-inspector")
            .resizable(true)
            .default_size(400.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    self.flow_props(ui, &mut changed);
                    ui.separator();
                    self.node_inspector(ui, &mut changed);
                    ui.separator();
                    self.info_section(ui);
                });
            });
        if changed {
            self.mark_dirty();
        }
    }

    fn flow_props(&mut self, ui: &mut egui::Ui, changed: &mut bool) {
        egui::CollapsingHeader::new("流程属性")
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("flow-props")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        row_text(ui, changed, "名称", &mut self.flow.name);
                        row_text(ui, changed, "标题", &mut self.flow.title);
                        row_text(ui, changed, "副标题", &mut self.flow.subtitle);
                        ui.label("入口");
                        let ids: Vec<String> =
                            self.flow.nodes.iter().map(|n| n.id.clone()).collect();
                        *changed |=
                            combo_ids(ui, "entry", &ids, &mut self.flow.entry, false, "（无）");
                        ui.end_row();
                    });
            });
    }

    fn node_inspector(&mut self, ui: &mut egui::Ui, changed: &mut bool) {
        let idx = self.selected;
        let ids: Vec<String> = self.flow.nodes.iter().map(|n| n.id.clone()).collect();
        let scene_ids: Vec<String> = self
            .flow
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Scene)
            .map(|n| n.id.clone())
            .collect();
        let Some(node) = self.flow.nodes.get_mut(idx) else {
            ui.weak("未选中节点");
            return;
        };
        ui.heading("节点属性");
        egui::Grid::new("node-basic")
            .num_columns(2)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                row_text(ui, changed, "ID", &mut node.id);
                row_text(ui, changed, "标签", &mut node.label);
                ui.label("类型");
                let mut kind = node.kind;
                egui::ComboBox::from_id_salt("node-kind")
                    .selected_text(format!("{}（{}）", kind.label(), kind.as_str()))
                    .show_ui(ui, |ui| {
                        for k in NodeKind::ALL {
                            if ui
                                .selectable_value(
                                    &mut kind,
                                    k,
                                    format!("{}（{}）", k.label(), k.as_str()),
                                )
                                .changed()
                            {
                                *changed = true;
                            }
                        }
                    });
                if kind != node.kind {
                    node.set_kind(kind);
                    *changed = true;
                }
                ui.end_row();
            });
        ui.separator();
        match node.kind {
            NodeKind::Video => {
                egui::Grid::new("node-video")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        row_text(ui, changed, "视频源", &mut node.source);
                        ui.label("单帧宽");
                        *changed |= ui
                            .add(
                                egui::DragValue::new(&mut node.cell_width)
                                    .range(64..=1024)
                                    .speed(8),
                            )
                            .changed();
                        ui.end_row();
                        row_f32(ui, changed, "淡入", &mut node.fade_in, 0.0..=10.0, 0.05);
                        row_f32(ui, changed, "淡出", &mut node.fade_out, 0.0..=10.0, 0.05);
                        row_f32(ui, changed, "音量", &mut node.volume, 0.0..=1.0, 0.02);
                        row_next(ui, changed, "播完去向", &ids, &mut node.next);
                    });
            }
            NodeKind::Image => {
                egui::Grid::new("node-image")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        row_text(ui, changed, "图片", &mut node.image);
                        row_f32(
                            ui,
                            changed,
                            "停留时长",
                            &mut node.duration,
                            0.1..=120.0,
                            0.1,
                        );
                        row_f32(ui, changed, "淡入", &mut node.fade_in, 0.0..=10.0, 0.05);
                        row_f32(ui, changed, "淡出", &mut node.fade_out, 0.0..=10.0, 0.05);
                        row_next(ui, changed, "播完去向", &ids, &mut node.next);
                    });
            }
            NodeKind::Menu => {
                egui::Grid::new("node-menu")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        row_text(ui, changed, "背景图", &mut node.background);
                        row_text(ui, changed, "提示文案", &mut node.hint);
                    });
                ui.separator();
                ui.label("菜单项");
                let mut remove: Option<usize> = None;
                for (i, item) in node.items.iter_mut().enumerate() {
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.strong(format!("{}.", i + 1));
                            *changed |= ui
                                .add(
                                    egui::TextEdit::singleline(&mut item.label)
                                        .desired_width(160.0),
                                )
                                .changed();
                            if ui.small_button("删除").clicked() {
                                remove = Some(i);
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("动作");
                            egui::ComboBox::from_id_salt(("item-action", i))
                                .selected_text(action_label(&item.action))
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_value(
                                            &mut item.action,
                                            "goto".to_string(),
                                            "goto：跳转节点",
                                        )
                                        .changed()
                                    {
                                        *changed = true;
                                    }
                                    if ui
                                        .selectable_value(
                                            &mut item.action,
                                            "toggle_sound".to_string(),
                                            "toggle_sound：音效开关",
                                        )
                                        .changed()
                                    {
                                        *changed = true;
                                    }
                                });
                        });
                        if item.action == "goto" {
                            ui.horizontal(|ui| {
                                ui.label("目标节点");
                                *changed |= combo_ids(
                                    ui,
                                    ("item-target", i),
                                    &ids,
                                    &mut item.target,
                                    false,
                                    "（无）",
                                );
                            });
                        } else {
                            ui.horizontal(|ui| {
                                ui.label("关闭态文案");
                                *changed |= ui
                                    .add(
                                        egui::TextEdit::singleline(&mut item.alt_label)
                                            .desired_width(160.0),
                                    )
                                    .changed();
                            });
                        }
                    });
                }
                if let Some(i) = remove {
                    node.items.remove(i);
                    *changed = true;
                }
                if ui.button("+ 添加菜单项").clicked() {
                    node.items.push(MenuItem {
                        label: "新菜单项".to_string(),
                        action: "goto".to_string(),
                        target: String::new(),
                        alt_label: String::new(),
                    });
                    *changed = true;
                }
            }
            NodeKind::Scene => {
                ui.label("暂停菜单（默认隐藏；Esc / 手柄 Start / 返回键唤出，唤出时场景世界暂停）");
                egui::Grid::new("node-scene")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        row_text(ui, changed, "场景文件", &mut node.scene);
                        row_text(ui, changed, "暂停菜单标题", &mut node.title);
                        row_text(ui, changed, "暂停菜单提示", &mut node.hint);
                        row_text(ui, changed, "返回按钮", &mut node.back_label);
                        ui.label("返回目标");
                        *changed |=
                            combo_ids(ui, "scene-back", &ids, &mut node.back, false, "（无）");
                        ui.end_row();
                        row_text(ui, changed, "下一场景按钮", &mut node.next_label);
                        ui.label("下一场景目标");
                        *changed |=
                            combo_ids(ui, "scene-next", &scene_ids, &mut node.next, true, "（无）");
                        ui.end_row();
                    });
            }
            NodeKind::Settings => settings_inspector(ui, changed, node, &ids),
        }
    }

    fn info_section(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("时间线（线性前缀）")
            .default_open(true)
            .show(ui, |ui| {
                ui.monospace(self.timeline.trim_end());
            });
        egui::CollapsingHeader::new(format!("校验问题（{}）", self.issues.len()))
            .default_open(true)
            .show(ui, |ui| {
                if self.issues.is_empty() {
                    ui.colored_label(
                        Color32::from_rgb(120, 200, 140),
                        "无问题：可以生成并启动引擎",
                    );
                } else {
                    for issue in &self.issues {
                        ui.colored_label(Color32::from_rgb(240, 110, 100), format!("• {issue}"));
                    }
                }
            });
    }
}

impl eframe::App for FlowApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_engine();
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("flow-toolbar").show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("flow-status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.status);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(format!("{} 个节点", self.flow.nodes.len()));
                });
            });
        });
        self.nodes_panel(ui);
        self.inspector_panel(ui);
        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(clicked) = draw_flow_canvas(ui, &self.flow, self.selected) {
                self.selected = clicked;
            }
        });
    }
}

// ---------------------------------------------------------------- 辅助函数

/// 宽松载入：只解析 JSON 不校验，让 GUI 能打开带问题的流程并在右侧列出问题。
fn load_lenient(path: &Path) -> Result<Flow, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("解析 {} 失败: {e}", path.display()))
}
