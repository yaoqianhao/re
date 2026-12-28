//! 内置自绘文件选择弹窗（仿启动器 filepick，不引入第三方对话框依赖）。

use std::fs;
use std::path::{Path, PathBuf};

use eframe::egui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickKind {
    Scene,
    Script,
    Air,
}

impl PickKind {
    fn title(self) -> &'static str {
        match self {
            Self::Scene => "选择场景 JSON",
            Self::Script => "选择 Rhai 脚本",
            Self::Air => "选择 AIR 资产（.air.bin / .air.json）",
        }
    }

    fn accepts(self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        let lower = name.to_ascii_lowercase();
        match self {
            Self::Scene => lower.ends_with(".json") && !lower.ends_with(".air.json"),
            Self::Script => lower.ends_with(".rhai"),
            Self::Air => lower.ends_with(".air.bin") || lower.ends_with(".air.json"),
        }
    }
}

pub struct FilePicker {
    open: bool,
    kind: PickKind,
    dir: PathBuf,
    entries: Vec<PathBuf>,
    error: Option<String>,
    picked: Option<(PickKind, PathBuf)>,
    /// 仅允许选择这一个文件（如「场景已定，脚本只能是其配套 .rhai」），此时不列目录、不可翻上级。
    only: Option<PathBuf>,
}

impl Default for FilePicker {
    fn default() -> Self {
        Self {
            open: false,
            kind: PickKind::Scene,
            dir: PathBuf::from("."),
            entries: Vec::new(),
            error: None,
            picked: None,
            only: None,
        }
    }
}

impl FilePicker {
    /// 打开弹窗并定位到起始目录（不可用时退到当前目录），可选任意符合条件的文件。
    pub fn open(&mut self, kind: PickKind, start_dir: &Path) {
        self.kind = kind;
        self.open = true;
        self.picked = None;
        self.only = None;
        self.dir = if start_dir.is_dir() {
            start_dir.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        };
        self.refresh();
    }

    /// 受限模式：弹窗只列出并允许选择 `file` 这一个文件。
    pub fn open_only(&mut self, kind: PickKind, file: &Path) {
        self.kind = kind;
        self.open = true;
        self.picked = None;
        self.only = Some(file.to_path_buf());
        self.dir = file
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        self.refresh();
    }

    fn refresh(&mut self) {
        self.entries.clear();
        self.error = None;
        if let Some(only) = &self.only {
            if only.is_file() && self.kind.accepts(only) {
                self.entries = vec![only.clone()];
            } else {
                self.error = Some(format!("受限脚本不存在：{}", only.display()));
            }
            return;
        }
        let read = match fs::read_dir(&self.dir) {
            Ok(read) => read,
            Err(err) => {
                self.error = Some(format!("读取目录失败：{err}"));
                return;
            }
        };
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        for item in read.flatten() {
            let path = item.path();
            if path.is_dir() {
                dirs.push(path);
            } else if self.kind.accepts(&path) {
                files.push(path);
            }
        }
        dirs.sort();
        files.sort();
        self.entries = dirs;
        self.entries.extend(files);
    }

    fn enter(&mut self, dir: PathBuf) {
        self.dir = dir;
        self.refresh();
    }

    /// 每帧调用：绘制弹窗并在确认选择后返回 `(类型, 路径)`。
    pub fn show(&mut self, ctx: &egui::Context) -> Option<(PickKind, PathBuf)> {
        if !self.open {
            return self.picked.take();
        }
        let mut open = self.open;
        let mut enter_dir: Option<PathBuf> = None;
        let mut picked: Option<PathBuf> = None;
        egui::Window::new(self.kind.title())
            .open(&mut open)
            .default_size([560.0, 460.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let restricted = self.only.is_some();
                    if ui
                        .add_enabled(!restricted, egui::Button::new("上一级"))
                        .clicked()
                    {
                        if let Some(parent) = self.dir.parent() {
                            enter_dir = Some(parent.to_path_buf());
                        }
                    }
                    ui.label(self.dir.display().to_string());
                });
                if self.only.is_some() {
                    ui.colored_label(
                        egui::Color32::from_rgb(120, 190, 240),
                        "当前场景已选定：只能加载该场景的配套 .rhai 脚本",
                    );
                }
                if let Some(err) = &self.error {
                    ui.colored_label(egui::Color32::from_rgb(240, 90, 90), err);
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for path in &self.entries {
                            let is_dir = path.is_dir();
                            let label = if is_dir {
                                format!(
                                    "[目录] {}",
                                    path.file_name().and_then(|n| n.to_str()).unwrap_or("?")
                                )
                            } else {
                                path.file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("?")
                                    .to_owned()
                            };
                            if ui.selectable_label(false, label).clicked() {
                                if is_dir {
                                    enter_dir = Some(path.clone());
                                } else {
                                    picked = Some(path.clone());
                                }
                            }
                        }
                    });
            });
        if let Some(dir) = enter_dir {
            self.enter(dir);
        }
        if let Some(path) = picked {
            self.open = false;
            self.picked = Some((self.kind, path));
        }
        if !open {
            self.open = false;
        }
        self.picked.take()
    }
}
