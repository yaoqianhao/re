//! 系统 CJK 字体装载：候选路径直接取内核真源 `r3e_core::text::system_font_candidates()`，
//! 不再在工具壳里维护第三份字体路径表。

use std::fs;

use eframe::egui::{Context, FontData, FontDefinitions, FontFamily};

/// 给 egui 上下文装上第一份可用的系统中文字体（幂等：重复调用无副作用）。
pub fn install_chinese_font(context: &Context) {
    for (index, path) in r3e_core::text::system_font_candidates()
        .into_iter()
        .enumerate()
    {
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let name = format!("cjk_{index}");
        let mut definitions = FontDefinitions::default();
        definitions
            .font_data
            .insert(name.to_owned(), FontData::from_owned(bytes).into());
        definitions
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, name.to_owned());
        definitions
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push(name.to_owned());
        context.set_fonts(definitions);
        break;
    }
}
