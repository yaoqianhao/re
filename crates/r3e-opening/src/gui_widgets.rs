//! GUI 绘制与编辑控件小工具：节点属性表的行控件、id 下拉框，以及中间流程图绘制。

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Stroke, Vec2};
use r3e_tool_kit::eframe;

use crate::flow::{self, Flow, FlowNode, NodeKind, SettingOption};

pub fn action_label(action: &str) -> &'static str {
    match action {
        "goto" => "goto：跳转节点",
        "toggle_sound" => "toggle_sound：音效开关",
        _ => "（未知动作）",
    }
}

fn setting_key_label(key: &str) -> &'static str {
    match key {
        "resolution" => "resolution：分辨率",
        "tonemap" => "tonemap：色调映射",
        "bloom" => "bloom：泛光开关",
        "fxaa" => "fxaa：抗锯齿 FXAA",
        "ssao" => "ssao：环境光遮蔽",
        "exposure" => "exposure：曝光 EV",
        "sound" => "sound：音效开关",
        "volume" => "volume：主音量",
        "audio_profile" => "audio_profile：音效模式",
        "bgm_volume" => "bgm_volume：音乐音量",
        "sfx_volume" => "sfx_volume：音效音量",
        "ui_volume" => "ui_volume：界面音量",
        "audio_test" => "audio_test：试听音效（播放 / 停止）",
        "spatial" => "spatial：空间音频开关（3D 空间化）",
        "hrtf" => "hrtf：HRTF 数据集（内置合成 / 演示数据集）",
        "reflection" => "reflection：反射强度（几何声学反射能量倍率）",
        "probe" => "probe：声学探针开关（遮挡 / 反射射线）",
        "energy_viz" => "energy_viz：声学能量可视化开关（空间能量热力场）",
        "pad_layout" => "pad_layout：手柄按键布局",
        "bind.confirm" => "bind.confirm：确认键（自定义）",
        "bind.back" => "bind.back：返回键（自定义）",
        "bind.up" => "bind.up：上移键（自定义）",
        "bind.down" => "bind.down：下移键（自定义）",
        "bind.left" => "bind.left：左移键（自定义）",
        "bind.right" => "bind.right：右移键（自定义）",
        _ => "（未知选项）",
    }
}

/// 设置节点的属性检查器：背景 / 标题 / 提示 / 返回目标 + 选项行（键、标签、候选值）。
pub fn settings_inspector(
    ui: &mut egui::Ui,
    changed: &mut bool,
    node: &mut FlowNode,
    ids: &[String],
) {
    egui::Grid::new("node-settings")
        .num_columns(2)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            row_text(ui, changed, "背景图", &mut node.background);
            row_text(ui, changed, "页面标题", &mut node.title);
            row_text(ui, changed, "提示文案", &mut node.hint);
            row_text(ui, changed, "返回按钮", &mut node.back_label);
            ui.label("返回目标");
            *changed |= combo_ids(ui, "settings-back", ids, &mut node.back, false, "（无）");
            ui.end_row();
        });
    ui.separator();
    ui.label("设置选项（每项按候选值循环切换）");
    let mut remove: Option<usize> = None;
    for (i, opt) in node.options.iter_mut().enumerate() {
        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.strong(format!("{}.", i + 1));
                egui::ComboBox::from_id_salt(("opt-key", i))
                    .selected_text(setting_key_label(&opt.key))
                    .show_ui(ui, |ui| {
                        for key in flow::SETTING_KEYS {
                            if ui
                                .selectable_value(
                                    &mut opt.key,
                                    key.to_string(),
                                    setting_key_label(key),
                                )
                                .changed()
                            {
                                *changed = true;
                            }
                        }
                    });
                if ui.small_button("删除").clicked() {
                    remove = Some(i);
                }
            });
            ui.horizontal(|ui| {
                ui.label("标签");
                *changed |= ui
                    .add(egui::TextEdit::singleline(&mut opt.label).desired_width(160.0))
                    .changed();
            });
            if flow::is_binding_key(&opt.key) {
                ui.label("（自定义键位：候选值由运行时录入，无需在此配置）");
            }
            let mut rm_choice: Option<usize> = None;
            for (j, c) in opt.choices.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!("值 {}", j + 1));
                    *changed |= ui
                        .add(egui::TextEdit::singleline(c).desired_width(140.0))
                        .changed();
                    if ui.small_button("删除").clicked() {
                        rm_choice = Some(j);
                    }
                });
            }
            if let Some(j) = rm_choice {
                opt.choices.remove(j);
                *changed = true;
            }
            if !flow::is_binding_key(&opt.key) && ui.small_button("+ 候选值").clicked() {
                opt.choices.push("on".to_string());
                *changed = true;
            }
        });
    }
    if let Some(i) = remove {
        node.options.remove(i);
        *changed = true;
    }
    if ui.button("+ 添加选项").clicked() {
        node.options.push(SettingOption {
            key: "tonemap".to_string(),
            label: "新选项".to_string(),
            choices: vec!["off".to_string(), "on".to_string()],
        });
        *changed = true;
    }
}

pub fn row_text(ui: &mut egui::Ui, changed: &mut bool, label: &str, value: &mut String) {
    ui.label(label);
    *changed |= ui
        .add(egui::TextEdit::singleline(value).desired_width(220.0))
        .changed();
    ui.end_row();
}

pub fn row_f32(
    ui: &mut egui::Ui,
    changed: &mut bool,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    speed: f32,
) {
    ui.label(label);
    *changed |= ui
        .add(egui::DragValue::new(value).range(range).speed(speed))
        .changed();
    ui.end_row();
}

pub fn row_next(
    ui: &mut egui::Ui,
    changed: &mut bool,
    label: &str,
    ids: &[String],
    value: &mut String,
) {
    ui.label(label);
    *changed |= combo_ids(ui, "node-next", ids, value, false, "（无）");
    ui.end_row();
}

pub fn combo_ids(
    ui: &mut egui::Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    ids: &[String],
    value: &mut String,
    allow_empty: bool,
    none_text: &str,
) -> bool {
    let mut changed = false;
    let shown = if value.is_empty() {
        none_text.to_string()
    } else {
        value.clone()
    };
    egui::ComboBox::from_id_salt(salt)
        .selected_text(shown)
        .width(200.0)
        .show_ui(ui, |ui| {
            if allow_empty
                && ui
                    .selectable_value(value, String::new(), none_text)
                    .changed()
            {
                changed = true;
            }
            for id in ids {
                if ui
                    .selectable_value(value, id.clone(), id.as_str())
                    .changed()
                {
                    changed = true;
                }
            }
        });
    changed
}

fn kind_color(kind: NodeKind) -> Color32 {
    match kind {
        NodeKind::Video => Color32::from_rgb(48, 86, 132),
        NodeKind::Image => Color32::from_rgb(96, 84, 44),
        NodeKind::Menu => Color32::from_rgb(50, 106, 78),
        NodeKind::Scene => Color32::from_rgb(88, 64, 128),
        NodeKind::Settings => Color32::from_rgb(44, 100, 112),
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut s: String = text.chars().take(max.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

/// 中间画布：按顺序 3 行一列排节点框，先画边再画框，返回被点击的节点下标。
pub fn draw_flow_canvas(ui: &mut egui::Ui, flow: &Flow, selected: usize) -> Option<usize> {
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::from_rgb(22, 24, 30));
    if flow.nodes.is_empty() {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "左侧「+ 添加节点」开始搭建流程",
            FontId::proportional(16.0),
            Color32::from_rgb(130, 136, 150),
        );
        return None;
    }
    let box_size = Vec2::new(210.0, 76.0);
    let col_gap = 310.0;
    let row_gap = 124.0;
    let rows = 3usize;
    let origin: Pos2 = rect.left_top() + Vec2::new(30.0, 30.0);
    let mut boxes: Vec<(Rect, usize)> = Vec::new();
    for (i, _) in flow.nodes.iter().enumerate() {
        let col = i / rows;
        let row = i % rows;
        let min = origin + Vec2::new(col as f32 * col_gap, row as f32 * row_gap);
        boxes.push((Rect::from_min_size(min, box_size), i));
    }
    let center_of = |idx: usize| boxes[idx].0.center();
    let next_color = Color32::from_rgb(130, 152, 186);
    let goto_color = Color32::from_rgb(240, 170, 90);
    let back_color = Color32::from_rgb(150, 196, 150);
    let switch_color = Color32::from_rgb(180, 152, 240);
    for (i, node) in flow.nodes.iter().enumerate() {
        let from = center_of(i);
        let edge = |to_id: &str, label: &str, color: Color32| {
            let Some(j) = flow.node_index(to_id) else {
                return;
            };
            let to = center_of(j);
            let delta = to - from;
            let len = delta.length();
            if len < 1.0 {
                return;
            }
            let dir = delta / len;
            let start = from + dir * 62.0;
            let end = to - dir * 56.0;
            painter.line_segment([start, end], Stroke::new(1.6, color));
            let perp = Vec2::new(-dir.y, dir.x) * 5.0;
            let back = end - dir * 11.0;
            painter.line_segment([end, back + perp], Stroke::new(1.6, color));
            painter.line_segment([end, back - perp], Stroke::new(1.6, color));
            let mid = start + (end - start) * 0.5;
            painter.text(
                mid + Vec2::new(0.0, -10.0),
                egui::Align2::CENTER_CENTER,
                label,
                FontId::proportional(11.0),
                color,
            );
        };
        match node.kind {
            NodeKind::Video | NodeKind::Image => {
                edge(&node.next, "next", next_color);
            }
            NodeKind::Menu => {
                for item in &node.items {
                    if item.action == "goto" {
                        edge(&item.target, &item.label, goto_color);
                    }
                }
            }
            NodeKind::Scene => {
                edge(&node.back, "返回", back_color);
                if !node.next.is_empty() {
                    edge(&node.next, "下一场景", switch_color);
                }
            }
            NodeKind::Settings => {
                edge(&node.back, "返回", back_color);
            }
        }
    }
    for (rect, i) in &boxes {
        let node = &flow.nodes[*i];
        painter.rect_filled(*rect, 6.0, kind_color(node.kind));
        let stroke = if *i == selected {
            Stroke::new(2.5, Color32::from_rgb(255, 170, 80))
        } else {
            Stroke::new(1.0, Color32::from_rgb(70, 74, 86))
        };
        painter.rect_stroke(*rect, 6.0, stroke, egui::StrokeKind::Inside);
        let entry = if node.id == flow.entry { "▶ " } else { "" };
        painter.text(
            rect.left_top() + Vec2::new(10.0, 14.0),
            egui::Align2::LEFT_CENTER,
            format!("{entry}{} · {}", node.kind.label(), node.label),
            FontId::proportional(14.0),
            Color32::WHITE,
        );
        painter.text(
            rect.left_top() + Vec2::new(10.0, 36.0),
            egui::Align2::LEFT_CENTER,
            format!("id: {}", node.id),
            FontId::monospace(12.0),
            Color32::from_rgb(200, 204, 214),
        );
        let sub = match node.kind {
            NodeKind::Video => flow::media_stem(&node.source),
            NodeKind::Image => node.image.clone(),
            NodeKind::Menu => format!("{} 项菜单", node.items.len()),
            NodeKind::Scene => format!("{} · 暂停菜单", node.scene),
            NodeKind::Settings => format!("{} 项设置", node.options.len()),
        };
        painter.text(
            rect.left_top() + Vec2::new(10.0, 57.0),
            egui::Align2::LEFT_CENTER,
            truncate(&sub, 28),
            FontId::proportional(11.0),
            Color32::from_rgb(170, 176, 190),
        );
    }
    if response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            for (r, i) in &boxes {
                if r.contains(pos) {
                    return Some(*i);
                }
            }
        }
    }
    None
}
