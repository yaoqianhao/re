//! `R3E_QUALITY_UNATTENDED` 放行边界测试。
//!
//! 规则本体从 `app.rs::window_event` 抽到 `quality_capture_guard`，
//! 测试逐条锁定：无人值守只放宽焦点与输入噪声，结构性错误一律失败。

use super::quality_capture_guard::{
    capture_focus_valid, capture_invalid_reason, CaptureEventClass,
};

const EXPECTED: Option<(u32, u32)> = Some((1000, 600));

#[test]
fn attended_mode_rejects_focus_and_every_input_class() {
    let cases = [
        (CaptureEventClass::FocusLost, "window lost focus"),
        (CaptureEventClass::Keyboard, "keyboard input received"),
        (CaptureEventClass::MouseButton, "mouse input received"),
        (CaptureEventClass::MouseWheel, "mouse wheel input received"),
        (CaptureEventClass::CursorMoved, "cursor moved"),
    ];
    for (class, reason) in cases {
        assert_eq!(
            capture_invalid_reason(class, false, EXPECTED),
            Some(reason),
            "有人值守下 {class:?} 必须失败并给出原提示文案"
        );
    }
}

#[test]
fn unattended_relaxes_only_focus_and_input_noise() {
    let relaxed = [
        CaptureEventClass::FocusLost,
        CaptureEventClass::Keyboard,
        CaptureEventClass::MouseButton,
        CaptureEventClass::MouseWheel,
        CaptureEventClass::CursorMoved,
    ];
    for class in relaxed {
        assert_eq!(
            capture_invalid_reason(class, true, EXPECTED),
            None,
            "无人值守下 {class:?} 应放行，避免自动化噪声打断截图"
        );
    }
}

#[test]
fn unattended_still_rejects_structural_events() {
    let cases = [
        (CaptureEventClass::Close, "window closed"),
        (CaptureEventClass::ScaleChanged, "window scale changed"),
        (
            CaptureEventClass::Resized {
                width: 800,
                height: 600,
            },
            "window size changed",
        ),
    ];
    for (class, reason) in cases {
        assert_eq!(
            capture_invalid_reason(class, true, EXPECTED),
            Some(reason),
            "无人值守下 {class:?} 仍是真错误，不得被开关掩盖"
        );
        assert_eq!(
            capture_invalid_reason(class, false, EXPECTED),
            Some(reason),
            "有人值守下 {class:?} 同样必须失败"
        );
    }
}

#[test]
fn resize_matching_requested_size_is_always_valid() {
    let matching = CaptureEventClass::Resized {
        width: 1000,
        height: 600,
    };
    for unattended in [false, true] {
        assert_eq!(capture_invalid_reason(matching, unattended, EXPECTED), None);
    }
}

#[test]
fn unrelated_events_never_fail_capture() {
    for unattended in [false, true] {
        assert_eq!(
            capture_invalid_reason(CaptureEventClass::Other, unattended, EXPECTED),
            None,
            "RedrawRequested 等无关事件不应触发采集失败"
        );
        assert_eq!(
            capture_invalid_reason(CaptureEventClass::FocusLost, unattended, None),
            if unattended {
                None
            } else {
                Some("window lost focus")
            },
            "没有期望尺寸时焦点规则仍独立生效"
        );
    }
}

#[test]
fn redraw_focus_check_follows_the_same_switch() {
    assert!(capture_focus_valid(true, false), "有人值守且有焦点：通过");
    assert!(!capture_focus_valid(false, false), "有人值守且失焦：失败");
    assert!(capture_focus_valid(true, true), "无人值守且有焦点：通过");
    assert!(capture_focus_valid(false, true), "无人值守且失焦：放行");
}
