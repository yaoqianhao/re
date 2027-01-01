//! 显示 / 用户设置：窗口分辨率请求与跨场景保留的设置会话表。
//!
//! 分辨率只登记「请求」：真正改窗口由宿主（runtime）在帧首取走并调用 winit，
//! 与 `scene_switch` 同一条「脚本申请、宿主落地」的路子；headless / 预览流没有窗口时
//! 请求被静默丢弃，脚本不受影响。
//!
//! 设置表是脚本侧的键值会话（`settings_set` / `settings_get`），存活在 `ScriptHost`
//! 上：场景切换重建脚本、热重载重跑脚本都不会丢，流程脚本据此在进入游戏场景时
//! 重新应用用户选过的后处理选项。

use super::*;

/// 注册窗口分辨率与设置会话的脚本函数。
pub(super) fn register(engine: &mut Engine, ctx: &ScriptContext) {
    // 请求把窗口客户区改为 w×h 物理像素（下一帧由宿主执行）。
    // 越界尺寸直接拒绝并打印说明，避免把窗口设成 0×0 或超出显卡上限。
    let c = ctx.clone();
    engine.register_fn("window_set_size", move |w: i64, h: i64| -> bool {
        if !(320..=7680).contains(&w) || !(200..=4320).contains(&h) {
            println!("[script] window_set_size: 尺寸 {w}x{h} 超出允许范围（320x200 ~ 7680x4320）");
            return false;
        }
        *c.window_req.borrow_mut() = Some((w as u32, h as u32));
        true
    });

    // 写一条设置（字符串键值）；同名覆盖。
    let c = ctx.clone();
    engine.register_fn("settings_set", move |key: &str, value: &str| {
        c.settings
            .borrow_mut()
            .insert(key.to_string(), value.to_string());
    });

    // 读一条设置；没写过时返回 default。
    let c = ctx.clone();
    engine.register_fn("settings_get", move |key: &str, default: &str| -> String {
        c.settings
            .borrow()
            .get(key)
            .cloned()
            .unwrap_or_else(|| default.to_string())
    });
}
