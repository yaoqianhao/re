//! 从 app.rs 拆出的 `EngineApp` 方法组。

use super::*;
use r3e_core::CameraInputMode;

/// 内置相机输入是否启用（FP5-B / 方案 §6.5）：场景声明 `input.camera = "script"` 时
/// `apply_camera_input` / 鼠标环绕平移 / 滚轮缩放 / 触屏相机手势全部让路；输入快照
/// （`mouse_x/y`、`mouse_dx/dy`、`scroll`、键盘与摇杆状态）仍照常写入供脚本读取。
#[inline]
fn builtin_camera_input_enabled(scene: &Scene) -> bool {
    scene.input_settings.camera == CameraInputMode::Engine
}

/// 一帧内置相机输入快照（手柄摇杆 / 扳机 + 键盘 WASD / 方向键 / E/Q + 触屏虚拟摇杆轴）。
///
/// 只收集不判门控：门控在 [`apply_camera_frame`] / [`orbit_scene_camera`] 等写相机处统一判。
#[derive(Debug, Clone, Copy, Default)]
struct CameraInputFrame {
    pad_connected: bool,
    left_x: f32,
    left_y: f32,
    right_x: f32,
    right_y: f32,
    zoom: f32,
    keys: MoveKeys,
    touch_move: (f32, f32),
}

impl CameraInputFrame {
    fn is_idle(&self) -> bool {
        let pad_move = self.pad_connected && (self.left_x != 0.0 || self.left_y != 0.0);
        self.keys.is_empty()
            && !pad_move
            && self.zoom == 0.0
            && self.right_x == 0.0
            && self.right_y == 0.0
            && self.touch_move == (0.0, 0.0)
    }
}

/// 按一帧快照推进内置相机；返回 `false` 表示被门控拦下（`camera = "script"`）。
fn apply_camera_frame(scene: &mut Scene, frame: &CameraInputFrame, dt: f32) -> bool {
    if !builtin_camera_input_enabled(scene) {
        return false;
    }
    let camera = &mut scene.camera;

    // 手柄右摇杆：环绕转视角
    if frame.right_x != 0.0 || frame.right_y != 0.0 {
        camera.orbit(
            -frame.right_x * PAD_ORBIT_SPEED * dt,
            frame.right_y * PAD_ORBIT_SPEED * dt,
        );
    }

    // 手柄扳机：RT 拉近 / LT 推远
    if frame.zoom != 0.0 {
        let offset = camera.position - camera.target;
        let len = (offset.length() * (1.0 - frame.zoom * PAD_ZOOM_SPEED * dt)).clamp(0.8, 80.0);
        camera.position = camera.target + offset.normalize_or_zero() * len;
    }

    let forward = (camera.target - camera.position).normalize_or_zero();
    let right = forward.cross(Vec3::Y).normalize_or_zero();
    let mut delta = Vec3::ZERO;

    if frame.keys.forward {
        delta += forward;
    }
    if frame.keys.back {
        delta -= forward;
    }
    if frame.keys.right {
        delta += right;
    }
    if frame.keys.left {
        delta -= right;
    }
    if frame.keys.up {
        delta += Vec3::Y;
    }
    if frame.keys.down {
        delta -= Vec3::Y;
    }

    // 左摇杆与触屏虚拟摇杆：模拟量直接叠加（不归一化，保留推杆幅度）
    let move_vec = delta.normalize_or_zero()
        + right * frame.left_x
        + forward * frame.left_y
        + right * frame.touch_move.0
        + forward * frame.touch_move.1;
    if move_vec.length_squared() > 1e-6 {
        let mag = move_vec.length().min(1.0);
        let step = move_vec.normalize() * MOVE_SPEED * mag * dt;
        camera.position += step;
        camera.target += step;
    }
    true
}

/// 鼠标移动快照推进（不判门控）：更新位置 / 累计位移并返回本帧 `(dx, dy)`。
///
/// `cursor_valid == false`（首个光标事件）位移记 0，避免从上个位置跳一大段。
/// FP5-B 下快照必须照常进 `InputState`——脚本相机的 `mouse_dx/dy` 靠它。
fn record_cursor_motion(input: &mut InputState, cursor_valid: bool, x: f64, y: f64) -> (f32, f32) {
    let dx = if cursor_valid {
        x as f32 - input.mouse_x
    } else {
        0.0
    };
    let dy = if cursor_valid {
        y as f32 - input.mouse_y
    } else {
        0.0
    };
    input.mouse_x = x as f32;
    input.mouse_y = y as f32;
    input.mouse_dx += dx;
    input.mouse_dy += dy;
    (dx, dy)
}

/// 滚轮快照推进（不判门控）：`scroll()` 供脚本读；相机缩放在 [`zoom_scene_camera`]
/// 里过门控。FP5-B 下滚轮仍写快照，但脚本相机可自行按它推拉距离。
pub(super) fn record_scroll(input: &mut InputState, amount: f32) {
    input.scroll += amount;
}

/// 鼠标拖拽环绕（已过门控）：向右拖 → 视角向右转。返回 `false` = `camera = "script"`。
fn orbit_scene_camera(scene: &mut Scene, dx: f32, dy: f32) -> bool {
    if dx == 0.0 && dy == 0.0 {
        return false;
    }
    if !builtin_camera_input_enabled(scene) {
        return false;
    }
    scene
        .camera
        .orbit(-dx * MOUSE_ORBIT_SENS, dy * MOUSE_ORBIT_SENS);
    true
}

/// 抓取式平移（已过门控）：画面跟随光标。返回 `false` = 空位移或被门控拦下。
fn pan_scene_camera(scene: &mut Scene, dx: f32, dy: f32) -> bool {
    if dx == 0.0 && dy == 0.0 {
        return false;
    }
    if !builtin_camera_input_enabled(scene) {
        return false;
    }
    let cam = &mut scene.camera;
    let forward = (cam.target - cam.position).normalize_or_zero();
    let right_v = forward.cross(Vec3::Y).normalize_or_zero();
    let up_v = right_v.cross(forward).normalize_or_zero();
    let k = (cam.position - cam.target).length().max(0.5) * MOUSE_PAN_SENS;
    let offset = -right_v * dx * k + up_v * dy * k;
    cam.position += offset;
    cam.target += offset;
    true
}

/// 滚轮 / 捏合缩放（已过门控，正值拉近，距离夹取 0.8~80）。
fn zoom_scene_camera(scene: &mut Scene, amount: f32) -> bool {
    if amount == 0.0 {
        return false;
    }
    if !builtin_camera_input_enabled(scene) {
        return false;
    }
    let cam = &mut scene.camera;
    let offset = cam.position - cam.target;
    let len = (offset.length() - amount * 0.6).clamp(0.8, 80.0);
    cam.position = cam.target + offset.normalize_or_zero() * len;
    true
}

impl EngineApp {
    pub(crate) fn apply_camera_input(&mut self, dt: f32) {
        // FP5-B：脚本独占相机时整段让路（输入快照仍由事件层照常写入，脚本可读）。
        if !builtin_camera_input_enabled(&self.scene.borrow()) {
            return;
        }
        // 手柄摇杆 / 扳机 + 键盘方向键快照（死区在输入层生效）
        let (pad_connected, lx, ly, rx, ry, zoom, keys) = {
            let i = self.input.borrow();
            let kb = &i.keyboard;
            (
                i.pad.connected,
                i.pad.axis_deadzone(PAD_LEFT_X),
                i.pad.axis_deadzone(PAD_LEFT_Y),
                i.pad.axis_deadzone(PAD_RIGHT_X),
                i.pad.axis_deadzone(PAD_RIGHT_Y),
                i.pad.axis(PAD_RT) - i.pad.axis(PAD_LT),
                MoveKeys {
                    forward: kb.down(KeyCode::W) || kb.down(KeyCode::ArrowUp),
                    back: kb.down(KeyCode::S) || kb.down(KeyCode::ArrowDown),
                    left: kb.down(KeyCode::A) || kb.down(KeyCode::ArrowLeft),
                    right: kb.down(KeyCode::D) || kb.down(KeyCode::ArrowRight),
                    up: kb.down(KeyCode::E),
                    down: kb.down(KeyCode::Q),
                },
            )
        };
        // 触屏虚拟摇杆：状态在 TouchRouter 里（core 的 InputState 不加字段）。
        let frame = CameraInputFrame {
            pad_connected,
            left_x: lx,
            left_y: ly,
            right_x: rx,
            right_y: ry,
            zoom,
            keys,
            touch_move: self.touch.move_axis(),
        };
        if frame.is_idle() {
            return;
        }
        self.scene.borrow_mut().write(|scene| {
            apply_camera_frame(scene, &frame, dt);
        });
    }

    /// 轮询手柄：先排空事件队列，再抓取当前状态快照写入输入层。
    pub(crate) fn poll_gamepad(&mut self) {
        let mut snapshot: Option<(String, [bool; PAD_BUTTON_COUNT], [f32; PAD_AXIS_COUNT])> = None;

        if let Some(gilrs) = self.gilrs.as_mut() {
            // 消费事件以刷新 gilrs 内部状态
            while gilrs.next_event().is_some() {}
            for (_id, pad) in gilrs.gamepads() {
                if !pad.is_connected() {
                    continue;
                }
                let mut buttons = [false; PAD_BUTTON_COUNT];
                for (i, mapped) in PAD_BUTTON_MAP.iter().enumerate() {
                    if let Some(b) = mapped {
                        buttons[i] = pad.is_pressed(*b);
                    }
                }
                let mut axes = [0.0f32; PAD_AXIS_COUNT];
                for (i, mapped) in PAD_AXIS_MAP.iter().enumerate() {
                    if let Some(a) = mapped {
                        axes[i] = pad.value(*a);
                    }
                }
                snapshot = Some((pad.name().to_string(), buttons, axes));
                break;
            }
        }

        // 原生手柄通道：Android 由平台层经 JNI 转发（gilrs 没有该平台后端）；
        // 桌面恒返回 None（手柄仍由上面的 gilrs 读）。下游的边沿、暂停与脚本重载
        // 触发逻辑因此完全复用，不必按平台分叉。
        if snapshot.is_none() {
            snapshot = r3e_platform::gamepad::snapshot();
        }

        let input = self.input.clone();
        let mut toggle_pause = false;
        let mut reload_script = false;

        {
            let mut st = input.borrow_mut();
            match snapshot {
                Some((name, buttons, axes)) => {
                    let first = !st.pad.connected;
                    st.pad.connected = true;
                    if st.pad.name != name {
                        st.pad.name = name.clone();
                    }
                    // 按当前按键布局把物理按键重排到逻辑按键（Nintendo 布局对调 A/B、X/Y）。
                    let layout = st.pad_layout;
                    let mapped: [bool; PAD_BUTTON_COUNT] = core::array::from_fn(|i: usize| {
                        buttons.get(layout.remap(i)).copied().unwrap_or(false)
                    });
                    for (slot, down) in st.pad.buttons.iter_mut().zip(mapped.iter()) {
                        slot.set(*down);
                    }
                    st.pad.axes = axes;
                    toggle_pause = st.pad.buttons[PAD_START].pressed;
                    reload_script = st.pad.buttons[PAD_BACK].pressed;
                    drop(st);
                    if first {
                        log::info!("手柄已连接: {name}");
                    }
                }
                None => {
                    if st.pad.connected {
                        st.pad.connected = false;
                        st.pad.name.clear();
                        st.pad.axes = [0.0; PAD_AXIS_COUNT];
                        for b in &mut st.pad.buttons {
                            b.set(false);
                        }
                        log::info!("手柄已断开");
                    }
                }
            }
        }

        if toggle_pause {
            self.paused = !self.paused;
            log::info!(
                "{}（手柄 Start）",
                if self.paused {
                    "已暂停"
                } else {
                    "继续运行"
                }
            );
        }
        if reload_script {
            let path = self.script_path.clone();
            match self.scripts.load_file(&path) {
                Ok(()) => log::info!("脚本已重载（手柄 Back）"),
                Err(e) => log::error!("重载失败: {e}"),
            }
        }
    }

    /// 本帧 UI 交互推进：把光标位置与左键边沿交给 core 的状态机。
    ///
    /// UI 通道被 `set_ui_enabled(false)` 关掉时不做命中——看不见的东西不该挡住点击。
    pub(crate) fn update_ui_interaction(&mut self) {
        let screen = self.screen_size();
        let cursor = {
            let i = self.input.borrow();
            if self.cursor_valid {
                Some((i.mouse_x, i.mouse_y))
            } else {
                None
            }
        };
        let (pressed, down, released) = {
            let i = self.input.borrow();
            (
                i.mouse_pressed(MOUSE_LEFT),
                i.mouse_down(MOUSE_LEFT),
                i.mouse_released(MOUSE_LEFT),
            )
        };
        let enabled = self.scene.borrow().ui_enabled;
        let scene = self.scene.borrow();
        let mut ui = self.ui_interaction.borrow_mut();
        ui.reset();
        if !enabled {
            ui.update(&[], screen, cursor, pressed, down, released);
            return;
        }
        ui.update(&scene.ui, screen, cursor, pressed, down, released);
    }

    /// 该屏幕坐标是否压在一个可见 UI 元素上（用于让 UI 吃掉相机拖动）。
    pub(crate) fn cursor_over_ui(&self, x: f32, y: f32) -> bool {
        if !self.scene.borrow().ui_enabled {
            return false;
        }
        let mut ui = self.ui_interaction.borrow_mut();
        ui.set_screen(self.screen_size());
        let scene = self.scene.borrow();
        ui.hit(&scene.ui, x, y).is_some()
    }

    /// 鼠标移动：更新位置 / 位移快照，并直接驱动相机（左键转视角、右键平移）。
    ///
    /// FP5-B：`input.camera = "script"` 时快照照常更新，但 `apply_look` / `apply_pan`
    /// 在内部被门控拦下，不再写相机（脚本自己读 `mouse_dx/dy` 转视角）。
    pub(crate) fn handle_cursor_moved(&mut self, x: f64, y: f64) {
        let (dx, dy, left, right) = {
            let mut i = self.input.borrow_mut();
            let (dx, dy) = record_cursor_motion(&mut i, self.cursor_valid, x, y);
            (dx, dy, i.mouse_down(MOUSE_LEFT), i.mouse_down(MOUSE_RIGHT))
        };
        self.cursor_valid = true;

        if !left && !right {
            return;
        }

        // 光标压在 UI 上时，这一拖属于 UI（按钮 / 滑块），相机不动。
        // 判断的是「当前位置」而不是「按下时位置」：从 UI 上开始拖、拖出到场景里，
        // 相机也不会突然接手——避免一下拖拽中途切换操纵对象。
        if self.cursor_over_ui(x as f32, y as f32) || self.ui_interaction.borrow().pointer_over_ui()
        {
            return;
        }

        if left {
            self.apply_look(dx, dy);
        }
        if right {
            self.apply_pan(dx, dy);
        }
    }

    /// 视角环绕：鼠标左键拖与触屏单指拖共用（向右拖 → 视角向右转）。
    ///
    /// 抽出来的原因：触屏没有「左键」，只有位移；共用同一入口才能保证
    /// 两种输入源的灵敏度、轴向、反转规则完全一致。
    pub(crate) fn apply_look(&mut self, dx: f32, dy: f32) {
        if (dx == 0.0 && dy == 0.0) || !builtin_camera_input_enabled(&self.scene.borrow()) {
            return;
        }
        self.scene.borrow_mut().write(|scene| {
            orbit_scene_camera(scene, dx, dy);
        });
    }

    /// 抓取式平移：鼠标右键拖与触屏双指拖共用（画面跟随光标）。
    pub(crate) fn apply_pan(&mut self, dx: f32, dy: f32) {
        if (dx == 0.0 && dy == 0.0) || !builtin_camera_input_enabled(&self.scene.borrow()) {
            return;
        }
        self.scene.borrow_mut().write(|scene| {
            pan_scene_camera(scene, dx, dy);
        });
    }

    /// 相机推拉：滚轮与双指捏合共用（正值拉近，距离夹取 0.8~80）。
    pub(crate) fn apply_zoom(&mut self, amount: f32) {
        if amount == 0.0 || !builtin_camera_input_enabled(&self.scene.borrow()) {
            return;
        }
        self.scene.borrow_mut().write(|scene| {
            zoom_scene_camera(scene, amount);
        });
    }

    pub(crate) fn handle_mouse_button(&mut self, button: MouseButton, state: ElementState) {
        let idx = match button {
            MouseButton::Left => MOUSE_LEFT,
            MouseButton::Right => MOUSE_RIGHT,
            MouseButton::Middle => MOUSE_MIDDLE,
            MouseButton::Back => MOUSE_BACK,
            MouseButton::Forward => MOUSE_FORWARD,
            MouseButton::Other(_) => return,
        };
        self.input
            .borrow_mut()
            .set_mouse_button(idx, state == ElementState::Pressed);
        log::trace!("鼠标 {button:?} {state:?}");
    }

    /// winit 物理键 → 引擎键位（修饰键左右、方向键、功能键、小键盘都靠它区分）。
    ///
    /// 字符键不走这里：逻辑键（`Key::Character`）才是当前键盘布局下的真实字符。
    pub(crate) fn physical_key_code(code: WinitKeyCode) -> Option<KeyCode> {
        Some(match code {
            WinitKeyCode::Backquote => KeyCode::Backquote,
            WinitKeyCode::Backslash => KeyCode::Backslash,
            WinitKeyCode::BracketLeft => KeyCode::BracketLeft,
            WinitKeyCode::BracketRight => KeyCode::BracketRight,
            WinitKeyCode::Comma => KeyCode::Comma,
            WinitKeyCode::Digit0 => KeyCode::Digit0,
            WinitKeyCode::Digit1 => KeyCode::Digit1,
            WinitKeyCode::Digit2 => KeyCode::Digit2,
            WinitKeyCode::Digit3 => KeyCode::Digit3,
            WinitKeyCode::Digit4 => KeyCode::Digit4,
            WinitKeyCode::Digit5 => KeyCode::Digit5,
            WinitKeyCode::Digit6 => KeyCode::Digit6,
            WinitKeyCode::Digit7 => KeyCode::Digit7,
            WinitKeyCode::Digit8 => KeyCode::Digit8,
            WinitKeyCode::Digit9 => KeyCode::Digit9,
            WinitKeyCode::Equal => KeyCode::Equal,
            WinitKeyCode::KeyA => KeyCode::A,
            WinitKeyCode::KeyB => KeyCode::B,
            WinitKeyCode::KeyC => KeyCode::C,
            WinitKeyCode::KeyD => KeyCode::D,
            WinitKeyCode::KeyE => KeyCode::E,
            WinitKeyCode::KeyF => KeyCode::F,
            WinitKeyCode::KeyG => KeyCode::G,
            WinitKeyCode::KeyH => KeyCode::H,
            WinitKeyCode::KeyI => KeyCode::I,
            WinitKeyCode::KeyJ => KeyCode::J,
            WinitKeyCode::KeyK => KeyCode::K,
            WinitKeyCode::KeyL => KeyCode::L,
            WinitKeyCode::KeyM => KeyCode::M,
            WinitKeyCode::KeyN => KeyCode::N,
            WinitKeyCode::KeyO => KeyCode::O,
            WinitKeyCode::KeyP => KeyCode::P,
            WinitKeyCode::KeyQ => KeyCode::Q,
            WinitKeyCode::KeyR => KeyCode::R,
            WinitKeyCode::KeyS => KeyCode::S,
            WinitKeyCode::KeyT => KeyCode::T,
            WinitKeyCode::KeyU => KeyCode::U,
            WinitKeyCode::KeyV => KeyCode::V,
            WinitKeyCode::KeyW => KeyCode::W,
            WinitKeyCode::KeyX => KeyCode::X,
            WinitKeyCode::KeyY => KeyCode::Y,
            WinitKeyCode::KeyZ => KeyCode::Z,
            WinitKeyCode::Minus => KeyCode::Minus,
            WinitKeyCode::Period => KeyCode::Period,
            WinitKeyCode::Quote => KeyCode::Quote,
            WinitKeyCode::Semicolon => KeyCode::Semicolon,
            WinitKeyCode::Slash => KeyCode::Slash,
            WinitKeyCode::AltLeft => KeyCode::AltLeft,
            WinitKeyCode::AltRight => KeyCode::AltRight,
            WinitKeyCode::Backspace => KeyCode::Backspace,
            WinitKeyCode::CapsLock => KeyCode::CapsLock,
            WinitKeyCode::ControlLeft => KeyCode::ControlLeft,
            WinitKeyCode::ControlRight => KeyCode::ControlRight,
            WinitKeyCode::Enter => KeyCode::Enter,
            WinitKeyCode::SuperLeft => KeyCode::SuperLeft,
            WinitKeyCode::SuperRight => KeyCode::SuperRight,
            WinitKeyCode::ShiftLeft => KeyCode::ShiftLeft,
            WinitKeyCode::ShiftRight => KeyCode::ShiftRight,
            WinitKeyCode::Space => KeyCode::Space,
            WinitKeyCode::Tab => KeyCode::Tab,
            WinitKeyCode::Delete => KeyCode::Delete,
            WinitKeyCode::End => KeyCode::End,
            WinitKeyCode::Home => KeyCode::Home,
            WinitKeyCode::Insert => KeyCode::Insert,
            WinitKeyCode::PageDown => KeyCode::PageDown,
            WinitKeyCode::PageUp => KeyCode::PageUp,
            WinitKeyCode::ArrowDown => KeyCode::ArrowDown,
            WinitKeyCode::ArrowLeft => KeyCode::ArrowLeft,
            WinitKeyCode::ArrowRight => KeyCode::ArrowRight,
            WinitKeyCode::ArrowUp => KeyCode::ArrowUp,
            WinitKeyCode::Escape => KeyCode::Escape,
            WinitKeyCode::F1 => KeyCode::F1,
            WinitKeyCode::F2 => KeyCode::F2,
            WinitKeyCode::F3 => KeyCode::F3,
            WinitKeyCode::F4 => KeyCode::F4,
            WinitKeyCode::F5 => KeyCode::F5,
            WinitKeyCode::F6 => KeyCode::F6,
            WinitKeyCode::F7 => KeyCode::F7,
            WinitKeyCode::F8 => KeyCode::F8,
            WinitKeyCode::F9 => KeyCode::F9,
            WinitKeyCode::F10 => KeyCode::F10,
            WinitKeyCode::F11 => KeyCode::F11,
            WinitKeyCode::F12 => KeyCode::F12,
            WinitKeyCode::Numpad0 => KeyCode::Numpad0,
            WinitKeyCode::Numpad1 => KeyCode::Numpad1,
            WinitKeyCode::Numpad2 => KeyCode::Numpad2,
            WinitKeyCode::Numpad3 => KeyCode::Numpad3,
            WinitKeyCode::Numpad4 => KeyCode::Numpad4,
            WinitKeyCode::Numpad5 => KeyCode::Numpad5,
            WinitKeyCode::Numpad6 => KeyCode::Numpad6,
            WinitKeyCode::Numpad7 => KeyCode::Numpad7,
            WinitKeyCode::Numpad8 => KeyCode::Numpad8,
            WinitKeyCode::Numpad9 => KeyCode::Numpad9,
            WinitKeyCode::NumpadAdd => KeyCode::NumpadAdd,
            WinitKeyCode::NumpadSubtract => KeyCode::NumpadSubtract,
            WinitKeyCode::NumpadMultiply => KeyCode::NumpadMultiply,
            WinitKeyCode::NumpadDivide => KeyCode::NumpadDivide,
            WinitKeyCode::NumpadDecimal => KeyCode::NumpadDecimal,
            _ => return None,
        })
    }

    /// winit 逻辑键 → 引擎键位（字符键、别名导航键）。
    pub(crate) fn logical_key_code(key: &Key) -> Option<KeyCode> {
        match key {
            Key::Character(text) => {
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => key_from_char(c),
                    _ => None,
                }
            }
            Key::Named(named) => Some(match named {
                NamedKey::Space => KeyCode::Space,
                NamedKey::Enter => KeyCode::Enter,
                NamedKey::Escape => KeyCode::Escape,
                NamedKey::Tab => KeyCode::Tab,
                NamedKey::Backspace => KeyCode::Backspace,
                NamedKey::Delete => KeyCode::Delete,
                NamedKey::Insert => KeyCode::Insert,
                NamedKey::Home => KeyCode::Home,
                NamedKey::End => KeyCode::End,
                NamedKey::PageUp => KeyCode::PageUp,
                NamedKey::PageDown => KeyCode::PageDown,
                NamedKey::ArrowUp => KeyCode::ArrowUp,
                NamedKey::ArrowDown => KeyCode::ArrowDown,
                NamedKey::ArrowLeft => KeyCode::ArrowLeft,
                NamedKey::ArrowRight => KeyCode::ArrowRight,
                NamedKey::Shift => KeyCode::ShiftLeft,
                NamedKey::Control => KeyCode::ControlLeft,
                NamedKey::Alt => KeyCode::AltLeft,
                NamedKey::Super | NamedKey::Meta => KeyCode::SuperLeft,
                NamedKey::CapsLock => KeyCode::CapsLock,
                NamedKey::F1 => KeyCode::F1,
                NamedKey::F2 => KeyCode::F2,
                NamedKey::F3 => KeyCode::F3,
                NamedKey::F4 => KeyCode::F4,
                NamedKey::F5 => KeyCode::F5,
                NamedKey::F6 => KeyCode::F6,
                NamedKey::F7 => KeyCode::F7,
                NamedKey::F8 => KeyCode::F8,
                NamedKey::F9 => KeyCode::F9,
                NamedKey::F10 => KeyCode::F10,
                NamedKey::F11 => KeyCode::F11,
                NamedKey::F12 => KeyCode::F12,
                _ => return None,
            }),
            _ => None,
        }
    }

    /// 一次按键事件 → 引擎键位。
    ///
    /// 字符键以逻辑键为准（布局相关：AZERTY 上按 "A" 就是 `A`），但小键盘要保留物理身份；
    /// 非字符键以物理键为准（能区分左右 Shift / Ctrl，逻辑键只能给出通用的 `Shift`）。
    pub(crate) fn key_code_of(logical: &Key, physical: PhysicalKey) -> Option<KeyCode> {
        let physical_code = match physical {
            PhysicalKey::Code(code) => Self::physical_key_code(code),
            _ => None,
        };
        match logical {
            Key::Character(_) => match physical_code {
                Some(code) if code.is_numpad() => Some(code),
                _ => Self::logical_key_code(logical).or(physical_code),
            },
            _ => physical_code.or_else(|| Self::logical_key_code(logical)),
        }
    }

    /// 处理键盘事件：先把状态写进输入层（脚本与本帧相机共享），再处理引擎级快捷键。
    ///
    /// `repeat`（系统自动重复）只更新持续状态，不重复触发快捷键，
    /// 因此按住空格不会来回切暂停。
    pub(crate) fn handle_key(
        &mut self,
        event_loop: &ActiveEventLoop,
        logical: Key,
        physical: PhysicalKey,
        state: ElementState,
        repeat: bool,
    ) {
        let pressed = state == ElementState::Pressed;
        if let Some(code) = Self::key_code_of(&logical, physical) {
            self.input.borrow_mut().keyboard.set(code, pressed);
        }

        if !pressed || repeat {
            return;
        }

        match &logical {
            // 脚本可调用 `set_escape_exit(false)` 接管 Esc（流程脚本用它做返回 / 暂停菜单唤出），
            // 默认仍保持引擎快捷键「Esc 退出」。
            Key::Named(NamedKey::Escape) => {
                if self.scripts.escape_exit_enabled() {
                    event_loop.exit();
                }
            }
            Key::Named(NamedKey::Space) => {
                self.paused = !self.paused;
                log::info!(
                    "{}",
                    if self.paused {
                        "已暂停"
                    } else {
                        "继续运行"
                    }
                );
            }
            Key::Named(NamedKey::F2) => match self.save_scene(None) {
                Ok(path) => log::info!("场景已保存 (scene saved): {}", path.display()),
                Err(e) => log::error!("场景保存失败: {e}"),
            },
            Key::Named(NamedKey::F5) => {
                let path = self.script_path.clone();
                if let Err(e) = self.scripts.load_file(&path) {
                    log::error!("重载失败: {e}");
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "app/camera_input_tests.rs"]
mod camera_input_tests;
