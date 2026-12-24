//! 内置文件选择弹窗：不引第三方对话框 crate（`rfd` 之类），只用一个 egui 窗口。
//!
//! 存在的理由与启动器整体一致：这台机器上加新依赖要过网络索引 + build script 的坑，
//! 而这里需要的只是「列目录 → 点一个 `.json`」，egui 自己就能画。代价是样式不如原生
//! 对话框，换来的是零依赖、零平台分支。
//!
//! 交互：双击或「选择」确认；「⬆ 上一级」与快捷位置换目录；只列目录 + `.json`。

use std::path::{Path, PathBuf};

use eframe::egui;

/// 目录里的一行。
#[derive(Debug, Clone)]
struct PickEntry {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: u64,
}

/// 收哪些文件（目录始终可进，目录本身也可能是要选的东西）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PickKind {
    /// 场景 JSON。
    #[default]
    SceneJson,
    /// 单个模型文件：`.glb` / `.gltf` / `.fbx`；`.blend` 可选中后会提示先导出。
    ModelFile,
    /// 只选目录：确认按钮选的是「当前目录」。
    Directory,
    /// 单个粒子特效（`.ron`）：左栏「特效」页的「打开特效…」。
    EffectRon,
}

impl PickKind {
    fn title(self) -> &'static str {
        match self {
            Self::SceneJson => "选择场景 JSON",
            Self::ModelFile => "选择模型文件（.glb / .gltf / .fbx / .blend）",
            Self::Directory => "选择目录",
            Self::EffectRon => "选择粒子特效（.ron）",
        }
    }

    /// 目录一律放行（要能往下翻），文件按种类过滤。
    fn matches(self, path: &Path) -> bool {
        match self {
            Self::SceneJson => is_scene_json(path),
            Self::ModelFile => is_model_file(path) || is_blend_file(path),
            Self::Directory => false,
            Self::EffectRon => is_effect_file(path),
        }
    }

    fn empty_hint(self) -> &'static str {
        match self {
            Self::SceneJson => "此目录没有子目录或 .json 文件",
            Self::ModelFile => "此目录没有子目录或模型文件（glb/gltf/fbx/blend）",
            Self::Directory => "此目录没有子目录",
            Self::EffectRon => "此目录没有子目录或 .ron 特效文件",
        }
    }
}

/// 文件选择器状态（挂在 [`crate::scenes::ScenePicker`] 上，跨帧保留）。
#[derive(Debug, Default)]
pub struct FilePicker {
    /// 是否正在显示。
    open: bool,
    /// 当前目录。
    dir: PathBuf,
    entries: Vec<PickEntry>,
    /// 单选中（未确认）的文件。
    selected: Option<PathBuf>,
    error: Option<String>,
    /// 快捷位置（标签 + 路径），由调用方按上下文给。
    shortcuts: Vec<(String, PathBuf)>,
    /// 这次在挑什么（决定标题、文件过滤与确认语义）。
    kind: PickKind,
}

impl FilePicker {
    /// 打开弹窗并跳到 `dir`（不是目录时退到它的父目录）。
    pub fn open(&mut self, dir: &Path, shortcuts: Vec<(String, PathBuf)>) {
        self.open_kind(dir, shortcuts, PickKind::SceneJson);
    }

    /// 按指定种类打开（模型库目录 / 单个模型文件 / 场景 JSON）。
    pub fn open_kind(&mut self, dir: &Path, shortcuts: Vec<(String, PathBuf)>, kind: PickKind) {
        self.shortcuts = shortcuts;
        self.selected = None;
        self.error = None;
        self.kind = kind;
        self.open = true;
        self.navigate(dir);
    }

    fn navigate(&mut self, dir: &Path) {
        self.dir = if dir.is_dir() {
            dir.to_path_buf()
        } else {
            dir.parent()
                .map(Path::to_path_buf)
                .filter(|parent| parent.is_dir())
                .unwrap_or_else(|| self.dir.clone())
        };
        self.reload();
    }

    fn reload(&mut self) {
        self.entries.clear();
        self.error = None;
        let read = match std::fs::read_dir(&self.dir) {
            Ok(read) => read,
            Err(error) => {
                self.error = Some(format!("读取 {} 失败：{error}", self.dir.display()));
                return;
            }
        };
        for entry in read.filter_map(Result::ok) {
            let path = entry.path();
            let is_dir = path.is_dir();
            let name = entry.file_name().to_string_lossy().into_owned();
            // 隐藏项（`.git` 一类）不进列表，免得翻目录时被它们占满。
            if name.starts_with('.') || (!is_dir && !self.kind.matches(&path)) {
                continue;
            }
            let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
            self.entries.push(PickEntry {
                name,
                path,
                is_dir,
                size,
            });
        }
        sort_entries(&mut self.entries);
    }

    /// 画弹窗；返回 `Some(path)` 表示用户确认了一个文件。
    pub fn show(&mut self, ctx: &egui::Context) -> Option<PathBuf> {
        if !self.open {
            return None;
        }
        let mut chosen: Option<PathBuf> = None;
        let mut still_open = true;
        let mut cancelled = false;
        egui::Window::new(self.kind.title())
            .open(&mut still_open)
            .collapsible(false)
            .resizable(true)
            .default_width(640.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("⬆ 上一级").clicked() {
                        if let Some(parent) = self.dir.parent().map(Path::to_path_buf) {
                            self.navigate(&parent);
                        }
                    }
                    ui.label(self.dir.display().to_string());
                });
                ui.horizontal_wrapped(|ui| {
                    for (label, path) in self.shortcuts.clone() {
                        if ui.small_button(label).clicked() {
                            self.navigate(&path);
                        }
                    }
                });
                if let Some(error) = &self.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, error);
                }
                ui.separator();
                // 闭包里不能再借 `self.entries`（要同时改 `selected`），先拷一份。
                let entries = self.entries.clone();
                let mut enter: Option<PathBuf> = None;
                egui::ScrollArea::vertical()
                    .id_salt("scene-file-picker-list")
                    .max_height(320.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if entries.is_empty() {
                            ui.label(self.kind.empty_hint());
                        }
                        for entry in &entries {
                            let text = if entry.is_dir {
                                format!("[目录] {}", entry.name)
                            } else {
                                format!("{:<48} {}", entry.name, human_size(entry.size))
                            };
                            let selected = self.selected.as_ref() == Some(&entry.path);
                            let response = ui.selectable_label(selected, text);
                            if response.clicked() {
                                if entry.is_dir {
                                    enter = Some(entry.path.clone());
                                } else {
                                    self.selected = Some(entry.path.clone());
                                }
                            }
                            if response.double_clicked() && !entry.is_dir {
                                chosen = Some(entry.path.clone());
                            }
                        }
                    });
                if let Some(dir) = enter {
                    self.navigate(&dir);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    // 「只选目录」时确认的就是当前所在目录，文件行只是用来往下翻。
                    if self.kind == PickKind::Directory {
                        if ui.button("选择此目录").clicked() {
                            chosen = Some(self.dir.clone());
                        }
                        if ui.button("取消").clicked() {
                            cancelled = true;
                        }
                        ui.label(format!("当前：{}", self.dir.display()));
                        return;
                    }
                    let picked = self.selected.clone();
                    if ui
                        .add_enabled(picked.is_some(), egui::Button::new("选择"))
                        .clicked()
                    {
                        chosen = picked.clone();
                    }
                    if ui.button("取消").clicked() {
                        cancelled = true;
                    }
                    match &picked {
                        Some(path) => ui.label(format!("已选：{}", path.display())),
                        None => ui.label("点一行选中，双击直接确认"),
                    };
                });
            });
        if chosen.is_some() || cancelled || !still_open {
            self.open = false;
        }
        chosen
    }
}

/// 只认 `.json`（场景文件的唯一扩展名）。
fn is_scene_json(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
}

/// 可直接交给统一资产管线的模型文件：`glb` / `gltf` / `fbx`。
pub(crate) fn is_model_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["glb", "gltf", "fbx"]
                .iter()
                .any(|format| ext.eq_ignore_ascii_case(format))
        })
}

/// Blender 工程只用于给出导出提示，不进入运行时的模型扫描与抓图管线。
fn is_blend_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("blend"))
}

/// 粒子特效的唯一扩展名（`particle_core::load_effect` 只吃 RON）。
pub(crate) fn is_effect_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ron"))
}

/// 目录在前，其次按名字（不区分大小写）。
fn sort_entries(entries: &mut [PickEntry]) {
    entries.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
}

fn human_size(bytes: u64) -> String {
    if bytes >= 1 << 20 {
        format!("{:.1} MB", bytes as f64 / (1u64 << 20) as f64)
    } else if bytes >= 1 << 10 {
        format!("{:.0} KB", bytes as f64 / (1u64 << 10) as f64)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, is_dir: bool) -> PickEntry {
        PickEntry {
            name: name.to_owned(),
            path: PathBuf::from(name),
            is_dir,
            size: 0,
        }
    }

    #[test]
    fn directories_come_first_then_case_insensitive_names() {
        let mut entries = vec![
            entry("zebra.json", false),
            entry("Alpha", true),
            entry("beta.json", false),
            entry("Beta2", true),
        ];
        sort_entries(&mut entries);
        assert_eq!(
            entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["Alpha", "Beta2", "beta.json", "zebra.json"]
        );
    }

    #[test]
    fn only_json_files_pass_the_filter() {
        assert!(is_scene_json(Path::new("_scene_Box_front.json")));
        assert!(is_scene_json(Path::new("A.JSON")));
        assert!(!is_scene_json(Path::new("readme.md")));
        assert!(!is_scene_json(Path::new("noext")));
    }

    #[test]
    fn model_filter_accepts_fbx_and_offers_blend_for_export_hint() {
        assert!(is_model_file(Path::new("Box.glb")));
        assert!(is_model_file(Path::new("A.GLTF")));
        assert!(is_model_file(Path::new("Character.FBX")));
        assert!(PickKind::ModelFile.matches(Path::new("scene.blend")));
        assert!(!is_model_file(Path::new("scene.blend")));
        assert!(!is_model_file(Path::new("_scene_Box_front.json")));
        assert!(!is_model_file(Path::new("noext")));
    }

    /// 无窗口跑一遍真实的 egui 帧：开目录、画列表、不确认 → 必须返回 `None` 且不 panic。
    ///
    /// 这条专门盯「弹窗只在点击时才执行」的那部分代码——它平时不进冒烟测试，
    /// 只靠真机点一次才发现问题太晚。
    #[test]
    fn show_draws_a_frame_and_confirms_nothing() {
        let ctx = egui::Context::default();
        let mut picker = FilePicker::default();
        picker.open(
            Path::new("."),
            vec![("当前目录".to_owned(), PathBuf::from("."))],
        );
        assert!(!picker.entries.is_empty(), "仓库根目录不该是空的");
        let mut chosen = None;
        // `FullOutput` 里的 `textures_delta` 必须消费掉，直接 drop 会 panic。
        let finish = |output: egui::FullOutput| {
            let mut output = output;
            output.textures_delta.clear();
        };
        finish(ctx.run_ui(egui::RawInput::default(), |_| {
            chosen = picker.show(&ctx);
        }));
        assert!(chosen.is_none());
        // 再跑一帧：窗口跨帧保留状态，不能因为重复绘制而报错。
        finish(ctx.run_ui(egui::RawInput::default(), |_| {
            chosen = picker.show(&ctx);
        }));
        assert!(chosen.is_none());
    }
}
