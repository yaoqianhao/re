use r3e_tool_kit::eframe;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, RichText};
use r3e_asset::AssetEntry;
use r3e_asset_tool::retarget::run::{RetargetOutcome, RetargetRequest};
use r3e_tool_kit::r3e_runtime::preview_host::PreviewAnimCommand;
use r3e_tool_kit::{FilePicker, PickFilter, ToolViewport};
use serde_json::Value;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use crate::hair_ui::{HairPick, HairState};
use crate::report;

#[derive(Clone, Default)]
pub struct Startup {
    pub model: Option<PathBuf>,
    pub capture: Option<PathBuf>,
    pub extensions: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Components,
    Materials,
    Textures,
    Animations,
    Rig,
    Problems,
    Retarget,
    Assemble,
    Hair,
}

impl Tab {
    const ALL: [Tab; 10] = [
        Tab::Overview,
        Tab::Components,
        Tab::Materials,
        Tab::Textures,
        Tab::Animations,
        Tab::Rig,
        Tab::Problems,
        Tab::Retarget,
        Tab::Assemble,
        Tab::Hair,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Overview => "概览",
            Self::Components => "组件",
            Self::Materials => "材质",
            Self::Textures => "贴图",
            Self::Animations => "动画",
            Self::Rig => "骨架",
            Self::Problems => "问题",
            Self::Retarget => "重定向",
            Self::Assemble => "组装",
            Self::Hair => "毛发",
        }
    }
}

pub struct AssetToolApp {
    pub(crate) entry: Option<AssetEntry>,
    pub(crate) source: Option<PathBuf>,
    bytes: u64,
    pub(crate) path_text: String,
    picker: FilePicker,
    pub(crate) viewport: ToolViewport,
    tab: Tab,
    pub(crate) status: String,
    report_path: String,
    capture_path: String,
    capture_frames: Option<(u32, PathBuf)>,
    retarget_source: String,
    retarget_target: String,
    retarget_out: String,
    retarget_map: String,
    retarget_anim: String,
    retarget_picks: String,
    retarget_scale_motion: bool,
    retarget_no_twist: bool,
    retarget_status: String,
    retarget_report: String,
    retarget_job: Option<Receiver<Result<RetargetOutcome, String>>>,
    pub(crate) assemble_base: String,
    pub(crate) assemble_dir: String,
    pub(crate) assemble_exts: Vec<(PathBuf, bool, String)>,
    pub(crate) assemble_status: String,
    pub(crate) hair: HairState,
    pub(crate) hair_picker: FilePicker,
    pub(crate) hair_pending: Option<HairPick>,
}

impl AssetToolApp {
    pub fn new(cc: &eframe::CreationContext<'_>, startup: Startup) -> Self {
        let mut viewport = ToolViewport::new();
        viewport.set_gpu(cc.wgpu_render_state.clone());
        let mut app = Self {
            entry: None,
            source: None,
            bytes: 0,
            path_text: String::new(),
            picker: FilePicker::default(),
            viewport,
            tab: Tab::Overview,
            status: "打开模型开始检查（视口与信息面板共用同一份 r3e 导入结果）".to_owned(),
            report_path: String::new(),
            capture_path: String::new(),
            capture_frames: startup.capture.map(|path| (30, path)),
            retarget_source: String::new(),
            retarget_target: String::new(),
            retarget_out: String::new(),
            retarget_map: String::new(),
            retarget_anim: String::new(),
            retarget_picks: String::new(),
            retarget_scale_motion: true,
            retarget_no_twist: false,
            retarget_status: "选择源动作与目标角色后点击“执行重定向”".to_owned(),
            retarget_report: String::new(),
            retarget_job: None,
            assemble_base: "assets/humanbase/female/humanbase_female.glb".to_owned(),
            assemble_dir: "assets/extensions".to_owned(),
            assemble_exts: Vec::new(),
            assemble_status: "选择基座与扩展（nh-extension/1）后点击“组装预览”".to_owned(),
            hair: HairState::new(),
            hair_picker: FilePicker::default(),
            hair_pending: None,
        };
        app.scan_extensions();
        if let Some(model) = startup.model {
            if startup.extensions.is_empty() {
                app.open_model(&model);
            } else {
                app.assemble_base = model.display().to_string();
                app.assemble_preview(&model, &startup.extensions);
            }
        }
        app
    }

    fn open_model(&mut self, path: &Path) {
        self.path_text = path.display().to_string();
        self.entry = None;
        self.source = None;
        self.bytes = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        let imported = match r3e_asset::ImporterRegistry::with_builtin().import(path) {
            Ok(entry) => Ok(entry),
            Err(error) => {
                let lower = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if lower.ends_with(".air.bin") || lower.ends_with(".air.json") {
                    r3e_asset::load_air_file(path).map_err(|air| format!("{error}；AIR：{air}"))
                } else {
                    Err(error.to_string())
                }
            }
        };
        match imported {
            Ok(entry) => {
                let count = entry.meshes.len();
                self.status = format!(
                    "已导入 {}：{} 个网格 / {} 条动画",
                    path.display(),
                    count,
                    entry.animations.len()
                );
                self.entry = Some(entry);
                self.source = Some(path.to_path_buf());
            }
            Err(error) => {
                self.status = format!("导入失败：{error}");
            }
        }
        if let Err(error) = self.viewport.start_model(path) {
            self.status = format!("{}；视口：{error}", self.status);
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("资产检查器（asset3d）");
            ui.separator();
            if ui.button("打开模型…").clicked() {
                self.picker
                    .open(PickFilter::Model, &r3e_tool_kit::default_start_dir());
            }
            ui.label("路径");
            ui.add(
                egui::TextEdit::singleline(&mut self.path_text)
                    .desired_width(340.0)
                    .hint_text("模型路径"),
            );
            if ui.button("重新导入").clicked() {
                let path = PathBuf::from(self.path_text.trim());
                if path.is_file() {
                    self.open_model(&path);
                } else {
                    self.status = "路径不存在".to_owned();
                }
            }
            ui.separator();
            ui.label("报告");
            ui.add(
                egui::TextEdit::singleline(&mut self.report_path)
                    .desired_width(150.0)
                    .hint_text("out.json"),
            );
            if ui.button("导出 JSON").clicked() {
                self.export_report();
            }
            ui.label("抓帧");
            ui.add(
                egui::TextEdit::singleline(&mut self.capture_path)
                    .desired_width(140.0)
                    .hint_text("out.png"),
            );
            if ui.button("截一张").clicked() {
                let path = if self.capture_path.trim().is_empty() {
                    PathBuf::from("asset_capture.png")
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

    fn export_report(&mut self) {
        let (Some(entry), Some(source)) = (&self.entry, &self.source) else {
            self.status = "没有已导入的资产".to_owned();
            return;
        };
        let path = if self.report_path.trim().is_empty() {
            source.with_extension("report.json")
        } else {
            PathBuf::from(self.report_path.trim())
        };
        let json = report::build_report(entry, source, self.bytes);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(
            &path,
            serde_json::to_string_pretty(&json).unwrap_or_default(),
        ) {
            Ok(()) => {
                self.report_path = path.display().to_string();
                self.status = format!("报告已写出 {}", path.display());
            }
            Err(error) => self.status = format!("写出失败：{error}"),
        }
    }

    fn left_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("asset-left")
            .resizable(true)
            .default_size(260.0)
            .show(ui, |ui| {
                ui.heading("资产");
                if let Some(source) = &self.source {
                    ui.label(
                        RichText::new(
                            source
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or("?"),
                        )
                        .strong(),
                    );
                    ui.small(source.display().to_string());
                    ui.small(format!("{} 字节", self.bytes));
                } else {
                    ui.label("未加载");
                }
                ui.separator();
                ui.heading("动画控制");
                let animations = self.viewport.animations();
                if animations.is_empty() {
                    ui.label("当前资产没有可播放动画实例");
                }
                for anim in &animations {
                    ui.group(|ui| {
                        ui.label(RichText::new(&anim.instance).strong());
                        ui.horizontal(|ui| {
                            let label = if anim.playing {
                                "⏸ 暂停"
                            } else {
                                "▶ 播放"
                            };
                            if ui.button(label).clicked() {
                                self.viewport.control_animation(PreviewAnimCommand::Play {
                                    instance: anim.instance.clone(),
                                    playing: !anim.playing,
                                });
                            }
                            ui.label(format!("{:.2}/{:.2}s", anim.time, anim.duration));
                        });
                        egui::ComboBox::from_id_salt(("clip", &anim.instance))
                            .selected_text(anim.clip.clone())
                            .show_ui(ui, |ui| {
                                for clip in &anim.clips {
                                    if ui.selectable_label(*clip == anim.clip, clip).clicked() {
                                        self.viewport.control_animation(PreviewAnimCommand::Clip {
                                            instance: anim.instance.clone(),
                                            clip: clip.clone(),
                                        });
                                    }
                                }
                            });
                    });
                }
                ui.separator();
                ui.heading("操作");
                if ui.button("清空并卸载").clicked() {
                    self.viewport.stop();
                    self.entry = None;
                    self.source = None;
                    self.status = "已卸载".to_owned();
                }
            });
    }

    fn right_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::right("asset-inspector")
            .resizable(true)
            .default_size(440.0)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for tab in Tab::ALL {
                        if ui.selectable_label(self.tab == tab, tab.label()).clicked() {
                            self.tab = tab;
                        }
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.tab_body(ui));
            });
    }

    fn tab_body(&mut self, ui: &mut egui::Ui) {
        if self.tab == Tab::Retarget {
            self.retarget_tab(ui);
            return;
        }
        if self.tab == Tab::Assemble {
            self.assemble_tab(ui);
            return;
        }
        if self.tab == Tab::Hair {
            self.hair_tab(ui);
            return;
        }
        if self.tab == Tab::Components {
            self.components_tab(ui);
            return;
        }
        let Some(entry) = &self.entry else {
            ui.label("请先打开一个模型文件");
            return;
        };
        match self.tab {
            Tab::Retarget | Tab::Assemble | Tab::Components | Tab::Hair => {}
            Tab::Overview => {
                let path = self.source.as_deref().unwrap_or(Path::new("?"));
                let overview = report::overview(entry, path, self.bytes);
                show_json_grid(ui, &overview);
            }
            Tab::Materials => {
                let rows = report::materials(entry);
                if rows.is_empty() {
                    ui.label("没有材质");
                }
                for row in rows {
                    ui.group(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "#{} {}",
                                row["index"],
                                row["name"].as_str().unwrap_or("?")
                            ))
                            .strong(),
                        );
                        ui.label(format!(
                            "base={:.3},{:.3},{:.3},{:.3}  metal={:.2}  rough={:.2}",
                            row["base_color"][0].as_f64().unwrap_or(0.0),
                            row["base_color"][1].as_f64().unwrap_or(0.0),
                            row["base_color"][2].as_f64().unwrap_or(0.0),
                            row["base_color"][3].as_f64().unwrap_or(1.0),
                            row["metallic"].as_f64().unwrap_or(0.0),
                            row["roughness"].as_f64().unwrap_or(0.0)
                        ));
                        ui.label(format!(
                            "双面={} 透明混合={} unlit={} 贴图={:?}",
                            row["double_sided"], row["alpha_blend"], row["unlit"], row["textures"]
                        ));
                    });
                }
            }
            Tab::Textures => {
                let rows = report::textures(entry);
                if rows.is_empty() {
                    ui.label("没有贴图");
                }
                egui::Grid::new("textures-grid")
                    .num_columns(4)
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label("index");
                        ui.label("文件");
                        ui.label("槽位");
                        ui.label("状态");
                        ui.end_row();
                        for row in rows {
                            ui.label(row["index"].to_string());
                            ui.label(row["filename"].as_str().unwrap_or("-"));
                            ui.label(row["slot"].as_str().unwrap_or("-"));
                            ui.label(format!(
                                "{} · {} B · {}",
                                if row["embedded"].as_bool().unwrap_or(false) {
                                    "内嵌"
                                } else {
                                    "外链"
                                },
                                row["bytes"].as_u64().unwrap_or(0),
                                if row["has_file"].as_bool().unwrap_or(false) {
                                    "可读"
                                } else {
                                    "缺失"
                                }
                            ));
                            ui.end_row();
                        }
                    });
            }
            Tab::Animations => {
                let rows = report::animations(entry);
                if rows.is_empty() {
                    ui.label("没有动画");
                }
                for row in rows {
                    ui.group(|ui| {
                        ui.label(RichText::new(row["name"].as_str().unwrap_or("?")).strong());
                        ui.label(format!(
                            "时长 {:.2}s · {} 条轨道",
                            row["duration"].as_f64().unwrap_or(0.0),
                            row["tracks"].as_u64().unwrap_or(0)
                        ));
                    });
                }
            }
            Tab::Rig => {
                show_json_grid(ui, &report::rig(entry));
                ui.separator();
                ui.label("骨骼表");
                for (index, skin) in entry.skins.iter().enumerate() {
                    ui.label(format!("#{index}: {} 关节", skin.joint_count()));
                }
            }
            Tab::Problems => {
                let problems = report::problems(entry);
                if problems.is_empty() {
                    ui.colored_label(Color32::from_rgb(110, 220, 140), "✔ 引擎审计未发现问题");
                }
                for problem in problems {
                    ui.colored_label(Color32::from_rgb(240, 170, 90), format!("• {problem}"));
                }
            }
        }
    }

    fn retarget_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("动作重定向（UE5 Mannequin → Tripo 人形）");
        ui.label("源动作、目标角色与输出均只写新 GLB，不修改已有 mesh / 材质 / 蒙皮。");
        ui.separator();
        egui::Grid::new("retarget-grid")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("源动作");
                ui.add(
                    egui::TextEdit::singleline(&mut self.retarget_source)
                        .desired_width(300.0)
                        .hint_text("源动作 .glb / .fbx / .vrm"),
                );
                ui.end_row();
                ui.label("目标角色");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.retarget_target)
                            .desired_width(240.0)
                            .hint_text("目标角色 .glb / .vrm"),
                    );
                    if ui.button("当前模型").clicked() && !self.path_text.trim().is_empty() {
                        self.retarget_target = self.path_text.trim().to_owned();
                    }
                });
                ui.end_row();
                ui.label("输出");
                ui.add(
                    egui::TextEdit::singleline(&mut self.retarget_out)
                        .desired_width(300.0)
                        .hint_text("输出 .glb（不能与输入相同）"),
                );
                ui.end_row();
                ui.label("映射文件");
                ui.add(
                    egui::TextEdit::singleline(&mut self.retarget_map)
                        .desired_width(300.0)
                        .hint_text("可选：骨骼映射 JSON 路径"),
                );
                ui.end_row();
                ui.label("动作名");
                ui.add(
                    egui::TextEdit::singleline(&mut self.retarget_anim)
                        .desired_width(300.0)
                        .hint_text("可选：多条动作时指定"),
                );
                ui.end_row();
                ui.label("自检骨骼");
                ui.add(
                    egui::TextEdit::singleline(&mut self.retarget_picks)
                        .desired_width(300.0)
                        .hint_text("可选：逗号分隔，默认自动挑"),
                );
                ui.end_row();
            });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.retarget_scale_motion, "根位移按腿长缩放");
            ui.checkbox(&mut self.retarget_no_twist, "排除 Twist 辅助骨");
        });
        let running = self.retarget_job.is_some();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!running, egui::Button::new("执行重定向"))
                .clicked()
            {
                self.start_retarget();
            }
            if running {
                ui.spinner();
                ui.label("重定向中…");
            }
        });
        ui.separator();
        ui.label(RichText::new(&self.retarget_status).strong());
        if !self.retarget_report.is_empty() {
            ui.separator();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.monospace(&self.retarget_report);
                });
        }
    }

    fn start_retarget(&mut self) {
        let request = RetargetRequest {
            source: PathBuf::from(self.retarget_source.trim()),
            target: PathBuf::from(self.retarget_target.trim()),
            out: PathBuf::from(self.retarget_out.trim()),
            map: {
                let text = self.retarget_map.trim();
                (!text.is_empty()).then(|| PathBuf::from(text))
            },
            anim: {
                let text = self.retarget_anim.trim();
                (!text.is_empty()).then(|| text.to_owned())
            },
            scale_motion: self.retarget_scale_motion,
            no_twist: self.retarget_no_twist,
            picks: {
                let text = self.retarget_picks.trim();
                if text.is_empty() {
                    None
                } else {
                    Some(
                        text.split(',')
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                            .collect(),
                    )
                }
            },
        };
        if let Err(error) = request.validate() {
            self.retarget_status = error;
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = r3e_asset_tool::retarget::run::run(&request);
            let _ = tx.send(result);
        });
        self.retarget_job = Some(rx);
        self.retarget_status = "重定向中…".to_owned();
        self.retarget_report.clear();
    }

    fn poll_retarget(&mut self) {
        let Some(rx) = &self.retarget_job else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(outcome)) => {
                self.retarget_status = format!(
                    "{}（自检{}）",
                    outcome.log,
                    if outcome.ok { "通过" } else { "失败" }
                );
                self.retarget_report = outcome.report;
                self.retarget_job = None;
                if outcome.ok {
                    let out = PathBuf::from(self.retarget_out.trim());
                    if out.is_file() {
                        self.open_model(&out);
                    }
                }
            }
            Ok(Err(error)) => {
                self.retarget_status = format!("失败：{error}");
                self.retarget_job = None;
            }
            Err(TryRecvError::Disconnected) => {
                self.retarget_status = "重定向线程提前结束".to_owned();
                self.retarget_job = None;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    fn center_panel(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            let context = ui.ctx().clone();
            ui.horizontal(|ui| {
                let mut anim = *self.viewport.anim_enabled();
                if ui.checkbox(&mut anim, "推进动画").changed() {
                    *self.viewport.anim_enabled() = anim;
                }
                ui.label(format!("{:.0} fps", self.viewport.measured_fps()));
                if let Some(entry) = &self.entry {
                    ui.separator();
                    ui.label(format!(
                        "{} 顶点 / {} 三角面 / {} 动画",
                        entry.vertex_total(),
                        entry.triangle_total(),
                        entry.animations.len()
                    ));
                }
            });
            ui.separator();
            let height = (ui.available_height() - 8.0).max(120.0);
            self.viewport.show(ui, height, &context);
            if let Some(error) = self.viewport.error() {
                ui.colored_label(Color32::from_rgb(240, 90, 90), error);
            }
        });
    }
}

fn show_json_grid(ui: &mut egui::Ui, value: &Value) {
    let Some(map) = value.as_object() else {
        ui.label(value.to_string());
        return;
    };
    egui::Grid::new("json-grid")
        .num_columns(2)
        .striped(true)
        .show(ui, |ui| {
            for (key, value) in map {
                ui.label(RichText::new(key).strong());
                ui.label(match value {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                });
                ui.end_row();
            }
        });
}

impl eframe::App for AssetToolApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(path) = self.picker.show(ctx) {
            self.open_model(&path);
        }
        if let Some(path) = self.hair_picker.show(ctx) {
            self.on_hair_picked(path);
        }
        if self.retarget_job.is_some() {
            self.poll_retarget();
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("asset-toolbar").show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("asset-status").show(ui, |ui| {
            ui.label(&self.status);
        });
        self.left_panel(ui);
        self.right_panel(ui);
        self.center_panel(ui);

        if let Some((frames, path)) = self.capture_frames.clone() {
            if let Some(code) = self.viewport.capture_exit(frames, &path) {
                std::process::exit(code);
            }
        }
    }
}
