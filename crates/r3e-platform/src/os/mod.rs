//! 按编译目标选择实现。**全仓的平台 cfg 只应出现在本文件与各平台文件里。**
//!
//! 每个平台模块都必须提供同一组函数：
//! `open_with_system` / `open_directory` / `detach_process` / `create_event_loop`
//! （Android 另有一组入口相关函数，见 [`android`]）。少一个就编译失败，
//! 因此「新增平台」不可能只改一半。

#[cfg(target_os = "android")]
pub mod android;
#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(
    target_os = "android",
    target_os = "ios",
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
)))]
mod other;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "android")]
use android as imp;
#[cfg(target_os = "ios")]
use ios as imp;
#[cfg(target_os = "linux")]
use linux as imp;
#[cfg(target_os = "macos")]
use macos as imp;
#[cfg(not(any(
    target_os = "android",
    target_os = "ios",
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
)))]
use other as imp;
#[cfg(target_os = "windows")]
use windows as imp;

pub use imp::{create_event_loop, detach_process, open_directory, open_with_system};

#[cfg(target_os = "android")]
pub use android::gamepad;

/// 非 Android 平台的原生手柄通道：不存在。
///
/// 桌面的手柄由 `gilrs` 直接读（见 `r3e_runtime::app_input::poll_gamepad`），
/// 不经过本层。这里保留同名函数是为了让上层不必按平台分叉：
/// `snapshot()` 恒 `None` 就等于「本平台没有原生手柄事件」。
#[cfg(not(target_os = "android"))]
pub mod gamepad {
    use r3e_core::input::{PAD_AXIS_COUNT, PAD_BUTTON_COUNT};

    /// 本平台没有原生手柄桥，恒返回 `None`。
    pub fn snapshot() -> Option<(String, [bool; PAD_BUTTON_COUNT], [f32; PAD_AXIS_COUNT])> {
        None
    }
}

/// 当前平台是否由本层提供原生手柄事件（Android 经 JNI，桌面走 gilrs）。
///
/// 运行时据此决定「还要不要初始化 gilrs」——gilrs 没有 Android 后端，
/// 在 Android 上 `Gilrs::new()` 必然失败，那条 warn 会误导人以为手柄不可用。
pub const fn has_native_gamepad() -> bool {
    cfg!(target_os = "android")
}
