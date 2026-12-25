//! 从 app.rs 拆出的 `EngineApp` 方法组。

use super::*;

impl EngineApp {
    pub(crate) fn apply_camera_input(&mut self, dt: f32) {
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
        let touch_move = self.touch.move_axis();
        let pad_move = pad_connected && (lx != 0.0 || ly != 0.0);
        if keys.is_empty()
            && !pad_move
            && zoom == 0.0
            && rx == 0.0
            && ry == 0.0
            && touch_move == (0.0, 0.0)
        {
            return;
        }

        self.scene.borrow_mut().write(|scene| {
            let camera = &mut scene.camera;

            // 手柄右摇杆：环绕转视角
            if rx != 0.0 || ry != 0.0 {
                camera.orbit(-rx * PAD_ORBIT_SPEED * dt, ry * PAD_ORBIT_SPEED * dt);
            }

            // 手柄扳机：RT 拉近 / LT 推远
            if zoom != 0.0 {
                let offset = camera.position - camera.target;
                let len = (offset.length() * (1.0 - zoom * PAD_ZOOM_SPEED * dt)).clamp(0.8, 80.0);
                camera.position = camera.target + offset.normalize_or_zero() * len;
            }

            let forward = (camera.target - camera.position).normalize_or_zero();
            let right = forward.cross(Vec3::Y).normalize_or_zero();
            let mut delta = Vec3::ZERO;

            if keys.forward {
                delta += forward;
            }
            if keys.back {
                delta -= forward;
            }
            if keys.right {
                delta += right;
            }
            if keys.left {
                delta -= right;
            }
            if keys.up {
                delta += Vec3::Y;
            }
            if keys.down {
                delta -= Vec3::Y;
            }

            // 左摇杆与触屏虚拟摇杆：模拟量直接叠加（不归一化，保留推杆幅度）
            let move_vec = delta.normalize_or_zero()
                + right * lx
                + forward * ly
                + right * touch_move.0
                + forward * touch_move.1;
            if move_vec.length_squared() > 1e-6 {
                let mag = move_vec.length().min(1.0);
                let step = move_vec.normalize() * MOVE_SPEED * mag * dt;
                camera.position += step;
                camera.target += step;
            }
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

        // Android：gilrs 没有 Android 后端（`Gilrs::new()` 直接失败），改读 Java 侧
        // InputDevice 事件桥接来的快照，下游的边沿与暂停/重载触发逻辑完全复用。
        #[cfg(target_os = "android")]
        if snapshot.is_none() {
            snapshot = crate::gamepad_android::snapshot();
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
                    for (slot, down) in st.pad.buttons.iter_mut().zip(buttons.iter()) {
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
    pub(crate) fn handle_cursor_moved(&mut self, x: f64, y: f64) {
        let (dx, dy, left, right) = {
            let mut i = self.input.borrow_mut();
            let dx = if self.cursor_valid {
                x as f32 - i.mouse_x
            } else {
                0.0
            };
            let dy = if self.cursor_valid {
                y as f32 - i.mouse_y
            } else {
                0.0
            };
            i.mouse_x = x as f32;
            i.mouse_y = y as f32;
            i.mouse_dx += dx;
            i.mouse_dy += dy;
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
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        self.scene.borrow_mut().write(|scene| {
            scene
                .camera
                .orbit(-dx * MOUSE_ORBIT_SENS, dy * MOUSE_ORBIT_SENS);
        });
    }

    /// 抓取式平移：鼠标右键拖与触屏双指拖共用（画面跟随光标）。
    pub(crate) fn apply_pan(&mut self, dx: f32, dy: f32) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        self.scene.borrow_mut().write(|scene| {
            let cam = &mut scene.camera;
            let forward = (cam.target - cam.position).normalize_or_zero();
            let right_v = forward.cross(Vec3::Y).normalize_or_zero();
            let up_v = right_v.cross(forward).normalize_or_zero();
            let k = (cam.position - cam.target).length().max(0.5) * MOUSE_PAN_SENS;
            let offset = -right_v * dx * k + up_v * dy * k;
            cam.position += offset;
            cam.target += offset;
        });
    }

    /// 相机推拉：滚轮与双指捏合共用（正值拉近，距离夹取 0.8~80）。
    pub(crate) fn apply_zoom(&mut self, amount: f32) {
        if amount == 0.0 {
            return;
        }
        self.scene.borrow_mut().write(|scene| {
            let cam = &mut scene.camera;
            let offset = cam.position - cam.target;
            let len = (offset.length() - amount * 0.6).clamp(0.8, 80.0);
            cam.position = cam.target + offset.normalize_or_zero() * len;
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
            Key::Named(NamedKey::Escape) => event_loop.exit(),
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
