//! 库入口：桌面 bin 之外，额外提供 Android 的 `android_main` 入口符号。
//!
//! 桌面与手机共用的是**同一条** `r3e_runtime::run`：本文件只做「平台符号 → 运行时」
//! 的转接，不写任何业务逻辑（薄壳约束由 `xtask` 的 dep-check 守着）。
//!
//! `android_main` 是 Android 的 OS ABI 符号，只能由最终产物 crate 导出；平台细节
//! （项目根、切 cwd、包内字体、事件循环句柄交接）全在 `r3e_platform::android`，所以
//! 本文件保留的这一行 `#[cfg(target_os = "android")]` 是全仓唯一的入口符号例外，由
//! `crates/r3e-platform/tests/platform_cfg_guard.rs` 看守。

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: r3e_platform::android::AndroidApp) {
    // 与桌面 `main.rs` 同源的日志初始化：平台层入口驱动在准备项目根时就会打日志。
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();
    // `run_entry` 负责取项目根、切 cwd、扫包内字体、交接事件循环句柄，再回调运行时启动。
    r3e_platform::android::run_entry(app, r3e_runtime::mobile::launch);
}
