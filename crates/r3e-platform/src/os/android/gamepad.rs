//! Android 原生手柄桥：`gilrs` 没有 Android 后端，手柄事件改由 Java 侧转发。
//!
//! # 为什么需要这一层
//! `gilrs` 只实现 Windows / Linux / macOS（及 web）后端，`Gilrs::new()` 在 Android 上
//! 直接返回 `Gilrs does not support current platform`。这是上游库的平台覆盖缺口，
//! 不是引擎 bug。Android 的手柄事件由系统派发到 Activity：摇杆是 `MotionEvent.AXIS_*`，
//! 按钮是 `KeyEvent.KEYCODE_BUTTON_*`，因此正确接法是在 Java 侧拦截、经 JNI 转发。
//!
//! # 数据流
//! `MainActivity.dispatchKeyEvent / dispatchGenericMotionEvent`（Java）
//! → `nativeGamepadButton / nativeGamepadAxis / nativeGamepadConnected`（JNI，见下）
//! → 本模块的全局快照 → `r3e_runtime::app_input::poll_gamepad` 每帧读成与 gilrs
//! 同构的 `(name, pressed, axes)` 三元组，下游的边沿、暂停与脚本重载逻辑完全复用。
//!
//! 映射与状态机都是纯函数，不依赖 JNI，桌面即可单测。

use r3e_core::input::{PAD_AXIS_COUNT, PAD_BUTTON_COUNT};
use std::sync::Mutex;

/// 手柄快照：JNI 回调写入、主循环读取。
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

/// Android `KeyEvent` 键码 → 引擎按钮索引（与 `r3e_runtime::app_input` 的下标一致）。
///
/// 键码是 AOSP 的公开常量，多年来保持稳定。
pub fn map_button(keycode: i32) -> Option<usize> {
    Some(match keycode {
        96 => 0,   // BUTTON_A
        97 => 1,   // BUTTON_B
        99 => 2,   // BUTTON_X
        100 => 3,  // BUTTON_Y
        102 => 4,  // BUTTON_L1
        103 => 5,  // BUTTON_R1
        109 => 6,  // BUTTON_SELECT
        108 => 7,  // BUTTON_START
        110 => 8,  // BUTTON_MODE
        106 => 9,  // BUTTON_THUMBL
        107 => 10, // BUTTON_THUMBR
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
pub fn map_axis(axis: i32, value: f32) -> Option<(usize, f32)> {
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
pub fn set_button(keycode: i32, down: bool) {
    let Some(idx) = map_button(keycode) else {
        return;
    };
    if let Ok(mut guard) = PAD.lock() {
        guard.get_or_insert_with(Snapshot::default).pressed[idx] = down;
    }
}

/// 写轴值（未知轴码忽略）。
pub fn set_axis(axis: i32, value: f32) {
    let Some((idx, v)) = map_axis(axis, value) else {
        return;
    };
    if let Ok(mut guard) = PAD.lock() {
        guard.get_or_insert_with(Snapshot::default).axes[idx] = v;
    }
}

/// 标记手柄连接 / 断开并记录设备名。
pub fn set_connected(connected: bool, name: &str) {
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
pub fn snapshot() -> Option<(String, [bool; PAD_BUTTON_COUNT], [f32; PAD_AXIS_COUNT])> {
    PAD.lock()
        .ok()?
        .as_ref()
        .map(|s| (s.name.clone(), s.pressed, s.axes))
}

/// JNI 壳：只做参数搬运，映射与状态都在外层（可桌面单测）。
///
/// 符号名由 `Java_<包名>_<类名>_<方法名>` 决定，类在
/// `android/app/src/main/java/com/r3e/app/MainActivity.java`。
mod jni_bridge {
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
        assert_eq!(map_button(96), Some(0)); // A
        assert_eq!(map_button(97), Some(1)); // B
        assert_eq!(map_button(99), Some(2)); // X
        assert_eq!(map_button(100), Some(3)); // Y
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
        assert_eq!(map_axis(14, 1.0), Some((3, -1.0))); // 右摇杆 Y 同样取反
        assert_eq!(map_axis(17, 0.8), Some((4, 0.8))); // 扳机不取反
        assert_eq!(map_axis(99, 1.0), None); // 未知轴忽略
    }

    #[test]
    fn snapshot_roundtrip_through_setters() {
        set_connected(true, "TestPad");
        set_button(96, true);
        set_axis(0, 0.75);
        let (name, pressed, axes) = snapshot().expect("已连接应有快照");
        assert_eq!(name, "TestPad");
        assert!(pressed[0]);
        assert!(!pressed[1]);
        assert!((axes[0] - 0.75).abs() < 1e-6);
        set_connected(false, "");
        assert!(snapshot().is_none());
    }
}
