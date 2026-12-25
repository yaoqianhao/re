//! 库入口：桌面 bin 之外，额外提供 Android 的 `android_main`。
//!
//! 桌面与手机共用的是**同一条** `r3e_runtime::run`：本文件只做「平台符号 → 运行时」
//! 的转接，不写任何业务逻辑（薄壳约束由 `xtask` 的 dep-check 守着）。
//!
//! Android 侧的资源根不是 `cwd`：Java 层在 `onCreate` 里把 APK 内 `assets/` 解压到
//! `filesDir/r3e`，再通过静态方法 `projectRoot()` 回传路径（见 `android/` 工程）。

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: r3e_runtime::mobile::AndroidApp) {
    r3e_runtime::mobile::android_main(app);
}
