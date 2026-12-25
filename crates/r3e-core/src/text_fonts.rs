//! 各平台中文系统字体候选表（[`crate::text::system_font_candidates`] 的真源）。
//!
//! 从 `text.rs` 拆出来只为让它不再贴着 800 行门禁：这张表纯数据，改它的人只想改
//! 「先试哪个字体」，不该在那份 1100 行的排版实现里翻。
//!
//! # 一张表覆盖所有平台，不做 `cfg` 分叉
//! 候选路径**不保证存在**：调用方 `FontSet::load_system_default` 逐个 `exists()` 试，
//! 桌面机器上 `/system/fonts/*` 不存在、手机 / 平板上 `C:/Windows/...` 不存在，都会被
//! 自然跳过。平台差异交给 `exists()` 判定，本表不写 `cfg(target_os)` —— 平台 cfg 全仓
//! 只允许出现在 `r3e-platform`（`r3e-app` 的 `android_main` 入口符号是唯一例外）。
//!
//! # 顺序
//! - Android 的系统 TrueType 兜底：`DroidSans.ttf` / `Roboto-Regular.ttf`。包内字体
//!   （`assets/fonts/*`）由入口层转成 `--font` 注入，优先级更高；这里的系统路径只兜底。
//!   **不要**把 `/system/fonts/NotoSansCJK-Regular.ttc` 排前面：那个字体是 CFF 轮廓，
//!   fontdue 栅格化不出位图（实测 0 字形），列大文件也画不出来。中日韩字形交给包内资产字体。
//! - 桌面：Windows 雅黑 / 黑体 / 等线，macOS 苹方，Linux 文泉驿与 Noto CJK。

use std::path::PathBuf;

/// 按「好看程度」排序的候选路径（不保证存在，调用方逐个 `exists()` 试）。
pub(crate) fn candidates() -> Vec<PathBuf> {
    [
        // Android 系统字体（TrueType；避开 CFF 轮廓的 Noto CJK）
        "/system/fonts/DroidSans.ttf",
        "/system/fonts/Roboto-Regular.ttf",
        // Windows
        "C:/Windows/Fonts/msyh.ttc",
        "C:/Windows/Fonts/msyh.ttf",
        "C:/Windows/Fonts/msyhbd.ttc",
        "C:/Windows/Fonts/simhei.ttf",
        "C:/Windows/Fonts/msyhl.ttc",
        "C:/Windows/Fonts/Deng.ttf",
        "C:/Windows/Fonts/simsun.ttc",
        "C:/Windows/Fonts/segoeui.ttf",
        // macOS
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        // Linux
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect()
}
