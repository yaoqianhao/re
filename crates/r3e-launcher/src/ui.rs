use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use eframe::egui::{self, Color32, ColorImage, Context, FontData, FontDefinitions, FontFamily};
use eframe::egui::{Pos2, Rect, Sense, TextureHandle, TextureOptions};

use crate::jobs::{open_with_system, JobAction, JobManager, JobMessage, JobRequest};
use crate::profile::{
    default_output_dir, resolve_output_dir, scan_models, ModelAsset, RenderProfile, SizePreset,
    VIEW_NAMES,
};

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
    profile: RenderProfile,
    output_dir: String,
    jobs: JobManager,
    status: TaskStatus,
    notice: Option<String>,
    artifacts: Option<crate::jobs::JobArtifacts>,
    preview_path: Option<PathBuf>,
    preview_texture: Option<TextureHandle>,
    preview_error: Option<String>,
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
        Self {
            root,
            models,
            scan_error,
            filter: String::new(),
            selected_model,
            selected_variant,
            profile: RenderProfile::default(),
            output_dir,
            jobs: JobManager::new(),
            status: TaskStatus::Idle,
            notice: None,
            artifacts: None,
            preview_path: None,
            preview_texture: None,
            preview_error: None,
            log_lines: Vec::new(),
        }
    }

    fn selected_variant_name(&self) -> Option<String> {
        let model = self.models.get(self.selected_model?)?;
        model
            .variants
            .get(self.selected_variant)
            .map(|variant| variant.name.clone())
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
        let Some(variant) = self.selected_variant_name() else {
            self.notice = Some("当前模型没有可用变体".to_owned());
            return;
        };
        let views = match action {
            JobAction::Gif => vec!["iso".to_owned()],
            JobAction::Engine => vec!["front".to_owned()],
            JobAction::Capture | JobAction::Both => self.profile.selected_views(),
        };
        if views.is_empty() {
            self.notice = Some("请至少选择一个视图".to_owned());
            return;
        }
        if self.output_dir.trim().is_empty() {
            self.notice = Some("输出目录不能为空".to_owned());
            return;
        }
        if self.profile.width == 0 || self.profile.height == 0 {
            self.notice = Some("分辨率宽和高必须大于零".to_owned());
            return;
        }
        let request = JobRequest {
            action,
            root: self.root.clone(),
            model: self.models[model_index].name.clone(),
            variant,
            out_dir: resolve_output_dir(&self.root, &self.output_dir),
            width: self.profile.width,
            height: self.profile.height,
            views,
            postfx: self.profile.postfx(),
        };
        match self.jobs.start(request, context) {
            Ok(()) => {
                self.notice = None;
                self.status = TaskStatus::Running(format!("正在{}", action.label()));
                self.artifacts = None;
                self.preview_path = None;
                self.preview_texture = None;
                self.preview_error = None;
                self.log_lines.clear();
            }
            Err(error) => self.notice = Some(error),
        }
    }

    fn receive_jobs(&mut self, context: &Context) {
        for message in self.jobs.drain_messages() {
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
                let filter = self.filter.to_lowercase();
                let visible: Vec<usize> = self
                    .models
                    .iter()
                    .enumerate()
                    .filter(|(_, model)| model.name.to_lowercase().contains(&filter))
                    .map(|(index, _)| index)
                    .collect();
                egui::ScrollArea::vertical()
                    .id_salt("model_list")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if visible.is_empty() {
                            ui.label("没有匹配的模型");
                        }
                        for index in visible {
                            let selected = self.selected_model == Some(index);
                            if ui
                                .selectable_label(selected, &self.models[index].name)
                                .clicked()
                            {
                                self.select_model(index);
                            }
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
                ui.horizontal(|ui| {
                    if ui.button("启动引擎").clicked() {
                        self.start_job(JobAction::Engine, context);
                    }
                    if ui.button("打开产物目录").clicked() {
                        self.open_output_dir();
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
            self.show_preview(ui, preview_height);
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
                let selected = self.preview_path.as_ref() == Some(&png.path);
                if ui.selectable_label(selected, &png.view).clicked() {
                    self.load_preview(context, png.path);
                }
            }
            if let Some(gif) = artifacts.gif {
                if ui.button("打开 GIF").clicked() {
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

fn drag_value(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(value).speed(0.01).range(range));
    });
}

fn load_color_image(path: &Path) -> Result<ColorImage, String> {
    let image = image::open(path)
        .map_err(|error| format!("读取图片 {} 失败：{error}", path.display()))?
        .to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, image.as_raw()))
}

/// 微软雅黑优先；失败时按需求退回 Segoe UI，再交给 egui 默认字体。
fn install_chinese_font(context: &Context) {
    let candidates = [
        ("microsoft_yahei", r"C:\Windows\Fonts\msyh.ttc"),
        ("segoe_ui", r"C:\Windows\Fonts\segoeui.ttf"),
    ];
    for (name, path) in candidates {
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        let mut definitions = FontDefinitions::default();
        definitions
            .font_data
            .insert(name.to_owned(), FontData::from_owned(bytes).into());
        definitions
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, name.to_owned());
        context.set_fonts(definitions);
        break;
    }
}
