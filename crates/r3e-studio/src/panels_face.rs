//! 捏脸页（二级子页）：捏脸总表 + 眼型 / 唇部 / 耳朵 / 指甲。
//!
//! 每个子页都是「同一份 `face_shape` 63 轴的分组入口 + 该页预设」，读数与写值都
//! 回 `StudioRecipe.face_shape`，拖动即通过 `apply_face_live` 下发到引擎视口；
//! 材质轴 / 程序化轴在烘焙阶段落地（面板上有明确标注）。

use r3e_tool_kit::eframe;

use std::collections::BTreeMap;

use eframe::egui;
use nh_customize::face_shape::FaceSex;
use r3e_tool_kit::ViewPreset;

use crate::app::StudioApp;
use crate::face_audit::kind_label;
use crate::face_looks::{lip_swatches, FaceSubTab};
use crate::recipe::face_value;

/// 预设的 (id, 显示名, 参数对列表)。
type NamedPreset = (&'static str, &'static str, Vec<(&'static str, f32)>);

pub(crate) fn face_tab(app: &mut StudioApp, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        for tab in FaceSubTab::ALL {
            if ui
                .selectable_label(app.face_subtab == tab, tab.label())
                .clicked()
            {
                app.face_subtab = tab;
                app.focus_current_panel();
            }
        }
    });
    ui.separator();
    match app.face_subtab {
        FaceSubTab::Shape => shape_page(app, ui),
        FaceSubTab::Eyes => eyes_page(app, ui),
        FaceSubTab::Lips => lips_page(app, ui),
        FaceSubTab::Ears => ears_page(app, ui),
        FaceSubTab::Nails => nails_page(app, ui),
        other => crate::panels_looks::page(app, ui, other),
    }
}

/// 实时预览状态行（命中数来自引擎回执，不是面板自说自话）。
pub(crate) fn live_status(app: &StudioApp, ui: &mut egui::Ui) {
    if app.live_suppressed {
        ui.colored_label(
            egui::Color32::from_rgb(220, 160, 70),
            "当前视口为烘焙产物：实时叠加已停用（重新载入基座可恢复实时捏脸）",
        );
    } else if let Some(report) = app.live_report {
        ui.label(format!(
            "实时形变：骨骼命中 {} 根 · 形态键命中 {} 个（唇形 4 轴实时顶点位移；材质 10 轴 + 眼角 2 轴在烘焙时落地）",
            report.bones, report.morph_targets
        ));
    } else {
        ui.label("尚未载入模型：载入基座后拖动滑杆可实时预览");
    }
}

fn defaults_for(app: &StudioApp) -> BTreeMap<String, f32> {
    let sex = FaceSex::parse(&app.recipe.sex).unwrap_or(FaceSex::Unisex);
    app.face_catalog.default_recipe_for(sex).values
}

/// 一行参数滑杆：返回是否被改动（范围取参数表，不是手抄魔法数）。
fn param_slider(
    app: &mut StudioApp,
    ui: &mut egui::Ui,
    defaults: &BTreeMap<String, f32>,
    id: &str,
) -> bool {
    let Some(param) = app.face_catalog.get(id).cloned() else {
        ui.label(format!("参数表缺项：{id}"));
        return false;
    };
    let fallback = defaults.get(&param.id).copied().unwrap_or(param.default);
    let mut value = face_value(&app.recipe, &param.id, fallback);
    let mut changed = false;
    ui.horizontal(|ui| {
        let label = ui.label(format!("{}（{}）", param.label, param.id));
        // 悬停提示按需拼字符串：63 个滑杆每帧都拼一遍纯属白费。
        if label.hovered() {
            let drivers: Vec<String> = param
                .bones
                .iter()
                .map(|driver| format!("骨:{}", driver.bone))
                .chain(
                    param
                        .morphs
                        .iter()
                        .map(|driver| format!("形态键:{}", driver.morph)),
                )
                .collect();
            label.on_hover_text(format!(
                "驱动：{} · 类型：{}",
                if drivers.is_empty() {
                    "无".to_owned()
                } else {
                    drivers.join(", ")
                },
                kind_label(param.kind)
            ));
        }
        if ui
            .add(egui::Slider::new(&mut value, param.min..=param.max))
            .changed()
        {
            app.recipe.face_shape.insert(param.id.clone(), value);
            app.focus_preview(crate::focus::face_param_region(&param.group, &param.id));
            changed = true;
        }
        ui.small(kind_label(param.kind));
    });
    changed
}

fn apply_pairs(app: &mut StudioApp, pairs: &[(&'static str, f32)]) {
    for (id, value) in pairs {
        if let Some(param) = app.face_catalog.get(id) {
            app.recipe
                .face_shape
                .insert((*id).to_owned(), param.clamp(*value));
        }
    }
}

fn matches_pairs(
    app: &StudioApp,
    defaults: &BTreeMap<String, f32>,
    pairs: &[(&'static str, f32)],
) -> bool {
    pairs.iter().all(|(id, want)| {
        let fallback = defaults.get(*id).copied().unwrap_or(*want);
        (face_value(&app.recipe, id, fallback) - want).abs() < 1e-4
    })
}

fn preset_buttons(
    app: &mut StudioApp,
    ui: &mut egui::Ui,
    defaults: &BTreeMap<String, f32>,
    presets: &[NamedPreset],
) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        for (id, label, pairs) in presets {
            let active = matches_pairs(app, defaults, pairs);
            if ui
                .selectable_label(active, *label)
                .on_hover_text(format!("id={id}"))
                .clicked()
            {
                apply_pairs(app, pairs);
                app.status = format!("已套用「{label}」预设");
                changed = true;
            }
        }
    });
    changed
}

fn shape_page(app: &mut StudioApp, ui: &mut egui::Ui) {
    live_status(app, ui);
    ui.separator();
    ui.heading("neohuman 捏脸预设（8 套，FacePreset）");
    let mut changed = false;
    let mut overview_changed = false;
    ui.horizontal_wrapped(|ui| {
        for preset in nh_customize::presets() {
            let label = format!("{}（{}）", preset.label, preset.style);
            if ui
                .button(label)
                .on_hover_text(format!("id={} · sex={}", preset.id, preset.sex.as_str()))
                .clicked()
            {
                app.recipe.apply_face_preset(preset, &app.face_catalog);
                app.status = format!("已套用捏脸预设「{}」", preset.label);
                changed = true;
                overview_changed = true;
            }
        }
    });
    ui.separator();
    ui.horizontal(|ui| {
        ui.label("性别域");
        egui::ComboBox::from_id_salt("face-sex")
            .selected_text(app.recipe.sex.clone())
            .show_ui(ui, |ui| {
                for sex in ["unisex", "female", "male"] {
                    if ui
                        .selectable_value(&mut app.recipe.sex, sex.to_owned(), sex)
                        .changed()
                    {
                        changed = true;
                        overview_changed = true;
                    }
                }
            });
        ui.label("幅度");
        let amplitude_changed = ui
            .add(
                egui::Slider::new(&mut app.recipe.amplitude, 0.0..=2.0)
                    .text("amplitude")
                    .step_by(0.05),
            )
            .changed();
        changed |= amplitude_changed;
        overview_changed |= amplitude_changed;
        if ui.button("恢复默认").clicked() {
            let sex = FaceSex::parse(&app.recipe.sex).unwrap_or(FaceSex::Unisex);
            app.recipe.face_shape = app.face_catalog.default_recipe_for(sex).values;
            app.status = "捏脸已恢复默认".to_owned();
            changed = true;
            overview_changed = true;
        }
    });
    if overview_changed {
        app.focus_preview(ViewPreset::Head);
    }
    ui.separator();
    let catalog = app.face_catalog.clone();
    let defaults = defaults_for(app);
    for group in catalog.groups() {
        egui::CollapsingHeader::new(group.to_string())
            .default_open(group == "轮廓" || group == "眉骨")
            .show(ui, |ui| {
                for param in catalog.group(group) {
                    changed |= param_slider(app, ui, &defaults, &param.id);
                }
            });
    }
    if changed {
        app.apply_face_live();
    }
}

fn eyes_page(app: &mut StudioApp, ui: &mut egui::Ui) {
    live_status(app, ui);
    ui.separator();
    let defaults = defaults_for(app);
    let presets: Vec<NamedPreset> = nh_customize::eye_shape_presets()
        .iter()
        .map(|preset| (preset.id, preset.label, preset.pairs()))
        .collect();
    let mut changed = preset_buttons(app, ui, &defaults, &presets);
    ui.separator();
    ui.heading("眼皮类型（程序化顶点位移，烘焙后可见）");
    egui::ComboBox::from_id_salt("face-eyelid")
        .selected_text(nh_customize::eyelid::choice_label(app.recipe.eyelid_type))
        .show_ui(ui, |ui| {
            for choice in 0..nh_customize::eyelid::CHOICE_COUNT {
                if ui
                    .selectable_value(
                        &mut app.recipe.eyelid_type,
                        choice,
                        nh_customize::eyelid::choice_label(choice),
                    )
                    .changed()
                {
                    changed = true;
                }
            }
        });
    ui.separator();
    ui.heading("眼型九轴");
    for id in nh_customize::EYE_SHAPE_PARAMS {
        changed |= param_slider(app, ui, &defaults, id);
        if matches!(
            id,
            "canthus_inner" | "canthus_outer" | "lid_upper_arc" | "lid_lower_arc"
        ) {
            ui.small("↳ 该轴含程序化顶点位移，烘焙后完整可见");
        }
    }
    if changed {
        app.apply_face_live();
        app.focus_preview(ViewPreset::Eyes);
    }
}

fn lips_page(app: &mut StudioApp, ui: &mut egui::Ui) {
    live_status(app, ui);
    ui.separator();
    let defaults = defaults_for(app);
    let presets: Vec<NamedPreset> = nh_customize::lip_presets()
        .iter()
        .map(|preset| (preset.id, preset.label, preset.pairs()))
        .collect();
    let mut changed = preset_buttons(app, ui, &defaults, &presets);
    ui.separator();
    ui.heading("唇形九轴");
    for id in nh_customize::LIP_SHAPE_PARAMS {
        changed |= param_slider(app, ui, &defaults, id);
        if matches!(
            id,
            "lip_cupid_bow" | "lip_upper_arc" | "lip_lower_arc" | "lip_pout"
        ) {
            ui.small("↳ 实时预览按顶点位移刷新；烘焙时同一套公式写入顶点");
        }
    }
    ui.separator();
    ui.heading("唇色");
    changed |= param_slider(app, ui, &defaults, "lip_color");
    ui.small("↳ 实时替换脸皮贴图；烘焙时同一套混色结果回写进 GLB 贴图");
    ui.small("真彩调色：点色块或「调色板」打开色彩板 + RGB/HSV 通道滑块，可任意调配");
    ui.label(format!(
        "命名色档（写入配方 lip 段；当前：{}）",
        app.recipe.lip.label()
    ));
    ui.horizontal_wrapped(|ui| {
        for (index, swatch) in lip_swatches().iter().enumerate() {
            let active = app.recipe.lip.swatch_index() == Some(index);
            if color_chip(ui, swatch.srgb, active)
                .on_hover_text(format!("{} {}", swatch.label, swatch.id))
                .clicked()
            {
                app.recipe.lip.set_swatch(index);
                app.hex_inputs
                    .insert("lip", crate::face_looks::hex_of_srgb(swatch.srgb));
                app.status = format!("唇色色档：{}", swatch.label);
                changed = true;
            }
        }
    });
    let cur = app.recipe.lip.srgb;
    if let Some(srgb) = crate::color_editor::color_field(
        &mut app.color_editor,
        &mut app.hex_inputs,
        ui,
        "lip",
        "自定义唇色",
        cur,
    ) {
        app.recipe.lip.set_custom(srgb);
        app.status = format!("唇色自由取色：{}", crate::face_looks::hex_of_srgb(srgb));
        changed = true;
    }
    if changed {
        app.apply_face_live();
        app.focus_preview(ViewPreset::Lips);
    }
}

fn ears_page(app: &mut StudioApp, ui: &mut egui::Ui) {
    live_status(app, ui);
    ui.separator();
    let defaults = defaults_for(app);
    let presets: Vec<NamedPreset> = nh_customize::ear_shape_presets()
        .iter()
        .map(|preset| (preset.id, preset.label, preset.pairs()))
        .collect();
    let mut changed = preset_buttons(app, ui, &defaults, &presets);
    ui.separator();
    ui.heading("耳形八轴");
    for id in nh_customize::EAR_SHAPE_PARAMS {
        changed |= param_slider(app, ui, &defaults, id);
    }
    if changed {
        app.apply_face_live();
        app.focus_preview(ViewPreset::Ears);
    }
}

fn nails_page(app: &mut StudioApp, ui: &mut egui::Ui) {
    live_status(app, ui);
    ui.separator();
    let defaults = defaults_for(app);
    let presets: Vec<NamedPreset> = nh_customize::nail_presets()
        .iter()
        .map(|preset| (preset.id, preset.label, preset.pairs().collect()))
        .collect();
    let preset_changed = preset_buttons(app, ui, &defaults, &presets);
    if preset_changed {
        // 选了指甲预设 = 按预设的色轴走，清掉之前的真彩覆盖。
        app.recipe.nails = crate::face_looks::RecipeNails::default();
    }
    let mut changed = preset_changed;
    ui.separator();
    ui.heading("指甲五轴（材质轴 + 花纹贴图，烘焙时绘制）");
    for id in nh_customize::NAIL_PARAMS {
        let slider_changed = param_slider(app, ui, &defaults, id);
        if slider_changed {
            match id {
                "nail_base" => app.recipe.nails.base_srgb = None,
                "nail_pattern_color" => app.recipe.nails.pattern_srgb = None,
                _ => {}
            }
        }
        changed |= slider_changed;
    }
    ui.separator();
    ui.heading("指甲真彩色（可任意调配，烘焙时生效）");
    ui.small("真彩调色：点色块或「调色板」打开色彩板 + RGB/HSV 通道滑块，可任意调配");
    let base_axis = face_value(
        &app.recipe,
        "nail_base",
        defaults.get("nail_base").copied().unwrap_or(0.18),
    );
    let pattern_axis = face_value(
        &app.recipe,
        "nail_pattern_color",
        defaults.get("nail_pattern_color").copied().unwrap_or(0.10),
    );
    let base_effective = app
        .recipe
        .nails
        .base_srgb
        .unwrap_or_else(|| nh_customize::nail_style::base_rgb(base_axis));
    let pattern_effective = app
        .recipe
        .nails
        .pattern_srgb
        .unwrap_or_else(|| nh_customize::nail_style::accent_rgb(pattern_axis));
    if let Some(srgb) = crate::color_editor::color_field(
        &mut app.color_editor,
        &mut app.hex_inputs,
        ui,
        "nail_base",
        "指甲底色",
        base_effective,
    ) {
        app.recipe.nails.base_srgb = Some(srgb);
        app.status = format!("指甲底色：{}", crate::face_looks::hex_of_srgb(srgb));
        changed = true;
    }
    if app.recipe.nails.base_srgb.is_some() && ui.button("底色跟随色轴").clicked() {
        app.recipe.nails.base_srgb = None;
        changed = true;
    }
    if let Some(srgb) = crate::color_editor::color_field(
        &mut app.color_editor,
        &mut app.hex_inputs,
        ui,
        "nail_pattern",
        "花纹颜色",
        pattern_effective,
    ) {
        app.recipe.nails.pattern_srgb = Some(srgb);
        app.status = format!("指甲花纹色：{}", crate::face_looks::hex_of_srgb(srgb));
        changed = true;
    }
    if app.recipe.nails.pattern_srgb.is_some() && ui.button("花纹色跟随色轴").clicked() {
        app.recipe.nails.pattern_srgb = None;
        changed = true;
    }
    ui.small("真彩覆盖生效时，对应色轴滑块不再决定颜色（点跟随色轴可恢复按色轴取值）");
    ui.small("指甲花纹在烘焙时生成 tile 并按指甲 UV 包围盒回写进底色贴图");
    if changed {
        app.apply_face_live();
        app.focus_preview(ViewPreset::Hands);
    }
}

pub(crate) fn color_chip(ui: &mut egui::Ui, srgb: [u8; 3], active: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
    let fill = egui::Color32::from_rgb(srgb[0], srgb[1], srgb[2]);
    ui.painter().rect_filled(rect, 3.0, fill);
    let stroke_color = if active {
        egui::Color32::from_rgb(255, 255, 255)
    } else {
        egui::Color32::from_rgb(40, 40, 40)
    };
    ui.painter().rect_stroke(
        rect,
        3.0,
        (if active { 2.0 } else { 1.0 }, stroke_color),
        egui::StrokeKind::Inside,
    );
    response
}
