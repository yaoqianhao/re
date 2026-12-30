use r3e_tool_kit::eframe;
use std::path::{Path, PathBuf};
use std::time::Instant;

use eframe::egui::{self, Color32};
use r3e_anim_core::doc::{AnimDocument, ClipId, KeyId, NotifyId, TrackId};
use r3e_tool_kit::{FilePicker, PickFilter, ToolViewport};

use crate::inspector;
use crate::project;
use crate::timeline;

#[derive(Clone, Default)]
pub struct Startup {
    pub project: Option<PathBuf>,
    pub air: Option<PathBuf>,
    pub capture: Option<PathBuf>,
}

pub struct AnimEditorApp {
    pub(crate) doc: Option<AnimDocument>,
    pub(crate) project_path: Option<PathBuf>,
    pub(crate) project_text: String,
    pub(crate) source_text: String,
    pub(crate) picker: FilePicker,
    pub(crate) viewport: ToolViewport,
    pub(crate) selected_clip: Option<ClipId>,
    pub(crate) selected_track: Option<TrackId>,
    pub(crate) selected_key: Option<KeyId>,
    pub(crate) selected_notify: Option<NotifyId>,
    pub(crate) time: f32,
    pub(crate) playing: bool,
    pub(crate) last_tick: Instant,
    pub(crate) status: String,
    pub(crate) capture_path: String,
    pub(crate) capture_frames: Option<(u32, PathBuf)>,
    pub(crate) new_target_node: u64,
    pub(crate) new_channel: usize,
    pub(crate) snapshot: Option<anim_asset::AssetSnapshot>,
    pub(crate) air_dir: String,
    pub(crate) air_stem: String,
    pub(crate) air_format: String,
    pub(crate) air_source_status: String,
}

impl AnimEditorApp {
    pub fn new(cc: &eframe::CreationContext<'_>, startup: Startup) -> Self {
        let mut viewport = ToolViewport::new();
        viewport.set_gpu(cc.wgpu_render_state.clone());
        let mut app = Self {
            doc: None,
            project_path: None,
            project_text: String::new(),
            source_text: String::new(),
            picker: FilePicker::default(),
            viewport,
            selected_clip: None,
            selected_track: None,
            selected_key: None,
            selected_notify: None,
            time: 0.0,
            playing: false,
            last_tick: Instant::now(),
            status: "新建或打开一个 .json 动画工程".to_owned(),
            capture_path: String::new(),
            capture_frames: startup.capture.map(|path| (30, path)),
            new_target_node: 0,
            new_channel: 0,
            snapshot: None,
            air_dir: String::new(),
            air_stem: String::new(),
            air_format: "both".to_owned(),
            air_source_status: String::new(),
        };
        if let Some(path) = startup.air {
            app.import_air_path(&path);
        } else if let Some(path) = startup.project {
            app.open_project(&path);
        } else {
            app.new_project();
        }
        app
    }

    /// 导入 AIR / GLB 源资产为可编辑文档，同时保留源快照用于再导出。
    pub(crate) fn import_air_path(&mut self, path: &Path) {
        match crate::air::import_air_doc(path) {
            Ok(imported) => {
                self.selected_clip = imported
                    .doc
                    .active_clip
                    .or_else(|| imported.doc.clips.first().map(|clip| clip.id));
                self.selected_track = None;
                self.selected_key = None;
                self.selected_notify = None;
                self.source_text = imported.doc.source.path.clone();
                self.project_path = None;
                self.project_text.clear();
                self.time = 0.0;
                self.playing = false;
                self.air_dir = path
                    .parent()
                    .map(|dir| dir.display().to_string())
                    .unwrap_or_default();
                self.air_stem = crate::air::default_stem(&imported.doc);
                self.air_source_status = "已从 AIR/GLB 导入".to_owned();
                let warnings = imported.warnings.len();
                let clips = imported.doc.clips.len();
                let tracks: usize = imported
                    .doc
                    .clips
                    .iter()
                    .map(|clip| clip.tracks.len())
                    .sum();
                self.status = format!(
                    "已导入 {}：{clips} 个片段 / {tracks} 条轨道，告警 {warnings} 条",
                    path.display()
                );
                self.doc = Some(imported.doc);
                self.snapshot = Some(imported.snapshot);
            }
            Err(error) => self.status = format!("AIR 导入失败：{error}"),
        }
    }

    /// 把当前文档编译回 AIR（缺快照时按源资产自动重建）。
    pub(crate) fn export_air(&mut self) {
        if self.doc.is_none() {
            self.status = "没有已打开的动画文档".to_owned();
            return;
        }
        if self.snapshot.is_none() {
            let source_text = self.source_text.trim().to_owned();
            if source_text.is_empty() {
                self.status =
                    "缺少源资产快照：请先导入 AIR/GLB，或在「源模型」填写源资产路径".to_owned();
                return;
            }
            let candidate = PathBuf::from(&source_text);
            let resolved = if candidate.is_absolute() {
                candidate
            } else {
                self.project_path
                    .as_ref()
                    .and_then(|project| project.parent().map(|dir| dir.join(&candidate)))
                    .filter(|path| path.is_file())
                    .unwrap_or(candidate)
            };
            match crate::air::snapshot_from_source(&resolved) {
                Ok(snapshot) => {
                    self.snapshot = Some(snapshot);
                    self.air_source_status = "已从源资产重建快照".to_owned();
                }
                Err(error) => {
                    self.status = format!("重建源资产快照失败：{error}");
                    return;
                }
            }
        }
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        let out_dir = if self.air_dir.trim().is_empty() {
            crate::air::default_out_dir(self.project_path.as_deref(), doc)
        } else {
            PathBuf::from(self.air_dir.trim())
        };
        let stem = if self.air_stem.trim().is_empty() {
            crate::air::default_stem(doc)
        } else {
            self.air_stem.trim().to_owned()
        };
        match crate::air::export_doc(doc, snapshot, &out_dir, &stem, &self.air_format) {
            Ok(exported) => {
                self.air_dir = out_dir.display().to_string();
                self.air_stem = stem;
                self.status = format!("AIR 导出完成：{}", crate::air::describe_export(&exported));
            }
            Err(error) => self.status = format!("AIR 导出失败：{error}"),
        }
    }

    /// 回写 GLB：对齐 anim-app 的 `<源 stem>.edited.glb`。只改动画，不覆盖源文件。
    pub(crate) fn writeback_glb(&mut self) {
        let Some(doc) = self.doc.as_ref() else {
            self.status = "没有已打开的动画文档".to_owned();
            return;
        };
        let source_text = self.source_text.trim().to_owned();
        if !source_text.to_ascii_lowercase().ends_with(".glb") {
            self.status = "回写 GLB 需要源资产是 .glb".to_owned();
            return;
        }
        let candidate = PathBuf::from(&source_text);
        let source = if candidate.is_absolute() {
            candidate
        } else {
            self.project_path
                .as_ref()
                .and_then(|project| project.parent().map(|dir| dir.join(&candidate)))
                .filter(|path| path.is_file())
                .unwrap_or(candidate)
        };
        if !source.is_file() {
            self.status = format!("源 GLB 不存在：{}", source.display());
            return;
        }
        let snapshot = if let Some(snapshot) = self.snapshot.as_ref() {
            snapshot.clone()
        } else {
            match crate::air::snapshot_from_source(&source) {
                Ok(snapshot) => {
                    self.snapshot = Some(snapshot.clone());
                    snapshot
                }
                Err(error) => {
                    self.status = format!("重建源资产快照失败：{error}");
                    return;
                }
            }
        };
        let stem = source
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_else(|| "model".to_owned());
        let out = source.with_file_name(format!("{stem}.edited.glb"));
        match crate::air::writeback_doc(doc, &snapshot, &source, &out, doc.fps.max(1) as f32) {
            Ok(report) => {
                self.status = format!(
                    "已回写 GLB：{}（{} 条动画）",
                    out.display(),
                    report.animations
                );
            }
            Err(error) => self.status = format!("回写 GLB 失败：{error}"),
        }
    }

    fn new_project(&mut self) {
        let source = self.source_text.trim().to_owned();
        let mut doc = AnimDocument::new(project::source_ref(&source));
        let clip_id = project::ensure_clip(&mut doc);
        self.selected_clip = Some(clip_id);
        self.selected_track = None;
        self.selected_key = None;
        self.selected_notify = None;
        self.doc = Some(doc);
        self.project_path = None;
        self.project_text.clear();
        self.time = 0.0;
        self.playing = false;
        self.status = "已新建动画工程（默认含一个 1 秒片段）".to_owned();
        self.reload_source_preview();
    }

    fn open_project(&mut self, path: &Path) {
        match crate::air::open_project(path) {
            Ok(opened) => {
                let doc = opened.doc;
                self.selected_clip = doc
                    .active_clip
                    .or_else(|| doc.clips.first().map(|clip| clip.id));
                self.selected_track = None;
                self.selected_key = None;
                self.selected_notify = None;
                self.source_text = doc.source.path.clone();
                self.project_text = path.display().to_string();
                self.project_path = Some(path.to_path_buf());
                self.time = 0.0;
                self.playing = false;
                let clips = doc.clips.len();
                let status_note = opened.source_status.clone();
                self.air_stem = crate::air::default_stem(&doc);
                self.air_dir = crate::air::default_out_dir(Some(path), &doc)
                    .display()
                    .to_string();
                self.air_source_status = status_note.clone();
                self.doc = Some(doc);
                self.snapshot = opened.snapshot;
                self.status = format!("已打开 {}（{clips} 个片段；{status_note}）", path.display());
                if let Some(source) = opened.source {
                    self.start_source_preview(&source);
                } else if !self.source_text.trim().is_empty() {
                    self.status = format!("{}；源模型未解析到可预览文件", self.status);
                }
            }
            Err(error) => self.status = error,
        }
    }

    fn save_project(&mut self) {
        let Some(doc) = &self.doc else {
            return;
        };
        let path = if self.project_text.trim().is_empty() {
            self.project_path.clone()
        } else {
            Some(PathBuf::from(self.project_text.trim()))
        };
        let Some(path) = path else {
            self.status = "请填写保存路径（.json）".to_owned();
            return;
        };
        match project::save_project(&path, doc) {
            Ok(()) => {
                self.project_path = Some(path.clone());
                self.project_text = path.display().to_string();
                self.status = format!("已保存 {}", path.display());
            }
            Err(error) => self.status = error,
        }
    }

    pub(crate) fn replace_source(&mut self, source: &str) {
        self.source_text = source.to_owned();
        if let Some(doc) = self.doc.as_mut() {
            doc.source.path = source.to_owned();
        }
        self.reload_source_preview();
    }

    fn reload_source_preview(&mut self) {
        let source = self.source_text.trim().to_owned();
        if source.is_empty() {
            return;
        }
        let candidate = PathBuf::from(&source);
        let resolved = if candidate.is_absolute() {
            Some(candidate.clone())
        } else {
            self.project_path
                .as_ref()
                .and_then(|project| project.parent().map(|dir| dir.join(&candidate)))
                .filter(|path| path.is_file())
                .or_else(|| candidate.is_file().then_some(candidate))
        };
        if let Some(path) = resolved {
            self.start_source_preview(&path);
        } else {
            self.status = format!("源模型不存在：{source}");
        }
    }

    fn start_source_preview(&mut self, path: &Path) {
        match self.viewport.start_model(path) {
            Ok(()) => self.status = format!("{}（视口已加载源模型）", self.status),
            Err(error) => self.status = format!("源模型预览失败：{error}"),
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("动画编辑器");
            ui.separator();
            if ui.button("打开工程…").clicked() {
                self.picker
                    .open(PickFilter::AnimProject, &r3e_tool_kit::default_start_dir());
            }
            if ui.button("导入 AIR…").clicked() {
                self.picker
                    .open(PickFilter::Air, &r3e_tool_kit::default_start_dir());
            }
            if ui.button("新建").clicked() {
                self.new_project();
            }
            ui.label("工程");
            ui.add(
                egui::TextEdit::singleline(&mut self.project_text)
                    .desired_width(280.0)
                    .hint_text("project.json"),
            );
            if ui.button("保存").clicked() {
                self.save_project();
            }
            ui.separator();
            ui.label("源模型");
            ui.add(
                egui::TextEdit::singleline(&mut self.source_text)
                    .desired_width(240.0)
                    .hint_text("hero.glb"),
            );
            if ui.button("载入预览").clicked() {
                if let Some(doc) = self.doc.as_mut() {
                    doc.source.path = self.source_text.trim().to_owned();
                }
                self.reload_source_preview();
            }
            ui.separator();
            ui.label("抓帧");
            ui.add(
                egui::TextEdit::singleline(&mut self.capture_path)
                    .desired_width(130.0)
                    .hint_text("out.png"),
            );
            if ui.button("截一张").clicked() {
                let path = if self.capture_path.trim().is_empty() {
                    PathBuf::from("anim_capture.png")
                } else {
                    PathBuf::from(self.capture_path.trim())
                };
                match self.viewport.capture_png(&path) {
                    Ok(()) => self.status = format!("已写出 {}", path.display()),
                    Err(error) => self.status = error,
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("AIR 导出");
            ui.label("目录");
            ui.add(
                egui::TextEdit::singleline(&mut self.air_dir)
                    .desired_width(220.0)
                    .hint_text("输出目录"),
            );
            ui.label("文件名");
            ui.add(
                egui::TextEdit::singleline(&mut self.air_stem)
                    .desired_width(120.0)
                    .hint_text("hero"),
            );
            egui::ComboBox::from_id_salt("air-format")
                .selected_text(self.air_format.clone())
                .show_ui(ui, |ui| {
                    for format in ["bin", "json", "both"] {
                        ui.selectable_value(&mut self.air_format, format.to_owned(), format);
                    }
                });
            if ui.button("导出 AIR").clicked() {
                self.export_air();
            }
            if self
                .source_text
                .trim()
                .to_ascii_lowercase()
                .ends_with(".glb")
                && ui.button("回写 GLB").clicked()
            {
                self.writeback_glb();
            }
            if !self.air_source_status.is_empty() {
                ui.separator();
                ui.label(&self.air_source_status);
            }
        });
    }

    fn left_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("anim-left")
            .resizable(true)
            .default_size(250.0)
            .show(ui, |ui| {
                let Some(doc) = self.doc.as_mut() else {
                    ui.label("没有工程");
                    return;
                };
                ui.heading("片段");
                let mut add_clip = false;
                let mut remove_clip = None;
                ui.horizontal(|ui| {
                    add_clip = ui.button("+ 片段").clicked();
                    if ui.button("删除片段").clicked() {
                        remove_clip = self.selected_clip;
                    }
                });
                if add_clip {
                    let id = project::add_clip(doc);
                    self.selected_clip = Some(id);
                    self.selected_track = None;
                    self.selected_key = None;
                    self.status = "已新增片段".to_owned();
                }
                if let Some(id) = remove_clip {
                    if project::remove_clip(doc, id) {
                        self.selected_clip = doc.active_clip;
                        self.selected_track = None;
                        self.selected_key = None;
                    }
                }
                egui::ScrollArea::vertical()
                    .max_height(180.0)
                    .show(ui, |ui| {
                        for clip in &doc.clips {
                            let label = format!(
                                "{}  [{:.2}s · {} 轨]",
                                clip.name,
                                clip.duration,
                                clip.tracks.len()
                            );
                            if ui
                                .selectable_label(self.selected_clip == Some(clip.id), label)
                                .clicked()
                            {
                                self.selected_clip = Some(clip.id);
                                self.selected_track = None;
                                self.selected_key = None;
                                self.selected_notify = None;
                            }
                        }
                    });
                ui.separator();
                ui.heading("轨道");
                let Some(clip_id) = self.selected_clip else {
                    ui.label("选择片段");
                    return;
                };
                ui.horizontal(|ui| {
                    ui.label("目标节点");
                    ui.add(egui::DragValue::new(&mut self.new_target_node).range(0..=9999));
                    egui::ComboBox::from_id_salt("new-channel")
                        .selected_text(channel_names()[self.new_channel])
                        .show_ui(ui, |ui| {
                            for (index, name) in channel_names().iter().enumerate() {
                                ui.selectable_value(&mut self.new_channel, index, *name);
                            }
                        });
                });
                ui.horizontal(|ui| {
                    if ui.button("+ 轨道").clicked() {
                        if let Some(track_id) = project::add_track(doc, clip_id) {
                            if let Some(clip) = doc.clip_mut(clip_id) {
                                if let Some(track) =
                                    clip.tracks.iter_mut().find(|track| track.id == track_id)
                                {
                                    let node = r3e_anim_core::doc::NodeId(self.new_target_node);
                                    track.target = r3e_anim_core::doc::TargetRef::Node {
                                        id: node,
                                        path: String::new(),
                                    };
                                    track.channel = channel_from_index(self.new_channel);
                                }
                            }
                            self.selected_track = Some(track_id);
                            self.selected_key = None;
                            self.status = format!("已新增轨道 #{}", track_id.0);
                        }
                    }
                    if ui.button("删除轨道").clicked() {
                        if let Some(track_id) = self.selected_track {
                            if project::remove_track(doc, clip_id, track_id) {
                                self.selected_track = None;
                                self.selected_key = None;
                            }
                        }
                    }
                });
                let Some(clip) = doc.clip(clip_id) else {
                    return;
                };
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for track in &clip.tracks {
                        let label = format!(
                            "{:?}/{:?} · {} 帧{}",
                            track.channel,
                            track.target,
                            track.keys.len(),
                            if track.muted { " 静音" } else { "" }
                        );
                        if ui
                            .selectable_label(self.selected_track == Some(track.id), label)
                            .clicked()
                        {
                            self.selected_track = Some(track.id);
                            self.selected_key = None;
                        }
                    }
                });
            });
    }

    fn center_panel(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            let context = ui.ctx().clone();
            let duration = self.clip_duration();
            let clip_locked = self
                .selected_clip
                .and_then(|id| self.doc.as_ref().and_then(|doc| doc.clip(id)))
                .is_none();
            ui.horizontal(|ui| {
                let play_label = if self.playing {
                    "⏸ 暂停"
                } else {
                    "▶ 播放"
                };
                if ui.button(play_label).clicked() {
                    self.playing = !self.playing;
                }
                if ui.button("⏮").on_hover_text("回到 0 秒").clicked() {
                    self.time = 0.0;
                }
                ui.label("时间");
                ui.add(
                    egui::DragValue::new(&mut self.time)
                        .speed(0.01)
                        .range(0.0..=duration.max(0.01)),
                );
                ui.label(format!("/ {:.2}s", duration));
                let mut looping = self
                    .doc
                    .as_ref()
                    .and_then(|doc| self.selected_clip.and_then(|id| doc.clip(id)))
                    .is_some_and(|clip| clip.loop_mode == r3e_anim_core::doc::LoopMode::Loop);
                if ui.checkbox(&mut looping, "循环").changed() {
                    if let Some(clip) = self
                        .doc
                        .as_mut()
                        .and_then(|doc| self.selected_clip.and_then(|id| doc.clip_mut(id)))
                    {
                        clip.loop_mode = if looping {
                            r3e_anim_core::doc::LoopMode::Loop
                        } else {
                            r3e_anim_core::doc::LoopMode::Once
                        };
                    }
                }
                ui.label(format!("{:.0} fps", self.viewport.measured_fps()));
            });
            ui.separator();
            let viewport_height = (ui.available_height() * 0.48).max(150.0);
            self.viewport.show(ui, viewport_height, &context);
            if let Some(error) = self.viewport.error() {
                ui.colored_label(Color32::from_rgb(240, 90, 90), error);
            }
            ui.separator();
            let doc = self.doc.as_ref();
            let track = doc.and_then(|doc| {
                let clip_id = self.selected_clip?;
                let clip = doc.clip(clip_id)?;
                let track_id = self.selected_track?;
                clip.tracks.iter().find(|track| track.id == track_id)
            });
            let notifies: Vec<_> = doc
                .and_then(|doc| self.selected_clip.and_then(|id| doc.clip(id)))
                .map(|clip| clip.notifies.clone())
                .unwrap_or_default();
            let changed = timeline::show_timeline(
                ui,
                track,
                &notifies,
                duration,
                &mut self.time,
                self.selected_key,
            );
            if changed {
                self.playing = false;
            }
            ui.add_enabled_ui(!clip_locked, |ui| {
                timeline::show_curve(ui, track, duration, self.time, self.selected_key);
            });
        });
    }

    fn clip_duration(&self) -> f32 {
        self.doc
            .as_ref()
            .and_then(|doc| self.selected_clip.and_then(|id| doc.clip(id)))
            .map(|clip| clip.duration.max(0.01))
            .unwrap_or(1.0)
    }

    fn advance_playback(&mut self) {
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.last_tick)
            .as_secs_f32()
            .min(0.1);
        self.last_tick = now;
        if !self.playing {
            return;
        }
        let duration = self.clip_duration();
        let looping = self
            .doc
            .as_ref()
            .and_then(|doc| self.selected_clip.and_then(|id| doc.clip(id)))
            .is_some_and(|clip| clip.loop_mode == r3e_anim_core::doc::LoopMode::Loop);
        self.time += dt;
        if self.time >= duration {
            if looping {
                self.time %= duration;
            } else {
                self.time = duration;
                self.playing = false;
            }
        }
    }
}

pub(crate) fn channel_names() -> &'static [&'static str] {
    &[
        "Translation",
        "Rotation",
        "Scale",
        "MorphWeight",
        "Pointer(3)",
        "Visibility",
    ]
}

pub(crate) fn channel_from_index(index: usize) -> r3e_anim_core::doc::Channel {
    use r3e_anim_core::doc::Channel;
    match index {
        0 => Channel::Translation,
        1 => Channel::Rotation,
        2 => Channel::Scale,
        3 => Channel::MorphWeight,
        4 => Channel::Pointer { components: 3 },
        _ => Channel::Visibility,
    }
}

pub(crate) fn channel_to_index(channel: r3e_anim_core::doc::Channel) -> usize {
    use r3e_anim_core::doc::Channel;
    match channel {
        Channel::Translation => 0,
        Channel::Rotation => 1,
        Channel::Scale => 2,
        Channel::MorphWeight => 3,
        Channel::Pointer { .. } => 4,
        Channel::Visibility => 5,
    }
}

impl eframe::App for AnimEditorApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(path) = self.picker.show(ctx) {
            let lower = path.to_string_lossy().to_ascii_lowercase();
            if lower.ends_with(".json") && !lower.ends_with(".air.json") {
                self.open_project(&path);
            } else {
                // 与 anim-app `import_asset` 一致：AIR / GLB / glTF / FBX 都走源资产导入。
                self.import_air_path(&path);
            }
        }
        self.advance_playback();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        egui::Panel::top("anim-toolbar").show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("anim-status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.status);
                if let Some(doc) = &self.doc {
                    ui.separator();
                    ui.label(format!(
                        "{} 片段 · 版本 {} · {} fps",
                        doc.clips.len(),
                        doc.version,
                        doc.fps
                    ));
                }
            });
        });
        self.left_panel(ui);
        inspector::show(self, ui);
        self.center_panel(ui);
        if self.playing {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }

        if let Some((frames, path)) = self.capture_frames.clone() {
            if let Some(code) = self.viewport.capture_exit(frames, &path) {
                std::process::exit(code);
            }
        }
    }
}
