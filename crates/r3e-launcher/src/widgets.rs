//! 界面小工具：中文字体、图片解码、带标签的数值框。
//!
//! 从 `ui.rs` 拆出来的理由很实际：`ui.rs` 已经贴着单文件 800 行的门禁，P3 再加
//! 控件就会越线；而这几个函数与启动器状态无关，是纯粹的输入输出。

use std::fs;
use std::path::Path;

use eframe::egui::{self, ColorImage, Context, FontData, FontDefinitions, FontFamily};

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
