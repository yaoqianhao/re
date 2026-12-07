//! 质量截图采集期间的窗口事件有效性判定（纯函数）。
//!
//! 从 `app.rs::window_event` 抽出，便于单元测试锁定
//! `R3E_QUALITY_UNATTENDED` 的放行边界：无人值守只放宽「焦点」与「输入噪声」
//! 两类校验；关闭、缩放、尺寸变化、显式输入仍必须失败。
//!
//! 之所以先映射到 [`CaptureEventClass`] 再判定，而不是直接接收 `winit::event::WindowEvent`：
//! `KeyEvent::platform_specific` 是 `pub(crate)`，外部测试无法构造完整键盘事件。
//! 分类层与 winit 事件一一对应，判定层只吃枚举，规则可被逐条单测。

/// 与 `window_event` 关心的 winit 窗口事件一一对应的分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureEventClass {
    Close,
    FocusLost,
    ScaleChanged,
    Resized { width: u32, height: u32 },
    Keyboard,
    MouseButton,
    MouseWheel,
    CursorMoved,
    Other,
}

/// 采集有效性判定：返回 Some(原因) 表示本次采集应失败。
///
/// `unattended` 为 `R3E_QUALITY_UNATTENDED` 是否置位。
/// `expected_size` 为命令行请求的窗口尺寸 `(width, height)`。
pub(crate) fn capture_invalid_reason(
    class: CaptureEventClass,
    unattended: bool,
    expected_size: Option<(u32, u32)>,
) -> Option<&'static str> {
    match class {
        CaptureEventClass::Close => Some("window closed"),
        CaptureEventClass::FocusLost if !unattended => Some("window lost focus"),
        CaptureEventClass::ScaleChanged => Some("window scale changed"),
        CaptureEventClass::Resized { width, height } if Some((width, height)) != expected_size => {
            Some("window size changed")
        }
        CaptureEventClass::Keyboard if !unattended => Some("keyboard input received"),
        CaptureEventClass::MouseButton if !unattended => Some("mouse input received"),
        CaptureEventClass::MouseWheel if !unattended => Some("mouse wheel input received"),
        CaptureEventClass::CursorMoved if !unattended => Some("cursor moved"),
        _ => None,
    }
}

/// `RedrawRequested` 阶段的焦点有效性：无人值守时跳过 has_focus 校验。
pub(crate) fn capture_focus_valid(focused: bool, unattended: bool) -> bool {
    unattended || focused
}
