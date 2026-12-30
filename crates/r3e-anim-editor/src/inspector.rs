use eframe::egui::{self, Color32, RichText};
use r3e_anim_core::doc::{
    Extrapolation, Interp, KeyId, KeyValue, LoopMode, TangentMode, TargetRef,
};
use r3e_anim_core::NotifyCategory;
use r3e_tool_kit::eframe;

use crate::app::{channel_from_index, channel_names, channel_to_index, AnimEditorApp};
use crate::project;

pub fn show(app: &mut AnimEditorApp, ui: &mut egui::Ui) {
    egui::Panel::right("anim-inspector")
        .resizable(true)
        .default_size(430.0)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| content(app, ui));
        });
}

fn content(app: &mut AnimEditorApp, ui: &mut egui::Ui) {
    if app.doc.is_none() {
        ui.label("没有工程");
        return;
    }
    clip_section(app, ui);
    ui.separator();
    track_section(app, ui);
    ui.separator();
    key_section(app, ui);
    ui.separator();
    notify_section(app, ui);
}

fn clip_section(app: &mut AnimEditorApp, ui: &mut egui::Ui) {
    let Some(clip_id) = app.selected_clip else {
        ui.label("未选择片段");
        return;
    };
    let Some(doc) = app.doc.as_mut() else {
        return;
    };
    let Some(clip) = doc.clip_mut(clip_id) else {
        return;
    };
    ui.heading(format!("片段 #{}", clip_id.0));
    egui::Grid::new("clip-grid").num_columns(2).show(ui, |ui| {
        ui.label("名称");
        ui.text_edit_singleline(&mut clip.name);
        ui.end_row();
        ui.label("时长（秒）");
        ui.add(
            egui::DragValue::new(&mut clip.duration)
                .speed(0.01)
                .range(0.01..=600.0),
        );
        ui.end_row();
        ui.label("循环");
        let mut looping = clip.loop_mode == LoopMode::Loop;
        if ui.checkbox(&mut looping, "").changed() {
            clip.loop_mode = if looping {
                LoopMode::Loop
            } else {
                LoopMode::Once
            };
        }
        ui.end_row();
        ui.label("标签色");
        ui.color_edit_button_srgb(&mut clip.color);
        ui.end_row();
        ui.label("根运动");
        ui.label(
            clip.root_motion
                .as_ref()
                .map(|motion| format!("骨骼 #{} · 提取偏航={}", motion.bone.0, motion.extract_yaw))
                .unwrap_or_else(|| "无".to_owned()),
        );
        ui.end_row();
    });
}

fn track_section(app: &mut AnimEditorApp, ui: &mut egui::Ui) {
    let (Some(clip_id), Some(track_id)) = (app.selected_clip, app.selected_track) else {
        ui.label("未选择轨道");
        return;
    };
    let Some(doc) = app.doc.as_mut() else {
        return;
    };
    let mut add_key = false;
    let locked = {
        let Some(track) = doc
            .clip_mut(clip_id)
            .and_then(|clip| clip.tracks.iter_mut().find(|track| track.id == track_id))
        else {
            return;
        };
        ui.heading(format!("轨道 #{}", track_id.0));
        ui.horizontal(|ui| {
            ui.label("通道");
            let current = channel_to_index(track.channel);
            egui::ComboBox::from_id_salt("track-channel")
                .selected_text(channel_names()[current])
                .show_ui(ui, |ui| {
                    for (index, name) in channel_names().iter().enumerate() {
                        if ui.selectable_label(current == index, *name).clicked() {
                            track.channel = channel_from_index(index);
                        }
                    }
                });
        });
        ui.horizontal(|ui| {
            ui.label("插值外推");
            egui::ComboBox::from_id_salt("track-extrap")
                .selected_text(format!("{:?}", track.extrapolation))
                .show_ui(ui, |ui| {
                    for mode in [
                        Extrapolation::Constant,
                        Extrapolation::Linear,
                        Extrapolation::Cycle,
                    ] {
                        ui.selectable_value(&mut track.extrapolation, mode, format!("{mode:?}"));
                    }
                });
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut track.muted, "静音");
            ui.checkbox(&mut track.locked, "锁定");
        });
        target_editor(ui, &mut track.target);
        ui.separator();
        if ui.button("+ 关键帧（当前时间）").clicked() {
            add_key = true;
        }
        track.locked
    };
    if add_key {
        if let Some(key_id) = project::add_key(doc, clip_id, track_id, app.time) {
            app.selected_key = Some(key_id);
            app.status = format!("已在 {:.2}s 插入关键帧 #{}", app.time, key_id.0);
        }
    }
    if locked {
        ui.colored_label(Color32::YELLOW, "轨道已锁定");
    }
}

fn target_editor(ui: &mut egui::Ui, target: &mut TargetRef) {
    ui.horizontal(|ui| {
        ui.label("目标");
        match target {
            TargetRef::Node { id, path } => {
                ui.add(egui::DragValue::new(&mut id.0).prefix("#"));
                ui.add(
                    egui::TextEdit::singleline(path)
                        .desired_width(160.0)
                        .hint_text("节点路径"),
                );
            }
            TargetRef::Morph { mesh, target } => {
                ui.label("网格");
                ui.add(egui::DragValue::new(&mut mesh.0).prefix("#"));
                ui.add(
                    egui::TextEdit::singleline(target)
                        .desired_width(140.0)
                        .hint_text("morph 名"),
                );
            }
            TargetRef::Material { id, pointer } => {
                ui.label("材质");
                ui.add(egui::DragValue::new(&mut id.0).prefix("#"));
                ui.add(egui::TextEdit::singleline(pointer).desired_width(140.0));
            }
            TargetRef::Pointer { pointer } => {
                ui.add(egui::TextEdit::singleline(pointer).desired_width(240.0));
            }
            TargetRef::NodeVisibility { id, path } => {
                ui.label("可见性");
                ui.add(egui::DragValue::new(&mut id.0).prefix("#"));
                ui.add(egui::TextEdit::singleline(path).desired_width(130.0));
            }
        }
    });
}

fn key_section(app: &mut AnimEditorApp, ui: &mut egui::Ui) {
    let (Some(clip_id), Some(track_id)) = (app.selected_clip, app.selected_track) else {
        return;
    };
    let doc = match app.doc.as_mut() {
        Some(doc) => doc,
        None => return,
    };
    let Some(clip) = doc.clip(clip_id) else {
        return;
    };
    let Some(track) = clip.tracks.iter().find(|track| track.id == track_id) else {
        return;
    };
    ui.heading(format!("关键帧（{}）", track.keys.len()));
    let keys_snapshot: Vec<(KeyId, f32, f32)> = track
        .keys
        .iter()
        .map(|key| (key.id, key.time, key.value.to_array()[0]))
        .collect();
    let mut delete_key: Option<KeyId> = None;
    egui::ScrollArea::vertical()
        .max_height(120.0)
        .show(ui, |ui| {
            for (id, time, first) in &keys_snapshot {
                let label = format!("#{}  {:.2}s  v0={:.3}", id.0, time, first);
                if ui
                    .selectable_label(app.selected_key == Some(*id), label)
                    .clicked()
                {
                    app.selected_key = Some(*id);
                }
            }
        });
    if let Some(key_id) = app.selected_key {
        let Some(track) = doc
            .clip_mut(clip_id)
            .and_then(|clip| clip.tracks.iter_mut().find(|track| track.id == track_id))
        else {
            return;
        };
        if let Some(key) = track.keys.iter_mut().find(|key| key.id == key_id) {
            ui.separator();
            ui.label(RichText::new(format!("编辑关键帧 #{}", key_id.0)).strong());
            egui::Grid::new("key-grid").num_columns(2).show(ui, |ui| {
                ui.label("时间");
                let mut time = key.time;
                if ui
                    .add(
                        egui::DragValue::new(&mut time)
                            .speed(0.01)
                            .range(0.0..=600.0),
                    )
                    .changed()
                {
                    key.time = time;
                }
                ui.end_row();
                ui.label("插值");
                egui::ComboBox::from_id_salt("key-interp")
                    .selected_text(format!("{:?}", key.interp))
                    .show_ui(ui, |ui| {
                        for interp in [
                            Interp::Constant,
                            Interp::Linear,
                            Interp::Bezier,
                            Interp::CubicHermite,
                        ] {
                            ui.selectable_value(&mut key.interp, interp, format!("{interp:?}"));
                        }
                    });
                ui.end_row();
                ui.label("切线模式");
                egui::ComboBox::from_id_salt("key-tangent")
                    .selected_text(format!("{:?}", key.tangent_mode))
                    .show_ui(ui, |ui| {
                        for mode in [
                            TangentMode::Auto,
                            TangentMode::AutoClamped,
                            TangentMode::Free,
                            TangentMode::Linear,
                            TangentMode::Step,
                            TangentMode::Weighted,
                        ] {
                            ui.selectable_value(&mut key.tangent_mode, mode, format!("{mode:?}"));
                        }
                    });
                ui.end_row();
                ui.label("值");
                edit_key_value(ui, &mut key.value);
                ui.end_row();
            });
            if ui.button("删除关键帧").clicked() {
                delete_key = Some(key_id);
            }
        }
        track.normalize_keys();
    }
    if let Some(key_id) = delete_key {
        project::delete_key(doc, clip_id, track_id, key_id);
        app.selected_key = None;
        app.status = format!("已删除关键帧 #{}", key_id.0);
    }
}

fn edit_key_value(ui: &mut egui::Ui, value: &mut KeyValue) -> bool {
    let mut changed = false;
    match value {
        KeyValue::Scalar(x) => {
            changed |= ui.add(egui::DragValue::new(x).speed(0.01)).changed();
        }
        KeyValue::Vec2(values) => {
            for x in values.iter_mut() {
                changed |= ui.add(egui::DragValue::new(x).speed(0.01)).changed();
            }
        }
        KeyValue::Vec3(values) => {
            for x in values.iter_mut() {
                changed |= ui.add(egui::DragValue::new(x).speed(0.01)).changed();
            }
        }
        KeyValue::Vec4(values) | KeyValue::Quat(values) | KeyValue::Color(values) => {
            for x in values.iter_mut() {
                changed |= ui.add(egui::DragValue::new(x).speed(0.01)).changed();
            }
        }
    }
    changed
}

fn notify_section(app: &mut AnimEditorApp, ui: &mut egui::Ui) {
    let Some(clip_id) = app.selected_clip else {
        return;
    };
    let doc = match app.doc.as_mut() {
        Some(doc) => doc,
        None => return,
    };
    let Some(clip) = doc.clip(clip_id) else {
        return;
    };
    ui.heading(format!("Notify（{}）", clip.notifies.len()));
    let mut add = false;
    let mut delete = None;
    ui.horizontal(|ui| {
        add = ui.button("+ Notify（当前时间）").clicked();
        if ui.button("删除选中").clicked() {
            delete = app.selected_notify;
        }
    });
    if add {
        if let Some(id) = project::add_notify(doc, clip_id, app.time) {
            app.selected_notify = Some(id);
        }
    }
    if let Some(id) = delete {
        project::delete_notify(doc, clip_id, id);
        app.selected_notify = None;
    }
    let Some(clip) = doc.clip_mut(clip_id) else {
        return;
    };
    for notify in &clip.notifies {
        let label = format!(
            "{:.2}s  {} [{}]{}",
            notify.time,
            notify.name,
            notify.category.as_air_str(),
            if notify.once_per_loop {
                " · 每循环一次"
            } else {
                ""
            }
        );
        if ui
            .selectable_label(app.selected_notify == Some(notify.id), label)
            .clicked()
        {
            app.selected_notify = Some(notify.id);
        }
    }
    let Some(notify_id) = app.selected_notify else {
        return;
    };
    if let Some(notify) = clip
        .notifies
        .iter_mut()
        .find(|notify| notify.id == notify_id)
    {
        ui.separator();
        ui.label(RichText::new(format!("Notify #{}", notify_id.0)).strong());
        egui::Grid::new("notify-grid")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("时间");
                ui.add(
                    egui::DragValue::new(&mut notify.time)
                        .speed(0.01)
                        .range(0.0..=600.0),
                );
                ui.end_row();
                ui.label("名称");
                ui.text_edit_singleline(&mut notify.name);
                ui.end_row();
                ui.label("分类");
                egui::ComboBox::from_id_salt("notify-category")
                    .selected_text(notify.category.as_air_str().to_owned())
                    .show_ui(ui, |ui| {
                        let categories = [
                            NotifyCategory::Audio,
                            NotifyCategory::Vfx,
                            NotifyCategory::Gameplay,
                            NotifyCategory::Camera,
                        ];
                        for category in categories {
                            ui.selectable_value(
                                &mut notify.category,
                                category.clone(),
                                category.as_air_str(),
                            );
                        }
                    });
                ui.end_row();
                ui.label("每循环一次");
                ui.checkbox(&mut notify.once_per_loop, "");
                ui.end_row();
                ui.label("Payload");
                ui.label(notify.payload.to_string());
                ui.end_row();
            });
    }
}
