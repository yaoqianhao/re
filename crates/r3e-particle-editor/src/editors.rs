//! 模块 / 材质 / 曲线 / RON / 校验页编辑器：从 app.rs 拆出，避免单文件超过 800 行门禁。

use eframe::egui::{self, Color32};
use particle_core::{ModuleAsset, ModuleStage};
use r3e_tool_kit::eframe;

use crate::app::ParticleEditorApp;
use crate::model::{
    add_color_gradient, add_curve, add_curve_point, add_gradient_point, remove_curve_point,
    remove_gradient_point,
};

/// 模块参数编辑器：不借 `&mut self`，避免与 `self.doc` 的可变借用冲突。
pub(crate) fn module_editor(
    ui: &mut egui::Ui,
    module: &mut ModuleAsset,
    dirty: &mut bool,
    new_param: &mut (String, f32),
) {
    ui.heading(format!("模块：{}", module.id));
    egui::Grid::new("module-grid")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("模块 ID");
            ui.text_edit_singleline(&mut module.id);
            ui.end_row();
            ui.label("阶段");
            ui.label(format!("{:?}", module.stage));
            ui.end_row();
            ui.label("曲线");
            let mut curve = module.curve.clone().unwrap_or_default();
            let response = ui.text_edit_singleline(&mut curve);
            if response.changed() {
                module.curve = (!curve.trim().is_empty()).then(|| curve.trim().to_owned());
                *dirty = true;
            }
            ui.end_row();
            ui.label("颜色渐变");
            let mut gradient = module.color_gradient.clone().unwrap_or_default();
            if ui.text_edit_singleline(&mut gradient).changed() {
                module.color_gradient =
                    (!gradient.trim().is_empty()).then(|| gradient.trim().to_owned());
                *dirty = true;
            }
            ui.end_row();
            ui.label("曲线绝对时间");
            if ui.checkbox(&mut module.curve_is_absolute, "").changed() {
                *dirty = true;
            }
            ui.end_row();
        });
    ui.separator();
    ui.label("参数表");
    let mut remove_key: Option<String> = None;
    let keys: Vec<String> = module.parameters.keys().cloned().collect();
    egui::Grid::new("module-params")
        .num_columns(3)
        .show(ui, |ui| {
            for key in &keys {
                ui.label(key);
                if let Some(value) = module.parameters.get_mut(key) {
                    if ui.add(egui::DragValue::new(value).speed(0.05)).changed() {
                        *dirty = true;
                    }
                }
                if ui.small_button("×").clicked() {
                    remove_key = Some(key.clone());
                }
                ui.end_row();
            }
        });
    if let Some(key) = remove_key {
        module.parameters.remove(&key);
        *dirty = true;
    }
    ui.horizontal(|ui| {
        ui.label("新参数");
        ui.add(
            egui::TextEdit::singleline(&mut new_param.0)
                .desired_width(120.0)
                .hint_text("名"),
        );
        ui.add(egui::DragValue::new(&mut new_param.1).speed(0.05));
        if ui.button("添加").clicked() && !new_param.0.trim().is_empty() {
            module
                .parameters
                .insert(new_param.0.trim().to_owned(), new_param.1);
            new_param.0.clear();
            *dirty = true;
        }
    });
    if module.stage == ModuleStage::Render {
        ui.colored_label(Color32::YELLOW, "Render 阶段请改在「渲染器」页编辑");
    }
}

/// 材质属性编辑器（effect.materials 与 renderer.sprite_material 共用）。
pub(crate) fn material_editor(
    ui: &mut egui::Ui,
    material: &mut particle_core::MaterialAsset,
    dirty: &mut bool,
    status: &mut String,
) {
    egui::Grid::new("material-grid")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("贴图");
            let mut path = material.texture_path.clone().unwrap_or_default();
            if ui.text_edit_singleline(&mut path).changed() {
                material.texture_path = (!path.trim().is_empty()).then(|| path.trim().to_owned());
                *dirty = true;
            }
            ui.end_row();
            ui.label("颜色 tint");
            if ui
                .color_edit_button_rgba_unmultiplied(&mut material.tint)
                .changed()
            {
                *dirty = true;
            }
            ui.end_row();
            ui.label("混合");
            egui::ComboBox::from_id_salt("blend-mode")
                .selected_text(material.blend_mode.clone())
                .show_ui(ui, |ui| {
                    for mode in ["alpha", "additive", "premultiplied"] {
                        ui.selectable_value(&mut material.blend_mode, mode.to_owned(), mode);
                    }
                });
            ui.end_row();
            ui.label("自发光");
            ui.add(egui::DragValue::new(&mut material.emissive_intensity).speed(0.05));
            ui.end_row();
            ui.label("软粒子");
            ui.checkbox(&mut material.soft_particle, "");
            ui.end_row();
            ui.label("软距离");
            ui.add(
                egui::DragValue::new(&mut material.soft_distance)
                    .speed(0.01)
                    .range(0.0..=20.0),
            );
            ui.end_row();
            ui.label("溶解量 / 边");
            ui.horizontal(|ui| {
                ui.add(
                    egui::DragValue::new(&mut material.dissolve_amount)
                        .speed(0.01)
                        .range(0.0..=1.0),
                );
                ui.add(
                    egui::DragValue::new(&mut material.dissolve_edge)
                        .speed(0.005)
                        .range(0.0..=1.0),
                );
            });
            ui.end_row();
            ui.label("UV 滚动 x / y");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut material.uv_scroll[0]).speed(0.01));
                ui.add(egui::DragValue::new(&mut material.uv_scroll[1]).speed(0.01));
            });
            ui.end_row();
            ui.label("序列帧分格");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut material.sub_uv_tiles[0]).range(1..=64));
                ui.add(egui::DragValue::new(&mut material.sub_uv_tiles[1]).range(1..=64));
            });
            ui.end_row();
        });
    if ui.button("校验该材质").clicked() {
        match particle_core::validate_material("material", material) {
            Ok(()) => *status = "材质校验通过".to_owned(),
            Err(error) => *status = format!("材质校验失败：{error}"),
        }
    }
}

impl ParticleEditorApp {
    pub(crate) fn curve_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("曲线");
        if ui.button("+ 曲线").clicked() {
            let name = add_curve(&mut self.doc.effect);
            self.selected_curve = Some(name);
            self.mark_dirty();
        }
        ui.horizontal_wrapped(|ui| {
            let names: Vec<String> = self.doc.effect.curves.keys().cloned().collect();
            for name in names {
                if ui
                    .selectable_label(self.selected_curve.as_deref() == Some(name.as_str()), &name)
                    .clicked()
                {
                    self.selected_curve = Some(name);
                }
            }
        });
        if let Some(name) = self.selected_curve.clone() {
            if let Some(curve) = self.doc.effect.curves.get_mut(&name) {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(format!("曲线 {name}"));
                    if ui.button("+ 点").clicked() {
                        add_curve_point(curve);
                        self.doc.dirty = true;
                    }
                });
                let mut remove = None;
                egui::Grid::new("curve-points")
                    .num_columns(3)
                    .show(ui, |ui| {
                        for (index, point) in curve.points.iter_mut().enumerate() {
                            ui.label(format!("#{index}"));
                            ui.add(
                                egui::DragValue::new(&mut point.time)
                                    .speed(0.01)
                                    .range(0.0..=1.0),
                            );
                            ui.add(egui::DragValue::new(&mut point.value).speed(0.01));
                            if ui.small_button("×").clicked() {
                                remove = Some(index);
                            }
                            ui.end_row();
                        }
                    });
                if let Some(index) = remove {
                    remove_curve_point(curve, index);
                    self.doc.dirty = true;
                }
            }
        }
        ui.separator();
        ui.heading("颜色渐变");
        if ui.button("+ 渐变").clicked() {
            let name = add_color_gradient(&mut self.doc.effect);
            self.selected_gradient = Some(name);
            self.mark_dirty();
        }
        ui.horizontal_wrapped(|ui| {
            let names: Vec<String> = self.doc.effect.color_gradients.keys().cloned().collect();
            for name in names {
                if ui
                    .selectable_label(
                        self.selected_gradient.as_deref() == Some(name.as_str()),
                        &name,
                    )
                    .clicked()
                {
                    self.selected_gradient = Some(name);
                }
            }
        });
        if let Some(name) = self.selected_gradient.clone() {
            if let Some(gradient) = self.doc.effect.color_gradients.get_mut(&name) {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(format!("渐变 {name}"));
                    if ui.button("+ 点").clicked() {
                        add_gradient_point(gradient);
                        self.doc.dirty = true;
                    }
                });
                let mut remove = None;
                egui::Grid::new("gradient-points")
                    .num_columns(3)
                    .show(ui, |ui| {
                        for (index, point) in gradient.points.iter_mut().enumerate() {
                            ui.label(format!("#{index}"));
                            ui.add(
                                egui::DragValue::new(&mut point.time)
                                    .speed(0.01)
                                    .range(0.0..=1.0),
                            );
                            ui.color_edit_button_rgba_unmultiplied(&mut point.color);
                            if ui.small_button("×").clicked() {
                                remove = Some(index);
                            }
                            ui.end_row();
                        }
                    });
                if let Some(index) = remove {
                    remove_gradient_point(gradient, index);
                    self.doc.dirty = true;
                }
            }
        }
    }

    pub(crate) fn ron_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("从文档刷新").clicked() {
                self.ron_stale = true;
            }
            if ui.button("从文本应用").clicked() {
                let text = self.ron_text.clone();
                match self.doc.replace_from_ron(&text) {
                    Ok(()) => {
                        self.status = "RON 文本已应用".to_owned();
                        self.apply_to_preview();
                    }
                    Err(error) => self.status = error,
                }
            }
        });
        ui.label("直接编辑 RON；点「从文本应用」按粒子模型解析并校验。");
        ui.add(
            egui::TextEdit::multiline(&mut self.ron_text)
                .code_editor()
                .desired_rows(28)
                .desired_width(f32::INFINITY),
        );
        if self.ron_stale {
            if let Ok(text) = self.doc.to_ron_text() {
                self.ron_text = text;
                self.ron_stale = false;
            }
        }
    }

    pub(crate) fn validate_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("特效校验");
        if ui.button("重新校验").clicked() {
            self.status = match self.doc.validate() {
                Ok(()) => "校验通过".to_owned(),
                Err(error) => format!("校验失败：{error}"),
            };
        }
        match self.doc.validate() {
            Ok(()) => {
                ui.colored_label(Color32::from_rgb(110, 220, 140), "✔ 校验通过");
            }
            Err(error) => {
                ui.colored_label(Color32::from_rgb(240, 90, 90), format!("✘ {error}"));
            }
        }
        ui.separator();
        ui.label(format!("名称：{}", self.doc.effect.name));
        ui.label(format!("Seed：{}", self.doc.effect.seed));
        ui.label(format!("发射器：{}", self.doc.effect.emitters.len()));
        let module_count: usize = self
            .doc
            .effect
            .emitters
            .iter()
            .map(|emitter| emitter.modules.len())
            .sum();
        ui.label(format!("模块总数：{module_count}"));
        ui.label(format!("材质：{}", self.doc.effect.materials.len()));
        ui.label(format!("曲线：{}", self.doc.effect.curves.len()));
        ui.label(format!(
            "颜色渐变：{}",
            self.doc.effect.color_gradients.len()
        ));
        ui.separator();
        ui.label("特效资产字段（只读）");
        ui.label(format!("name = {:?}", self.doc.effect.name));
    }
}
