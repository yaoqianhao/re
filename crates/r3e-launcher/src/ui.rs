use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, Color32, Context};
use eframe::egui::{TextureHandle, TextureOptions};

use crate::filepick::{FilePicker, PickKind};
use crate::gifplayer::GifPlayer;
use crate::jobs::{
    open_directory, open_with_system, JobAction, JobManager, JobMessage, JobRequest,
};
use crate::liveview::LivePanel;
use crate::profile::{
    default_models_root, default_output_dir, list_profiles, load_profile, load_settings,
    models_root_text, profiles_dir, resolve_output_dir, save_profile, save_settings, scan_models,
    LauncherSettings, LightSettings, ModelAsset, RenderProfile, VIEW_NAMES,
};
use crate::scenes::ScenePicker;
use crate::widgets::{
    drag_value, install_chinese_font, load_color_image, show_png_preview, show_size_controls,
};

const TONEMAPS: [&str; 5] = ["none", "reinhard", "aces", "neutral", "agx"];
const VIEW_LABELS: [&str; 5] = ["正面", "等轴", "顶部", "侧面", "背面"];

#[path = "ui_anim.rs"]
mod ui_anim;
#[path = "ui_console.rs"]
mod ui_console;
#[path = "ui_effects.rs"]
mod ui_effects;
#[path = "ui_left.rs"]
mod ui_left;
#[path = "ui_lights.rs"]
mod ui_lights;
#[path = "ui_live.rs"]
mod ui_live;
#[path = "ui_models.rs"]
mod ui_models;
#[path = "ui_motion.rs"]
mod ui_motion;
#[path = "ui_scene.rs"]
mod ui_scene;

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
    /// 模型库根目录（文本框内容，绝对路径或相对仓库根）。
    models_root: String,
    /// 「模型库目录 / 单个模型文件」共用的选择器（与场景选择器分开，互不打断）。
    models_picker: FilePicker,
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
    /// 内嵌实时预览（wgpu 31 同进程）：引擎渲进原生纹理，画面贴在中间栏。
    live: LivePanel,
    /// `--live-autostart`：第一帧自动进入内嵌预览（真机验收入口）。
    autostart_live: Option<PathBuf>,
    /// `--live-model PATH`：第一帧直接用单个 glb/gltf/fbx 起预览（单文件通道的验收入口）。
    autostart_model: Option<PathBuf>,
    /// `--live-size WxH`：覆盖预览渲染尺寸（4K/8K、竖屏的验收入口）。
    live_size_override: Option<(u32, u32)>,
    /// `--live-anim-clip NAME[:SEC]`：预览起来后切到该片段并停在 `SEC`（验收入口）。
    pending_anim: Option<(String, f32)>,
    /// 可选加载的场景（磁盘扫描）+ 选择状态，见 `scenes.rs`。
    scene: ScenePicker,
    /// 底部「引擎控制台」（`ui_console.rs`）。
    console: ui_console::Console,
    /// 左栏「资产 / 特效」两页的状态与分页选择（`ui_effects.rs`）。
    effects: ui_effects::EffectsPanel,
    /// 动作运动模板配置（P2：写回模式 / 接触旋转，`ui_motion.rs`）。
    motion: ui_motion::MotionPanel,
}

impl LauncherApp {
    pub fn new(context: &eframe::CreationContext<'_>, root: PathBuf) -> Self {
        install_chinese_font(&context.egui_ctx);
        // 模型库根目录可配置（`_ref/launcher_settings.json`），空/缺失回落默认目录。
        let settings = load_settings(&root);
        let motion = ui_motion::MotionPanel::from_settings(&settings);
        let models_root = if settings.models_root.trim().is_empty() {
            models_root_text(&root, &default_models_root(&root))
        } else {
            settings.models_root
        };
        let (models, scan_error) = match scan_models(&resolve_output_dir(&root, &models_root)) {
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
        // 内嵌预览用 eframe 的 wgpu 设备（wgpu 31，与引擎同源），不是另开一份。
        let mut live = LivePanel::default();
        live.set_gpu(context.wgpu_render_state.clone());
        // 场景清单启动时扫一次（IO 只发生在这里 / 刷新 / 任务结束）。
        let mut scene = ScenePicker::default();
        scene.refresh(&root, &output_dir);
        Self {
            root,
            models,
            scan_error,
            models_root,
            models_picker: FilePicker::default(),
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
            live,
            autostart_live: None,
            autostart_model: None,
            live_size_override: None,
            pending_anim: None,
            scene,
            console: ui_console::Console::default(),
            effects: ui_effects::EffectsPanel::default(),
            motion,
        }
    }

    /// 覆盖预览渲染尺寸（`--live-size` 用；不传则用参数面板里的宽高）。
    pub fn set_live_size(&mut self, size: (u32, u32)) {
        self.live_size_override = Some(size);
    }

    /// 让下一帧直接开始内嵌预览（`--live-autostart` 用）。
    pub fn autostart_live(&mut self, scene: PathBuf) {
        self.autostart_live = Some(scene);
    }

    /// 让下一帧直接用单个模型文件起预览（`--live-model` 用）。
    pub fn autostart_model(&mut self, model: PathBuf) {
        self.autostart_model = Some(model);
    }

    /// 验收模式：内嵌预览渲 30 帧后写 PNG 并退出（`--live-capture` 用）。
    pub fn set_live_capture(&mut self, path: PathBuf) {
        self.live.set_capture(path, 30);
    }

    fn select_model(&mut self, index: usize) {
        if self.selected_model == Some(index) {
            return;
        }
        self.selected_model = Some(index);
        self.selected_variant = self.models[index].default_variant();
    }

    // 单文件模型 / 场景热切换的方法都在 `ui_live.rs`（`mod ui_live`），
    // 模型库配置与选择器在 `ui_models.rs`（`mod ui_models`）。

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
            scene: None,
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
            JobAction::Engine | JobAction::RpcPostfx | JobAction::Scene => vec!["front".to_owned()],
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
            // 启动引擎直连「当前预览 / 选中的场景」，没有再回落到 r1 截屏。
            // 都为 None 时交给引擎自己的默认场景（`assets/scene.json`）。
            scene: (action == JobAction::Engine)
                .then(|| {
                    self.scene
                        .current
                        .clone()
                        .or_else(|| self.scene.pick.clone())
                })
                .flatten(),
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
                    let succeeded = report.result.is_ok();
                    // 任务可能刚写出新的场景 JSON，清单跟着更新一次。
                    self.refresh_scenes();
                    self.status = match report.result {
                        Ok(message) => TaskStatus::Success(message),
                        Err(message) => TaskStatus::Failed(message),
                    };
                    // 「内嵌预览」先补场景：任务成功后紧接着把预览拉起来。
                    if succeeded && self.live.pending() {
                        self.live.clear_pending();
                        if let Some(scene) = self
                            .selected_model
                            .and_then(|index| self.live_scene_path(index))
                        {
                            if scene.is_file() {
                                self.start_live_with(&scene);
                            }
                        }
                    }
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

    fn show_parameters(&mut self, ui: &mut egui::Ui) {
        egui::Panel::right("parameters_panel")
            .resizable(true)
            .default_size(310.0)
            .min_size(250.0)
            .show(ui, |ui| {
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
                            self.start_job(action, ui.ctx());
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.button("启动引擎").clicked() {
                        self.start_job(JobAction::Engine, ui.ctx());
                    }
                    if ui.button("启动引擎（可调参）").clicked() {
                        self.start_engine_with_rpc(ui.ctx());
                    }
                    if ui.button("打开产物目录").clicked() {
                        self.open_output_dir();
                    }
                });
                // 内嵌实时预览：引擎以子进程跑，画面收回本窗口（P4-B）。
                if self.live.controls(ui) {
                    self.begin_live(ui.ctx());
                }
                // 预览开着时换模型：左栏选中哪个就切哪个（单文件模型直接按 glb 起）。
                if self.live.is_active()
                    && ui
                        .button("加载选中模型")
                        .on_hover_text("把左栏选中的模型热切换到当前预览（也可在控制台敲 :model）")
                        .clicked()
                {
                    self.reload_live_selected();
                }
                ui.horizontal(|ui| {
                    ui.label("RPC 端口");
                    ui.add(egui::DragValue::new(&mut self.rpc_port).range(1..=65535));
                    ui.label("令牌");
                    ui.add(egui::TextEdit::singleline(&mut self.rpc_token).desired_width(60.0));
                    if ui.button("应用后处理").clicked() {
                        self.start_job(JobAction::RpcPostfx, ui.ctx());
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
                        self.start_batch(JobAction::Capture, ui.ctx());
                    }
                    let gif = if count > 0 {
                        format!("批量 GIF（{count}）")
                    } else {
                        "批量 GIF（筛选结果）".to_owned()
                    };
                    if ui.button(gif).clicked() {
                        self.start_batch(JobAction::Gif, ui.ctx());
                    }
                    if ui.button("生成联系表").clicked() {
                        self.start_contact_sheet(ui.ctx());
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
                        show_size_controls(
                            ui,
                            &mut self.profile.size_preset,
                            &mut self.profile.width,
                            &mut self.profile.height,
                        );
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
                        self.show_light_parameters(ui);
                        ui.separator();
                        self.show_animation_parameters(ui);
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

    fn open_output_dir(&mut self) {
        let directory = resolve_output_dir(&self.root, &self.output_dir);
        // 目录统一走 `open_directory`：它不经 shell，创建失败也能带出原因。
        if let Err(error) = open_directory(&directory) {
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

    fn show_center(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            // 面板 API 收 &mut Ui，但贴图 / 重绘仍走 Context：在闭包入口取一次。
            let context = ui.ctx().clone();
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
            if let Some(status) = self.live.status_line() {
                ui.colored_label(Color32::YELLOW, status);
            }
            ui.separator();
            self.show_scene_bar(ui);
            self.show_artifact_buttons(&context, ui);
            ui.add_space(6.0);
            let preview_height = (ui.available_height() - 220.0).max(90.0);
            if self.live.is_active() {
                // 面板参数每帧下发一次；预览侧按值比对，只有变了才写进场景。
                let panel = self.profile.postfx().to_scene();
                let lights = self.profile.lights.to_preview();
                self.live
                    .show_viewport(ui, preview_height, &context, Some(panel), Some(lights));
            } else {
                let mut drawn_gif = false;
                if self.show_gif {
                    if let Some(player) = self.gif.as_mut() {
                        player.show(ui, preview_height);
                        drawn_gif = true;
                    }
                }
                if !drawn_gif {
                    show_png_preview(
                        ui,
                        preview_height,
                        self.preview_texture.as_ref(),
                        self.preview_error
                            .as_deref()
                            .unwrap_or("点击上方视图，在此预览 PNG；或点「内嵌预览」实时渲染"),
                    );
                }
            }
            ui.separator();
            self.show_bottom_tabs(ui);
        });
        if self.jobs.is_running() {
            ui.ctx().request_repaint_after(Duration::from_millis(120));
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
}

impl eframe::App for LauncherApp {
    /// 0.38 起把「后台消息 / 逻辑」与「画 UI」拆开：这里只收抓图与预览进程的消息。
    fn logic(&mut self, context: &Context, _frame: &mut eframe::Frame) {
        self.receive_jobs(context);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Some(scene) = self.autostart_live.take() {
            self.start_live_with(&scene);
        }
        if let Some(model) = self.autostart_model.take() {
            self.start_live_model(&model);
        }
        // 命令行的动画覆盖排在这里：预览刚在上面装配完，实例才存在。
        self.apply_pending_anim();
        self.apply_pending_effect();
        self.show_left(ui);
        self.show_parameters(ui);
        self.show_center(ui);
    }
}
