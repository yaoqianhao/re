//! 角色工作台主窗口：左灯光预设/动作包，中引擎视口，右 neohuman 对齐面板。

use r3e_tool_kit::eframe;

use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, RichText};
use nh_body::BodyCatalog;
use nh_customize::face_shape::FaceShapeCatalog;
use r3e_tool_kit::r3e_runtime::preview_host::PreviewAnimCommand;
use r3e_tool_kit::{FilePicker, PickFilter, ToolViewport, ViewPreset};

use crate::bake;
use crate::panels::{self, Tab};
use crate::recipe::{to_scene_postfx, Preset, StudioRecipe};

#[derive(Clone, Default)]
pub struct Startup {
    pub model: Option<PathBuf>,
    pub recipe: Option<PathBuf>,
    pub preset: Option<String>,
    pub sets: Vec<(String, f32)>,
    pub export_dir: Option<PathBuf>,
    pub capture: Option<PathBuf>,
    /// 启动镜头预设：`full`（全身）/ `head`（头部）。
    pub view: Option<String>,
}

pub struct StudioApp {
    pub(crate) recipe: StudioRecipe,
    pub(crate) recipe_path: Option<PathBuf>,
    pub(crate) recipe_text: String,
    pub(crate) model_text: String,
    pub(crate) picker: FilePicker,
    pub(crate) viewport: ToolViewport,
    pub(crate) tab: Tab,
    pub(crate) status: String,
    pub(crate) new_slider_name: String,
    pub(crate) capture_path: String,
    pub(crate) capture_frames: Option<(u32, PathBuf)>,
    pub(crate) bake_out: String,
    pub(crate) bake_status: String,
    pub(crate) assets_dir: PathBuf,
    pub(crate) face_catalog: FaceShapeCatalog,
    pub(crate) body_catalog: BodyCatalog,
}

impl StudioApp {
    pub fn new(cc: &eframe::CreationContext<'_>, startup: Startup) -> Self {
        let mut viewport = ToolViewport::new();
        viewport.set_gpu(cc.wgpu_render_state.clone());
        let assets_dir = locate_assets_dir();
        let mut app = Self {
            recipe: StudioRecipe::default(),
            recipe_path: None,
            recipe_text: String::new(),
            model_text: String::new(),
            picker: FilePicker::default(),
            viewport,
            tab: Tab::Face,
            status: "选择基座模型/配方开始（基座素材见「基座/素材」页）".to_owned(),
            new_slider_name: String::new(),
            capture_path: String::new(),
            capture_frames: startup.capture.map(|path| (30, path)),
            bake_out: startup
                .export_dir
                .map(|path| path.display().to_string())
                .unwrap_or_default(),
            bake_status: String::new(),
            assets_dir,
            face_catalog: FaceShapeCatalog::default_human(),
            body_catalog: BodyCatalog::default_human(),
        };
        if let Some(spec) = startup.preset {
            match app.recipe.apply_face_preset_spec(&spec, &app.face_catalog) {
                Ok(message) => app.status = format!("已套用捏脸预设：{message}"),
                Err(error) => app.status = error,
            }
        }
        if let Some(recipe) = startup.recipe {
            app.load_recipe_with_fallback(&recipe);
        }
        for (id, value) in &startup.sets {
            match app
                .recipe
                .set_param(id, *value, &app.face_catalog, &app.body_catalog)
            {
                Ok(applied) => app.status = format!("参数：{id} = {applied}"),
                Err(error) => app.status = error,
            }
        }
        if !startup.sets.is_empty() {
            app.apply_view_controls();
        }
        let model = startup.model.or_else(|| {
            (!app.recipe.source_model.trim().is_empty())
                .then(|| PathBuf::from(&app.recipe.source_model))
                .filter(|path| path.is_file())
        });
        if let Some(model) = model {
            app.open_model(&model);
        } else if !app.viewport.is_active() {
            if let Some(default_base) = bake::default_base_asset(&app.assets_dir) {
                app.status = format!("未指定模型，已载入默认基座 {}", default_base.display());
                app.load_base(&default_base);
            }
        }
        if let Some(view) = startup.view.as_deref() {
            if let Some(preset) = parse_view_preset(view) {
                app.viewport.set_view_preset(preset);
            } else {
                app.status = format!("未知镜头 `{view}`（可用：full / head）");
            }
        }
        app
    }

    pub(crate) fn load_recipe_with_fallback(&mut self, path: &Path) {
        match StudioRecipe::load(path) {
            Ok((recipe, notes)) => {
                self.recipe = recipe;
                self.recipe_path = Some(path.to_path_buf());
                self.recipe_text = path.display().to_string();
                self.model_text = self.recipe.source_model.clone();
                self.status = format!(
                    "已载入配方 {}（{} 条对齐说明）",
                    path.display(),
                    notes.len()
                );
                let resolved = self.resolve_model_path(&self.recipe.source_model, Some(path));
                if let Some(model) = resolved {
                    self.recipe.source_model = model.display().to_string();
                    self.model_text = self.recipe.source_model.clone();
                    self.open_model(&model);
                } else if let Some(default_base) = bake::default_base_asset(&self.assets_dir) {
                    self.recipe.source_model = default_base.display().to_string();
                    self.model_text = self.recipe.source_model.clone();
                    self.status = format!(
                        "{}；配方源资产不可用，已回落到既有基座 {}",
                        self.status,
                        default_base.display()
                    );
                    self.open_model(&default_base);
                }
                self.apply_view_controls();
            }
            Err(error) => self.status = error,
        }
    }

    pub(crate) fn load_base(&mut self, path: &Path) {
        self.recipe.source_model = path.display().to_string();
        self.model_text = self.recipe.source_model.clone();
        self.open_model(path);
    }

    fn resolve_model_path(&self, text: &str, recipe_path: Option<&Path>) -> Option<PathBuf> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        let candidate = PathBuf::from(trimmed);
        if candidate.is_file() {
            return Some(candidate);
        }
        if candidate.is_absolute() {
            return None;
        }
        let candidates = [
            recipe_path.and_then(|path| path.parent().map(|dir| dir.join(&candidate))),
            Some(self.assets_dir.join(&candidate)),
        ];
        candidates.into_iter().flatten().find(|path| path.is_file())
    }

    fn save_recipe(&mut self) {
        self.recipe.source_model = self.model_text.trim().to_owned();
        let path = if self.recipe_text.trim().is_empty() {
            self.recipe_path.clone()
        } else {
            Some(PathBuf::from(self.recipe_text.trim()))
        };
        let Some(path) = path else {
            self.status = "请填写配方保存路径（.json）".to_owned();
            return;
        };
        match self.recipe.save(&path) {
            Ok(()) => {
                self.recipe_path = Some(path.clone());
                self.recipe_text = path.display().to_string();
                self.status = format!("配方已保存 {}", path.display());
            }
            Err(error) => self.status = error,
        }
    }

    pub(crate) fn open_model(&mut self, path: &Path) {
        self.model_text = path.display().to_string();
        match self.viewport.start_model(path) {
            Ok(()) => {
                self.status = format!("视口已载入 {}", path.display());
                self.apply_view_controls();
            }
            Err(error) => self.status = format!("模型预览失败：{error}"),
        }
    }

    pub(crate) fn apply_lights(&mut self) {
        let lights = self.recipe.lights;
        self.viewport.set_lights(lights.into());
        self.viewport
            .set_studio_rig(lights.fill_intensity, lights.rim_intensity);
    }

    pub(crate) fn apply_view_controls(&mut self) {
        self.apply_lights();
        self.viewport
            .set_postfx(Some(to_scene_postfx(&self.recipe.postfx)));
        if let Some(clip) = self.recipe.expression_clip.clone() {
            for anim in self.viewport.animations() {
                if anim.morph && anim.clips.iter().any(|name| name == &clip) {
                    self.viewport.control_animation(PreviewAnimCommand::Clip {
                        instance: anim.instance.clone(),
                        clip: clip.clone(),
                    });
                }
            }
        }
    }

    /// 烘焙当前配方到 GLB，并按需把结果载入视口。
    pub(crate) fn bake_character(&mut self, preview: bool) {
        let base_text = if self.model_text.trim().is_empty() {
            self.recipe.source_model.clone()
        } else {
            self.model_text.clone()
        };
        let Some(base) = self.resolve_model_path(&base_text, self.recipe_path.as_deref()) else {
            self.bake_status = format!("找不到基座模型：{base_text}");
            return;
        };
        let out_dir = if self.bake_out.trim().is_empty() {
            bake::default_export_dir()
        } else {
            PathBuf::from(self.bake_out.trim())
        };
        let stem = base
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("character");
        match bake::bake_bundle(&self.recipe, &base, &out_dir, stem) {
            Ok(bundle) => {
                self.bake_out = out_dir.display().to_string();
                self.bake_status = format!(
                    "烘焙完成 → {} · {}",
                    out_dir.display(),
                    bundle.summary.describe()
                );
                self.status = self.bake_status.clone();
                if preview {
                    self.open_model(&bundle.baked_path);
                }
            }
            Err(error) => {
                self.bake_status = format!("烘焙失败：{error}");
                self.status = self.bake_status.clone();
            }
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("角色工作台（neohuman 对齐）");
            ui.separator();
            if ui.button("打开模型…").clicked() {
                self.picker
                    .open(PickFilter::Model, &r3e_tool_kit::default_start_dir());
            }
            if ui.button("打开配方…").clicked() {
                self.picker
                    .open(PickFilter::Recipe, &r3e_tool_kit::default_start_dir());
            }
            ui.label("模型");
            ui.add(
                egui::TextEdit::singleline(&mut self.model_text)
                    .desired_width(230.0)
                    .hint_text("character.glb"),
            );
            if ui.button("载入").clicked() {
                let path = PathBuf::from(self.model_text.trim());
                if path.is_file() {
                    self.open_model(&path);
                } else {
                    self.status = "模型路径不存在".to_owned();
                }
            }
            ui.label("配方");
            ui.add(
                egui::TextEdit::singleline(&mut self.recipe_text)
                    .desired_width(200.0)
                    .hint_text("recipe.json"),
            );
            if ui.button("保存").clicked() {
                self.save_recipe();
            }
            ui.separator();
            ui.label("抓帧");
            ui.add(
                egui::TextEdit::singleline(&mut self.capture_path)
                    .desired_width(110.0)
                    .hint_text("out.png"),
            );
            if ui.button("截一张").clicked() {
                let path = if self.capture_path.trim().is_empty() {
                    PathBuf::from("studio_capture.png")
                } else {
                    PathBuf::from(self.capture_path.trim())
                };
                match self.viewport.capture_png(&path) {
                    Ok(()) => self.status = format!("已写出 {}", path.display()),
                    Err(error) => self.status = error,
                }
            }
        });
    }

    fn left_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("studio-left")
            .resizable(true)
            .default_size(270.0)
            .show(ui, |ui| {
                ui.heading("灯光/后期预设");
                for (preset, label) in Preset::ALL {
                    if ui.button(label).clicked() {
                        self.recipe.apply_preset(preset);
                        self.apply_view_controls();
                        self.status = format!("已应用预设「{label}」并同步到引擎视口");
                    }
                }
                ui.separator();
                ui.heading("动作包");
                let animations = self.viewport.animations();
                if animations.is_empty() {
                    ui.label("模型没有动画/表情片段");
                }
                for anim in &animations {
                    ui.group(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} {}",
                                anim.instance,
                                if anim.morph {
                                    "[表情/morph]"
                                } else {
                                    "[骨骼]"
                                }
                            ))
                            .strong(),
                        );
                        ui.horizontal(|ui| {
                            if ui
                                .button(if anim.playing {
                                    "⏸ 暂停"
                                } else {
                                    "▶ 播放"
                                })
                                .clicked()
                            {
                                self.viewport.control_animation(PreviewAnimCommand::Play {
                                    instance: anim.instance.clone(),
                                    playing: !anim.playing,
                                });
                            }
                            ui.label(format!("{:.2}/{:.2}s", anim.time, anim.duration));
                            ui.label(format!("x{:.2}", anim.speed));
                        });
                        ui.horizontal(|ui| {
                            ui.label("速度");
                            let mut speed = anim.speed;
                            if ui
                                .add(
                                    egui::DragValue::new(&mut speed)
                                        .speed(0.05)
                                        .range(0.0..=4.0),
                                )
                                .changed()
                            {
                                self.viewport.control_animation(PreviewAnimCommand::Speed {
                                    instance: anim.instance.clone(),
                                    speed,
                                });
                            }
                            let mut looping = anim.looping;
                            if ui.checkbox(&mut looping, "循环").changed() {
                                self.viewport
                                    .control_animation(PreviewAnimCommand::Looping {
                                        instance: anim.instance.clone(),
                                        looping,
                                    });
                            }
                        });
                        let current = anim.clip.clone();
                        egui::ComboBox::from_id_salt(("studio-clip", &anim.instance))
                            .selected_text(current.clone())
                            .show_ui(ui, |ui| {
                                for clip in &anim.clips {
                                    if ui.selectable_label(*clip == current, clip).clicked() {
                                        self.viewport.control_animation(PreviewAnimCommand::Clip {
                                            instance: anim.instance.clone(),
                                            clip: clip.clone(),
                                        });
                                        if anim.morph {
                                            self.recipe.expression_clip = Some(clip.clone());
                                        }
                                    }
                                }
                            });
                    });
                }
                ui.separator();
                ui.label(format!("{:.0} fps", self.viewport.measured_fps()));
            });
    }

    fn center_panel(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            let context = ui.ctx().clone();
            ui.horizontal(|ui| {
                let mut anim = *self.viewport.anim_enabled();
                if ui.checkbox(&mut anim, "推进动画/表情").changed() {
                    *self.viewport.anim_enabled() = anim;
                }
                ui.separator();
                ui.label("镜头");
                if ui.button("全身").clicked() {
                    self.viewport.set_view_preset(ViewPreset::FullBody);
                }
                if ui.button("头部").clicked() {
                    self.viewport.set_view_preset(ViewPreset::Head);
                }
                if let Some(error) = self.viewport.error() {
                    ui.colored_label(Color32::from_rgb(240, 90, 90), error);
                }
            });
            ui.separator();
            let height = (ui.available_height() - 8.0).max(120.0);
            self.viewport.show(ui, height, &context);
        });
    }
}

impl eframe::App for StudioApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(path) = self.picker.show(ctx) {
            let is_json = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
            if is_json {
                self.load_recipe_with_fallback(&path);
            } else {
                self.open_model(&path);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("studio-toolbar").show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("studio-status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.status);
                if self.viewport.is_active() {
                    ui.separator();
                    ui.label(format!("视口 {:.0} fps", self.viewport.measured_fps()));
                }
            });
        });
        self.left_panel(ui);
        panels::right_panel(self, ui);
        self.center_panel(ui);

        if let Some((frames, path)) = self.capture_frames.clone() {
            if let Some(code) = self.viewport.capture_exit(frames, &path) {
                std::process::exit(code);
            }
        }
    }
}

fn parse_view_preset(raw: &str) -> Option<ViewPreset> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "full" | "body" | "fullbody" | "全身" => Some(ViewPreset::FullBody),
        "head" | "face" | "头部" => Some(ViewPreset::Head),
        _ => None,
    }
}

/// 资产根定位：开发形态读 re 仓库的 `assets/humanbase/`；
/// 打包形态与 neohuman 当前输出一致（exe 同目录 `assets/`，基座与随包素材平铺）。
pub(crate) fn locate_assets_dir() -> PathBuf {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(Path::to_path_buf);
        for _ in 0..3 {
            if let Some(current) = dir {
                roots.push(current.clone());
                dir = current.parent().map(Path::to_path_buf);
            } else {
                break;
            }
        }
    }
    if let Some(root) = r3e_tool_kit::discover_repo_root() {
        roots.push(root);
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(root) = manifest.parent().and_then(|crates| crates.parent()) {
        roots.push(root.to_path_buf());
    }
    for root in roots {
        let humanbase = root.join("assets").join("humanbase");
        if bake::base_asset_path(&humanbase, bake::DEFAULT_BASE_ASSET).is_some()
            || bake::base_asset_path(&humanbase, bake::MALE_WARDROBE_BASE_ASSET).is_some()
        {
            return humanbase;
        }
        let assets = root.join("assets");
        if bake::base_asset_path(&assets, bake::DEFAULT_BASE_ASSET).is_some()
            || bake::base_asset_path(&assets, bake::MALE_WARDROBE_BASE_ASSET).is_some()
            || assets.join("weapons").is_dir()
        {
            return assets;
        }
    }
    PathBuf::from("assets/humanbase")
}
