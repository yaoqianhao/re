//! 左栏（资产列表）：从 `ui.rs` 拆出。
//!
//! 拆分的直接原因：P4 的内嵌预览按钮把 `ui.rs` 推过 800 行门禁，而左栏这段
//! 「扫模型 → 过滤 → 勾选」与预览/参数面板没有耦合，整体搬走最省事。

use super::*;

impl LauncherApp {
    pub(crate) fn show_left(&mut self, context: &Context) {
        egui::SidePanel::left("assets_panel")
            .resizable(true)
            .default_width(235.0)
            .min_width(180.0)
            .show(context, |ui| {
                ui.heading("资产");
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("输入模型名过滤")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(8.0);
                if let Some(model_index) = self.selected_model {
                    let model = &self.models[model_index];
                    ui.label(format!("当前：{}", model.name));
                    let mut variant_index = self.selected_variant;
                    egui::ComboBox::from_label("变体")
                        .selected_text(
                            model
                                .variants
                                .get(variant_index)
                                .map(|variant| variant.name.as_str())
                                .unwrap_or("无可用变体"),
                        )
                        .width(170.0)
                        .show_ui(ui, |ui| {
                            for (index, variant) in model.variants.iter().enumerate() {
                                let format_label = if variant.has_glb { "GLB" } else { "glTF" };
                                ui.selectable_value(
                                    &mut variant_index,
                                    index,
                                    format!("{}（{format_label}）", variant.name),
                                );
                            }
                        });
                    self.selected_variant = variant_index;
                }
                if let Some(error) = &self.scan_error {
                    ui.colored_label(Color32::LIGHT_RED, error);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("全选筛选结果").clicked() {
                        let indices = self.filtered_indices();
                        self.batch.extend(indices);
                    }
                    if ui.button("清空勾选").clicked() {
                        self.batch.clear();
                    }
                    ui.label(format!("已选 {}", self.batch.len()));
                });
                let visible = self.filtered_indices();
                egui::ScrollArea::vertical()
                    .id_salt("model_list")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if visible.is_empty() {
                            ui.label("没有匹配的模型");
                        }
                        for index in visible {
                            let name = self.models[index].name.clone();
                            ui.horizontal(|ui| {
                                // 勾选框是批量任务的选择集，点名字是「看这个模型」，两者独立。
                                let mut checked = self.batch.contains(&index);
                                if ui.checkbox(&mut checked, "").changed() {
                                    if checked {
                                        self.batch.insert(index);
                                    } else {
                                        self.batch.remove(&index);
                                    }
                                }
                                let selected = self.selected_model == Some(index);
                                if ui.selectable_label(selected, &name).clicked() {
                                    self.select_model(index);
                                }
                            });
                        }
                    });
            });
    }
}
