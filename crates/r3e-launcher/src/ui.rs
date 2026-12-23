use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, Color32, Context};
use eframe::egui::{Pos2, Rect, Sense, TextureHandle, TextureOptions};

use crate::gifplayer::GifPlayer;
use crate::jobs::{open_with_system, JobAction, JobManager, JobMessage, JobRequest};
use crate::profile::{
    default_output_dir, list_profiles, load_profile, profiles_dir, resolve_output_dir,
    save_profile, scan_models, ModelAsset, RenderProfile, SizePreset, VIEW_NAMES,
};
use crate::widgets::{drag_value, install_chinese_font, load_color_image};

const TONEMAPS: [&str; 5] = ["none", "reinhard", "aces", "neutral", "agx"];
const SIZE_PRESETS: [SizePreset; 4] = [
    SizePreset::Hd,
    SizePreset::Small,
    SizePreset::FullHd,
    SizePreset::Custom,
];
const VIEW_LABELS: [&str; 5] = ["正面", "等轴", "顶部", "侧面", "背面"];

enum TaskStatus {
    Idle,
    Running(String),
    Success(String),
    Failed(String),
}

impl TaskStatus {
    fn text(&self) -> String {
        match self {
            Self::Idle => "状态：空闲".to_owned(),
            Self::Running(message) => format!("状态：运行中 — {message}"),
            Self::Success(message) => format!("状态：成功 — {message}"),
            Self::Failed(message) => format!("状态：失败 — {message}"),
        }
    }

    fn is_running(&self) -> bool {
        matches!(self, Self::Running(_))
    }
}

pub struct LauncherApp {
    root: PathBuf,
    models: Vec<ModelAsset>,
    scan_error: Option<String>,
    filter: String,
    selected_model: Option<usize>,
    selected_variant: usize,
    /// 批量任务的勾选集合（模型下标）。
    batch: BTreeSet<usize>,
    profile: RenderProfile,
    profile_name: String,
    profile_list: Vec<String>,
    /// 下拉里当前选中的存档名。
    profile_pick: String,
    output_dir: String,
    jobs: JobManager,
    status: TaskStatus,
    notice: Option<String>,
    artifacts: Option<crate::jobs::JobArtifacts>,
    preview_path: Option<PathBuf>,
    preview_texture: Option<TextureHandle>,
    preview_error: Option<String>,
    /// 界面内播放的 GIF（点了「播放 GIF」才有）。
    gif: Option<GifPlayer>,
    /// 预览区当前显示 GIF 而不是 PNG。
    show_gif: bool,
    /// 引擎 RPC 端口（0 = 不启用编辑器桥）与握手令牌。
    rpc_port: u16,
    rpc_token: String,
    log_lines: Vec<String>,
}

impl LauncherApp {
    pub fn new(context: &eframe::CreationContext<'_>, root: PathBuf) -> Self {
        install_chinese_font(&context.egui_ctx);
        let (models, scan_error) =
            match scan_models(&root.join("glTF-Sample-Assets").join("Models")) {
                Ok(models) => (models, None),
                Err(error) => (Vec::new(), Some(error)),
            };
        let (selected_model, selected_variant) = if models.is_empty() {
            (None, 0)
        } else {
            (Some(0), models[0].default_variant())
        };
        let output_dir = default_output_dir(&root).to_string_lossy().into_owned();
        let profile_list = list_profiles(&root);
        Self {
            root,
            models,
            scan_error,
            filter: String::new(),
            selected_model,
            selected_variant,
            batch: BTreeSet::new(),
            profile: RenderProfile::default(),
            profile_name: "default".to_owned(),
            profile_list,
            profile_pick: String::new(),
            output_dir,
            jobs: JobManager::new(),
            status: TaskStatus::Idle,
            notice: None,
            artifacts: None,
            preview_path: None,
            preview_texture: None,
            preview_error: None,
            gif: None,
            show_gif: false,
            rpc_port: crate::jobs::DEFAULT_RPC_PORT,
            rpc_token: "dev".to_owned(),
            log_lines: Vec::new(),
        }
    }

    fn select_model(&mut self, index: usize) {
        if self.selected_model == Some(index) {
            return;
        }
        self.selected_model = Some(index);
        self.selected_variant = self.models[index].default_variant();
    }

    fn start_job(&mut self, action: JobAction, context: &Context) {
        if self.jobs.is_running() {
            self.notice = Some("已有抓图任务运行中，请等待完成或先取消".to_owned());
            return;
        }
        let Some(model_index) = self.selected_model else {
            self.notice = Some("请先选择一个模型".to_owned());
            return;
        };
        let request = match self.build_request(model_index, action) {
            Ok(request) => request,
            Err(error) => {
                self.notice = Some(error);
                return;
            }
        };
        match self.jobs.start(request, context) {
            Ok(()) => self.reset_for_job(action.label()),
            Err(error) => self.notice = Some(error),
        }
    }

    /// 批量：对勾选的模型（没勾选时对当前筛选结果）串行跑同一种动作。
    fn start_batch(&mut self, action: JobAction, context: &Context) {
        if self.jobs.is_running() {
            self.notice = Some("已有抓图任务运行中，请等待完成或先取消".to_owned());
            return;
        }
        let indices: Vec<usize> = if self.batch.is_empty() {
            self.filtered_indices()
        } else {
            self.batch.iter().copied().collect()
        };
        if indices.is_empty() {
            self.notice = Some("没有可批量的模型：先勾选左侧模型，或让筛选框有结果".to_owned());
            return;
        }
        let mut requests = Vec::with_capacity(indices.len());
        for index in indices {
            match self.build_request(index, action) {
                Ok(request) => requests.push(request),
                Err(error) => {
                    self.notice = Some(error);
                    return;
                }
            }
        }
        let label = format!("批量{}（{} 个模型）", action.label(), requests.len());
        match self.jobs.start_batch(requests, context) {
            Ok(()) => self.reset_for_job(&label),
            Err(error) => self.notice = Some(error),
        }
    }

    /// 启动交互引擎并打开 RPC：端口先由启动器占一个（`--rpc-port 0` 的真实端口
    /// 不会回报给启动器），之后「应用后处理」就打到这个端口。
    fn start_engine_with_rpc(&mut self, context: &Context) {
        self.rpc_port = crate::jobs::pick_free_port();
        self.start_job(JobAction::Engine, context);
    }

    /// 联系表：把当前输出目录里已有的抓图拼成一张表，列 = 参数面板勾选的视图。
    fn start_contact_sheet(&mut self, context: &Context) {
        if self.jobs.is_running() {
            self.notice = Some("已有任务运行中，请等待完成或先取消".to_owned());
            return;
        }
        let views = self.profile.selected_views();
        if views.is_empty() {
            self.notice = Some("请至少勾选一个视图（它就是联系表的列）".to_owned());
            return;
        }
        if self.output_dir.trim().is_empty() {
            self.notice = Some("输出目录不能为空".to_owned());
            return;
        }
        // 勾了模型就只拼这些，没勾就交给脚本按目录里的产物走。
        let sheet_models: Vec<String> = self
            .batch
            .iter()
            .filter_map(|index| self.models.get(*index))
            .map(|model| model.name.clone())
            .collect();
        let request = JobRequest {
            action: JobAction::ContactSheet,
            root: self.root.clone(),
            model: String::new(),
            variant: String::new(),
            out_dir: resolve_output_dir(&self.root, &self.output_dir),
            width: self.profile.width,
            height: self.profile.height,
            views,
            postfx: self.profile.postfx(),
            sheet_models,
            rpc_port: self.rpc_port,
            rpc_token: self.rpc_token.clone(),
        };
        match self.jobs.start(request, context) {
            Ok(()) => self.reset_for_job(JobAction::ContactSheet.label()),
            Err(error) => self.notice = Some(error),
        }
    }

    fn build_request(&self, model_index: usize, action: JobAction) -> Result<JobRequest, String> {
        let model = self
            .models
            .get(model_index)
            .ok_or_else(|| "模型下标失效".to_owned())?;
        let variant = model
            .variants
            .get(
                if model_index == self.selected_model.unwrap_or(usize::MAX) {
                    self.selected_variant
                } else {
                    model.default_variant()
                },
            )
            .ok_or_else(|| format!("模型 {} 没有可用变体", model.name))?;
        let views = match action {
            JobAction::Gif => vec!["iso".to_owned()],
            JobAction::Engine | JobAction::RpcPostfx => vec!["front".to_owned()],
            JobAction::Capture | JobAction::Both => self.profile.selected_views(),
            // 联系表由 start_contact_sheet 单独构造请求，不走这里。
            JobAction::ContactSheet => self.profile.selected_views(),
        };
        if views.is_empty() {
            return Err("请至少选择一个视图".to_owned());
        }
        if self.output_dir.trim().is_empty() {
            return Err("输出目录不能为空".to_owned());
        }
        if self.profile.width == 0 || self.profile.height == 0 {
            return Err("分辨率宽和高必须大于零".to_owned());
        }
        Ok(JobRequest {
            action,
            root: self.root.clone(),
            model: model.name.clone(),
            variant: variant.name.clone(),
            out_dir: resolve_output_dir(&self.root, &self.output_dir),
            width: self.profile.width,
            height: self.profile.height,
            views,
            postfx: self.profile.postfx(),
            sheet_models: Vec::new(),
            rpc_port: self.rpc_port,
            rpc_token: self.rpc_token.clone(),
        })
    }

    fn reset_for_job(&mut self, label: &str) {
        self.notice = None;
        self.status = TaskStatus::Running(label.to_owned());
        self.artifacts = None;
        self.preview_path = None;
        self.preview_texture = None;
        self.preview_error = None;
        self.gif = None;
        self.show_gif = false;
        self.log_lines.clear();
    }

    fn filtered_indices(&self) -> Vec<usize> {
        let filter = self.filter.to_lowercase();
        self.models
            .iter()
            .enumerate()
            .filter(|(_, model)| model.name.to_lowercase().contains(&filter))
            .map(|(index, _)| index)
            .collect()
    }

    fn receive_jobs(&mut self, context: &Context) {
        for message in self.jobs.drain_messages(context) {
            match message {
                JobMessage::Progress(message) => self.status = TaskStatus::Running(message),
                JobMessage::Log(log) => {
                    self.log_lines = if log.is_empty() {
                        Vec::new()
                    } else {
                        log.lines().map(str::to_owned).collect()
                    };
                }
                JobMessage::Finished(report) => {
                    self.status = match report.result {
                        Ok(message) => TaskStatus::Success(message),
                        Err(message) => TaskStatus::Failed(message),
                    };
                    if let Some(artifacts) = report.artifacts {
                        let first_png = artifacts.pngs.first().map(|png| png.path.clone());
                        self.artifacts = Some(artifacts);
                        if let Some(path) = first_png {
                            self.load_preview(context, path);
                        }
                    }
                }
            }
        }
    }

    fn load_preview(&mut self, context: &Context, path: PathBuf) {
        self.preview_path = Some(path.clone());
        self.preview_error = None;
        match load_color_image(&path) {
            Ok(image) => {
                self.preview_texture = Some(context.load_texture(
                    path.to_string_lossy(),
                    image,
                    TextureOptions::LINEAR,
                ));
            }
            Err(error) => {
                self.preview_texture = None;
                self.preview_error = Some(error);
            }
        }
    }

    fn show_left(&mut self, context: &Context) {
        egui::SidePanel::left("assets_panel")
            .resizable(true)
            .default_width(235.0)
            .min_width(180.0)
            .show(context, |ui| {
                ui.heading("资产");
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("输入模型名过滤")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(8.0);
                if let Some(model_index) = self.selected_model {
                    let model = &self.models[model_index];
                    ui.label(format!("当前：{}", model.name));
                    let mut variant_index = self.selected_variant;
                    egui::ComboBox::from_label("变体")
                        .selected_text(
                            model
                                .variants
                                .get(variant_index)
                                .map(|variant| variant.name.as_str())
                                .unwrap_or("无可用变体"),
                        )
                        .width(170.0)
                        .show_ui(ui, |ui| {
                            for (index, variant) in model.variants.iter().enumerate() {
                                let format_label = if variant.has_glb { "GLB" } else { "glTF" };
                                ui.selectable_value(
                                    &mut variant_index,
                                    index,
                                    format!("{}（{format_label}）", variant.name),
                                );
                            }
                        });
                    self.selected_variant = variant_index;
                }
                if let Some(error) = &self.scan_error {
                    ui.colored_label(Color32::LIGHT_RED, error);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("全选筛选结果").clicked() {
                        let indices = self.filtered_indices();
                        self.batch.extend(indices);
                    }
                    if ui.button("清空勾选").clicked() {
                        self.batch.clear();
                    }
                    ui.label(format!("已选 {}", self.batch.len()));
                });
                let visible = self.filtered_indices();
                egui::ScrollArea::vertical()
                    .id_salt("model_list")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if visible.is_empty() {
                            ui.label("没有匹配的模型");
                        }
                        for index in visible {
                            let name = self.models[index].name.clone();
                            ui.horizontal(|ui| {
                                // 勾选框是批量任务的选择集，点名字是「看这个模型」，两者独立。
                                let mut checked = self.batch.contains(&index);
                                if ui.checkbox(&mut checked, "").changed() {
                                    if checked {
                                        self.batch.insert(index);
                                    } else {
                                        self.batch.remove(&index);
                                    }
                                }
                                let selected = self.selected_model == Some(index);
                                if ui.selectable_label(selected, &name).clicked() {
                                    self.select_model(index);
                                }
                            });
                        }
                    });
            });
    }

    fn show_parameters(&mut self, context: &Context) {
        egui::SidePanel::right("parameters_panel")
            .resizable(true)
            .default_width(310.0)
            .min_width(275.0)
            .show(context, |ui| {
                ui.heading("参数");
                ui.label("输出目录");
                ui.add(
                    egui::TextEdit::singleline(&mut self.output_dir).desired_width(f32::INFINITY),
                );
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    for (label, action) in [
                        ("截屏", JobAction::Capture),
                        ("抓 GIF", JobAction::Gif),
                        ("截屏 + GIF", JobAction::Both),
                    ] {
                        if ui.button(label).clicked() {
                            self.start_job(action, context);
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.button("启动引擎").clicked() {
                        self.start_job(JobAction::Engine, context);
                    }
                    if ui.button("启动引擎（可调参）").clicked() {
                        self.start_engine_with_rpc(context);
                    }
                    if ui.button("打开产物目录").clicked() {
                        self.open_output_dir();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("RPC 端口");
                    ui.add(egui::DragValue::new(&mut self.rpc_port).range(1..=65535));
                    ui.label("令牌");
                    ui.add(egui::TextEdit::singleline(&mut self.rpc_token).desired_width(60.0));
                    if ui.button("应用后处理").clicked() {
                        self.start_job(JobAction::RpcPostfx, context);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let count = self.batch.len();
                    let capture = if count > 0 {
                        format!("批量截屏（{count}）")
                    } else {
                        "批量截屏（筛选结果）".to_owned()
                    };
                    if ui.button(capture).clicked() {
                        self.start_batch(JobAction::Capture, context);
                    }
                    let gif = if count > 0 {
                        format!("批量 GIF（{count}）")
                    } else {
                        "批量 GIF（筛选结果）".to_owned()
                    };
                    if ui.button(gif).clicked() {
                        self.start_batch(JobAction::Gif, context);
                    }
                    if ui.button("生成联系表").clicked() {
                        self.start_contact_sheet(context);
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("参数档");
                    ui.add(egui::TextEdit::singleline(&mut self.profile_name).desired_width(110.0));
                    if ui.button("保存").clicked() {
                        self.save_current_profile();
                    }
                });
                ui.horizontal(|ui| {
                    let mut picked = self.profile_pick.clone();
                    egui::ComboBox::from_id_salt("profile_pick")
                        .selected_text(if picked.is_empty() {
                            "（无存档）".to_owned()
                        } else {
                            picked.clone()
                        })
                        .width(140.0)
                        .show_ui(ui, |ui| {
                            for name in self.profile_list.clone() {
                                ui.selectable_value(&mut picked, name.clone(), name);
                            }
                        });
                    self.profile_pick = picked;
                    if ui.button("加载").clicked() {
                        self.load_selected_profile();
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("parameter_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.show_size_controls(ui);
                        ui.add_space(8.0);
                        ui.label("视图");
                        for (index, name) in VIEW_NAMES.iter().enumerate() {
                            ui.checkbox(
                                &mut self.profile.views[index],
                                format!("{}（{name}）", VIEW_LABELS[index]),
                            );
                        }
                        ui.add_space(8.0);
                        egui::ComboBox::from_label("色调映射")
                            .selected_text(&self.profile.tonemap)
                            .show_ui(ui, |ui| {
                                for tonemap in TONEMAPS {
                                    ui.selectable_value(
                                        &mut self.profile.tonemap,
                                        tonemap.to_owned(),
                                        tonemap,
                                    );
                                }
                            });
                        ui.add(
                            egui::Slider::new(&mut self.profile.exposure, -8.0..=16.0).text("曝光"),
                        );
                        ui.separator();
                        ui.checkbox(&mut self.profile.bloom.enabled, "启用 Bloom");
                        drag_value(
                            ui,
                            "threshold",
                            &mut self.profile.bloom.threshold,
                            0.0..=64.0,
                        );
                        drag_value(ui, "knee", &mut self.profile.bloom.knee, 0.0..=8.0);
                        drag_value(
                            ui,
                            "intensity",
                            &mut self.profile.bloom.intensity,
                            0.0..=4.0,
                        );
                        ui.checkbox(&mut self.profile.fxaa, "启用 FXAA");
                        ui.separator();
                        ui.checkbox(&mut self.profile.ssao.enabled, "启用 SSAO");
                        drag_value(ui, "radius", &mut self.profile.ssao.radius, 0.0..=16.0);
                        drag_value(ui, "bias", &mut self.profile.ssao.bias, 0.0..=1.0);
                        drag_value(ui, "intensity", &mut self.profile.ssao.intensity, 0.0..=8.0);
                        ui.horizontal(|ui| {
                            ui.label("samples");
                            ui.add(
                                egui::DragValue::new(&mut self.profile.ssao.samples).range(1..=64),
                            );
                        });
                    });
            });
    }

    fn show_size_controls(&mut self, ui: &mut egui::Ui) {
        egui::ComboBox::from_label("分辨率")
            .selected_text(self.profile.size_preset.label())
            .show_ui(ui, |ui| {
                for preset in SIZE_PRESETS {
                    ui.selectable_value(&mut self.profile.size_preset, preset, preset.label());
                }
            });
        if let Some((width, height)) = self.profile.size_preset.resolution() {
            self.profile.width = width;
            self.profile.height = height;
        }
        ui.horizontal(|ui| {
            ui.label("宽");
            if ui
                .add(egui::DragValue::new(&mut self.profile.width).range(1..=7680))
                .changed()
            {
                self.profile.size_preset = SizePreset::Custom;
            }
            ui.label("高");
            if ui
                .add(egui::DragValue::new(&mut self.profile.height).range(1..=4320))
                .changed()
            {
                self.profile.size_preset = SizePreset::Custom;
            }
        });
    }

    fn open_output_dir(&mut self) {
        let directory = resolve_output_dir(&self.root, &self.output_dir);
        let result = fs::create_dir_all(&directory)
            .map_err(|error| format!("创建输出目录失败：{error}"))
            .and_then(|_| open_with_system(&directory));
        if let Err(error) = result {
            self.notice = Some(error);
        }
    }

    fn save_current_profile(&mut self) {
        match save_profile(&self.root, &self.profile_name, &self.profile) {
            Ok(path) => {
                self.profile_list = list_profiles(&self.root);
                self.profile_pick = self.profile_name.clone();
                self.notice = Some(format!("已保存参数档：{}", path.display()));
            }
            Err(error) => self.notice = Some(error),
        }
    }

    fn load_selected_profile(&mut self) {
        if self.profile_pick.is_empty() {
            self.notice = Some("没有可加载的参数档".to_owned());
            return;
        }
        let path = profiles_dir(&self.root).join(format!("{}.json", self.profile_pick));
        match load_profile(&path) {
            Ok(profile) => {
                self.profile = profile;
                self.profile_name = self.profile_pick.clone();
                self.notice = Some(format!("已加载参数档：{}", self.profile_pick));
            }
            Err(error) => self.notice = Some(error),
        }
    }

    fn show_center(&mut self, context: &Context) {
        egui::CentralPanel::default().show(context, |ui| {
            let model_name = self
                .selected_model
                .and_then(|index| self.models.get(index))
                .map(|model| model.name.as_str())
                .unwrap_or("未选择模型");
            ui.horizontal(|ui| {
                ui.heading(model_name);
                if self.status.is_running() {
                    ui.spinner();
                    if ui.button("取消").clicked() {
                        match self.jobs.cancel() {
                            Ok(()) => self.notice = Some("已请求取消任务".to_owned()),
                            Err(error) => self.notice = Some(error),
                        }
                    }
                }
            });
            ui.label(self.status.text());
            if let Some(notice) = &self.notice {
                ui.colored_label(Color32::YELLOW, notice);
            }
            ui.separator();
            self.show_artifact_buttons(context, ui);
            ui.add_space(6.0);
            let preview_height = (ui.available_height() - 220.0).max(90.0);
            let mut drawn_gif = false;
            if self.show_gif {
                if let Some(player) = self.gif.as_mut() {
                    player.show(ui, preview_height);
                    drawn_gif = true;
                }
            }
            if !drawn_gif {
                self.show_preview(ui, preview_height);
            }
            ui.separator();
            ui.label("进程日志（末尾 60 行）");
            egui::ScrollArea::vertical()
                .id_salt("process_log")
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if self.log_lines.is_empty() {
                        ui.label("暂无日志");
                    } else {
                        for line in &self.log_lines {
                            ui.label(line);
                        }
                    }
                });
        });
        if self.jobs.is_running() {
            context.request_repaint_after(Duration::from_millis(120));
        }
    }

    fn show_artifact_buttons(&mut self, context: &Context, ui: &mut egui::Ui) {
        let Some(artifacts) = self.artifacts.clone() else {
            ui.label("本次产物：暂无");
            return;
        };
        ui.label(format!(
            "本次产物：{} / {}",
            artifacts.model, artifacts.variant
        ));
        ui.horizontal_wrapped(|ui| {
            if artifacts.pngs.is_empty() {
                ui.label("没有可用 PNG");
            }
            for png in artifacts.pngs {
                let selected = self.preview_path.as_ref() == Some(&png.path) && !self.show_gif;
                if ui.selectable_label(selected, &png.view).clicked() {
                    self.show_gif = false;
                    self.load_preview(context, png.path);
                }
            }
            if let Some(gif) = artifacts.gif {
                if ui.button("界面播放").clicked() {
                    match GifPlayer::load(context, &gif) {
                        Ok(player) => {
                            self.gif = Some(player);
                            self.show_gif = true;
                        }
                        Err(error) => self.notice = Some(error),
                    }
                }
                if ui.button("用系统打开").clicked() {
                    if let Err(error) = open_with_system(&gif) {
                        self.notice = Some(error);
                    }
                }
            }
        });
    }

    fn show_preview(&mut self, ui: &mut egui::Ui, height: f32) {
        let size = egui::vec2(ui.available_width(), height);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter().rect_filled(rect, 4.0, Color32::from_gray(20));
        if let Some(texture) = &self.preview_texture {
            let texture_size = texture.size_vec2();
            let scale = (rect.width() / texture_size.x)
                .min(rect.height() / texture_size.y)
                .max(0.0001);
            let image_rect = Rect::from_center_size(rect.center(), texture_size * scale);
            ui.painter().image(
                texture.id(),
                image_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            return;
        }
        let message = self
            .preview_error
            .as_deref()
            .unwrap_or("点击上方视图，在此预览 PNG");
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            message,
            egui::FontId::proportional(16.0),
            Color32::GRAY,
        );
    }
}

impl eframe::App for LauncherApp {
    fn update(&mut self, context: &Context, _frame: &mut eframe::Frame) {
        self.receive_jobs(context);
        self.show_left(context);
        self.show_parameters(context);
        self.show_center(context);
    }
}
