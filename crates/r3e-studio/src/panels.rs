//! 右侧属性面板（对齐 neohuman 面板）：配方 / 基座素材 / 捏脸 / 体型 / 表情 / 光照 / 后期。

use r3e_tool_kit::eframe;

use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::{self, RichText};
use nh_customize::face_shape::FaceSex;

use crate::app::StudioApp;
use crate::bake;
use crate::recipe::{body_value, face_value, to_scene_postfx};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    Recipe,
    Base,
    Face,
    Body,
    Expression,
    Lights,
    PostFx,
}

impl Tab {
    const ALL: [Tab; 7] = [
        Tab::Recipe,
        Tab::Base,
        Tab::Face,
        Tab::Body,
        Tab::Expression,
        Tab::Lights,
        Tab::PostFx,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Recipe => "角色配方",
            Self::Base => "基座/素材",
            Self::Face => "捏脸",
            Self::Body => "体型",
            Self::Expression => "表情/morph",
            Self::Lights => "光照",
            Self::PostFx => "后期",
        }
    }
}

pub(crate) fn right_panel(app: &mut StudioApp, ui: &mut egui::Ui) {
    egui::Panel::right("studio-right")
        .resizable(true)
        .default_size(460.0)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for tab in Tab::ALL {
                    if ui.selectable_label(app.tab == tab, tab.label()).clicked() {
                        app.tab = tab;
                    }
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| match app.tab {
                    Tab::Recipe => recipe_tab(app, ui),
                    Tab::Base => base_tab(app, ui),
                    Tab::Face => face_tab(app, ui),
                    Tab::Body => body_tab(app, ui),
                    Tab::Expression => expression_tab(app, ui),
                    Tab::Lights => lights_tab(app, ui),
                    Tab::PostFx => postfx_tab(app, ui),
                });
        });
}

fn recipe_tab(app: &mut StudioApp, ui: &mut egui::Ui) {
    egui::Grid::new("studio-recipe")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("角色名");
            ui.text_edit_singleline(&mut app.recipe.name);
            ui.end_row();
            ui.label("基座模型");
            if ui
                .text_edit_singleline(&mut app.recipe.source_model)
                .changed()
            {
                app.model_text = app.recipe.source_model.clone();
            }
            ui.end_row();
            ui.label("性别域");
            egui::ComboBox::from_id_salt("studio-sex")
                .selected_text(app.recipe.sex.clone())
                .show_ui(ui, |ui| {
                    for sex in ["unisex", "female", "male"] {
                        ui.selectable_value(&mut app.recipe.sex, sex.to_owned(), sex);
                    }
                });
            ui.end_row();
            ui.label("表情片段");
            let mut clip = app.recipe.expression_clip.clone().unwrap_or_default();
            if ui.text_edit_singleline(&mut clip).changed() {
                app.recipe.expression_clip =
                    (!clip.trim().is_empty()).then(|| clip.trim().to_owned());
                app.apply_view_controls();
            }
            ui.end_row();
            ui.label("外观色（线性 RGB）");
            ui.horizontal(|ui| {
                for value in app.recipe.look_color.iter_mut() {
                    ui.add(egui::DragValue::new(value).speed(0.01).range(0.0..=1.0));
                }
            });
            ui.end_row();
        });
    ui.separator();
    ui.label(format!(
        "捏脸 {} 项 · 体型 {} 项 · 形态覆盖 {} 项 · 版本 v{}",
        app.recipe.face_shape.len(),
        app.recipe.body_shape.len(),
        app.recipe.morphs.len(),
        app.recipe.version
    ));
    if ui.button("校验配方").clicked() {
        app.status = match app.recipe.validate() {
            Ok(()) => "配方校验通过".to_owned(),
            Err(error) => format!("配方校验失败：{error}"),
        };
    }
    ui.separator();
    ui.heading("烘焙导出 GLB（neohuman 捏脸 + 体型落地）");
    ui.label("输出目录");
    ui.add(
        egui::TextEdit::singleline(&mut app.bake_out)
            .desired_width(f32::INFINITY)
            .hint_text("留空则写到 <exe 目录>/studio-export"),
    );
    ui.horizontal(|ui| {
        if ui.button("烘焙 GLB").clicked() {
            app.bake_character(false);
        }
        if ui.button("烘焙并载入预览").clicked() {
            app.bake_character(true);
        }
    });
    if !app.bake_status.is_empty() {
        ui.label(&app.bake_status);
    }
}

fn base_tab(app: &mut StudioApp, ui: &mut egui::Ui) {
    ui.heading("基座资产（对齐 neohuman 当前打包输出）");
    let bases = bake::list_base_assets(&app.assets_dir);
    if bases.is_empty() {
        ui.label("未找到基座：需要 female/humanbase_female.glb / male/humanbase_male.glb");
    }
    for (path, label) in bases {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("?");
        let mb = std::fs::metadata(&path)
            .map(|meta| meta.len() as f32 / 1_048_576.0)
            .unwrap_or(0.0);
        ui.horizontal(|ui| {
            if ui.button("载入基座").clicked() {
                app.load_base(&path);
            }
            ui.label(format!("{label} · {name}  ({mb:.1} MB)"));
        });
    }
    ui.separator();
    ui.heading("随包相关素材");
    for (label, rel) in [
        ("武器（大剑样例）", "weapons"),
        ("大剑动作包", "greatsword/animation"),
        ("眉毛", "eyebrow"),
        ("睫毛", "lash"),
        ("扩展", "extensions"),
    ] {
        let dir = app.assets_dir.join(rel);
        let count = std::fs::read_dir(&dir)
            .map(|read| {
                read.flatten()
                    .filter(|entry| entry.path().is_file())
                    .count()
            })
            .unwrap_or(0);
        let state = if dir.is_dir() {
            format!("{count} 个文件")
        } else {
            "未找到".to_owned()
        };
        ui.label(format!("{label} · {rel}：{state}"));
    }
    ui.separator();
    ui.heading("neohuman 既有配方（recipes/）");
    let recipes = bake::list_recipe_assets(&app.assets_dir);
    if recipes.is_empty() {
        ui.label("未找到 <资产目录>/recipes/*.json");
    }
    for path in recipes {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("?");
        ui.horizontal(|ui| {
            if ui.button("载入配方").clicked() {
                app.load_recipe_with_fallback(&path);
            }
            ui.label(name);
        });
    }
    ui.separator();
    ui.label(format!("资产目录：{}", app.assets_dir.display()));
}

fn face_tab(app: &mut StudioApp, ui: &mut egui::Ui) {
    ui.heading("neohuman 捏脸预设（8 套，FacePreset）");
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
                    ui.selectable_value(&mut app.recipe.sex, sex.to_owned(), sex);
                }
            });
        ui.label("幅度");
        ui.add(
            egui::Slider::new(&mut app.recipe.amplitude, 0.0..=2.0)
                .text("amplitude")
                .step_by(0.05),
        );
        if ui.button("恢复默认").clicked() {
            let sex = FaceSex::parse(&app.recipe.sex).unwrap_or(FaceSex::Unisex);
            app.recipe.face_shape = app.face_catalog.default_recipe_for(sex).values;
            app.status = "捏脸已恢复默认".to_owned();
        }
    });
    ui.separator();
    let catalog = app.face_catalog.clone();
    let sex = FaceSex::parse(&app.recipe.sex).unwrap_or(FaceSex::Unisex);
    let defaults = catalog.default_recipe_for(sex).values;
    for group in catalog.groups() {
        egui::CollapsingHeader::new(group.to_string())
            .default_open(group == "轮廓")
            .show(ui, |ui| {
                for param in catalog.group(group) {
                    let mut value = face_value(
                        &app.recipe,
                        &param.id,
                        defaults.get(&param.id).copied().unwrap_or(param.default),
                    );
                    ui.horizontal(|ui| {
                        ui.label(format!("{}（{}）", param.label, param.id));
                        if ui
                            .add(egui::Slider::new(&mut value, param.min..=param.max))
                            .changed()
                        {
                            app.recipe.face_shape.insert(param.id.clone(), value);
                        }
                    });
                }
            });
    }
}

fn body_tab(app: &mut StudioApp, ui: &mut egui::Ui) {
    ui.heading("neohuman 体型参数表（BodyCatalog）");
    if ui.button("恢复默认体型").clicked() {
        app.recipe.body_shape.clear();
        app.status = "体型已恢复默认".to_owned();
    }
    ui.separator();
    let catalog = app.body_catalog.clone();
    let groups: BTreeSet<String> = catalog
        .params
        .iter()
        .map(|param| format!("{:?}", param.group))
        .collect();
    for group in groups {
        egui::CollapsingHeader::new(&group)
            .default_open(group == "Length" || group == "Width")
            .show(ui, |ui| {
                for param in &catalog.params {
                    if format!("{:?}", param.group) != group {
                        continue;
                    }
                    let mut value = body_value(&app.recipe, param.id, param.default);
                    ui.horizontal(|ui| {
                        ui.label(format!("{}（{}）", param.label, param.id));
                        if ui
                            .add(egui::Slider::new(&mut value, param.min..=param.max))
                            .changed()
                        {
                            app.recipe.body_shape.insert(param.id.to_owned(), value);
                        }
                    });
                }
            });
    }
}

fn expression_tab(app: &mut StudioApp, ui: &mut egui::Ui) {
    ui.heading("表情 / morph");
    ui.label("当前表情片段");
    let mut clip_text = app.recipe.expression_clip.clone().unwrap_or_default();
    if ui
        .add(
            egui::TextEdit::singleline(&mut clip_text)
                .desired_width(f32::INFINITY)
                .hint_text("从下方列表点选"),
        )
        .changed()
    {
        app.recipe.expression_clip =
            (!clip_text.trim().is_empty()).then(|| clip_text.trim().to_owned());
    }
    let animations = app.viewport.animations();
    let mut picked: Option<String> = None;
    for anim in animations.iter().filter(|anim| anim.morph) {
        ui.group(|ui| {
            ui.label(RichText::new(&anim.instance).strong());
            ui.horizontal_wrapped(|ui| {
                for clip in &anim.clips {
                    let selected = app.recipe.expression_clip.as_deref() == Some(clip.as_str());
                    if ui.selectable_label(selected, clip).clicked() {
                        picked = Some(clip.clone());
                    }
                }
            });
        });
    }
    if animations.iter().all(|anim| !anim.morph) {
        ui.label("当前基座没有 morph 动画实例（可加载 *_arkit.glb / *_gui.glb 基座）");
    }
    if let Some(clip) = picked {
        app.recipe.expression_clip = Some(clip.clone());
        app.status = format!("表情片段切换为 {clip}");
        app.apply_view_controls();
    }
    ui.separator();
    ui.heading("morph 权重覆盖（保存进配方）");
    morph_map_editor(
        ui,
        "recipe-morphs",
        &mut app.recipe.morphs,
        &mut app.new_slider_name,
    );
}

fn morph_map_editor(
    ui: &mut egui::Ui,
    id: &str,
    morphs: &mut BTreeMap<String, f32>,
    new_name: &mut String,
) {
    let mut remove: Option<String> = None;
    let keys: Vec<String> = morphs.keys().cloned().collect();
    egui::Grid::new(format!("{id}-grid"))
        .num_columns(3)
        .striped(true)
        .show(ui, |ui| {
            for key in &keys {
                ui.label(key);
                if let Some(value) = morphs.get_mut(key) {
                    ui.add(egui::Slider::new(value, 0.0..=1.0));
                }
                if ui.small_button("×").clicked() {
                    remove = Some(key.clone());
                }
                ui.end_row();
            }
        });
    if let Some(key) = remove {
        morphs.remove(&key);
    }
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(new_name)
                .desired_width(140.0)
                .hint_text("morph target 名"),
        );
        if ui.button("添加覆盖").clicked() && !new_name.trim().is_empty() {
            morphs.insert(new_name.trim().to_owned(), 0.0);
            new_name.clear();
        }
    });
}

fn lights_tab(app: &mut StudioApp, ui: &mut egui::Ui) {
    let mut touched = false;
    let lights = &mut app.recipe.lights;
    egui::Grid::new("studio-lights")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("太阳方位角");
            touched |= ui
                .add(
                    egui::DragValue::new(&mut lights.yaw_deg)
                        .speed(1.0)
                        .range(-180.0..=180.0),
                )
                .changed();
            ui.end_row();
            ui.label("太阳高度角");
            touched |= ui
                .add(
                    egui::DragValue::new(&mut lights.pitch_deg)
                        .speed(1.0)
                        .range(-89.0..=89.0),
                )
                .changed();
            ui.end_row();
            ui.label("太阳强度");
            touched |= ui
                .add(egui::Slider::new(&mut lights.sun_intensity, 0.0..=5.0))
                .changed();
            ui.end_row();
            ui.label("色温（0冷/0.5中性/1暖）");
            touched |= ui
                .add(egui::Slider::new(&mut lights.warmth, 0.0..=1.0))
                .changed();
            ui.end_row();
            ui.label("环境光强度");
            touched |= ui
                .add(egui::Slider::new(&mut lights.env_intensity, 0.0..=3.0))
                .changed();
            ui.end_row();
            ui.label("常数环境光");
            touched |= ui
                .add(egui::Slider::new(&mut lights.ambient, 0.0..=1.0))
                .changed();
            ui.end_row();
            ui.label("辅光强度（正面补光）");
            touched |= ui
                .add(egui::Slider::new(&mut lights.fill_intensity, 0.0..=3.0))
                .changed();
            ui.end_row();
            ui.label("轮廓光强度（背光）");
            touched |= ui
                .add(egui::Slider::new(&mut lights.rim_intensity, 0.0..=3.0))
                .changed();
            ui.end_row();
        });
    if touched {
        app.apply_lights();
    }
    ui.horizontal(|ui| {
        if ui.button("应用灯光").clicked() {
            app.apply_lights();
            app.status = "灯光（主光 + 辅光 + 轮廓光）已下发到引擎视口".to_owned();
        }
        if ui.button("恢复默认灯光").clicked() {
            app.recipe.lights = Default::default();
            app.apply_lights();
            app.status = "已恢复工作台默认灯光（含辅光 / 轮廓光）".to_owned();
        }
    });
}

fn postfx_tab(app: &mut StudioApp, ui: &mut egui::Ui) {
    let mut touched = false;
    let postfx = &mut app.recipe.postfx;
    egui::Grid::new("studio-postfx")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("曝光 EV");
            touched |= ui
                .add(egui::Slider::new(&mut postfx.exposure, -6.0..=6.0).step_by(0.05))
                .changed();
            ui.end_row();
            ui.label("色调映射");
            egui::ComboBox::from_id_salt("studio-tonemap")
                .selected_text(postfx.tonemap.clone())
                .show_ui(ui, |ui| {
                    for mode in ["none", "reinhard", "aces", "neutral", "agx"] {
                        if ui.selectable_label(postfx.tonemap == mode, mode).clicked() {
                            postfx.tonemap = mode.to_owned();
                            touched = true;
                        }
                    }
                });
            ui.end_row();
            ui.label("泛光");
            touched |= ui.checkbox(&mut postfx.bloom_enabled, "").changed();
            ui.end_row();
            ui.label("泛光阈值");
            touched |= ui
                .add(egui::Slider::new(&mut postfx.bloom_threshold, 0.1..=16.0))
                .changed();
            ui.end_row();
            ui.label("泛光软膝");
            touched |= ui
                .add(egui::Slider::new(&mut postfx.bloom_knee, 0.0..=4.0))
                .changed();
            ui.end_row();
            ui.label("泛光强度");
            touched |= ui
                .add(egui::Slider::new(&mut postfx.bloom_intensity, 0.0..=2.0))
                .changed();
            ui.end_row();
            ui.label("FXAA");
            touched |= ui.checkbox(&mut postfx.fxaa, "").changed();
            ui.end_row();
        });
    let clicked = ui.button("应用后期").clicked();
    if touched || clicked {
        app.viewport
            .set_postfx(Some(to_scene_postfx(&app.recipe.postfx)));
        if clicked {
            app.status = "后处理已下发到引擎视口".to_owned();
        }
    }
}
