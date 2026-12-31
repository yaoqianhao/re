//! 内置自绘文件选择弹窗（零第三方对话框依赖），按工具过滤扩展名。

use std::fs;
use std::path::{Path, PathBuf};

use eframe::egui;

/// 各工具需要挑选的文件类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickFilter {
    /// RON 粒子特效。
    Effect,
    /// 可预览的 3D 模型（与引擎导入注册表一致：glb / gltf / fbx / obj / air）。
    Model,
    /// Wavefront OBJ（毛发发卡等静态网格）。
    Obj,
    /// 贴图图片（png / jpg / tga / bmp / webp）。
    Texture,
    /// 动画工程（`.json` / `.a3d-anim.json`）。
    AnimProject,
    /// 动画源资产（AIR `.air.bin/.air.json` 或 GLB/glTF/FBX，对齐 anim-app `import_asset`）。
    Air,
    /// 角色配方 JSON。
    Recipe,
}

impl PickFilter {
    pub fn title(self) -> &'static str {
        match self {
            Self::Effect => "选择粒子特效（.ron）",
            Self::Model => "选择 3D 模型",
            Self::Obj => "选择 OBJ 网格（.obj）",
            Self::Texture => "选择贴图（PNG / JPG / TGA / BMP / WEBP）",
            Self::AnimProject => "选择动画工程",
            Self::Air => "选择动画资产（AIR / GLB / glTF / FBX）",
            Self::Recipe => "选择角色配方（.json）",
        }
    }

    pub fn accepts(self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return false;
        };
        let lower = name.to_ascii_lowercase();
        match self {
            Self::Effect => lower.ends_with(".ron"),
            Self::Model => {
                lower.ends_with(".glb")
                    || lower.ends_with(".gltf")
                    || lower.ends_with(".fbx")
                    || lower.ends_with(".obj")
                    || lower.ends_with(".air")
                    || lower.ends_with(".airb")
                    || lower.ends_with(".air.bin")
                    || lower.ends_with(".air.json")
            }
            Self::Obj => lower.ends_with(".obj"),
            Self::Texture => {
                lower.ends_with(".png")
                    || lower.ends_with(".jpg")
                    || lower.ends_with(".jpeg")
                    || lower.ends_with(".tga")
                    || lower.ends_with(".bmp")
                    || lower.ends_with(".webp")
            }
            Self::AnimProject => lower.ends_with(".json"),
            Self::Air => {
                lower.ends_with(".air.bin")
                    || lower.ends_with(".air.json")
                    || lower.ends_with(".glb")
                    || lower.ends_with(".gltf")
                    || lower.ends_with(".fbx")
            }
            Self::Recipe => lower.ends_with(".json"),
        }
    }
}

/// 文件选择器状态：每帧调用 [`FilePicker::show`]，选中后返回路径。
#[derive(Default)]
pub struct FilePicker {
    open: bool,
    filter: Option<PickFilter>,
    dir: PathBuf,
    entries: Vec<PathBuf>,
    error: Option<String>,
    picked: Option<PathBuf>,
}

impl FilePicker {
    /// 打开弹窗并定位到起始目录（不可用时退到当前目录）。
    pub fn open(&mut self, filter: PickFilter, start_dir: &Path) {
        self.filter = Some(filter);
        self.open = true;
        self.picked = None;
        self.dir = if start_dir.is_dir() {
            start_dir.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        };
        self.refresh();
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    fn refresh(&mut self) {
        self.entries.clear();
        self.error = None;
        let Some(filter) = self.filter else {
            return;
        };
        let read = match fs::read_dir(&self.dir) {
            Ok(read) => read,
            Err(error) => {
                self.error = Some(format!("读取目录失败：{error}"));
                return;
            }
        };
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        for item in read.flatten() {
            let path = item.path();
            if path.is_dir() {
                dirs.push(path);
            } else if filter.accepts(&path) {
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

    /// 每帧调用：绘制弹窗并在确认选择后返回所选的绝对/原始路径。
    pub fn show(&mut self, ctx: &egui::Context) -> Option<PathBuf> {
        if !self.open {
            return self.picked.take();
        }
        let Some(filter) = self.filter else {
            self.open = false;
            return None;
        };
        let mut open = self.open;
        let mut enter_dir: Option<PathBuf> = None;
        let mut picked: Option<PathBuf> = None;
        egui::Window::new(filter.title())
            .open(&mut open)
            .default_size([560.0, 440.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("上一级").clicked() {
                        if let Some(parent) = self.dir.parent() {
                            enter_dir = Some(parent.to_path_buf());
                        }
                    }
                    ui.label(self.dir.display().to_string());
                });
                if let Some(error) = &self.error {
                    ui.colored_label(egui::Color32::from_rgb(240, 90, 90), error);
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
                                    path.file_name()
                                        .and_then(|name| name.to_str())
                                        .unwrap_or("?")
                                )
                            } else {
                                path.file_name()
                                    .and_then(|name| name.to_str())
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
            self.picked = Some(path);
        }
        if !open {
            self.open = false;
        }
        self.picked.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_filter_accepts_supported_extensions() {
        assert!(PickFilter::Model.accepts(Path::new("a.glb")));
        assert!(PickFilter::Model.accepts(Path::new("A.GLTF")));
        assert!(PickFilter::Model.accepts(Path::new("a.fbx")));
        assert!(PickFilter::Model.accepts(Path::new("a.obj")));
        assert!(PickFilter::Model.accepts(Path::new("a.air")));
        assert!(PickFilter::Model.accepts(Path::new("a.air.bin")));
        assert!(!PickFilter::Model.accepts(Path::new("a.vrm")));
        assert!(!PickFilter::Model.accepts(Path::new("a.ron")));
        assert!(PickFilter::Effect.accepts(Path::new("fire.ron")));
        assert!(PickFilter::Obj.accepts(Path::new("card.OBJ")));
        assert!(!PickFilter::Obj.accepts(Path::new("card.glb")));
        assert!(PickFilter::Texture.accepts(Path::new("color.PNG")));
        assert!(PickFilter::Texture.accepts(Path::new("alpha.jpg")));
        assert!(!PickFilter::Texture.accepts(Path::new("card.obj")));
    }
}
