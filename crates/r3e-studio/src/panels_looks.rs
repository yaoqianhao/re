//! 捏脸页（外观 / 配方类子页）：瞳色、肤色、细节、维度、体检、脸码。

use nh_customize::detail::DetailRegion;
use nh_customize::face_shape::FaceSex;
use nh_customize::{DetailField, IrisWeave, PupilForm};
use r3e_tool_kit::eframe::egui::{self, RichText};
use r3e_tool_kit::ViewPreset;
use serde_json::{json, Value};

use crate::app::StudioApp;
use crate::face_audit::{audit_against_asset, audit_summary, catalog_rows};
use crate::face_looks::{hex_of_srgb, FaceSubTab};

/// 八档常见人像底色（sRGB，与 neohuman 工作台同表）。
pub(crate) const SKIN_PRESETS: [(&str, [u8; 3]); 8] = [
    ("苍白", [243, 232, 222]),
    ("白皙", [233, 214, 199]),
    ("自然", [209, 184, 168]),
    ("小麦", [190, 158, 132]),
    ("蜜色", [160, 124, 96]),
    ("深棕", [110, 80, 62]),
    ("深褐", [92, 58, 38]),
    ("乌木", [66, 42, 30]),
];

pub(crate) fn page(app: &mut StudioApp, ui: &mut egui::Ui, tab: FaceSubTab) {
    match tab {
        FaceSubTab::EyeColor => eye_color_page(app, ui),
        FaceSubTab::Skin => skin_page(app, ui),
        FaceSubTab::Detail => detail_page(app, ui),
        FaceSubTab::Dimension => dimension_page(app, ui),
        FaceSubTab::Check => check_page(app, ui),
        FaceSubTab::Code => code_page(app, ui),
        _ => {}
    }
}

fn eye_color_page(app: &mut StudioApp, ui: &mut egui::Ui) {
    ui.label("实时重绘眼贴图（与烘焙同一套 EyePaint 着色）；烘焙时按开关回写贴图或因子。");
    let mut changed = ui
        .checkbox(&mut app.recipe.eye.enabled, "启用瞳色（enabled）")
        .changed();
    ui.separator();
    ui.label("内置 224 档眼瞳色板（14 族 × 16 档）");
    let palette = &app.eye_palette;
    let current = app.recipe.eye.iris_srgb;
    let mut picked: Option<[u8; 3]> = None;
    let families = palette.families();
    let family_names = palette.family_names();
    egui::ScrollArea::vertical()
        .max_height(190.0)
        .id_salt("eye-palette")
        .show(ui, |ui| {
            for (index, slug) in families.iter().enumerate() {
                let label = family_names.get(index).copied().unwrap_or(slug);
                ui.horizontal(|ui| {
                    ui.small(label);
                    ui.horizontal_wrapped(|ui| {
                        for swatch in palette.swatches().iter().filter(|s| s.family == *slug) {
                            let active = current == swatch.srgb;
                            if super::panels_face::color_chip(ui, swatch.srgb, active)
                                .on_hover_text(format!("{} {}", swatch.name, swatch.id))
                                .clicked()
                            {
                                picked = Some(swatch.srgb);
                            }
                        }
                    });
                });
            }
        });
    if let Some(srgb) = picked {
        app.recipe.eye.iris_srgb = srgb;
        app.hex_inputs.insert("iris", hex_of_srgb(srgb));
        app.status = "已套用眼瞳色板色档".to_owned();
        changed = true;
    }
    ui.separator();
    ui.small("真彩调色：点色块或「调色板」打开色彩板 + RGB/HSV 通道滑块，可任意调配");
    let cur = app.recipe.eye.iris_srgb;
    if let Some(srgb) = crate::color_editor::color_field(
        &mut app.color_editor,
        &mut app.hex_inputs,
        ui,
        "iris",
        "虹膜",
        cur,
    ) {
        app.recipe.eye.iris_srgb = srgb;
        changed = true;
    }
    let cur = app.recipe.eye.pupil_srgb;
    if let Some(srgb) = crate::color_editor::color_field(
        &mut app.color_editor,
        &mut app.hex_inputs,
        ui,
        "pupil",
        "瞳孔",
        cur,
    ) {
        app.recipe.eye.pupil_srgb = srgb;
        changed = true;
    }
    let cur = app.recipe.eye.sclera_srgb;
    if let Some(srgb) = crate::color_editor::color_field(
        &mut app.color_editor,
        &mut app.hex_inputs,
        ui,
        "sclera",
        "眼白",
        cur,
    ) {
        app.recipe.eye.sclera_srgb = srgb;
        // 选了非默认眼白色却停在旧默认 `sclera_mix = 0` 时，自动启用满强度染色。
        if app.recipe.eye.sclera_mix <= 1e-4 && srgb != crate::face_looks::default_sclera_srgb() {
            app.recipe.eye.sclera_mix = 1.0;
        }
        app.status = format!("眼白色：{}", hex_of_srgb(srgb));
        changed = true;
    }
    ui.separator();
    changed |= ui
        .checkbox(&mut app.recipe.eye.pupil_follow, "瞳孔跟随虹膜")
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut app.recipe.eye.sclera_mix, 0.0..=1.0)
                .text("眼白染色强度（sclera_mix）"),
        )
        .on_hover_text("0 = 保持资产原眼白；调眼白颜色会自动置 1，任意强度可再手动拖回")
        .changed();
    ui.horizontal(|ui| {
        ui.label("虹膜花纹");
        let mut weave = app.recipe.eye.weave_enum();
        egui::ComboBox::from_id_salt("eye-weave")
            .selected_text(weave.label())
            .show_ui(ui, |ui| {
                for option in IrisWeave::ALL {
                    if ui
                        .selectable_value(&mut weave, option, option.label())
                        .changed()
                    {
                        changed = true;
                    }
                }
            });
        let next = weave.as_str().to_owned();
        if app.recipe.eye.weave != next {
            app.recipe.eye.weave = next;
            changed = true;
        }
    });
    changed |= ui
        .add(egui::Slider::new(&mut app.recipe.eye.weave_strength, 0.0..=1.0).text("花纹强度"))
        .changed();
    ui.horizontal(|ui| {
        ui.label("瞳孔形状");
        let mut form = app.recipe.eye.pupil_form_enum();
        egui::ComboBox::from_id_salt("eye-form")
            .selected_text(form.label())
            .show_ui(ui, |ui| {
                for option in PupilForm::ALL {
                    if ui
                        .selectable_value(&mut form, option, option.label())
                        .changed()
                    {
                        changed = true;
                    }
                }
            });
        let next = form.as_str().to_owned();
        if app.recipe.eye.form != next {
            app.recipe.eye.form = next;
            changed = true;
        }
    });
    changed |= ui
        .add(egui::Slider::new(&mut app.recipe.eye.pupil_scale, 0.5..=1.8).text("瞳孔大小倍率"))
        .changed();
    ui.checkbox(
        &mut app.recipe.eye.bake_texture,
        "烘焙贴图（关 = 只写因子，通用查看器看不出花纹）",
    );
    if ui.button("恢复默认瞳色").clicked() {
        app.recipe.eye = Default::default();
        app.hex_inputs
            .insert("iris", hex_of_srgb(app.recipe.eye.iris_srgb));
        app.hex_inputs
            .insert("pupil", hex_of_srgb(app.recipe.eye.pupil_srgb));
        app.hex_inputs
            .insert("sclera", hex_of_srgb(app.recipe.eye.sclera_srgb));
        changed = true;
    }
    if changed {
        app.apply_face_live();
        app.focus_preview(ViewPreset::Eyes);
    }
}

fn skin_page(app: &mut StudioApp, ui: &mut egui::Ui) {
    ui.label("实时按肤色改写皮肤材质底色因子；烘焙时按开关把像素回写贴图或只写因子。");
    let mut changed = false;
    ui.label("常用肤色");
    ui.horizontal_wrapped(|ui| {
        for (label, srgb) in SKIN_PRESETS {
            let active = app.recipe.skin.srgb == srgb;
            if super::panels_face::color_chip(ui, srgb, active)
                .on_hover_text(format!("{label} {}", hex_of_srgb(srgb)))
                .clicked()
            {
                app.recipe.skin.srgb = srgb;
                app.hex_inputs.insert("skin", hex_of_srgb(srgb));
                app.status = format!("肤色色档：{label}");
                changed = true;
            }
        }
    });
    ui.separator();
    let palette = crate::skin_palette::palette();
    ui.label(format!(
        "肤色调色板（{} 族 × {} 档 = {} 档，男女基座通用；点任意色块即选）",
        palette.families().len(),
        crate::skin_palette::SKIN_STEPS_PER_FAMILY,
        palette.len()
    ));
    let current = app.recipe.skin.srgb;
    let mut picked: Option<([u8; 3], String)> = None;
    egui::ScrollArea::vertical()
        .max_height(165.0)
        .id_salt("skin-palette")
        .show(ui, |ui| {
            for (index, slug) in palette.families().iter().enumerate() {
                let label = palette.family_names().get(index).copied().unwrap_or(slug);
                ui.horizontal(|ui| {
                    ui.small(label);
                    ui.horizontal_wrapped(|ui| {
                        for swatch in palette.swatches().iter().filter(|s| s.family == *slug) {
                            let active = current == swatch.srgb;
                            if super::panels_face::color_chip(ui, swatch.srgb, active)
                                .on_hover_text(format!("{} {}", swatch.name, swatch.id))
                                .clicked()
                            {
                                picked = Some((swatch.srgb, swatch.name.clone()));
                            }
                        }
                    });
                });
            }
        });
    if let Some((srgb, name)) = picked {
        app.recipe.skin.srgb = srgb;
        app.hex_inputs.insert("skin", hex_of_srgb(srgb));
        app.status = format!("肤色色板：{name}");
        changed = true;
    }
    ui.separator();
    ui.small("真彩调色：点色块或「调色板」打开色彩板 + RGB/HSV 通道滑块，可任意调配");
    let cur = app.recipe.skin.srgb;
    if let Some(srgb) = crate::color_editor::color_field(
        &mut app.color_editor,
        &mut app.hex_inputs,
        ui,
        "skin",
        "自定义肤色",
        cur,
    ) {
        app.recipe.skin.srgb = srgb;
        app.status = format!("肤色自由取色：{}", hex_of_srgb(srgb));
        changed = true;
    }
    changed |= ui
        .checkbox(
            &mut app.recipe.skin.use_material,
            "同时写材质标量（use_material）",
        )
        .changed();
    ui.checkbox(
        &mut app.recipe.skin.bake_texture,
        "烘焙贴图（关 = 只写 baseColorFactor，产物仍用原贴图）",
    );
    ui.separator();
    let matched_swatch = crate::skin_palette::palette()
        .find_srgb(app.recipe.skin.srgb)
        .map(|swatch| swatch.name.clone());
    ui.small(format!(
        "当前：{} · {} · {} · {}",
        hex_of_srgb(app.recipe.skin.srgb),
        matched_swatch.as_deref().unwrap_or("自由取色 / 常用色档"),
        if app.recipe.skin.bake_texture {
            "贴图回写"
        } else {
            "仅材质因子"
        },
        if app.recipe.skin.tint().is_some() {
            "已偏离默认肤色"
        } else {
            "默认肤色（导出不改动）"
        }
    ));
    if ui.button("恢复默认肤色").clicked() {
        app.recipe.skin = Default::default();
        app.hex_inputs
            .insert("skin", hex_of_srgb(app.recipe.skin.srgb));
        changed = true;
    }
    if changed {
        app.apply_face_live();
        app.focus_preview(ViewPreset::Face);
    }
}

fn detail_page(app: &mut StudioApp, ui: &mut egui::Ui) {
    ui.label(
        "细节层（13 层 / 58 字段）已接入实时预览与烘焙：12 个贴图层画进脸皮贴图，虹膜层映射到眼贴图；每次修改立即生效。",
    );
    ui.label(format!(
        "已开启 {} 层 · {}",
        nh_customize::detail_edit::open_layers(&app.detail_spec),
        app.detail_status
    ));
    if ui.button("清空细节").clicked() {
        app.detail_spec = Default::default();
        app.recipe.detail = serde_json::json!({});
        app.detail_status = "细节层已清空（预览已刷新）".to_owned();
        app.schedule_look_live();
        app.focus_preview(ViewPreset::Face);
    }
    ui.separator();
    egui::ScrollArea::vertical()
        .id_salt("detail-layers")
        .show(ui, |ui| {
            for (layer, label) in nh_customize::DETAIL_LAYERS {
                egui::CollapsingHeader::new(format!("{label}（{layer}）"))
                    .id_salt(layer)
                    .show(ui, |ui| {
                        for field in nh_customize::detail_edit::layer_fields(layer) {
                            detail_field_row(app, ui, field);
                        }
                    });
            }
        });
}

fn detail_field_row(app: &mut StudioApp, ui: &mut egui::Ui, field: &DetailField) {
    let current = nh_customize::detail_get(&app.detail_spec, field.layer, field.field);
    let mut new_value: Option<Value> = None;
    ui.horizontal(|ui| {
        ui.label(field.label)
            .on_hover_text(format!("{}.{}", field.layer, field.field));
        match field.kind {
            nh_customize::FieldKind::Unit { step } => {
                let mut value = current
                    .as_ref()
                    .and_then(|v| v.as_f64())
                    .map(|v| v as f32)
                    .unwrap_or(0.0);
                if ui
                    .add(egui::Slider::new(&mut value, 0.0..=1.0).step_by(f64::from(step)))
                    .changed()
                {
                    new_value = Some(json!(value));
                }
            }
            nh_customize::FieldKind::Scale { min, max, step } => {
                let mut value = current
                    .as_ref()
                    .and_then(|v| v.as_f64())
                    .map(|v| v as f32)
                    .unwrap_or(min);
                if ui
                    .add(egui::Slider::new(&mut value, min..=max).step_by(f64::from(step)))
                    .changed()
                {
                    new_value = Some(json!(value));
                }
            }
            nh_customize::FieldKind::Enum { options } => {
                let mut value = current
                    .as_ref()
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| options.first().copied().unwrap_or("").to_owned());
                egui::ComboBox::from_id_salt(field.field)
                    .selected_text(value.clone())
                    .show_ui(ui, |ui| {
                        for option in options {
                            if ui
                                .selectable_value(&mut value, (*option).to_owned(), *option)
                                .changed()
                            {
                                new_value = Some(json!(option));
                            }
                        }
                    });
            }
            nh_customize::FieldKind::Color => {
                let mut text = match &current {
                    Some(Value::String(text)) => text.clone(),
                    _ => String::new(),
                };
                let rgb = nh_customize::detail_edit::parse_hex(&text);
                if let Some(rgb) = rgb {
                    super::panels_face::color_chip(ui, rgb, false);
                }
                if ui
                    .add(egui::TextEdit::singleline(&mut text).desired_width(78.0))
                    .changed()
                {
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        new_value = Some(Value::Null);
                    } else if nh_customize::detail_edit::parse_hex(trimmed).is_some() {
                        new_value = Some(json!(trimmed));
                    }
                }
                for tint in nh_customize::DETAIL_TINTS {
                    if ui.small_button(tint).clicked() {
                        new_value = Some(json!(tint));
                    }
                }
            }
            nh_customize::FieldKind::Regions => {
                let selected: Vec<String> = current
                    .as_ref()
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                for region in DetailRegion::ALL {
                    let mut on = selected.iter().any(|s| s == region.as_str());
                    if ui.toggle_value(&mut on, region.as_str()).changed() {
                        let mut next: Vec<String> = selected
                            .iter()
                            .filter(|s| s.as_str() != region.as_str())
                            .cloned()
                            .collect();
                        if on {
                            next.push(region.as_str().to_owned());
                        }
                        new_value = Some(json!(next));
                    }
                }
            }
            nh_customize::FieldKind::Text => {
                let mut text = current
                    .as_ref()
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
                    .unwrap_or_default();
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut text)
                            .desired_width(150.0)
                            .hint_text("贴图路径（空 = 不用）"),
                    )
                    .changed()
                {
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        new_value = Some(Value::Null);
                    } else {
                        new_value = Some(json!(trimmed));
                    }
                }
            }
        }
    });
    if let Some(value) = new_value {
        match nh_customize::detail_set(&mut app.detail_spec, field.layer, field.field, &value) {
            Ok(_) => {
                app.recipe.detail = nh_customize::spec_to_recipe(&app.detail_spec);
                app.detail_status =
                    format!("已更新 {}.{}（预览+烘焙生效）", field.layer, field.field);
                app.schedule_look_live();
                app.focus_preview(crate::focus::detail_layer_region(field.layer));
            }
            Err(error) => app.detail_status = format!("设置失败：{error}"),
        }
    }
}

fn dimension_page(app: &mut StudioApp, ui: &mut egui::Ui) {
    ui.label(
        "维度层 = 性别默认 → 风格预设 → 年龄 → 人种（优先级 ethnic > age > style），不新增参数轴。",
    );
    let presets = nh_customize::presets();
    let current_preset = app
        .recipe
        .dimension
        .base_preset
        .clone()
        .unwrap_or_else(|| presets[0].id.to_owned());
    let mut base_id = current_preset.clone();
    ui.horizontal(|ui| {
        ui.label("基础预设");
        egui::ComboBox::from_id_salt("dim-base-preset")
            .selected_text(
                presets
                    .iter()
                    .find(|p| p.id == current_preset)
                    .map(|p| p.label)
                    .unwrap_or("自定义"),
            )
            .show_ui(ui, |ui| {
                for preset in presets {
                    ui.selectable_value(&mut base_id, preset.id.to_owned(), preset.label);
                }
            });
    });
    if base_id != current_preset {
        app.recipe.dimension.base_preset = Some(base_id.clone());
    }
    let mut ethnic = app.recipe.dimension.ethnic.clone();
    ui.horizontal(|ui| {
        ui.label("人种轴");
        egui::ComboBox::from_id_salt("dim-ethnic")
            .selected_text(
                ethnic
                    .as_deref()
                    .and_then(nh_customize::ethnic_item)
                    .map(|item| item.label)
                    .unwrap_or("不套用"),
            )
            .show_ui(ui, |ui| {
                if ui.selectable_value(&mut ethnic, None, "不套用").changed() {
                    app.recipe.dimension.ethnic = None;
                }
                for item in nh_customize::ETHNIC_AXIS.items {
                    if ui
                        .selectable_value(&mut ethnic, Some(item.id.to_owned()), item.label)
                        .changed()
                    {
                        app.recipe.dimension.ethnic = Some(item.id.to_owned());
                    }
                }
            });
    });
    ui.horizontal(|ui| {
        let mut enabled = app.recipe.dimension.age_years.is_some();
        if ui.checkbox(&mut enabled, "套用年龄").changed() {
            app.recipe.dimension.age_years = if enabled { Some(28.0) } else { None };
        }
        if let Some(age) = app.recipe.dimension.age_years.as_mut() {
            let (lo, hi) = nh_customize::AGE_YEARS_RANGE;
            ui.add(egui::Slider::new(age, lo..=hi).text("岁"));
            if let Some(item) = nh_customize::age_item(nh_customize::nearest_age_id(*age)) {
                ui.small(format!("最近档位：{}", item.label));
            }
        }
    });
    if ui.button("套用维度层（覆盖当前捏脸参数）").clicked() {
        let sex = FaceSex::parse(&app.recipe.sex).unwrap_or(FaceSex::Unisex);
        let preset = presets
            .iter()
            .find(|p| p.id == base_id)
            .unwrap_or(&presets[0]);
        match nh_customize::layered_recipe_at_age(
            &app.face_catalog,
            sex,
            app.recipe.dimension.ethnic.as_deref(),
            app.recipe.dimension.age_years,
            preset,
        ) {
            Ok(layered) => {
                app.recipe.face_shape = layered.recipe.values;
                for (id, weight) in &layered.morphs {
                    app.recipe.morphs.insert((*id).to_owned(), *weight);
                }
                app.status = format!(
                    "已套用维度层：{}（{} 条补丁，{} 条形态键补丁）",
                    preset.label,
                    layered.trace.len(),
                    layered.morphs.len()
                );
                app.apply_face_live();
                app.focus_preview(ViewPreset::Head);
            }
            Err(error) => {
                app.status = format!("维度层套用失败：{error}");
            }
        }
    }
    if let Some(age) = app.recipe.dimension.age_years {
        if let Some(item) = nh_customize::age_item(nh_customize::nearest_age_id(age)) {
            ui.small(format!("年龄锚点：{} 岁附近", item.label));
        }
    }
}

fn check_page(app: &mut StudioApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        if ui.button("读取/刷新基座体检").clicked() {
            app.refresh_asset_facts();
        }
        if let Some(facts) = app.asset_facts.as_ref() {
            if facts.path.is_empty() {
                ui.small("未指定基座");
            } else {
                ui.small(format!("基座：{}", facts.path));
            }
        }
    });
    if let Some(facts) = app.asset_facts.as_ref() {
        if let Some(error) = &facts.error {
            ui.colored_label(egui::Color32::from_rgb(220, 120, 80), error);
        }
        ui.small(format!(
            "骨骼 {} · 形态键 {} · 材质 {} · 拓扑 {:?}",
            facts.bone_names.len(),
            facts.morph_names.len(),
            facts.material_names.len(),
            facts.topology_id
        ));
    }
    ui.separator();
    let catalog = app.face_catalog.clone();
    let rows = catalog_rows(&catalog);
    let lines = audit_against_asset(&rows, app.asset_facts.as_ref());
    let summary = audit_summary(&catalog, &rows, &lines);
    for line in &summary {
        ui.label(line);
    }
    ui.separator();
    let histogram: Vec<String> = crate::face_audit::kind_histogram(&lines)
        .into_iter()
        .map(|(kind, count)| format!("{kind} {count}"))
        .collect();
    ui.label(format!(
        "逐项核对（{} 项：{}）",
        lines.len(),
        histogram.join(" / ")
    ));
    egui::ScrollArea::vertical()
        .id_salt("check-lines")
        .show(ui, |ui| {
            egui::Grid::new("check-grid")
                .striped(true)
                .num_columns(5)
                .show(ui, |ui| {
                    ui.strong("参数");
                    ui.strong("分组");
                    ui.strong("类型");
                    ui.strong("结论");
                    ui.strong("驱动落点");
                    ui.end_row();
                    for line in &lines {
                        ui.label(format!("{}（{}）", line.label, line.id));
                        ui.label(&line.group);
                        ui.label(line.kind);
                        let color = match line.verdict {
                            "基座命中" => egui::Color32::from_rgb(120, 200, 120),
                            "由烘焙落地" => egui::Color32::from_rgb(140, 170, 220),
                            "待体检" => egui::Color32::from_gray(180),
                            _ => egui::Color32::from_rgb(230, 140, 90),
                        };
                        let verdict = if line.asset_total > 0 {
                            format!(
                                "{}（{}/{}）",
                                line.verdict, line.asset_hits, line.asset_total
                            )
                        } else {
                            line.verdict.to_owned()
                        };
                        ui.colored_label(color, verdict);
                        ui.label(line.drivers.join(", "));
                        ui.end_row();
                    }
                });
        });
}

fn code_page(app: &mut StudioApp, ui: &mut egui::Ui) {
    ui.label("脸码覆盖 63 项捏脸参数 + 幅度 + 拓扑指纹（形态键覆盖 / 瞳色 / 肤色不随脸码传递）。");
    if ui.button("编码当前捏脸为脸码").clicked() {
        app.refresh_asset_facts();
        let topology = app.asset_facts.as_ref().and_then(|f| f.topology_id);
        let face = app.recipe.face_recipe(&app.face_catalog);
        match nh_customize::encode_face_code_auto(&face, &app.face_catalog, &[], &[], topology) {
            Ok(code) => {
                app.face_code_text = code.clone();
                app.code_status = format!(
                    "已编码（{} 字符{}）",
                    code.len(),
                    topology
                        .map(|id| format!("，拓扑 {id}"))
                        .unwrap_or_default()
                );
                ui.ctx().copy_text(code);
            }
            Err(error) => app.code_status = format!("编码失败：{error}"),
        }
    }
    ui.horizontal(|ui| {
        ui.label("脸码");
        ui.add(
            egui::TextEdit::singleline(&mut app.face_code_text)
                .desired_width(260.0)
                .hint_text("粘贴脸码到此处再点解码"),
        );
    });
    ui.horizontal(|ui| {
        if ui.button("解码并应用").clicked() {
            app.refresh_asset_facts();
            let topology = app.asset_facts.as_ref().and_then(|f| f.topology_id);
            let text = app.face_code_text.trim().to_owned();
            match nh_customize::decode_face_code_any(&text, &app.face_catalog, &[], topology) {
                Ok(decoded) => {
                    app.recipe.face_shape = decoded.recipe.values;
                    app.recipe.amplitude = decoded.recipe.amplitude;
                    let extras = decoded.extras.len();
                    app.code_status = if extras > 0 {
                        format!("已应用脸码（另有 {extras} 项形态键库覆盖未在基座上应用）")
                    } else if topology.is_some() && decoded.meta.topology.is_none() {
                        "已应用脸码（码内无拓扑指纹，未做拓扑校验）".to_owned()
                    } else {
                        "已应用脸码".to_owned()
                    };
                    app.apply_face_live();
                    app.focus_preview(ViewPreset::Head);
                }
                Err(error) => app.code_status = format!("解码失败：{error}"),
            }
        }
        if ui.button("复制脸码").clicked() {
            ui.ctx().copy_text(app.face_code_text.clone());
            app.code_status = "已复制".to_owned();
        }
        if ui.button("清空").clicked() {
            app.face_code_text.clear();
            app.code_status.clear();
        }
    });
    ui.label(RichText::new(&app.code_status).weak());
}
