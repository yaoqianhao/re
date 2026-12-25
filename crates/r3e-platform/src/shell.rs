//! 外壳命令：把「用系统程序打开文件 / 目录」和「子进程脱离父控制台」收成一组签名。
//!
//! 上层（启动器）只管说「打开这个」，具体是 `cmd /c start`、`explorer`、`open` 还是
//! `xdg-open` 由 [`crate::os`] 选出的平台模块决定。Android / iOS 显式返回「未支持」，
//! 因为移动平台上「打开文件」是另一套模型（Intent / UIActivityViewController）。
//!
//! [`detach_process`] 同理：只有 Windows 需要 `DETACHED_PROCESS` 这类创建标志，
//! 其它平台是空实现 —— 调用方因此不必按平台分叉。

pub use crate::os::{detach_process, open_directory, open_with_system};
