//! 界面小工具：中文字体、图片解码、带标签的数值框。
//!
//! 从 `ui.rs` 拆出来的理由很实际：`ui.rs` 已经贴着单文件 800 行的门禁，P3 再加
//! 控件就会越线；而这几个函数与启动器状态无关，是纯粹的输入输出。

use std::fs;
use std::path::Path;

use eframe::egui::{
    self, Color32, ColorImage, Context, FontData, FontDefinitions, FontFamily, Pos2, Rect, Sense,
    TextureHandle,
};

/// 微软雅黑优先；失败时按需求退回 Segoe UI，再交给 egui 默认字体。
pub fn install_chinese_font(context: &Context) {
    let candidates = [
        ("microsoft_yahei", r"C:\Windows\Fonts\msyh.ttc"),
        ("segoe_ui", r"C:\Windows\Fonts\segoeui.ttf"),
    ];
    for (name, path) in candidates {
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        let mut definitions = FontDefinitions::default();
        definitions
            .font_data
            .insert(name.to_owned(), FontData::from_owned(bytes).into());
        definitions
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, name.to_owned());
        context.set_fonts(definitions);
        break;
    }
}

pub fn drag_value(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(value).speed(0.01).range(range));
    });
}

pub fn load_color_image(path: &Path) -> Result<ColorImage, String> {
    let image = image::open(path)
        .map_err(|error| format!("读取图片 {} 失败：{error}", path.display()))?
        .to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, image.as_raw()))
}

/// 分辨率预设下拉 + 宽高数值框（改宽高即视为自定义）。
///
/// 从 `ui.rs` 搬到这里：`ui.rs` 一度贴到 800 行门禁，而这段与启动器状态无关。
pub fn show_size_controls(
    ui: &mut egui::Ui,
    preset: &mut crate::profile::SizePreset,
    width: &mut u32,
    height: &mut u32,
) {
    use crate::profile::{SizePreset, MAX_PIXEL_SIDE};
    egui::ComboBox::from_label("分辨率")
        .selected_text(preset.label())
        .show_ui(ui, |ui| {
            for preset_option in SizePreset::ALL {
                ui.selectable_value(preset, preset_option, preset_option.label());
            }
        });
    if let Some((preset_width, preset_height)) = preset.resolution() {
        *width = preset_width;
        *height = preset_height;
    }
    ui.horizontal(|ui| {
        ui.label("宽");
        if ui
            .add(egui::DragValue::new(width).range(1..=MAX_PIXEL_SIDE))
            .changed()
        {
            *preset = SizePreset::Custom;
        }
        ui.label("高");
        if ui
            .add(egui::DragValue::new(height).range(1..=MAX_PIXEL_SIDE))
            .changed()
        {
            *preset = SizePreset::Custom;
        }
    });
    // 竖屏预设直接说清楚用途，免得被当成「横屏填错了」。
    if preset.is_portrait() {
        ui.colored_label(Color32::LIGHT_BLUE, "竖屏比例：适合手机 / 平板竖持出图");
    }
    // 4K 起显存与单帧耗时陡增（8K 一帧 3300 万像素、约 130 MB RGBA），
    // 提前说清楚比让用户等一次超时好。
    if u64::from(*width) * u64::from(*height) >= 3840 * 2160 {
        let megapixels = u64::from(*width) * u64::from(*height) / 1_000_000;
        ui.colored_label(
            Color32::LIGHT_YELLOW,
            format!("{megapixels} MP：显存与单帧耗时显著上升，预览帧率会明显下降"),
        );
    }
}

/// 在中间栏按可用宽度等比画一张纹理（没有纹理时给一句灰字提示）。
///
/// 从 `ui.rs` 搬到这里的理由同样是行数：它是纯绘制，不带任何启动器状态。
pub fn show_png_preview(
    ui: &mut egui::Ui,
    height: f32,
    texture: Option<&TextureHandle>,
    message: &str,
) {
    let size = egui::vec2(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, 4.0, Color32::from_gray(20));
    if let Some(texture) = texture {
        let texture_size = texture.resolution_vec2();
        let scale = (rect.width() / texture_size.x)
            .min(rect.height() / texture_size.y)
            .max(0.0001);
        let image_rect = Rect::from_center_size(rect.center(), texture_size * scale);
        ui.painter().image(
            texture.id(),
            image_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        return;
    }
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        message,
        egui::FontId::proportional(16.0),
        Color32::GRAY,
    );
}
