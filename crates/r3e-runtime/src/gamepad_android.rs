//! Android 手柄桥接：gilrs 没有 Android 后端，手柄输入改由 Java 侧 `InputDevice` 事件提供。
//!
//! # 为什么 gilrs 在 Android 上初始化失败
//! gilrs 只实现了 Windows / Linux / macOS（及 web）后端，`Gilrs::new()` 在 Android 上
//! 直接返回错误，于是手柄被标记为断开。这不是本引擎的 bug，而是上游库的平台覆盖缺口。
//! Android 的手柄事件由系统派发到 Activity：摇杆是 `MotionEvent` 的 `AXIS_*`，
//! 按钮是 `KeyEvent` 的 `KEYCODE_BUTTON_*`，因此正确接法是在 Java 侧拦截、经 JNI 转发。
//!
//! # 数据流
//! `MainActivity.dispatchKeyEvent / dispatchGenericMotionEvent`（Java）
//! → `nativeGamepadButton / nativeGamepadAxis / nativeGamepadConnected`（JNI）
//! → 本模块的全局快照 → [`poll_gamepad`](crate::EngineApp) 每帧读成与 gilrs 同构的
//! `(name, pressed, axes)` 三元组，下游的边沿与暂停/重载触发逻辑完全复用。
//!
//! 映射是纯函数（`map_button` / `map_axis`），不依赖 JNI，桌面即可单测。

use r3e_core::input::{PAD_AXIS_COUNT, PAD_BUTTON_COUNT};
use std::sync::Mutex;

/// 手柄快照：JNI 回调写入、`poll_gamepad` 读取。`None` 表示尚未收到任何手柄事件。
#[derive(Clone)]
struct Snapshot {
    name: String,
    pressed: [bool; PAD_BUTTON_COUNT],
    axes: [f32; PAD_AXIS_COUNT],
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            name: "Android Gamepad".to_string(),
            pressed: [false; PAD_BUTTON_COUNT],
            axes: [0.0; PAD_AXIS_COUNT],
        }
    }
}

static PAD: Mutex<Option<Snapshot>> = Mutex::new(None);

/// Android `KeyEvent` 键码 → 引擎按钮索引（与 `app::PAD_BUTTON_MAP` 的下标一致）。
///
/// 键码是 AOSP 的公开常量（`KEYCODE_BUTTON_A=96` 等），多年来保持稳定。
pub(crate) fn map_button(keycode: i32) -> Option<usize> {
    Some(match keycode {
        96 => 0,   // BUTTON_A → South
        97 => 1,   // BUTTON_B → East
        99 => 2,   // BUTTON_X → West
        100 => 3,  // BUTTON_Y → North
        102 => 4,  // BUTTON_L1 → LeftTrigger
        103 => 5,  // BUTTON_R1 → RightTrigger
        109 => 6,  // BUTTON_SELECT → Select
        108 => 7,  // BUTTON_START → Start
        110 => 8,  // BUTTON_MODE → Mode
        106 => 9,  // BUTTON_THUMBL → LeftThumb
        107 => 10, // BUTTON_THUMBR → RightThumb
        19 => 11,  // DPAD_UP
        20 => 12,  // DPAD_DOWN
        21 => 13,  // DPAD_LEFT
        22 => 14,  // DPAD_RIGHT
        _ => return None,
    })
}

/// Android `MotionEvent` 轴码 →（引擎轴索引, 归一化值）。
///
/// Android 的 Y 轴向上为负，与 gilrs（向上为正）相反，因此两个 Y 轴都取反，
/// 保证「摇杆上推 = 前进」在手柄与触屏上方向一致。
pub(crate) fn map_axis(axis: i32, value: f32) -> Option<(usize, f32)> {
    Some(match axis {
        0 => (0, value),   // AXIS_X → LeftStickX
        1 => (1, -value),  // AXIS_Y → LeftStickY（取反）
        11 => (2, value),  // AXIS_Z → RightStickX
        14 => (3, -value), // AXIS_RZ → RightStickY（取反）
        17 => (4, value),  // AXIS_LTRIGGER → LeftZ
        18 => (5, value),  // AXIS_RTRIGGER → RightZ
        _ => return None,
    })
}

/// 写按钮状态（未知键码忽略）。
pub(crate) fn set_button(keycode: i32, down: bool) {
    let Some(idx) = map_button(keycode) else {
        return;
    };
    if let Ok(mut guard) = PAD.lock() {
        let snap = guard.get_or_insert_with(Snapshot::default);
        snap.pressed[idx] = down;
    }
}

/// 写轴值（未知轴码忽略）。
pub(crate) fn set_axis(axis: i32, value: f32) {
    let Some((idx, v)) = map_axis(axis, value) else {
        return;
    };
    if let Ok(mut guard) = PAD.lock() {
        let snap = guard.get_or_insert_with(Snapshot::default);
        snap.axes[idx] = v;
    }
}

/// 标记手柄连接 / 断开并记录设备名。
pub(crate) fn set_connected(connected: bool, name: &str) {
    if let Ok(mut guard) = PAD.lock() {
        if connected {
            let snap = guard.get_or_insert_with(Snapshot::default);
            if !name.is_empty() {
                snap.name = name.to_string();
            }
        } else {
            *guard = None;
        }
    }
}

/// 读当前快照；没有任何手柄事件时返回 `None`（等价于「手柄断开」）。
pub(crate) fn snapshot() -> Option<(String, [bool; PAD_BUTTON_COUNT], [f32; PAD_AXIS_COUNT])> {
    PAD.lock()
        .ok()?
        .as_ref()
        .map(|s| (s.name.clone(), s.pressed, s.axes))
}

#[cfg(target_os = "android")]
mod jni_bridge {
    //! JNI 壳：只做参数搬运，映射与状态都在外层（可桌面单测）。
    use jni::objects::{JClass, JString};
    use jni::sys::{jboolean, jfloat, jint};
    use jni::JNIEnv;

    #[no_mangle]
    pub extern "system" fn Java_com_r3e_app_MainActivity_nativeGamepadButton(
        _env: JNIEnv,
        _class: JClass,
        keycode: jint,
        down: jboolean,
    ) {
        super::set_button(keycode, down != 0);
    }

    #[no_mangle]
    pub extern "system" fn Java_com_r3e_app_MainActivity_nativeGamepadAxis(
        _env: JNIEnv,
        _class: JClass,
        axis: jint,
        value: jfloat,
    ) {
        super::set_axis(axis, value);
    }

    #[no_mangle]
    pub extern "system" fn Java_com_r3e_app_MainActivity_nativeGamepadConnected(
        mut env: JNIEnv,
        _class: JClass,
        connected: jboolean,
        name: JString,
    ) {
        let name = if connected != 0 {
            env.get_string(&name)
                .ok()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            String::new()
        };
        super::set_connected(connected != 0, &name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_map_covers_face_shoulders_and_dpad() {
        assert_eq!(map_button(96), Some(0)); // A → South
        assert_eq!(map_button(97), Some(1)); // B → East
        assert_eq!(map_button(99), Some(2)); // X → West
        assert_eq!(map_button(100), Some(3)); // Y → North
        assert_eq!(map_button(108), Some(7)); // START
        assert_eq!(map_button(109), Some(6)); // SELECT
        assert_eq!(map_button(19), Some(11)); // DPAD_UP
        assert_eq!(map_button(22), Some(14)); // DPAD_RIGHT
                                              // 非手柄键码（如音量键 24）不该映射。
        assert_eq!(map_button(24), None);
        assert_eq!(map_button(0), None);
    }

    #[test]
    fn axis_map_inverts_y_to_match_gilrs() {
        // 左摇杆上推：Android AXIS_Y = -1，引擎 LeftStickY 应为 +1（前进）。
        assert_eq!(map_axis(1, -1.0), Some((1, 1.0)));
        assert_eq!(map_axis(0, 0.5), Some((0, 0.5)));
        // 右摇杆 Y 同样取反。
        assert_eq!(map_axis(14, 1.0), Some((3, -1.0)));
        // 扳机不取反。
        assert_eq!(map_axis(17, 0.8), Some((4, 0.8)));
        // 未知轴（如 AXIS_HAT_X）忽略。
        assert_eq!(map_axis(99, 1.0), None);
    }

    #[test]
    fn snapshot_roundtrip_through_setters() {
        set_connected(true, "TestPad");
        set_button(96, true); // A
        set_axis(0, 0.75); // LeftStickX
        let (name, pressed, axes) = snapshot().expect("已连接应有快照");
        assert_eq!(name, "TestPad");
        assert!(pressed[0]);
        assert!(!pressed[1]);
        assert!((axes[0] - 0.75).abs() < 1e-6);
        set_connected(false, "");
        assert!(snapshot().is_none());
    }
}
