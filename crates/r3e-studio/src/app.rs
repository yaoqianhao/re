//! 角色工作台主窗口：左灯光预设/动作包，中引擎视口，右 neohuman 对齐面板。

use r3e_tool_kit::eframe;

use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, RichText};
use nh_body::BodyCatalog;
use nh_customize::face_shape::FaceShapeCatalog;
use r3e_tool_kit::r3e_runtime::preview_host::PreviewAnimCommand;
use r3e_tool_kit::{FilePicker, PickFilter, ToolViewport, ViewPreset};

use crate::bake;
use crate::face_audit::AssetFacts;
use crate::face_looks::{hex_of_srgb, FaceSubTab};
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
    /// 最近一次由右侧面板 / 镜头按钮触发的聚焦区域（同区域去重，避免打断手动观察）。
    pub(crate) focus_region: Option<ViewPreset>,
    pub(crate) status: String,
    pub(crate) new_slider_name: String,
    pub(crate) capture_path: String,
    pub(crate) capture_frames: Option<(u32, PathBuf)>,
    pub(crate) bake_out: String,
    pub(crate) bake_status: String,
    pub(crate) assets_dir: PathBuf,
    pub(crate) face_catalog: FaceShapeCatalog,
    pub(crate) body_catalog: BodyCatalog,
    /// 捏脸页内二级子页。
    pub(crate) face_subtab: FaceSubTab,
    /// 内置 224 档眼瞳色板（只构造一次）。
    pub(crate) eye_palette: nh_customize::EyePalette,
    /// 最近一次实时形变下发的回执（骨骼/形态键命中数）。
    pub(crate) live_report: Option<r3e_tool_kit::r3e_runtime::preview_deform::DeformReport>,
    /// 视口当前是否处于「烘焙产物预览」：此时不再叠加实时形变（否则双重变形）。
    pub(crate) live_suppressed: bool,
    /// 细节层编辑态（与 `recipe.detail` 同步）。
    pub(crate) detail_spec: nh_customize::DetailSpec,
    /// 细节层操作反馈。
    pub(crate) detail_status: String,
    /// 脸码输入框与状态提示。
    pub(crate) face_code_text: String,
    pub(crate) code_status: String,
    /// 当前基座的资产事实（体检 / 脸码按钮按需读取并缓存）。
    pub(crate) asset_facts: Option<AssetFacts>,
    /// 外观色 hex 草稿框（sRGB 文本 ↔ 配方通道双向同步）。
    pub(crate) hex_inputs: std::collections::BTreeMap<&'static str, String>,
    /// 唇形四轴（唇峰 / 上下唇弧度 / 唇前突）实时顶点位移基线。
    pub(crate) lip_shape_live: Option<crate::lip_shape_live::LipShapeLive>,
    /// 当前预览模型的脸皮贴图源图（实时唇色替换贴图用）。
    pub(crate) lip_source: Option<crate::lip_bake::LipTextureSource>,
    /// 当前预览模型的面部细节 UV 锚点（实时细节绘制用）。
    pub(crate) detail_map: Option<crate::detail_map::FaceDetailMap>,
    /// 上一次实时唇色下发的参数指纹（一致则跳过重绘）。
    pub(crate) lip_live_key: Option<String>,
    /// 脸皮源图按当前肤色逐像素染色后的缓存（键 = 肤色参数）。
    pub(crate) lip_tint_key: Option<String>,
    pub(crate) lip_tint_rgb: Option<Vec<u8>>,
    /// 当前预览模型的眼球源贴图 + 虹膜几何（实时瞳色用）。
    pub(crate) eye_source: Option<crate::look_live::EyeLiveSource>,
    /// 当前预览模型的皮肤材质名清单（实时肤色用）。
    pub(crate) skin_materials: Vec<String>,
    /// 材质本底色因子原始值（实时肤色乘法基准）。
    pub(crate) material_base_colors: Vec<(String, [f32; 4])>,
    /// 上一次实时瞳色/肤色下发的参数指纹。
    pub(crate) eye_live_key: Option<String>,
    pub(crate) skin_live_key: Option<String>,
    /// 真彩色调色板浮窗状态（皮肤 / 瞳色 / 唇色 / 指甲共用）。
    pub(crate) color_editor: crate::color_editor::ColorEditorState,
    /// 实时外观贴图最近一次刷新时间（连续拖动时合并重绘，避免卡顿）。
    pub(crate) look_live_last: Option<std::time::Instant>,
    /// 是否有被节流推迟的外观刷新待补。
    pub(crate) look_live_pending: bool,
    /// 当前 egui 上下文（用于节流后的补帧请求）。
    pub(crate) ui_ctx: Option<egui::Context>,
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
            focus_region: None,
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
            face_subtab: FaceSubTab::Shape,
            eye_palette: crate::face_looks::eye_palette(),
            live_report: None,
            live_suppressed: false,
            detail_spec: nh_customize::DetailSpec::default(),
            detail_status: String::new(),
            face_code_text: String::new(),
            code_status: String::new(),
            asset_facts: None,
            hex_inputs: std::collections::BTreeMap::new(),
            lip_shape_live: None,
            lip_source: None,
            detail_map: None,
            lip_live_key: None,
            lip_tint_key: None,
            lip_tint_rgb: None,
            eye_source: None,
            skin_materials: Vec::new(),
            material_base_colors: Vec::new(),
            eye_live_key: None,
            skin_live_key: None,
            color_editor: crate::color_editor::ColorEditorState::default(),
            look_live_last: None,
            look_live_pending: false,
            ui_ctx: None,
        };
        app.sync_face_editor_fields();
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
                app.focus_region = Some(preset);
                app.viewport.set_view_preset(preset);
            } else {
                app.status = format!(
                    "未知镜头 `{view}`（可用：full / head / eyes / nose / lips / ears / hands / torso / upper / arms / legs / feet）"
                );
            }
        }
        app
    }

    /// 把配方里的外观段 / 细节段 / 维度段同步进编辑态（切换配方后必须调用）。
    pub(crate) fn sync_face_editor_fields(&mut self) {
        self.recipe.eye.normalize();
        self.recipe.dimension.normalize();
        self.hex_inputs
            .insert("iris", hex_of_srgb(self.recipe.eye.iris_srgb));
        self.hex_inputs
            .insert("pupil", hex_of_srgb(self.recipe.eye.pupil_srgb));
        self.hex_inputs
            .insert("sclera", hex_of_srgb(self.recipe.eye.sclera_srgb));
        self.hex_inputs
            .insert("skin", hex_of_srgb(self.recipe.skin.srgb));
        self.hex_inputs
            .insert("lip", hex_of_srgb(self.recipe.lip.srgb));
        match nh_customize::parse_detail(&self.recipe.detail, &|_| true) {
            Ok(parsed) => {
                self.detail_spec = parsed.spec;
                self.detail_status = if parsed.unknown.is_empty() {
                    "细节配方已同步".to_owned()
                } else {
                    format!("细节配方有 {} 项未识别（已忽略）", parsed.unknown.len())
                };
            }
            Err(error) => {
                self.detail_spec = nh_customize::DetailSpec::default();
                self.detail_status = format!("细节配方解析失败，已重置：{error}");
            }
        }
        self.asset_facts = None;
    }

    /// 把当前捏脸参数实时下发到引擎视口（骨骼局部偏移 + 形态键权重）。
    ///
    /// 烘焙产物预览时跳过：GLB 里已经把偏移烘进 rest / 权重，再叠一次就是双重变形。
    pub(crate) fn apply_face_live(&mut self) {
        if self.live_suppressed {
            self.live_report = None;
            return;
        }
        let preview = crate::face_live::evaluate_face_preview(&self.recipe, &self.face_catalog);
        self.live_report = self.viewport.apply_deform(&preview.morphs, &preview.bones);
        // 外观贴图较重：连续拖动时由 schedule_look_live 合并到 ~90ms 一次。
        self.schedule_look_live();
    }

    /// 聚焦预览视口到指定观察区域；同一区域连续操作不重复重置镜头。
    pub(crate) fn focus_preview(&mut self, region: ViewPreset) {
        if self.focus_region == Some(region) || !self.viewport.is_active() {
            return;
        }
        self.focus_region = Some(region);
        self.viewport.set_view_preset(region);
    }

    /// 右侧当前页签 / 捏脸子页变化后，按页面语义聚焦预览。
    pub(crate) fn focus_current_panel(&mut self) {
        if let Some(region) = crate::focus::tab_region(self.tab, self.face_subtab) {
            self.focus_preview(region);
        }
    }

    /// 按需读取当前基座资产事实（体检 / 脸码使用），结果缓存在 `asset_facts`。
    pub(crate) fn refresh_asset_facts(&mut self) {
        let text = if self.model_text.trim().is_empty() {
            self.recipe.source_model.clone()
        } else {
            self.model_text.clone()
        };
        let resolved = self.resolve_model_path(&text, self.recipe_path.as_deref());
        let facts = match resolved {
            Some(path) => AssetFacts::probe(&path),
            None => AssetFacts {
                path: text,
                error: Some("尚未载入基座模型".to_owned()),
                ..AssetFacts::default()
            },
        };
        self.asset_facts = Some(facts);
    }

    pub(crate) fn load_recipe_with_fallback(&mut self, path: &Path) {
        match StudioRecipe::load(path) {
            Ok((recipe, notes)) => {
                self.recipe = recipe;
                self.recipe_path = Some(path.to_path_buf());
                self.recipe_text = path.display().to_string();
                self.model_text = self.recipe.source_model.clone();
                self.sync_face_editor_fields();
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
        self.color_editor.close();
        self.focus_region = None;
        self.live_suppressed = false;
        self.look_live_last = None;
        self.look_live_pending = false;
        self.lip_shape_live = None;
        self.lip_live_key = None;
        self.lip_tint_key = None;
        self.lip_tint_rgb = None;
        self.eye_live_key = None;
        self.skin_live_key = None;
        self.material_base_colors.clear();
        // 预览前修正打包基座的遗留（男基座唇骨权重 / 女基座眼裂与眼贴图），
        // 改动写到临时缓存副本，不修改用户资产。
        let prepared = crate::model_prep::prepare_preview(path);
        self.lip_source = prepared.lip_source;
        self.detail_map = if self.lip_source.is_some() {
            crate::detail_map::FaceDetailMap::extract_from_path(&prepared.path)
        } else {
            None
        };
        self.eye_source = prepared.eye_source;
        self.skin_materials = prepared.skin_materials;
        match self.viewport.start_model(&prepared.path) {
            Ok(()) => {
                self.material_base_colors = self.viewport.material_base_colors();
                self.rebuild_lip_shape_live();
                let mut status = format!("视口已载入 {}", path.display());
                if !prepared.notes.is_empty() {
                    status.push_str(&format!("（{}）", prepared.notes.join("；")));
                }
                self.status = status;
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
        self.apply_face_live();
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
                    // 烘焙产物已把形变烘进 rest / 权重：关掉实时叠加，避免双重变形。
                    self.live_suppressed = true;
                    self.look_live_pending = false;
                    self.lip_shape_live = None;
                    self.lip_source = None;
                    self.detail_map = None;
                    self.lip_live_key = None;
                    self.lip_tint_key = None;
                    self.lip_tint_rgb = None;
                    self.eye_source = None;
                    self.eye_live_key = None;
                    self.skin_materials.clear();
                    self.skin_live_key = None;
                    self.material_base_colors.clear();
                    self.viewport.apply_deform(&[], &[]);
                    self.live_report = None;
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
                    self.focus_preview(ViewPreset::FullBody);
                }
                if ui.button("头部").clicked() {
                    self.focus_preview(ViewPreset::Head);
                }
                if let Some(error) = self.viewport.error() {
                    ui.colored_label(Color32::from_rgb(240, 90, 90), error);
                }
            });
            ui.separator();
            let height = (ui.available_height() - 8.0).max(120.0);
            self.viewport.show(ui, height, &context);
            // 命令行抓帧要跑满固定帧数：静态预览已不再常驻 60fps，这里主动补帧。
            if self.capture_frames.is_some() {
                context.request_repaint();
            }
        });
    }
}

impl eframe::App for StudioApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ui_ctx = Some(ctx.clone());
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
        self.flush_look_live(ui.ctx());
        self.flush_lip_shape_live();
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
        "upper" | "upperbody" | "upper_body" | "上半身" => Some(ViewPreset::UpperBody),
        "torso" | "躯干" => Some(ViewPreset::Torso),
        "head" | "face" | "头部" => Some(ViewPreset::Head),
        "face_close" | "面部" => Some(ViewPreset::Face),
        "eyes" | "eye" | "眼部" => Some(ViewPreset::Eyes),
        "nose" | "鼻部" => Some(ViewPreset::Nose),
        "lips" | "lip" | "唇部" => Some(ViewPreset::Lips),
        "ears" | "ear" | "耳部" => Some(ViewPreset::Ears),
        "arms" | "arm" | "手臂" => Some(ViewPreset::Arms),
        "hands" | "hand" | "nails" | "手" => Some(ViewPreset::Hands),
        "legs" | "leg" | "腿" => Some(ViewPreset::Legs),
        "feet" | "foot" | "脚" => Some(ViewPreset::Feet),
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
