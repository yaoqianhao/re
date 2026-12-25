//! iOS 适配：**占位实现**。函数签名与其它平台一致，行为一律显式返回「未支持」。
//!
//! # 为什么先占位
//! 把 iOS 列进 [`Platform`](crate::Platform) 但不给半成品实现，理由与图形家族一致：
//! 避免出现「枚举里有、跑起来没有」的假选项。这里保留文件的目的只有一个 ——
//! 让「新增平台」的落点唯一且明确，不必等真做的时候才发现要改哪些地方。
//!
//! # 接入 iOS 需要补的缺口（按最小可行顺序）
//! 1. **入口**：iOS 没有 `android_main`，需要在 `main` 里建 `UIApplicationMain`
//!    （`objc2` / `objc2-ui-kit`），再把 `winit` 的 `EventLoop` 建在那个线程上；
//!    `winit` 的 iOS 后端要求窗口在 `EventLoop` 之后创建，且必须在主线程。
//! 2. **资产根**：iOS 应用是 `.app` 包，`NSBundle.mainBundle.resourcePath` 就是只读资源根，
//!    不需要像 Android 那样解压一份 —— `crate::android::enter_project_root` 那一步可省。
//! 3. **事件循环**：`create_event_loop` 改为经 `objc2` 拿 `UIApplication` 后构造。
//! 4. **外壳命令**：iOS 沙箱禁止拉起外部进程，`open_with_system` / `open_directory`
//!    应保持现在的「显式失败」，真要分享走 `UIActivityViewController`。
//! 5. **手柄**：`GCController` 回调，形态与 Android 的 `InputDevice` 桥相同
//!    （本层给 `gamepad::snapshot` 加一份 iOS 实现即可）。

use std::path::Path;
use std::process::Command;

use winit::event_loop::EventLoop;

/// iOS 沙箱禁止拉起外部进程。
pub fn open_with_system(path: &Path) -> Result<(), String> {
    Err(format!(
        "iOS 不支持拉起外部程序打开文件（{}）：需接入 UIActivityViewController",
        path.display()
    ))
}

/// 同 [`open_with_system`]：iOS 没有可打开的文件管理器。
pub fn open_directory(path: &Path) -> Result<(), String> {
    Err(format!(
        "iOS 不支持打开目录（{}）：沙箱内没有文件管理器",
        path.display()
    ))
}

/// iOS 进程由系统托管，空实现。
pub fn detach_process(_command: &mut Command) {}

/// iOS 入口尚未接入：见本文件头部「接入 iOS 需要补的缺口」第 1、3 条。
pub fn create_event_loop() -> Result<EventLoop<()>, String> {
    Err("iOS 入口尚未接入：需要 UIApplicationMain + winit iOS 后端的 EventLoop".to_string())
}
