//! 各平台中文系统字体候选表（[`crate::text::system_font_candidates`] 的真源）。
//!
//! 从 `text.rs` 拆出来只为让它不再贴着 800 行门禁：这张表纯数据，改它的人只想改
//! 「先试哪个字体」，不该在那份 1100 行的排版实现里翻。
//!
//! # 平台差异
//! - 桌面：Windows 雅黑 / 黑体 / 等线，macOS 苹方，Linux 文泉驿与 Noto CJK。
//! - Android：包内字体（`assets/fonts/*`）由入口层转成 `--font` 注入，优先级更高；
//!   这里的系统路径只兜底。**不要**把 `/system/fonts/NotoSansCJK-Regular.ttc` 排前面：
//!   那个字体是 CFF 轮廓，fontdue 栅格化不出位图（实测 0 字形），列大文件也画不出来。
//!   所以 Android 只列 TrueType 的拉丁兜底，中日韩字形交给 APK 里的资产字体。

use std::path::PathBuf;

/// 按「好看程度」排序的候选路径（不保证存在，调用方逐个 `exists()` 试）。
pub(crate) fn candidates() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "android")]
    for path in [
        "/system/fonts/DroidSans.ttf",
        "/system/fonts/Roboto-Regular.ttf",
    ] {
        out.push(PathBuf::from(path));
    }
    for path in [
        "C:/Windows/Fonts/msyh.ttc",
        "C:/Windows/Fonts/msyh.ttf",
        "C:/Windows/Fonts/msyhbd.ttc",
        "C:/Windows/Fonts/simhei.ttf",
        "C:/Windows/Fonts/msyhl.ttc",
        "C:/Windows/Fonts/Deng.ttf",
        "C:/Windows/Fonts/simsun.ttc",
        "C:/Windows/Fonts/segoeui.ttf",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    ] {
        out.push(PathBuf::from(path));
    }
    out
}
