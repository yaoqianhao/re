//! 真彩色（24 位 sRGB）编辑控件：色块 + hex + 浮动调色板。
//!
//! 调色板窗口同时提供两套可互相联动的通道：
//! * **HSV 体系**：2D 色彩板（饱和度 × 明度）+ 色相条 + H/S/V 滑块；
//! * **RGB 体系**：R/G/B 三个 0–255 通道滑块。
//!
//! 外加十六进制输入，任意 24 位颜色都能精确调配，不依赖固定色板或单一颜色空间。
//! 皮肤、瞳色（虹膜/瞳孔/眼白）、唇色、指甲颜色共用本控件。

use r3e_tool_kit::eframe::egui;

use crate::face_looks::{hex_of_srgb, parse_hex_color};

/// 真彩色调色板的界面状态（全工作台共享一份，同一时刻只开一个浮窗）。
pub struct ColorEditorState {
    /// 当前打开调色板的字段 key。
    open: Option<&'static str>,
    /// 打开时按钮锚点（浮窗默认位置）。
    anchor: Option<egui::Pos2>,
    /// 2D 色彩板渐变纹理缓存（按色相度数）。
    sv_texture: Option<(u16, egui::TextureHandle)>,
    /// 当前编辑中的 HSV 草稿（避免灰度/hue 舍入抖动）。
    hsv: [f32; 3],
    /// 与 HSV 草稿同步的 sRGB。
    synced_srgb: [u8; 3],
}

impl Default for ColorEditorState {
    fn default() -> Self {
        Self {
            open: None,
            anchor: None,
            sv_texture: None,
            hsv: [0.0, 0.0, 0.0],
            synced_srgb: [0, 0, 0],
        }
    }
}

impl ColorEditorState {
    /// 关闭浮窗（切换模型 / 切页时调用，避免残留）。
    pub fn close(&mut self) {
        self.open = None;
    }
}

/// sRGB 8 位 → HSV（H ∈ [0,360)，S/V ∈ [0,1]）。
pub fn srgb_to_hsv(srgb: [u8; 3]) -> [f32; 3] {
    let r = f32::from(srgb[0]) / 255.0;
    let g = f32::from(srgb[1]) / 255.0;
    let b = f32::from(srgb[2]) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let mut h = if delta <= 1e-6 {
        0.0
    } else if (max - r).abs() <= f32::EPSILON {
        60.0 * (((g - b) / delta) % 6.0)
    } else if (max - g).abs() <= f32::EPSILON {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    h = h.rem_euclid(360.0);
    let s = if max <= 1e-6 { 0.0 } else { delta / max };
    [h, s, max]
}

/// HSV → sRGB 8 位。
pub fn hsv_to_srgb(hsv: [f32; 3]) -> [u8; 3] {
    let h = hsv[0].rem_euclid(360.0);
    let s = hsv[1].clamp(0.0, 1.0);
    let v = hsv[2].clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0).floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to_u8 = |value: f32| ((value + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [to_u8(r), to_u8(g), to_u8(b)]
}

fn solid_swatch(ui: &mut egui::Ui, srgb: [u8; 3], active: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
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

/// 真彩色颜色字段：色块 + hex 输入 + “调色板”按钮，点击色块/按钮弹出调色浮窗。
///
/// 返回 `Some(新 sRGB)` 当用户通过 hex、色彩板或任一通道滑块改动了颜色。
pub fn color_field(
    state: &mut ColorEditorState,
    drafts: &mut std::collections::BTreeMap<&'static str, String>,
    ui: &mut egui::Ui,
    key: &'static str,
    label: &str,
    color: [u8; 3],
) -> Option<[u8; 3]> {
    let mut out: Option<[u8; 3]> = None;
    let mut open_now = false;
    let mut anchor = None;
    ui.horizontal(|ui| {
        ui.label(label);
        let active = state.open == Some(key);
        if solid_swatch(ui, color, active)
            .on_hover_text("点击打开真彩调色板")
            .clicked()
        {
            open_now = true;
        }
        let draft = drafts.entry(key).or_insert_with(|| hex_of_srgb(color));
        let resp = ui.add(egui::TextEdit::singleline(draft).desired_width(78.0));
        if resp.changed() {
            if let Some(srgb) = parse_hex_color(draft) {
                state.synced_srgb = srgb;
                state.hsv = srgb_to_hsv(srgb);
                if srgb != color {
                    out = Some(srgb);
                }
            }
        } else if !resp.has_focus() && parse_hex_color(draft) != Some(color) {
            // 外部改动（色板档位 / 配方载入 / 色轴）后，hex 草稿跟随当前颜色。
            *draft = hex_of_srgb(color);
        }
        let btn = ui.selectable_label(active, "调色板");
        anchor = Some(btn.rect.left_bottom() + egui::vec2(0.0, 4.0));
        if btn.clicked() {
            open_now = true;
        }
        ui.small(hex_of_srgb(color));
    });
    if open_now {
        state.open = Some(key);
        state.anchor = anchor;
        state.synced_srgb = color;
        state.hsv = srgb_to_hsv(color);
    }

    if state.open == Some(key) {
        let ctx = ui.ctx().clone();
        if let Some(edited) = show_editor_window(&ctx, state, key, label, color, state.anchor) {
            out = Some(edited);
        }
    }
    out
}

/// 绘制浮窗；窗口关闭时清空 `state.open`，返回本帧编辑结果。
fn show_editor_window(
    ctx: &egui::Context,
    state: &mut ColorEditorState,
    key: &'static str,
    label: &str,
    color: [u8; 3],
    anchor: Option<egui::Pos2>,
) -> Option<[u8; 3]> {
    let mut open = true;
    let mut close_clicked = false;
    let mut edited: Option<[u8; 3]> = None;
    let anchor = anchor.unwrap_or(egui::pos2(180.0, 140.0));
    egui::Window::new(format!("真彩调色板 · {label}"))
        .id(egui::Id::unique(("r3e-true-color", key)))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_pos(anchor)
        .default_width(252.0)
        .show(ctx, |ui| {
            if state.synced_srgb != color {
                state.synced_srgb = color;
                state.hsv = srgb_to_hsv(color);
            }
            ui.horizontal(|ui| {
                solid_swatch(ui, state.synced_srgb, false);
                ui.label(format!(
                    "HEX {} · RGB {}, {}, {}",
                    hex_of_srgb(state.synced_srgb),
                    state.synced_srgb[0],
                    state.synced_srgb[1],
                    state.synced_srgb[2]
                ));
            });
            ui.separator();

            // 1) HSV 色彩板（x = 饱和度，y = 明度）
            ui.label("色彩板（饱和度 × 明度，点击/拖动取色）");
            let hue_key = state.hsv[0].rem_euclid(360.0).round() as u16;
            if !matches!(&state.sv_texture, Some((hue, _)) if *hue == hue_key) {
                const TW: usize = 180;
                const TH: usize = 120;
                let mut pixels = Vec::with_capacity(TW * TH);
                for y in 0..TH {
                    let v = 1.0 - y as f32 / (TH - 1) as f32;
                    for x in 0..TW {
                        let s = x as f32 / (TW - 1) as f32;
                        let c = hsv_to_srgb([hue_key as f32, s, v]);
                        pixels.push(egui::Color32::from_rgb(c[0], c[1], c[2]));
                    }
                }
                let image = egui::ColorImage::new([TW, TH], pixels);
                let tex = ctx.load_texture(
                    format!("color-editor-sv-{key}-{hue_key}"),
                    image,
                    egui::TextureOptions::LINEAR,
                );
                state.sv_texture = Some((hue_key, tex));
            }
            let (board_rect, board_resp) =
                ui.allocate_exact_size(egui::vec2(236.0, 148.0), egui::Sense::click_and_drag());
            if let Some((_, tex)) = &state.sv_texture {
                ui.painter().image(
                    tex.id(),
                    board_rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            }
            let s = state.hsv[1].clamp(0.0, 1.0);
            let v = state.hsv[2].clamp(0.0, 1.0);
            let cursor = egui::pos2(
                board_rect.left() + s * board_rect.width(),
                board_rect.top() + (1.0 - v) * board_rect.height(),
            );
            ui.painter()
                .circle_stroke(cursor, 6.0, egui::Stroke::new(2.0, egui::Color32::WHITE));
            ui.painter()
                .circle_stroke(cursor, 7.5, egui::Stroke::new(1.0, egui::Color32::BLACK));
            if board_resp.clicked() || board_resp.dragged() {
                if let Some(pos) = board_resp.interact_pointer_pos() {
                    state.hsv[1] =
                        ((pos.x - board_rect.left()) / board_rect.width()).clamp(0.0, 1.0);
                    state.hsv[2] =
                        1.0 - ((pos.y - board_rect.top()) / board_rect.height()).clamp(0.0, 1.0);
                    let srgb = hsv_to_srgb(state.hsv);
                    state.synced_srgb = srgb;
                    edited = Some(srgb);
                }
            }

            // 2) 色相条
            let (hue_rect, hue_resp) =
                ui.allocate_exact_size(egui::vec2(236.0, 16.0), egui::Sense::click_and_drag());
            const SEGMENTS: usize = 72;
            for index in 0..SEGMENTS {
                let t0 = index as f32 / SEGMENTS as f32;
                let t1 = (index + 1) as f32 / SEGMENTS as f32;
                let c = hsv_to_srgb([((t0 + t1) * 0.5 * 360.0).min(359.9), 1.0, 1.0]);
                let segment = egui::Rect::from_min_max(
                    egui::pos2(hue_rect.left() + t0 * hue_rect.width(), hue_rect.top()),
                    egui::pos2(hue_rect.left() + t1 * hue_rect.width(), hue_rect.bottom()),
                );
                ui.painter()
                    .rect_filled(segment, 0.0, egui::Color32::from_rgb(c[0], c[1], c[2]));
            }
            let hue_x = hue_rect.left() + state.hsv[0].rem_euclid(360.0) / 360.0 * hue_rect.width();
            ui.painter().rect_stroke(
                egui::Rect::from_center_size(
                    egui::pos2(hue_x, hue_rect.center().y),
                    egui::vec2(4.0, hue_rect.height() + 4.0),
                ),
                1.0,
                egui::Stroke::new(1.5, egui::Color32::WHITE),
                egui::StrokeKind::Inside,
            );
            if hue_resp.clicked() || hue_resp.dragged() {
                if let Some(pos) = hue_resp.interact_pointer_pos() {
                    let h = ((pos.x - hue_rect.left()) / hue_rect.width()).clamp(0.0, 1.0) * 359.99;
                    state.hsv[0] = h;
                    let srgb = hsv_to_srgb(state.hsv);
                    state.synced_srgb = srgb;
                    edited = Some(srgb);
                }
            }
            ui.separator();

            // 3) RGB 通道滑块（0–255）
            ui.label("RGB 通道");
            let mut rgb = state.synced_srgb;
            let mut rgb_changed = false;
            for (index, name) in ["R", "G", "B"].iter().enumerate() {
                if ui
                    .add(egui::Slider::new(&mut rgb[index], 0..=255u8).text(*name))
                    .changed()
                {
                    rgb_changed = true;
                }
            }
            if rgb_changed {
                state.hsv = srgb_to_hsv(rgb);
                state.synced_srgb = rgb;
                edited = Some(rgb);
            }

            // 4) HSV 通道滑块
            ui.label("HSV 通道");
            let mut hsv = state.hsv;
            let mut hsv_changed = false;
            if ui
                .add(egui::Slider::new(&mut hsv[0], 0.0..=360.0).text("H°"))
                .changed()
            {
                hsv_changed = true;
            }
            let mut s_pct = hsv[1] * 100.0;
            if ui
                .add(egui::Slider::new(&mut s_pct, 0.0..=100.0).text("S%"))
                .changed()
            {
                hsv[1] = s_pct / 100.0;
                hsv_changed = true;
            }
            let mut v_pct = hsv[2] * 100.0;
            if ui
                .add(egui::Slider::new(&mut v_pct, 0.0..=100.0).text("V%"))
                .changed()
            {
                hsv[2] = v_pct / 100.0;
                hsv_changed = true;
            }
            if hsv_changed {
                state.hsv = hsv;
                let srgb = hsv_to_srgb(hsv);
                state.synced_srgb = srgb;
                edited = Some(srgb);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("关闭").clicked() {
                    close_clicked = true;
                }
                ui.small(format!(
                    "sRGB ({}, {}, {}) / #{}",
                    state.synced_srgb[0],
                    state.synced_srgb[1],
                    state.synced_srgb[2],
                    hex_of_srgb(state.synced_srgb)
                ));
            });
        });
    if close_clicked {
        open = false;
    }
    if !open {
        state.open = None;
        state.sv_texture = None;
    }
    edited
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_roundtrip_primaries_and_grays() {
        for srgb in [
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [255, 255, 0],
            [0, 255, 255],
            [255, 0, 255],
            [255, 255, 255],
            [0, 0, 0],
            [128, 128, 128],
            [209, 184, 168],
            [28, 27, 31],
        ] {
            let back = hsv_to_srgb(srgb_to_hsv(srgb));
            assert_eq!(back, srgb, "HSV 往返应还原 {srgb:?}，实得 {back:?}");
        }
    }

    #[test]
    fn hsv_conversion_matches_known_values() {
        assert_eq!(srgb_to_hsv([255, 0, 0]), [0.0, 1.0, 1.0]);
        let hsv = srgb_to_hsv([0, 128, 255]);
        assert!((hsv[0] - 209.88).abs() < 0.05, "hue {}", hsv[0]);
        assert!((hsv[1] - 1.0).abs() < 1e-6);
        assert_eq!(hsv_to_srgb([120.0, 1.0, 1.0]), [0, 255, 0]);
        assert_eq!(hsv_to_srgb([240.0, 1.0, 1.0]), [0, 0, 255]);
        assert_eq!(hsv_to_srgb([0.0, 0.0, 0.5]), [128, 128, 128]);
    }
}
