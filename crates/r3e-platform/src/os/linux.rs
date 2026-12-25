//! Linux 适配：`xdg-open` 拉起默认程序，事件循环走 winit 默认构造。

use std::path::Path;
use std::process::Command;

use winit::event_loop::EventLoop;

/// 用默认程序打开文件（`xdg-open <path>`）。
pub fn open_with_system(path: &Path) -> Result<(), String> {
    Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map_err(|error| format!("调用 xdg-open 打开 {} 失败：{error}", path.display()))?;
    Ok(())
}

/// 用文件管理器打开目录（不存在就先建）。
pub fn open_directory(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path)
        .map_err(|error| format!("创建目录 {} 失败：{error}", path.display()))?;
    open_with_system(path)
}

/// Linux 没有「脱离父控制台」这一步（是否需要 setsid 由调用方的服务管理决定），空实现。
pub fn detach_process(_command: &mut Command) {}

/// 桌面事件循环：winit 的默认构造即可。
pub fn create_event_loop() -> Result<EventLoop<()>, String> {
    EventLoop::new().map_err(|e| format!("创建事件循环失败: {e}"))
}
