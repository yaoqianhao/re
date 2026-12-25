//! 兜底平台（Web / 未知目标）：不支持的能力一律显式失败，不静默降级。
//!
//! 静默降级会把「平台没实现」伪装成「功能正常但没反应」，排查成本远高于一条明确的
//! 错误。真有平台要接进来时，按 `os/mod.rs` 的说明新增一个文件即可。

use std::path::Path;
use std::process::Command;

use winit::event_loop::EventLoop;

/// 该平台没有实现「用系统程序打开文件」。
pub fn open_with_system(path: &Path) -> Result<(), String> {
    Err(format!(
        "当前平台（{}）未实现「打开文件」（{}）",
        crate::Platform::current().name(),
        path.display()
    ))
}

/// 该平台没有实现「打开目录」。
pub fn open_directory(path: &Path) -> Result<(), String> {
    Err(format!(
        "当前平台（{}）未实现「打开目录」（{}）",
        crate::Platform::current().name(),
        path.display()
    ))
}

/// 该平台没有「脱离父控制台」的语义，空实现（不改变启动行为）。
pub fn detach_process(_command: &mut Command) {}

/// 该平台还没有事件循环实现：显式失败，而不是让 `winit` 在运行时给出更含糊的错误。
pub fn create_event_loop() -> Result<EventLoop<()>, String> {
    Err(format!(
        "当前平台（{}）未实现事件循环：请在 crates/r3e-platform/src/os/ 下新增实现",
        crate::Platform::current().name()
    ))
}
