//! asset3d 的「组装」与「组件」页：路径解析、基座 + 扩展组装预览、组件级隐藏 / 删除 / 贴图切换。

use std::path::{Path, PathBuf};

use r3e_tool_kit::eframe::egui::{self, Color32, RichText};

use crate::app::AssetToolApp;

/// 把界面/命令行里的相对路径解析成真实存在的路径。
///
/// 顺序：当前工作目录 → 可执行文件所在目录及其祖先目录 → 源码树根目录。
/// 这样从仓库根目录、`target\debug` 双击或 IDE 启动都能找到 `assets/...`。
pub(crate) fn resolve_asset_path(input: &str) -> Option<PathBuf> {
    let raw = PathBuf::from(input.trim());
    if raw.as_os_str().is_empty() {
        return None;
    }
    if raw.is_absolute() {
        return raw.exists().then_some(raw);
    }
    let mut candidates = vec![raw.clone()];
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join(&raw));
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent();
        for _ in 0..6 {
            let Some(current) = dir else { break };
            candidates.push(current.join(&raw));
            dir = current.parent();
        }
    }
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(&raw),
    );
    candidates.into_iter().find(|path| path.exists())
}

impl AssetToolApp {
    /// 执行组装预览（UI 按钮与命令行 `--ext` 共用）。
    pub(crate) fn assemble_preview(&mut self, base: &Path, exts: &[PathBuf]) {
        let Some(base_resolved) = resolve_asset_path(&base.display().to_string()) else {
            let cwd = std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "?".to_owned());
            self.assemble_status = format!(
                "找不到基座文件：{}（当前目录：{}，请填写绝对路径或从仓库根目录/带 assets 的目录启动）",
                base.display(),
                cwd
            );
            self.status = self.assemble_status.clone();
            return;
        };
        let mut exts_resolved = Vec::with_capacity(exts.len());
        for ext in exts {
            let Some(path) = resolve_asset_path(&ext.display().to_string()) else {
                self.assemble_status = format!("找不到扩展文件：{}", ext.display());
                self.status = self.assemble_status.clone();
                return;
            };
            exts_resolved.push(path);
        }
        match self
            .viewport
            .start_assembled(&base_resolved, &exts_resolved)
        {
            Ok(()) => {
                self.source = Some(base_resolved.clone());
                self.entry = None;
                self.assemble_status = format!(
                    "已组装预览：{} + {} 个扩展",
                    base_resolved.display(),
                    exts_resolved.len()
                );
                self.status = self.assemble_status.clone();
            }
            Err(error) => {
                self.assemble_status = format!("组装失败：{error}");
                self.status = self.assemble_status.clone();
            }
        }
    }

    /// 扫描扩展目录：列出 `*.glb`，读取旁边 `nh-extension/1` 清单摘要并默认勾选。
    pub(crate) fn scan_extensions(&mut self) {
        self.assemble_exts.clear();
        let Some(dir) = resolve_asset_path(&self.assemble_dir) else {
            let cwd = std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "?".to_owned());
            self.assemble_status = format!(
                "无法读取扩展目录 {}（当前目录：{}）",
                self.assemble_dir, cwd
            );
            return;
        };
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            self.assemble_status = format!("无法读取扩展目录 {}", dir.display());
            return;
        };
        let mut files: Vec<PathBuf> = read_dir
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| {
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("glb"))
            })
            .collect();
        files.sort();
        for path in files {
            let manifest = r3e_asset::assemble::NHExtensionManifest::discover(&path);
            let label = match &manifest {
                Some(m) => format!(
                    "{} [{} | {}]",
                    path.file_name().and_then(|n| n.to_str()).unwrap_or("?"),
                    if m.kind.is_empty() { "?" } else { &m.kind },
                    m.name
                ),
                None => format!(
                    "{}（无清单，按普通扩展合并）",
                    path.file_name().and_then(|n| n.to_str()).unwrap_or("?")
                ),
            };
            let checked = manifest.is_some();
            self.assemble_exts.push((path, checked, label));
        }
        self.assemble_status = format!("扫描到 {} 个扩展 GLB", self.assemble_exts.len());
    }

    /// 「组装」页：基座 + 扩展 → 内存合并 → 同视口预览。
    pub(crate) fn assemble_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("素材组装预览（nh-extension/1）").strong());
        ui.label("基座模型（GLB/FBX/AIR）");
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.assemble_base)
                    .desired_width(300.0)
                    .hint_text("基座模型路径"),
            );
            if ui.button("用当前模型").clicked() && !self.path_text.trim().is_empty() {
                self.assemble_base = self.path_text.trim().to_owned();
            }
        });
        ui.label("扩展目录");
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.assemble_dir)
                    .desired_width(300.0)
                    .hint_text("含 *.glb 与 *.json 清单的目录"),
            );
            if ui.button("扫描").clicked() {
                self.scan_extensions();
            }
        });
        ui.separator();
        if self.assemble_exts.is_empty() {
            ui.label("目录内没有可用的扩展 GLB");
        }
        for (path, checked, label) in &mut self.assemble_exts {
            ui.checkbox(checked, label.as_str());
            ui.small(path.display().to_string());
        }
        ui.separator();
        if ui.button("组装预览").clicked() {
            let base = PathBuf::from(self.assemble_base.trim());
            let exts: Vec<PathBuf> = self
                .assemble_exts
                .iter()
                .filter(|(_, checked, _)| *checked)
                .map(|(path, _, _)| path.clone())
                .collect();
            self.assemble_preview(&base, &exts);
        }
        ui.label(&self.assemble_status);
    }

    /// 「组件」页：逐组件隐藏 / 显示、删除、装载 / 卸载贴图。
    pub(crate) fn components_tab(&mut self, ui: &mut egui::Ui) {
        let components = self.viewport.components();
        ui.label(RichText::new("已加载资产组件").strong());
        ui.small("隐藏：仅关闭可见性；删除：从场景移除网格节点；卸载贴图：释放组件引用贴图，材质回退纯色。删除后重新导入或组装可恢复。");
        ui.separator();
        if components.is_empty() {
            ui.label("当前预览没有可管理的资产组件（请先打开模型或组装预览）");
            return;
        }
        for component in components {
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("#{} {}", component.index, component.name)).strong(),
                    );
                    if component.removed {
                        ui.label(RichText::new("已删除").color(Color32::from_rgb(220, 80, 80)));
                    } else if !component.visible {
                        ui.label(RichText::new("已隐藏").color(Color32::from_rgb(230, 170, 60)));
                    }
                    if !component.textures_loaded {
                        ui.label(
                            RichText::new("贴图已卸载").color(Color32::from_rgb(80, 160, 230)),
                        );
                    }
                });
                ui.small(format!(
                    "来源：{} · {} 顶点 / {} 三角形 · 材质 {} · 贴图 {}",
                    component.source,
                    component.vertex_count,
                    component.triangle_count,
                    component.material_indices.len(),
                    component.texture_indices.len()
                ));
                let mut action = None;
                ui.horizontal(|ui| {
                    let visible_label = if component.visible {
                        "隐藏"
                    } else {
                        "显示"
                    };
                    if ui
                        .add_enabled(!component.removed, egui::Button::new(visible_label))
                        .clicked()
                    {
                        action = Some(("visible", !component.visible));
                    }
                    if ui
                        .add_enabled(!component.removed, egui::Button::new("删除"))
                        .clicked()
                    {
                        action = Some(("remove", false));
                    }
                    let texture_label = if component.textures_loaded {
                        "卸载贴图"
                    } else {
                        "装载贴图"
                    };
                    if ui
                        .add_enabled(
                            !component.removed && !component.texture_indices.is_empty(),
                            egui::Button::new(texture_label),
                        )
                        .clicked()
                    {
                        action = Some(("textures", !component.textures_loaded));
                    }
                    if component.texture_indices.is_empty() {
                        ui.small("无贴图");
                    }
                });
                match action {
                    Some(("visible", visible)) => {
                        if self
                            .viewport
                            .set_component_visible(component.index, visible)
                        {
                            self.status = format!(
                                "组件 #{} 已{}",
                                component.index,
                                if visible { "显示" } else { "隐藏" }
                            );
                        }
                    }
                    Some(("remove", _)) => {
                        if self.viewport.remove_component(component.index) {
                            self.status = format!("组件 #{} 已从场景删除", component.index);
                        }
                    }
                    Some(("textures", loaded)) => {
                        match self
                            .viewport
                            .set_component_textures(component.index, loaded)
                        {
                            Ok(()) => {
                                self.status = format!(
                                    "组件 #{} 贴图已{}",
                                    component.index,
                                    if loaded { "装载" } else { "卸载" }
                                );
                            }
                            Err(error) => self.status = format!("贴图切换失败：{error}"),
                        }
                    }
                    _ => {}
                }
            });
        }
    }
}
