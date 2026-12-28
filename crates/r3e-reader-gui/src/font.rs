//! 系统 CJK 字体装载（与启动器 `widgets.rs` 同思路，附 Linux/macOS 常见回退字体）。

use std::fs;

use eframe::egui::{Context, FontData, FontDefinitions, FontFamily};

pub fn install_chinese_font(context: &Context) {
    let candidates = [
        ("microsoft_yahei", r"C:\Windows\Fonts\msyh.ttc"),
        ("simhei", r"C:\Windows\Fonts\simhei.ttf"),
        ("segoe_ui", r"C:\Windows\Fonts\segoeui.ttf"),
        ("pingfang", "/System/Library/Fonts/PingFang.ttc"),
        (
            "noto_cjk",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        ),
        (
            "noto_cjk2",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        ),
        ("wqy", "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc"),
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
        definitions
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push(name.to_owned());
        context.set_fonts(definitions);
        break;
    }
}
