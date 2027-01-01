//! 时钟与随机 / 键盘 / 鼠标 / 手柄。
//!
//! 由 M0-S2 从单体 `api.rs` 原样搬入，闭包体未做任何改写。

use super::*;

/// 键位绑定里的一条输入：键盘按键或鼠标按键。
#[derive(Clone, Copy)]
enum BindInput {
    Key(KeyCode),
    Mouse(usize),
}

/// 鼠标按键索引 → 规范绑定名（带 `mouse_` 前缀，避免和方向键 `left` / `right` 混淆）。
fn mouse_bind_name(index: usize) -> Option<&'static str> {
    match index {
        r3e_core::input::MOUSE_LEFT => Some("mouse_left"),
        r3e_core::input::MOUSE_RIGHT => Some("mouse_right"),
        r3e_core::input::MOUSE_MIDDLE => Some("mouse_middle"),
        r3e_core::input::MOUSE_BACK => Some("mouse_back"),
        r3e_core::input::MOUSE_FORWARD => Some("mouse_forward"),
        _ => None,
    }
}

/// 输入名 → 绑定输入：`mouse_*` 走鼠标按键解析，其余走键盘解析（含别名）。
fn parse_bind_input(name: &str) -> Option<BindInput> {
    let trimmed = name.trim().to_ascii_lowercase();
    if let Some(rest) = trimmed.strip_prefix("mouse_") {
        return parse_mouse_button(rest).map(BindInput::Mouse);
    }
    parse_key(&trimmed).map(BindInput::Key)
}

/// 输入名 → 规范名（键盘用 `KeyCode::name()`，鼠标用 `mouse_*`）；认不出返回 `None`。
fn canonical_bind_input(name: &str) -> Option<String> {
    match parse_bind_input(name)? {
        BindInput::Key(key) => Some(key.name().to_string()),
        BindInput::Mouse(index) => mouse_bind_name(index).map(str::to_string),
    }
}

/// 查动作当前绑定的输入（未绑定 / 名字损坏 → `None`）。
fn bound_input(ctx: &ScriptContext, action: &str) -> Option<BindInput> {
    let bound = ctx.bindings.borrow().get(action).cloned()?;
    parse_bind_input(&bound)
}

fn action_down(ctx: &ScriptContext, action: &str) -> bool {
    let Some(input) = bound_input(ctx, action) else {
        return false;
    };
    let state = ctx.input.borrow();
    match input {
        BindInput::Key(key) => state.keyboard.down(key),
        BindInput::Mouse(index) => state.mouse_down(index),
    }
}

fn action_pressed(ctx: &ScriptContext, action: &str) -> bool {
    let Some(input) = bound_input(ctx, action) else {
        return false;
    };
    let state = ctx.input.borrow();
    match input {
        BindInput::Key(key) => state.keyboard.pressed(key),
        BindInput::Mouse(index) => state.mouse_pressed(index),
    }
}

fn action_released(ctx: &ScriptContext, action: &str) -> bool {
    let Some(input) = bound_input(ctx, action) else {
        return false;
    };
    let state = ctx.input.borrow();
    match input {
        BindInput::Key(key) => state.keyboard.released(key),
        BindInput::Mouse(index) => state.mouse_released(index),
    }
}

/// 注册「时钟与随机 / 键盘 / 鼠标 / 手柄」域的脚本函数。
pub(super) fn register(engine: &mut Engine, ctx: &ScriptContext) {
    // ---------------- 时钟与随机 ----------------
    let c = ctx.clone();
    engine.register_fn("time", move || -> f64 { c.clock.borrow().time });

    let c = ctx.clone();
    engine.register_fn("frame", move || -> i64 { c.clock.borrow().frame as i64 });

    let c = ctx.clone();
    engine.register_fn("dt", move || -> f64 { c.clock.borrow().dt });

    // 瞬时帧率（1/dt）。HUD 文本常用，省得脚本自己算倒数还得防 0
    let c = ctx.clone();
    engine.register_fn("fps", move || -> f64 { c.clock.borrow().fps });

    let c = ctx.clone();
    engine.register_fn("rand", move |min: f64, max: f64| -> f64 {
        min + xorshift(&c.rng) * (max - min)
    });

    // ---------------- 输入：键盘 ----------------
    // 名字与鼠标 / 手柄保持同一套语义：down = 持续按住，pressed / released = 本帧边沿。
    let c = ctx.clone();
    engine.register_fn("key_down", move |key: &str| -> bool {
        match parse_key(key) {
            Some(k) => c.input.borrow().keyboard.down(k),
            None => {
                println!("[script] 未知按键 `{key}`（例：w / space / shift / f1 / up）");
                false
            }
        }
    });

    let c = ctx.clone();
    engine.register_fn("key_down", move |idx: i64| -> bool {
        match KeyCode::from_index(idx.max(0) as usize) {
            Some(k) => c.input.borrow().keyboard.down(k),
            None => false,
        }
    });

    let c = ctx.clone();
    engine.register_fn("key_pressed", move |key: &str| -> bool {
        match parse_key(key) {
            Some(k) => c.input.borrow().keyboard.pressed(k),
            None => {
                println!("[script] 未知按键 `{key}`");
                false
            }
        }
    });

    let c = ctx.clone();
    engine.register_fn("key_pressed", move |idx: i64| -> bool {
        match KeyCode::from_index(idx.max(0) as usize) {
            Some(k) => c.input.borrow().keyboard.pressed(k),
            None => false,
        }
    });

    let c = ctx.clone();
    engine.register_fn("key_released", move |key: &str| -> bool {
        match parse_key(key) {
            Some(k) => c.input.borrow().keyboard.released(k),
            None => {
                println!("[script] 未知按键 `{key}`");
                false
            }
        }
    });

    let c = ctx.clone();
    engine.register_fn("key_released", move |idx: i64| -> bool {
        match KeyCode::from_index(idx.max(0) as usize) {
            Some(k) => c.input.borrow().keyboard.released(k),
            None => false,
        }
    });

    // 任意键：脚本做「按任意键开始」这类交互时不必逐个枚举。
    let c = ctx.clone();
    engine.register_fn("key_any", move || -> bool {
        c.input.borrow().keyboard.any_down()
    });

    let c = ctx.clone();
    engine.register_fn("key_any_pressed", move || -> bool {
        c.input.borrow().keyboard.any_pressed()
    });

    // 当前按住的键名列表（HUD / 调试面板）。
    let c = ctx.clone();
    engine.register_fn("keys_held", move || -> Array {
        c.input
            .borrow()
            .keyboard
            .held()
            .into_iter()
            .map(|k| Dynamic::from(k.name().to_string()))
            .collect()
    });

    let c = ctx.clone();
    engine.register_fn("key_held_count", move || -> i64 {
        c.input.borrow().keyboard.held_count() as i64
    });

    // ---------------- 输入：鼠标 ----------------
    // 读数均为"本逻辑帧"的快照：pressed / released 只在该帧为 true。
    let c = ctx.clone();
    engine.register_fn("mouse_x", move || -> f64 {
        c.input.borrow().mouse_x as f64
    });

    let c = ctx.clone();
    engine.register_fn("mouse_y", move || -> f64 {
        c.input.borrow().mouse_y as f64
    });

    let c = ctx.clone();
    engine.register_fn("mouse_pos", move || -> Array {
        let i = c.input.borrow();
        vec![
            Dynamic::from(i.mouse_x as f64),
            Dynamic::from(i.mouse_y as f64),
        ]
    });

    let c = ctx.clone();
    engine.register_fn("mouse_dx", move || -> f64 {
        c.input.borrow().mouse_dx as f64
    });

    let c = ctx.clone();
    engine.register_fn("mouse_dy", move || -> f64 {
        c.input.borrow().mouse_dy as f64
    });

    let c = ctx.clone();
    engine.register_fn("mouse_moved", move || -> bool {
        let i = c.input.borrow();
        i.mouse_dx != 0.0 || i.mouse_dy != 0.0
    });

    let c = ctx.clone();
    engine.register_fn("scroll", move || -> f64 { c.input.borrow().scroll as f64 });

    let c = ctx.clone();
    engine.register_fn("mouse_down", move |btn: &str| -> bool {
        match parse_mouse_button(btn) {
            Some(i) => c.input.borrow().mouse_down(i),
            None => {
                println!("[script] 未知鼠标按键 `{btn}`（可选 left/right/middle/back/forward）");
                false
            }
        }
    });

    let c = ctx.clone();
    engine.register_fn("mouse_down", move |idx: i64| -> bool {
        c.input.borrow().mouse_down(idx.max(0) as usize)
    });

    let c = ctx.clone();
    engine.register_fn("mouse_pressed", move |btn: &str| -> bool {
        match parse_mouse_button(btn) {
            Some(i) => c.input.borrow().mouse_pressed(i),
            None => {
                println!("[script] 未知鼠标按键 `{btn}`");
                false
            }
        }
    });

    let c = ctx.clone();
    engine.register_fn("mouse_pressed", move |idx: i64| -> bool {
        c.input.borrow().mouse_pressed(idx.max(0) as usize)
    });

    let c = ctx.clone();
    engine.register_fn("mouse_released", move |btn: &str| -> bool {
        match parse_mouse_button(btn) {
            Some(i) => c.input.borrow().mouse_released(i),
            None => {
                println!("[script] 未知鼠标按键 `{btn}`");
                false
            }
        }
    });

    let c = ctx.clone();
    engine.register_fn("mouse_released", move |idx: i64| -> bool {
        c.input.borrow().mouse_released(idx.max(0) as usize)
    });

    // ---------------- 输入：手柄 ----------------
    let c = ctx.clone();
    engine.register_fn("gamepad_connected", move || -> bool {
        c.input.borrow().pad.connected
    });

    let c = ctx.clone();
    engine.register_fn("gamepad_name", move || -> String {
        c.input.borrow().pad.name.clone()
    });

    let c = ctx.clone();
    engine.register_fn("pad_down", move |btn: &str| -> bool {
        match parse_pad_button(btn) {
            Some(i) => c.input.borrow().pad_down(i),
            None => {
                println!("[script] 未知手柄按键 `{btn}`");
                false
            }
        }
    });

    let c = ctx.clone();
    engine.register_fn("pad_down", move |idx: i64| -> bool {
        c.input.borrow().pad_down(idx.max(0) as usize)
    });

    let c = ctx.clone();
    engine.register_fn("pad_pressed", move |btn: &str| -> bool {
        match parse_pad_button(btn) {
            Some(i) => c.input.borrow().pad_pressed(i),
            None => {
                println!("[script] 未知手柄按键 `{btn}`");
                false
            }
        }
    });

    let c = ctx.clone();
    engine.register_fn("pad_pressed", move |idx: i64| -> bool {
        c.input.borrow().pad_pressed(idx.max(0) as usize)
    });

    let c = ctx.clone();
    engine.register_fn("pad_released", move |btn: &str| -> bool {
        match parse_pad_button(btn) {
            Some(i) => c.input.borrow().pad_released(i),
            None => {
                println!("[script] 未知手柄按键 `{btn}`");
                false
            }
        }
    });

    let c = ctx.clone();
    engine.register_fn("pad_released", move |idx: i64| -> bool {
        c.input.borrow().pad_released(idx.max(0) as usize)
    });

    let c = ctx.clone();
    engine.register_fn("pad_axis", move |axis: &str| -> f64 {
        match parse_pad_axis(axis) {
            // 摇杆做死区处理，扳机（lt/rt 为 6、7 号之后的索引）保留原始值
            Some(i) => {
                let pad = &c.input.borrow().pad;
                let v = if i <= r3e_core::input::PAD_RIGHT_Y {
                    pad.axis_deadzone(i)
                } else {
                    pad.axis(i)
                };
                v as f64
            }
            None => {
                println!("[script] 未知手柄轴 `{axis}`");
                0.0
            }
        }
    });

    let c = ctx.clone();
    engine.register_fn("pad_axis", move |idx: i64| -> f64 {
        c.input.borrow().pad.axis(idx.max(0) as usize) as f64
    });

    // ---------------- 输入：手柄按键布局 ----------------
    let c = ctx.clone();
    engine.register_fn("pad_layout", move || -> String {
        c.input.borrow().pad_layout.name().to_string()
    });

    let c = ctx.clone();
    engine.register_fn("pad_set_layout", move |name: &str| -> bool {
        let Some(layout) = r3e_core::pad_layout::PadLayout::from_name(name) else {
            println!(
                "[script] pad_set_layout: 未知手柄布局 `{name}`（可选 xbox / playstation / nintendo）"
            );
            return false;
        };
        c.input.borrow_mut().pad_layout = layout;
        true
    });

    // ---------------- 输入：动作键位绑定（键盘 / 鼠标可自定义） ----------------
    // 动作名（confirm / back / up / down / left / right）→ 规范输入名。
    // 绑定表挂在宿主上，场景切换 / 脚本重建后仍保留；默认值见 `default_bindings()`。

    let c = ctx.clone();
    engine.register_fn("bind_get", move |action: &str| -> String {
        c.bindings.borrow().get(action).cloned().unwrap_or_default()
    });

    // 写一条绑定：输入名支持键盘规范名 / 常见别名与 mouse_left 等鼠标键名，
    // 写入时统一规范化（如 return → enter）；认不出的输入返回 false 且不改原值。
    let c = ctx.clone();
    engine.register_fn("bind_set", move |action: &str, input: &str| -> bool {
        let action = action.trim();
        if action.is_empty() {
            println!("[script] bind_set: 动作名不能为空");
            return false;
        }
        let Some(canonical) = canonical_bind_input(input) else {
            println!(
                "[script] bind_set: 未知输入 `{input}`（键盘名 / mouse_left / mouse_right / mouse_middle / mouse_back / mouse_forward）"
            );
            return false;
        };
        c.bindings
            .borrow_mut()
            .insert(action.to_string(), canonical);
        true
    });

    let c = ctx.clone();
    engine.register_fn("action_pressed", move |action: &str| -> bool {
        action_pressed(&c, action)
    });

    let c = ctx.clone();
    engine.register_fn("action_down", move |action: &str| -> bool {
        action_down(&c, action)
    });

    let c = ctx.clone();
    engine.register_fn("action_released", move |action: &str| -> bool {
        action_released(&c, action)
    });

    // 录制用：返回本帧刚按下的键 / 鼠标键规范名（没有则空串）。
    // 鼠标优先（点一下即录），随后按枚举顺序扫键盘；设置页绑定行据此录入新键位。
    // Esc 快捷键接管：默认 true（引擎直接退出）；流程脚本在 on_start 调 `set_escape_exit(false)`
    // 后 Esc 只进输入层，由脚本决定返回 / 关闭暂停菜单 / 暂停菜单唤出等行为。
    let c = ctx.clone();
    engine.register_fn("set_escape_exit", move |on: bool| -> bool {
        c.escape_exit.set(on);
        true
    });

    let c = ctx.clone();
    engine.register_fn("input_capture", move || -> String {
        let state = c.input.borrow();
        for index in 0..r3e_core::input::MOUSE_BUTTON_COUNT {
            if state.mouse_pressed(index) {
                if let Some(name) = mouse_bind_name(index) {
                    return name.to_string();
                }
            }
        }
        for index in 0..r3e_core::input::KEY_COUNT {
            if let Some(key) = KeyCode::from_index(index) {
                if state.keyboard.pressed(key) {
                    return key.name().to_string();
                }
            }
        }
        String::new()
    });
}
