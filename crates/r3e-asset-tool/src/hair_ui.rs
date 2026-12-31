//! asset3d 的「毛发」页：载入 OBJ 发卡 + 手动插入贴图 → 组装预览 → 导出 AIR。

use std::path::{Path, PathBuf};

use r3e_asset::AirDoc;
use r3e_asset_tool::hair::{
    self, HairExportFormat, HairKindOption, HairOptions, HairPart, HairSlot,
};
use r3e_tool_kit::eframe::egui::{self, RichText};
use r3e_tool_kit::PickFilter;

use crate::app::AssetToolApp;

/// 文件选择器的待处理目标（选完后回填到毛发面板）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HairPick {
    AddPart,
    ReplaceObj(usize),
    Texture(usize, HairSlot),
}

#[derive(Debug, Clone)]
pub(crate) struct HairPartUi {
    pub obj: String,
    pub name: String,
    pub textures: [String; 8],
}

impl HairPartUi {
    fn new(path: &Path, auto_fill: bool) -> (Self, usize) {
        let mut part = Self {
            obj: path.display().to_string(),
            name: String::new(),
            textures: std::array::from_fn(|_| String::new()),
        };
        let filled = if auto_fill {
            let mut model = part.to_model();
            let count = hair::apply_autofill(&mut model);
            part.apply_model(&model);
            count
        } else {
            0
        };
        (part, filled)
    }

    fn to_model(&self) -> HairPart {
        let resolve = |text: &str| -> Option<PathBuf> {
            let text = text.trim();
            if text.is_empty() {
                None
            } else {
                Some(
                    crate::assemble_ui::resolve_asset_path(text)
                        .unwrap_or_else(|| PathBuf::from(text)),
                )
            }
        };
        HairPart {
            obj: resolve(&self.obj).unwrap_or_default(),
            name: self.name.trim().to_owned(),
            textures: std::array::from_fn(|i| resolve(&self.textures[i])),
        }
    }

    fn apply_model(&mut self, model: &HairPart) {
        for slot in HairSlot::ALL {
            self.textures[slot.index()] = model.textures[slot.index()]
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default();
        }
    }
}

pub(crate) struct HairState {
    pub parts: Vec<HairPartUi>,
    pub scale: f32,
    pub kind: HairKindOption,
    pub specular_strength: f32,
    pub roughness: f32,
    pub transmission: f32,
    pub root_darkening: f32,
    pub root_at_v0: bool,
    pub alpha_cutoff: f32,
    pub embed_textures: bool,
    pub auto_fill_on_add: bool,
    pub output_base: String,
    pub format: HairExportFormat,
    pub status: String,
}

impl HairState {
    pub(crate) fn new() -> Self {
        let defaults = HairOptions::default();
        Self {
            parts: Vec::new(),
            scale: defaults.scale,
            kind: defaults.kind,
            specular_strength: defaults.specular_strength,
            roughness: defaults.roughness,
            transmission: defaults.transmission,
            root_darkening: defaults.root_darkening,
            root_at_v0: defaults.root_at_v0,
            alpha_cutoff: defaults.alpha_cutoff,
            embed_textures: defaults.embed_textures,
            auto_fill_on_add: true,
            output_base: "assets/hair/assembled_hair".to_owned(),
            format: HairExportFormat::Bin,
            status: "添加毛发 OBJ 与贴图后，点击“组装预览”或“导出 AIR”".to_owned(),
        }
    }

    fn to_options(&self) -> HairOptions {
        HairOptions {
            scale: self.scale,
            kind: self.kind,
            specular_strength: self.specular_strength,
            roughness: self.roughness,
            transmission: self.transmission,
            root_darkening: self.root_darkening,
            root_at_v0: self.root_at_v0,
            alpha_cutoff: self.alpha_cutoff,
            embed_textures: self.embed_textures,
        }
    }

    fn to_parts(&self) -> Vec<HairPart> {
        self.parts.iter().map(HairPartUi::to_model).collect()
    }
}

enum HairUiAction {
    Add,
    PickObj(usize),
    PickTexture(usize, HairSlot),
    AutoFill(usize),
    Remove(usize),
}

fn start_dir_for(input: &str) -> Option<PathBuf> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    let raw = PathBuf::from(text);
    let parent = raw.parent()?;
    if parent.as_os_str().is_empty() {
        return None;
    }
    let candidate = crate::assemble_ui::resolve_asset_path(&parent.display().to_string())
        .unwrap_or_else(|| parent.to_path_buf());
    candidate.is_dir().then_some(candidate)
}

fn doc_summary(doc: &AirDoc) -> String {
    let vertices: usize = doc.meshes.iter().map(|m| m.positions.len()).sum();
    let triangles: usize = doc.meshes.iter().map(|m| m.indices.len() / 3).sum();
    let texture_bytes: u64 = doc.textures.iter().map(|t| t.bytes).sum();
    format!(
        "{} 个部件 / {} 顶点 / {} 三角面 / {} 张贴图（{} KB）",
        doc.materials.len(),
        vertices,
        triangles,
        doc.textures.len(),
        texture_bytes / 1024
    )
}

impl AssetToolApp {
    pub(crate) fn hair_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("毛发资产组装（OBJ + 贴图 → AIR）");
        ui.small(
            "加载发卡 OBJ，在面板里手动插入贴图（也可自动匹配后覆盖），组装预览走引擎毛发管线，最后导出 AIR。",
        );
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("添加 OBJ…").clicked() {
                self.apply_hair_action(HairUiAction::Add);
            }
            if ui.button("清空部件").clicked() {
                self.hair.parts.clear();
                self.hair.status = "已清空部件".to_owned();
                self.status = self.hair.status.clone();
            }
            ui.checkbox(&mut self.hair.auto_fill_on_add, "添加时自动匹配贴图");
        });
        if self.hair.parts.is_empty() {
            ui.small(
                "尚未添加毛发 OBJ（素材目录示例：assets/humanbase/male/haircard、bread、eyebrow）",
            );
        }
        let mut action: Option<HairUiAction> = None;
        for (idx, part) in self.hair.parts.iter_mut().enumerate() {
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("部件 #{}", idx + 1)).strong());
                    if ui.small_button("自动填充贴图").clicked() {
                        action = Some(HairUiAction::AutoFill(idx));
                    }
                    if ui.small_button("移除").clicked() {
                        action = Some(HairUiAction::Remove(idx));
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("OBJ");
                    ui.add(
                        egui::TextEdit::singleline(&mut part.obj)
                            .desired_width(220.0)
                            .hint_text("毛发发卡 .obj"),
                    );
                    if ui.small_button("替换…").clicked() {
                        action = Some(HairUiAction::PickObj(idx));
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("名称");
                    ui.add(
                        egui::TextEdit::singleline(&mut part.name)
                            .desired_width(250.0)
                            .hint_text("材质名（留空 = OBJ 文件名）"),
                    );
                });
                for slot in HairSlot::ALL {
                    ui.horizontal(|ui| {
                        ui.label(slot.label());
                        if ui.small_button("选择…").clicked() {
                            action = Some(HairUiAction::PickTexture(idx, slot));
                        }
                        if ui.small_button("清除").clicked() {
                            part.textures[slot.index()].clear();
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut part.textures[slot.index()])
                                .desired_width(150.0)
                                .hint_text(slot.hint()),
                        );
                    });
                }
            });
        }
        if let Some(action) = action {
            self.apply_hair_action(action);
        }

        ui.separator();
        ui.heading("毛发材质参数（写入 AIR hair 契约）");
        egui::ComboBox::from_id_salt("hair-kind")
            .selected_text(format!("形态：{}", self.hair.kind.label()))
            .show_ui(ui, |ui| {
                for kind in [HairKindOption::Card, HairKindOption::Strand] {
                    ui.selectable_value(&mut self.hair.kind, kind, kind.label());
                }
            });
        ui.add(egui::Slider::new(&mut self.hair.specular_strength, 0.0..=4.0).text("主高光强度"));
        ui.add(egui::Slider::new(&mut self.hair.roughness, 0.02..=1.0).text("高光粗糙度"));
        ui.add(egui::Slider::new(&mut self.hair.transmission, 0.0..=2.0).text("透射 / 边缘光"));
        ui.add(egui::Slider::new(&mut self.hair.root_darkening, 0.0..=1.0).text("根梢压暗"));
        ui.checkbox(&mut self.hair.root_at_v0, "UV v=0 为发根");
        ui.add(egui::Slider::new(&mut self.hair.alpha_cutoff, 0.0..=1.0).text("Alpha 裁剪阈值"));
        ui.add(
            egui::DragValue::new(&mut self.hair.scale)
                .speed(0.001)
                .range(0.0001..=1000.0)
                .prefix("单位缩放 "),
        );
        ui.small("OBJ 无单位：素材坐标为毫米时可设 0.001，米制设 1.0；仅影响写入 AIR 的几何尺寸。");
        ui.checkbox(
            &mut self.hair.embed_textures,
            "导出时内嵌贴图（base64，单文件自包含）",
        );

        ui.separator();
        ui.heading("导出 AIR");
        ui.horizontal(|ui| {
            ui.label("输出基路径");
            ui.add(
                egui::TextEdit::singleline(&mut self.hair.output_base)
                    .desired_width(260.0)
                    .hint_text("assets/hair/assembled_hair"),
            );
        });
        egui::ComboBox::from_id_salt("hair-export-format")
            .selected_text(self.hair.format.label())
            .show_ui(ui, |ui| {
                for format in HairExportFormat::ALL {
                    ui.selectable_value(&mut self.hair.format, format, format.label());
                }
            });
        let (bin_path, json_path) = hair::export_paths(&self.hair.output_base, self.hair.format);
        let mut previews = Vec::new();
        if let Some(path) = &bin_path {
            previews.push(path.display().to_string());
        }
        if let Some(path) = &json_path {
            previews.push(path.display().to_string());
        }
        ui.small(format!("将写出：{}", previews.join(" 、 ")));

        ui.separator();
        let mut preview_clicked = false;
        let mut export_clicked = false;
        ui.horizontal(|ui| {
            if ui.button("组装预览").clicked() {
                preview_clicked = true;
            }
            if ui.button("导出 AIR").clicked() {
                export_clicked = true;
            }
        });
        if preview_clicked {
            self.hair_preview();
        }
        if export_clicked {
            self.hair_export();
        }
        ui.separator();
        ui.label(RichText::new(&self.hair.status).strong());
    }

    fn apply_hair_action(&mut self, action: HairUiAction) {
        match action {
            HairUiAction::Add => {
                self.hair_pending = Some(HairPick::AddPart);
                self.hair_picker
                    .open(PickFilter::Obj, &r3e_tool_kit::default_start_dir());
            }
            HairUiAction::PickObj(idx) => {
                let start = self
                    .hair
                    .parts
                    .get(idx)
                    .and_then(|part| start_dir_for(&part.obj))
                    .unwrap_or_else(r3e_tool_kit::default_start_dir);
                self.hair_pending = Some(HairPick::ReplaceObj(idx));
                self.hair_picker.open(PickFilter::Obj, &start);
            }
            HairUiAction::PickTexture(idx, slot) => {
                let start = self
                    .hair
                    .parts
                    .get(idx)
                    .and_then(|part| {
                        start_dir_for(&part.textures[slot.index()])
                            .or_else(|| start_dir_for(&part.obj))
                    })
                    .unwrap_or_else(r3e_tool_kit::default_start_dir);
                self.hair_pending = Some(HairPick::Texture(idx, slot));
                self.hair_picker.open(PickFilter::Texture, &start);
            }
            HairUiAction::AutoFill(idx) => {
                let Some(part) = self.hair.parts.get_mut(idx) else {
                    return;
                };
                let mut model = part.to_model();
                let filled = hair::apply_autofill(&mut model);
                part.apply_model(&model);
                self.hair.status = if filled > 0 {
                    format!(
                        "部件 #{} 自动匹配了 {filled} 张贴图（可继续手动覆盖）",
                        idx + 1
                    )
                } else {
                    "未找到可自动匹配的贴图（文件名需包含 color / normal / specular / alpha / ao）"
                        .to_owned()
                };
                self.status = self.hair.status.clone();
            }
            HairUiAction::Remove(idx) => {
                if idx < self.hair.parts.len() {
                    self.hair.parts.remove(idx);
                    self.hair.status = format!("已移除部件 #{}", idx + 1);
                    self.status = self.hair.status.clone();
                }
            }
        }
    }

    /// 文件选择器回调：把选中的 OBJ / 贴图回填到毛发面板。
    pub(crate) fn on_hair_picked(&mut self, path: PathBuf) {
        let Some(pick) = self.hair_pending.take() else {
            return;
        };
        let auto = self.hair.auto_fill_on_add;
        match pick {
            HairPick::AddPart => {
                let (part, filled) = HairPartUi::new(&path, auto);
                self.hair.parts.push(part);
                let idx = self.hair.parts.len();
                self.hair.status = if filled > 0 {
                    format!(
                        "已添加部件 #{idx}：{}（自动匹配 {filled} 张贴图）",
                        path.display()
                    )
                } else {
                    format!("已添加部件 #{idx}：{}", path.display())
                };
            }
            HairPick::ReplaceObj(idx) => {
                let Some(part) = self.hair.parts.get_mut(idx) else {
                    return;
                };
                part.obj = path.display().to_string();
                if auto {
                    let mut model = part.to_model();
                    let filled = hair::apply_autofill(&mut model);
                    part.apply_model(&model);
                    self.hair.status =
                        format!("部件 #{} 已替换 OBJ（自动匹配 {filled} 张贴图）", idx + 1);
                } else {
                    self.hair.status = format!("部件 #{} 已替换 OBJ", idx + 1);
                }
            }
            HairPick::Texture(idx, slot) => {
                let Some(part) = self.hair.parts.get_mut(idx) else {
                    return;
                };
                part.textures[slot.index()] = path.display().to_string();
                self.hair.status = format!("部件 #{} 的「{}」已指定", idx + 1, slot.label());
            }
        }
        self.status = self.hair.status.clone();
    }

    fn hair_preview(&mut self) {
        let parts = self.hair.to_parts();
        let mut options = self.hair.to_options();
        // 内存预览必须自包含：无论导出开关如何都内嵌贴图。
        options.embed_textures = true;
        match hair::build_doc(&parts, &options, "assembled_hair", None) {
            Ok(doc) => {
                let summary = doc_summary(&doc);
                match hair::preview_bytes(&doc) {
                    Ok(bytes) => match self
                        .viewport
                        .start_air_bytes(&bytes, Path::new("assembled_hair"))
                    {
                        Ok(()) => {
                            // 视口现在是组装结果，清掉先前打开模型的检查态避免面板张冠李戴。
                            self.entry = None;
                            self.source = None;
                            self.hair.status = format!("已组装并走毛发管线预览：{summary}");
                            self.status = self.hair.status.clone();
                        }
                        Err(error) => {
                            self.hair.status = format!("视口预览失败：{error}");
                            self.status = self.hair.status.clone();
                        }
                    },
                    Err(error) => {
                        self.hair.status = format!("AIR 编码失败：{error}");
                        self.status = self.hair.status.clone();
                    }
                }
            }
            Err(error) => {
                self.hair.status = format!("组装失败：{error}");
                self.status = self.hair.status.clone();
            }
        }
    }

    fn hair_export(&mut self) {
        let parts = self.hair.to_parts();
        let options = self.hair.to_options();
        let base = self.hair.output_base.trim().to_owned();
        let format = self.hair.format;
        let out_dir = hair::export_dir(&base, format);
        match hair::build_doc(&parts, &options, &base, Some(&out_dir)) {
            Ok(doc) => match hair::export_hair(&doc, &base, format) {
                Ok(paths) => {
                    let written = paths
                        .iter()
                        .map(|(path, bytes)| format!("{}（{} KB）", path.display(), bytes / 1024))
                        .collect::<Vec<_>>()
                        .join("、");
                    self.hair.status = format!("已导出 AIR：{written}");
                    self.status = self.hair.status.clone();
                }
                Err(error) => {
                    self.hair.status = format!("导出失败：{error}");
                    self.status = self.hair.status.clone();
                }
            },
            Err(error) => {
                self.hair.status = format!("组装失败：{error}");
                self.status = self.hair.status.clone();
            }
        }
    }
}
