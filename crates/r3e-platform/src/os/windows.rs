//! Windows 适配：外壳命令（`cmd /c start`、`explorer`）、子进程脱离控制台。

use std::path::Path;
use std::process::Command;

use winit::event_loop::EventLoop;

/// 用默认程序打开文件。路径会拼进 `cmd` 命令行，因此只适合「用户自己选的本地路径」。
pub fn open_with_system(path: &Path) -> Result<(), String> {
    Command::new("cmd")
        .arg("/c")
        .arg("start")
        .arg("")
        .arg(path)
        .spawn()
        .map_err(|error| format!("调用系统打开 {} 失败：{error}", path.display()))?;
    Ok(())
}

/// 用资源管理器打开目录（不存在就先建）。
///
/// 与 [`open_with_system`] 分开：目录走 `explorer.exe` 直连，不经 shell。`cmd /c start`
/// 把路径拼进命令行，目录不存在或被策略拦截时错误只落在弹出的控制台里，UI 侧只拿到
/// spawn 成功，用户看到的就是「什么也没发生」。`explorer` 无论成败都返回退出码 1，
/// 所以这里只看 spawn，失败再退回 shell 那条。
pub fn open_directory(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path)
        .map_err(|error| format!("创建目录 {} 失败：{error}", path.display()))?;
    match Command::new("explorer").arg(path).spawn() {
        Ok(_) => Ok(()),
        Err(error) => open_with_system(path)
            .map_err(|fallback| format!("打开目录 {} 失败：{error}；{fallback}", path.display())),
    }
}

/// 让子进程脱离父控制台（`DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`），
/// 启动器退出后引擎窗口仍继续运行。
pub fn detach_process(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0000_0008 | 0x0000_0200);
}

/// 桌面事件循环：winit 的默认构造即可。
pub fn create_event_loop() -> Result<EventLoop<()>, String> {
    EventLoop::new().map_err(|e| format!("创建事件循环失败: {e}"))
}
