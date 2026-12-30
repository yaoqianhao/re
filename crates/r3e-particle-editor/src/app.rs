use r3e_tool_kit::eframe;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, RichText};
use particle_core::EmitterTrack;
use r3e_tool_kit::{FilePicker, PickFilter, ToolViewport};

use crate::editors::{material_editor, module_editor};
use crate::model::{
    add_effect_material, add_emitter, add_module, add_renderer, duplicate_emitter,
    ensure_sprite_material, remove_emitter, remove_module, remove_renderer, track_label,
    EffectDocument, MODULE_PRESETS,
};

#[derive(Clone, Default)]
pub struct Startup {
    pub effect: Option<PathBuf>,
    pub capture: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Emitter,
    Module,
    Renderer,
    Material,
    Curve,
    Ron,
    Validate,
}

impl Tab {
    const ALL: [Tab; 7] = [
        Tab::Emitter,
        Tab::Module,
        Tab::Renderer,
        Tab::Material,
        Tab::Curve,
        Tab::Ron,
        Tab::Validate,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Emitter => "发射器",
            Self::Module => "模块",
            Self::Renderer => "渲染器",
            Self::Material => "材质",
            Self::Curve => "曲线/渐变",
            Self::Ron => "RON 源码",
            Self::Validate => "校验",
        }
    }
}

pub struct ParticleEditorApp {
    pub(crate) doc: EffectDocument,
    path_text: String,
    picker: FilePicker,
    viewport: ToolViewport,
    tab: Tab,
    selected_emitter: usize,
    selected_module: Option<usize>,
    selected_renderer: usize,
    selected_material: Option<String>,
    pub(crate) selected_curve: Option<String>,
    pub(crate) selected_gradient: Option<String>,
    new_module_id: String,
    new_param: (String, f32),
    pub(crate) ron_text: String,
    pub(crate) ron_stale: bool,
    pub(crate) status: String,
    preview_path: PathBuf,
    capture_path: String,
    capture_frames: Option<(u32, PathBuf)>,
}

impl ParticleEditorApp {
    pub fn new(cc: &eframe::CreationContext<'_>, startup: Startup) -> Self {
        let mut viewport = ToolViewport::new();
        viewport.set_gpu(cc.wgpu_render_state.clone());
        let mut app = Self {
            doc: EffectDocument::default(),
            path_text: String::new(),
            picker: FilePicker::default(),
            viewport,
            tab: Tab::Emitter,
            selected_emitter: 0,
            selected_module: None,
            selected_renderer: 0,
            selected_material: None,
            selected_curve: None,
            selected_gradient: None,
            new_module_id: "spawn_rate".to_owned(),
            new_param: ("param".to_owned(), 1.0),
            ron_text: String::new(),
            ron_stale: true,
            status: "新建特效：修改后点「应用到预览」即时查看".to_owned(),
            preview_path: default_preview_path(),
            capture_path: String::new(),
            capture_frames: startup.capture.map(|path| (30, path)),
        };
        if let Some(path) = startup.effect {
            app.open_path(&path);
        } else {
            app.apply_to_preview();
        }
        app
    }

    fn open_path(&mut self, path: &Path) {
        match EffectDocument::open(path) {
            Ok(document) => {
                self.doc = document;
                self.path_text = path.display().to_string();
                self.selected_emitter = 0;
                self.selected_module = None;
                self.selected_renderer = 0;
                self.selected_material = None;
                self.selected_curve = None;
                self.selected_gradient = None;
                self.ron_stale = true;
                self.preview_path = preview_path_for(Some(path));
                self.status = format!("已打开 {}", path.display());
                self.apply_to_preview();
            }
            Err(error) => self.status = error,
        }
    }

    pub(crate) fn apply_to_preview(&mut self) {
        if let Err(error) = self.doc.validate() {
            self.status = format!("校验未通过：{error}");
            return;
        }
        if let Err(error) = self.doc.write_preview(&self.preview_path) {
            self.status = error;
            return;
        }
        match self.viewport.start_effect(&self.preview_path) {
            Ok(()) => {
                self.status = format!("预览已刷新（{} 组发射器）", self.doc.effect.emitters.len());
            }
            Err(error) => self.status = format!("预览启动失败：{error}"),
        }
    }

    fn save_to_text_path(&mut self) {
        let path = PathBuf::from(self.path_text.trim());
        if path.as_os_str().is_empty() {
            self.status = "请先在顶部填写保存路径".to_owned();
            return;
        }
        match self.doc.save(&path) {
            Ok(()) => {
                self.preview_path = preview_path_for(Some(&path));
                self.status = format!("已保存 {}", path.display());
            }
            Err(error) => self.status = error,
        }
    }

    pub(crate) fn mark_dirty(&mut self) {
        self.doc.dirty = true;
        self.ron_stale = true;
    }

    fn sync_selection(&mut self) {
        let emitter = self.doc.effect.emitters.get(self.selected_emitter);
        let modules = emitter.map_or(0, |emitter| emitter.modules.len());
        if self.selected_module.is_some_and(|index| index >= modules) {
            self.selected_module = modules.checked_sub(1);
        }
        let renderers = emitter.map_or(0, |emitter| emitter.renderers.len());
        if self.selected_renderer >= renderers {
            self.selected_renderer = renderers.saturating_sub(1);
        }
    }

    // ------------------------------------------------------------ 顶部工具栏
    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("粒子特效编辑器");
            ui.separator();
            if ui.button("打开…").clicked() {
                self.picker
                    .open(PickFilter::Effect, &r3e_tool_kit::default_start_dir());
            }
            if ui.button("新建").clicked() {
                self.doc = EffectDocument::default();
                self.path_text.clear();
                self.selected_emitter = 0;
                self.selected_module = None;
                self.selected_renderer = 0;
                self.selected_material = None;
                self.selected_curve = None;
                self.selected_gradient = None;
                self.ron_stale = true;
                self.status = "已新建默认特效".to_owned();
                self.apply_to_preview();
            }
            ui.label("路径");
            ui.add(
                egui::TextEdit::singleline(&mut self.path_text)
                    .desired_width(360.0)
                    .hint_text("保存 / 另存的 .ron 路径"),
            );
            if ui.button("保存").clicked() {
                self.save_to_text_path();
            }
            ui.separator();
            if ui.button("应用到预览").clicked() {
                self.apply_to_preview();
            }
            ui.label("抓帧");
            ui.add(
                egui::TextEdit::singleline(&mut self.capture_path)
                    .desired_width(160.0)
                    .hint_text("输出 png"),
            );
            if ui.button("截一张").clicked() {
                let path = if self.capture_path.trim().is_empty() {
                    PathBuf::from("particle_capture.png")
                } else {
                    PathBuf::from(self.capture_path.trim())
                };
                match self.viewport.capture_png(&path) {
                    Ok(()) => self.status = format!("已写出 {}", path.display()),
                    Err(error) => self.status = error,
                }
            }
            if self.doc.dirty {
                ui.colored_label(Color32::YELLOW, "● 未保存");
            }
        });
    }

    // ------------------------------------------------------------ 左侧特效树
    fn left_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("particle-tree")
            .resizable(true)
            .default_size(240.0)
            .show(ui, |ui| {
                ui.heading("特效");
                ui.label(
                    RichText::new(format!(
                        "{}（seed {}）",
                        self.doc.effect.name, self.doc.effect.seed
                    ))
                    .small(),
                );
                ui.horizontal(|ui| {
                    if ui.button("+ 发射器").clicked() {
                        self.selected_emitter = add_emitter(&mut self.doc.effect);
                        self.selected_module = None;
                        self.selected_renderer = 0;
                        self.mark_dirty();
                    }
                    if ui.button("复制").clicked() {
                        if let Some(index) =
                            duplicate_emitter(&mut self.doc.effect, self.selected_emitter)
                        {
                            self.selected_emitter = index;
                            self.mark_dirty();
                        }
                    }
                    if ui.button("删除").clicked() {
                        if remove_emitter(&mut self.doc.effect, self.selected_emitter).is_some() {
                            self.selected_emitter = self
                                .selected_emitter
                                .min(self.doc.effect.emitters.len().saturating_sub(1));
                            self.selected_module = None;
                            self.selected_renderer = 0;
                            self.mark_dirty();
                        } else {
                            self.status = "至少保留一组发射器".to_owned();
                        }
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let count = self.doc.effect.emitters.len();
                    for index in 0..count {
                        let emitter = &self.doc.effect.emitters[index];
                        let label = format!(
                            "{}  [{} · {}]",
                            emitter.name,
                            track_label(emitter.track),
                            emitter.capacity
                        );
                        if ui
                            .selectable_label(self.selected_emitter == index, label)
                            .clicked()
                        {
                            self.selected_emitter = index;
                            self.selected_module = None;
                            self.selected_renderer = 0;
                        }
                    }
                    ui.separator();
                    ui.label(format!("材质表：{} 项", self.doc.effect.materials.len()));
                    ui.label(format!("曲线表：{} 项", self.doc.effect.curves.len()));
                    ui.label(format!(
                        "渐变表：{} 项",
                        self.doc.effect.color_gradients.len()
                    ));
                    ui.label(format!(
                        "用户参数：{} 项",
                        self.doc.effect.user_params.len()
                    ));
                });
            });
    }

    // ------------------------------------------------------------ 右侧属性页
    fn right_panel(&mut self, ui: &mut egui::Ui) {
        self.sync_selection();
        egui::Panel::right("particle-inspector")
            .resizable(true)
            .default_size(430.0)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for tab in Tab::ALL {
                        if ui.selectable_label(self.tab == tab, tab.label()).clicked() {
                            self.tab = tab;
                            if tab == Tab::Ron && self.ron_stale {
                                match self.doc.to_ron_text() {
                                    Ok(text) => {
                                        self.ron_text = text;
                                        self.ron_stale = false;
                                    }
                                    Err(error) => self.status = error,
                                }
                            }
                        }
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.tab {
                        Tab::Emitter => self.emitter_tab(ui),
                        Tab::Module => self.module_tab(ui),
                        Tab::Renderer => self.renderer_tab(ui),
                        Tab::Material => self.material_tab(ui),
                        Tab::Curve => self.curve_tab(ui),
                        Tab::Ron => self.ron_tab(ui),
                        Tab::Validate => self.validate_tab(ui),
                    });
            });
    }

    fn emitter_tab(&mut self, ui: &mut egui::Ui) {
        let Some(emitter) = self.doc.effect.emitters.get_mut(self.selected_emitter) else {
            ui.label("没有发射器");
            return;
        };
        ui.heading("发射器属性");
        egui::Grid::new("emitter-grid")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("名称");
                ui.text_edit_singleline(&mut emitter.name);
                ui.end_row();
                ui.label("ID");
                ui.text_edit_singleline(&mut emitter.id);
                ui.end_row();
                ui.label("轨道");
                let before = emitter.track;
                egui::ComboBox::from_id_salt("track")
                    .selected_text(track_label(emitter.track))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut emitter.track, EmitterTrack::Gpu, "GPU");
                        ui.selectable_value(&mut emitter.track, EmitterTrack::Cpu, "CPU");
                    });
                if before != emitter.track {
                    self.doc.dirty = true;
                }
                ui.end_row();
                ui.label("容量");
                ui.add(egui::DragValue::new(&mut emitter.capacity).range(1..=100_000));
                ui.end_row();
                ui.label("初始颜色");
                ui.color_edit_button_rgba_unmultiplied(&mut emitter.initial_color);
                ui.end_row();
                ui.label("初始尺寸");
                ui.add(egui::DragValue::new(&mut emitter.initial_size).speed(0.005));
                ui.end_row();
                ui.label("最大碰撞次数");
                ui.add(egui::DragValue::new(&mut emitter.max_collisions).range(0..=64));
                ui.end_row();
                ui.label("每帧最大接触");
                ui.add(egui::DragValue::new(&mut emitter.max_frame_contacts).range(0..=256));
                ui.end_row();
            });
        ui.separator();
        ui.label(format!(
            "模块 {} 个 / 渲染器 {} 个 / 光源组 {} 个",
            emitter.modules.len(),
            emitter.renderers.len(),
            emitter.beam_groups.len()
        ));
        if let Some(byte) = self.preview_path.to_str() {
            ui.small(format!("预览临时文件：{byte}"));
        }
    }

    fn module_tab(&mut self, ui: &mut egui::Ui) {
        let Some(emitter) = self.doc.effect.emitters.get_mut(self.selected_emitter) else {
            return;
        };
        ui.horizontal(|ui| {
            ui.label("新增模块");
            egui::ComboBox::from_id_salt("module-preset")
                .selected_text(self.new_module_id.clone())
                .show_ui(ui, |ui| {
                    for preset in MODULE_PRESETS {
                        ui.selectable_value(&mut self.new_module_id, (*preset).to_owned(), *preset);
                    }
                });
            if ui.button("添加").clicked() {
                let index = add_module(emitter, &self.new_module_id);
                self.selected_module = Some(index);
                self.doc.dirty = true;
            }
        });
        ui.separator();
        let mut remove_index = None;
        for (index, module) in emitter.modules.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let changed = ui.checkbox(&mut module.enabled, "").changed();
                let selected = self.selected_module == Some(index);
                if ui
                    .selectable_label(selected, format!("{}  [{:?}]", module.id, module.stage))
                    .clicked()
                {
                    self.selected_module = Some(index);
                }
                if changed {
                    self.doc.dirty = true;
                }
                if ui.small_button("×").on_hover_text("移除模块").clicked() {
                    remove_index = Some(index);
                }
            });
        }
        if let Some(index) = remove_index {
            if remove_module(emitter, index) {
                self.selected_module = None;
                self.doc.dirty = true;
            }
        }
        ui.separator();
        let Some(module) = self
            .selected_module
            .and_then(|index| emitter.modules.get_mut(index))
        else {
            ui.label("选择上方模块以编辑参数");
            return;
        };
        module_editor(ui, module, &mut self.doc.dirty, &mut self.new_param);
    }

    fn renderer_tab(&mut self, ui: &mut egui::Ui) {
        let Some(emitter) = self.doc.effect.emitters.get_mut(self.selected_emitter) else {
            return;
        };
        ui.horizontal(|ui| {
            if ui.button("+ 渲染器").clicked() {
                let index = add_renderer(emitter);
                self.selected_renderer = index;
                self.doc.dirty = true;
            }
            if ui.button("删除选中").clicked() {
                if remove_renderer(emitter, self.selected_renderer).is_some() {
                    self.selected_renderer = self
                        .selected_renderer
                        .min(emitter.renderers.len().saturating_sub(1));
                    self.doc.dirty = true;
                } else {
                    self.status = "至少保留一个渲染器".to_owned();
                }
            }
        });
        ui.separator();
        for (index, renderer) in emitter.renderers.iter().enumerate() {
            let label = format!(
                "{}  [{} · {}]",
                renderer.id,
                renderer.kind,
                if renderer.enabled { "启用" } else { "停用" }
            );
            if ui
                .selectable_label(self.selected_renderer == index, label)
                .clicked()
            {
                self.selected_renderer = index;
            }
        }
        ui.separator();
        let Some(renderer) = emitter.renderers.get_mut(self.selected_renderer) else {
            return;
        };
        ui.heading(format!("渲染器：{}", renderer.id));
        egui::Grid::new("renderer-grid")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("启用");
                ui.checkbox(&mut renderer.enabled, "");
                ui.end_row();
                ui.label("ID");
                ui.text_edit_singleline(&mut renderer.id);
                ui.end_row();
                ui.label("类型");
                egui::ComboBox::from_id_salt("renderer-kind")
                    .selected_text(renderer.kind.clone())
                    .show_ui(ui, |ui| {
                        for kind in ["sprite", "mesh", "ribbon", "trail", "light"] {
                            ui.selectable_value(&mut renderer.kind, kind.to_owned(), kind);
                        }
                    });
                ui.end_row();
                ui.label("材质引用");
                ui.text_edit_singleline(&mut renderer.material);
                ui.end_row();
                ui.label("尺寸倍率");
                ui.add(egui::DragValue::new(&mut renderer.size_multiplier).speed(0.01));
                ui.end_row();
                ui.label("混合模式");
                ui.text_edit_singleline(&mut renderer.blend_mode);
                ui.end_row();
            });
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("挂载 / 启用 sprite_material").clicked() {
                ensure_sprite_material(renderer);
                self.doc.dirty = true;
            }
            if renderer.sprite_material.is_some() && ui.button("移除 sprite_material").clicked() {
                renderer.sprite_material = None;
                self.doc.dirty = true;
            }
        });
        if let Some(material) = renderer.sprite_material.as_mut() {
            material_editor(ui, material, &mut self.doc.dirty, &mut self.status);
        }
    }

    fn material_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("特效材质表");
        let names: Vec<String> = self.doc.effect.materials.keys().cloned().collect();
        if ui.button("+ 材质").clicked() {
            let name = add_effect_material(&mut self.doc.effect);
            self.selected_material = Some(name);
            self.mark_dirty();
        }
        ui.horizontal_wrapped(|ui| {
            for name in &names {
                if ui
                    .selectable_label(
                        self.selected_material.as_deref() == Some(name.as_str()),
                        name,
                    )
                    .clicked()
                {
                    self.selected_material = Some(name.clone());
                }
            }
        });
        ui.separator();
        if let Some(name) = self.selected_material.clone() {
            if let Some(material) = self.doc.effect.materials.get_mut(&name) {
                ui.heading(format!("材质：{name}"));
                material_editor(ui, material, &mut self.doc.dirty, &mut self.status);
                if ui.button("删除该材质").clicked() {
                    self.doc.effect.materials.remove(&name);
                    self.selected_material = None;
                    self.doc.dirty = true;
                }
            }
        } else {
            ui.label("从上方选择或新增一份材质；也可在「渲染器」页编辑 sprite_material");
        }
    }

    fn center_panel(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            let context = ui.ctx().clone();
            ui.horizontal(|ui| {
                let mut paused = self
                    .viewport
                    .particles_mut()
                    .is_some_and(|particles| particles.paused());
                if ui
                    .button(if paused { "▶ 继续" } else { "⏸ 暂停" })
                    .clicked()
                {
                    paused = !paused;
                    if let Some(particles) = self.viewport.particles_mut() {
                        particles.set_paused(paused);
                    }
                }
                if ui.button("单步").clicked() {
                    if let Some(particles) = self.viewport.particles_mut() {
                        particles.step_once();
                    }
                }
                if ui.button("重播").clicked() {
                    if let Some(particles) = self.viewport.particles_mut() {
                        match particles.replay() {
                            Ok(()) => self.status = "已重播".to_owned(),
                            Err(error) => self.status = format!("重播失败：{error}"),
                        }
                    }
                }
                let mut anim = *self.viewport.anim_enabled();
                if ui.checkbox(&mut anim, "推进时间").changed() {
                    *self.viewport.anim_enabled() = anim;
                }
                if let Some(particles) = self.viewport.particles_mut() {
                    ui.label(format!(
                        "t={:.2}s  存活={}  发射器={}",
                        particles.elapsed(),
                        particles.alive(),
                        particles.emitters()
                    ));
                }
                ui.label(format!("{:.0} fps", self.viewport.measured_fps()));
            });
            ui.separator();
            let height = (ui.available_height() - 8.0).max(120.0);
            self.viewport.show(ui, height, &context);
            if let Some(error) = self.viewport.error() {
                ui.colored_label(Color32::from_rgb(240, 90, 90), error);
            }
        });
    }

    fn poll_picker(&mut self, ctx: &egui::Context) {
        if let Some(path) = self.picker.show(ctx) {
            self.open_path(&path);
        }
    }
}

impl eframe::App for ParticleEditorApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_picker(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("particle-toolbar").show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("particle-status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.status);
                if let Some(source) = self.viewport.source() {
                    ui.separator();
                    ui.label(format!("预览源：{}", source.display()));
                }
            });
        });
        self.left_panel(ui);
        self.right_panel(ui);
        self.center_panel(ui);

        // 命令行抓帧：渲满约定帧数写盘并退出（无显示环境也能验收 GPU 视口）。
        if let Some((frames, path)) = self.capture_frames.clone() {
            if let Some(code) = self.viewport.capture_exit(frames, &path) {
                std::process::exit(code);
            }
        }
    }
}

fn preview_path_for(source: Option<&Path>) -> PathBuf {
    match source
        .and_then(|path| path.parent())
        .filter(|dir| dir.is_dir())
    {
        Some(dir) => dir.join(".r3e-particle-preview.ron"),
        None => default_preview_path(),
    }
}

fn default_preview_path() -> PathBuf {
    std::env::temp_dir().join(format!("r3e-particle-preview-{}.ron", std::process::id()))
}
