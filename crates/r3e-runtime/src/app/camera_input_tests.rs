//! FP5-B 场景级相机输入门控（方案 §6.5 / §8.1）。
//!
//! 门控只关「相机写入」，不关「输入快照」：`mouse_dx/dy`、`scroll()`、键盘/摇杆状态
//! 照常进 `InputState` 供脚本读取；`camera = "script"` 时内置相机通道一个分量都不动。

use super::*;
use r3e_core::{CameraInputMode, InputSettings};

fn scene_with(mode: CameraInputMode) -> r3e_core::Scene {
    let mut scene =
        r3e_doc::parse_scene(r#"{"camera":{"position":[0.0,2.0,6.0],"target":[0.0,1.0,0.0]}}"#)
            .expect("最小相机场景应解析成功");
    scene.input_settings.camera = mode;
    scene
}

fn snapshot(scene: &Scene) -> ([f32; 3], [f32; 3]) {
    (
        scene.camera.position.to_array(),
        scene.camera.target.to_array(),
    )
}

fn assert_camera_unchanged(before: ([f32; 3], [f32; 3]), scene: &Scene, what: &str) {
    let after = snapshot(scene);
    assert_eq!(before, after, "{what} 后相机不得变化");
}

#[test]
fn script_mode_suppresses_pad_keyboard_and_touch_camera_snapshot() {
    let frame = CameraInputFrame {
        pad_connected: true,
        left_x: 1.0,
        left_y: 0.5,
        right_x: 0.8,
        right_y: -0.4,
        zoom: 0.9,
        keys: MoveKeys {
            forward: true,
            right: true,
            up: true,
            ..Default::default()
        },
        touch_move: (1.0, -1.0),
    };
    let dt = 1.0 / 60.0;

    // script：整帧输入被门控，相机纹丝不动，返回 false。
    let mut scripted = scene_with(CameraInputMode::Script);
    let before = snapshot(&scripted);
    assert!(!apply_camera_frame(&mut scripted, &frame, dt));
    assert_camera_unchanged(before, &scripted, "script 模式 apply_camera_frame");
    assert!(!builtin_camera_input_enabled(&scripted));

    // engine（缺省）：同一份输入照常推相机，返回 true。
    let mut engine = scene_with(CameraInputMode::Engine);
    engine.input_settings = InputSettings::default();
    assert!(builtin_camera_input_enabled(&engine));
    let before = snapshot(&engine);
    assert!(apply_camera_frame(&mut engine, &frame, dt));
    assert_ne!(before, snapshot(&engine), "engine 模式同一份输入应推相机");
}

#[test]
fn script_mode_suppresses_pointer_drag_and_wheel_camera_writes() {
    let mut scripted = scene_with(CameraInputMode::Script);
    let before = snapshot(&scripted);
    assert!(!orbit_scene_camera(&mut scripted, 24.0, -8.0));
    assert!(!pan_scene_camera(&mut scripted, 24.0, 10.0));
    assert!(!zoom_scene_camera(&mut scripted, 1.5));
    assert_camera_unchanged(before, &scripted, "script 模式环绕/平移/缩放");

    // engine 模式三条入口都照常写相机。
    let mut engine = scene_with(CameraInputMode::Engine);
    let before = snapshot(&engine);
    assert!(orbit_scene_camera(&mut engine, 24.0, -8.0));
    assert_ne!(before, snapshot(&engine), "环绕应改相机");
    let after_orbit = snapshot(&engine);
    assert!(pan_scene_camera(&mut engine, 12.0, 4.0));
    assert_ne!(after_orbit, snapshot(&engine), "平移应改相机");
    let after_pan = snapshot(&engine);
    assert!(zoom_scene_camera(&mut engine, 1.5));
    assert_ne!(after_pan, snapshot(&engine), "缩放应改相机");
}

#[test]
fn script_mode_keeps_pointer_and_scroll_snapshots_for_scripts() {
    let mut input = InputState::default();
    // 首个光标事件只建立基准，位移记 0。
    let (dx, dy) = record_cursor_motion(&mut input, false, 100.0, 50.0);
    assert_eq!((dx, dy), (0.0, 0.0));
    assert_eq!((input.mouse_x, input.mouse_y), (100.0, 50.0));

    // 后续移动照常累计位移（脚本相机的 yaw/pitch 来源）。
    let (dx, dy) = record_cursor_motion(&mut input, true, 124.0, 42.0);
    assert_eq!((dx, dy), (24.0, -8.0));
    assert_eq!((input.mouse_dx, input.mouse_dy), (24.0, -8.0));
    assert_eq!((input.mouse_x, input.mouse_y), (124.0, 42.0));

    // 滚轮同样照常进快照（脚本用它推拉相机距离）。
    record_scroll(&mut input, 1.5);
    record_scroll(&mut input, -0.5);
    assert!(
        (input.scroll - 1.0).abs() < 1e-6,
        "scroll 应累计为 1.0，实际 {}",
        input.scroll
    );
}
