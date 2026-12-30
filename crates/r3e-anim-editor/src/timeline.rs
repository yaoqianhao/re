use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use r3e_anim_core::doc::{AnimTrack, KeyId};
use r3e_anim_core::eval::sample_track;
use r3e_anim_core::Notify;
use r3e_tool_kit::eframe;

const BG: Color32 = Color32::from_rgb(24, 26, 30);
const GRID: Color32 = Color32::from_rgb(52, 56, 64);
const PLAYHEAD: Color32 = Color32::from_rgb(255, 190, 70);
const KEY_IDLE: Color32 = Color32::from_rgb(120, 190, 255);
const KEY_SELECTED: Color32 = Color32::from_rgb(255, 235, 120);

fn time_to_x(rect: Rect, time: f32, duration: f32) -> f32 {
    let ratio = if duration > 0.0 {
        (time / duration).clamp(0.0, 1.0)
    } else {
        0.0
    };
    rect.left() + rect.width() * ratio
}

fn x_to_time(rect: Rect, x: f32, duration: f32) -> f32 {
    let ratio = ((x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
    ratio * duration.max(0.0)
}

/// 画时间轴；点击/拖动改 `time`，返回时间是否变化。
pub fn show_timeline(
    ui: &mut egui::Ui,
    track: Option<&AnimTrack>,
    notifies: &[Notify],
    duration: f32,
    time: &mut f32,
    selected_key: Option<KeyId>,
) -> bool {
    let width = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 104.0), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, BG);
    let duration = duration.max(0.01);
    let label_h = 18.0;
    let lane_rect = Rect::from_min_max(
        Pos2::new(rect.left(), rect.top() + label_h),
        Pos2::new(rect.right(), rect.bottom() - 24.0),
    );
    // 刻度
    let step = if duration > 8.0 {
        1.0
    } else if duration > 2.0 {
        0.5
    } else {
        0.1
    };
    let mut tick = 0.0f32;
    while tick <= duration + 1e-4 {
        let x = time_to_x(lane_rect, tick, duration);
        painter.line_segment(
            [
                Pos2::new(x, lane_rect.top()),
                Pos2::new(x, lane_rect.bottom()),
            ],
            Stroke::new(1.0, GRID),
        );
        if tick.rem_euclid(step * 2.0) < step * 0.5 || (tick / step).round() % 2.0 == 0.0 {
            painter.text(
                Pos2::new(x + 2.0, rect.top() + 2.0),
                egui::Align2::LEFT_TOP,
                format!("{tick:.1}s"),
                egui::FontId::proportional(10.0),
                Color32::GRAY,
            );
        }
        tick += step;
    }
    // 关键帧
    if let Some(track) = track {
        let mid_y = lane_rect.center().y;
        for key in &track.keys {
            let x = time_to_x(lane_rect, key.time, duration);
            let selected = selected_key == Some(key.id);
            let r = if selected { 6.0 } else { 4.5 };
            let points = vec![
                Pos2::new(x, mid_y - r),
                Pos2::new(x + r, mid_y),
                Pos2::new(x, mid_y + r),
                Pos2::new(x - r, mid_y),
            ];
            painter.add(egui::Shape::convex_polygon(
                points,
                if selected { KEY_SELECTED } else { KEY_IDLE },
                Stroke::new(1.0, Color32::from_gray(20)),
            ));
        }
    }
    // Notify 标记
    let notify_y = rect.bottom() - 12.0;
    for notify in notifies {
        let x = time_to_x(lane_rect, notify.time, duration);
        painter.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(x, notify_y - 8.0),
                Pos2::new(x + 5.0, notify_y + 2.0),
                Pos2::new(x - 5.0, notify_y + 2.0),
            ],
            Color32::from_rgb(190, 120, 255),
            Stroke::new(1.0, Color32::from_gray(20)),
        ));
    }
    // 播放头
    let play_x = time_to_x(lane_rect, *time, duration);
    painter.line_segment(
        [
            Pos2::new(play_x, rect.top()),
            Pos2::new(play_x, rect.bottom()),
        ],
        Stroke::new(2.0, PLAYHEAD),
    );
    painter.text(
        Pos2::new((play_x + 4.0).min(rect.right() - 30.0), label_h + 2.0),
        egui::Align2::LEFT_TOP,
        format!("{:.2}", *time),
        egui::FontId::proportional(11.0),
        PLAYHEAD,
    );

    let mut changed = false;
    if (response.clicked() || response.dragged()) && response.interact_pointer_pos().is_some() {
        if let Some(pos) = response.interact_pointer_pos() {
            if rect.contains(pos) {
                let new_time = x_to_time(lane_rect, pos.x, duration);
                if (new_time - *time).abs() > 1e-4 {
                    *time = new_time;
                    changed = true;
                }
            }
        }
    }
    changed
}

/// 画所选轨道第 0 分量的采样曲线（无关键帧时显示提示）。
pub fn show_curve(
    ui: &mut egui::Ui,
    track: Option<&AnimTrack>,
    duration: f32,
    time: f32,
    selected_key: Option<KeyId>,
) {
    let width = ui.available_width().max(120.0);
    let (rect, _response) = ui.allocate_exact_size(Vec2::new(width, 150.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, BG);
    let Some(track) = track else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "选择一条轨道查看曲线",
            egui::FontId::proportional(12.0),
            Color32::GRAY,
        );
        return;
    };
    if track.keys.is_empty() {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "该轨道暂无关键帧（用「+ 关键帧」在当前时间插入）",
            egui::FontId::proportional(12.0),
            Color32::GRAY,
        );
        return;
    }
    let duration = duration.max(0.01);
    let samples = rect.width().clamp(120.0, 600.0) as usize;
    let mut min_v = f32::MAX;
    let mut max_v = f32::MIN;
    let mut points: Vec<(f32, f32, f32)> = Vec::with_capacity(samples + 1);
    for index in 0..=samples {
        let t = duration * index as f32 / samples as f32;
        let value = sample_track(track, t)
            .map(|value| value.to_array()[0])
            .unwrap_or(0.0);
        min_v = min_v.min(value);
        max_v = max_v.max(value);
        points.push((t, value, 0.0));
    }
    if (max_v - min_v).abs() < 1e-4 {
        max_v += 0.5;
        min_v -= 0.5;
    }
    let pad = (max_v - min_v) * 0.12;
    let min_v = min_v - pad;
    let max_v = max_v + pad;
    let value_to_y = |value: f32| {
        let ratio = (value - min_v) / (max_v - min_v).max(1e-5);
        rect.bottom() - 8.0 - ratio * (rect.height() - 16.0)
    };
    let mut line = Vec::with_capacity(points.len());
    for (t, value, _) in &points {
        line.push(Pos2::new(time_to_x(rect, *t, duration), value_to_y(*value)));
    }
    painter.add(egui::Shape::line(
        line,
        Stroke::new(1.5, Color32::from_rgb(120, 220, 170)),
    ));
    for key in &track.keys {
        let value = key.value.to_array()[0];
        let x = time_to_x(rect, key.time, duration);
        let y = value_to_y(value);
        let selected = selected_key == Some(key.id);
        painter.circle_filled(
            Pos2::new(x, y),
            if selected { 5.0 } else { 3.5 },
            if selected { KEY_SELECTED } else { KEY_IDLE },
        );
    }
    let px = time_to_x(rect, time, duration);
    painter.line_segment(
        [Pos2::new(px, rect.top()), Pos2::new(px, rect.bottom())],
        Stroke::new(1.5, PLAYHEAD),
    );
    painter.text(
        Pos2::new(rect.left() + 4.0, rect.top() + 2.0),
        egui::Align2::LEFT_TOP,
        format!("范围 [{min_v:.3}, {max_v:.3}] · 分量 0"),
        egui::FontId::proportional(10.0),
        Color32::GRAY,
    );
}
