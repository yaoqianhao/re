//! 动作键位绑定（`bind_get` / `bind_set` / `action_*` / `input_capture`）的脚本侧行为测试。
//!
//! 锁五件事：
//! ① 默认绑定齐全（confirm=enter / back=backspace / 方向键），未知动作返回空串；
//! ② `bind_set` 规范化输入名（return→enter、别名鼠标键），未知输入 / 空动作返回 false；
//! ③ `action_pressed` / `action_down` / `action_released` 按绑定表分派到键盘与鼠标；
//! ④ `input_capture` 返回本帧刚按下的键 / 鼠标键规范名（鼠标优先）；
//! ⑤ 绑定表挂在宿主上：脚本重新载入后自定义绑定仍然保留。

use r3e_physics::PhysicsFacade;
use std::cell::RefCell;
use std::rc::Rc;

use r3e_core::{InputState, KeyCode, Scene};
use r3e_doc::Document;
use r3e_physics::Physics;
use r3e_script::ScriptHost;

struct Fixture {
    host: ScriptHost,
    input: Rc<RefCell<InputState>>,
}

fn fixture() -> Fixture {
    let scene = Rc::new(RefCell::new(Document::new(Scene::new())));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    let host = ScriptHost::new(scene, PhysicsFacade::wrap(physics), input.clone());
    Fixture { host, input }
}

impl Fixture {
    fn eval_bool(&mut self, src: &str) -> bool {
        self.host
            .eval(src)
            .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"))
            .as_bool()
            .unwrap_or_else(|_| panic!("{src} 应返回布尔"))
    }

    fn eval_string(&mut self, src: &str) -> String {
        self.host
            .eval(src)
            .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"))
            .into_string()
            .unwrap_or_else(|_| panic!("{src} 应返回字符串"))
    }
}

#[test]
fn default_bindings_are_complete_and_unknown_action_is_empty() {
    let mut f = fixture();
    assert_eq!(f.eval_string(r#"bind_get("confirm")"#), "enter");
    assert_eq!(f.eval_string(r#"bind_get("back")"#), "backspace");
    assert_eq!(f.eval_string(r#"bind_get("up")"#), "up");
    assert_eq!(f.eval_string(r#"bind_get("down")"#), "down");
    assert_eq!(f.eval_string(r#"bind_get("left")"#), "left");
    assert_eq!(f.eval_string(r#"bind_get("right")"#), "right");
    assert_eq!(f.eval_string(r#"bind_get("ghost")"#), "");
    // 未绑定的动作永远不触发
    assert!(!f.eval_bool(r#"action_pressed("ghost")"#));
    assert!(!f.eval_bool(r#"action_down("ghost")"#));
    assert!(!f.eval_bool(r#"action_released("ghost")"#));
}

#[test]
fn bind_set_normalizes_names_and_rejects_unknown_inputs() {
    let mut f = fixture();
    assert!(f.eval_bool(r#"bind_set("confirm", "F")"#));
    assert_eq!(f.eval_string(r#"bind_get("confirm")"#), "f");
    // 键盘别名规范成 KeyCode 名
    assert!(f.eval_bool(r#"bind_set("confirm", "return")"#));
    assert_eq!(f.eval_string(r#"bind_get("confirm")"#), "enter");
    assert!(f.eval_bool(r#"bind_set("confirm", "esc")"#));
    assert_eq!(f.eval_string(r#"bind_get("confirm")"#), "escape");
    // 鼠标键名保留 mouse_ 前缀，与方向键 left / right 区分
    assert!(f.eval_bool(r#"bind_set("confirm", "mouse_left")"#));
    assert_eq!(f.eval_string(r#"bind_get("confirm")"#), "mouse_left");
    assert!(f.eval_bool(r#"bind_set("confirm", "mouse_forward")"#));
    assert_eq!(f.eval_string(r#"bind_get("confirm")"#), "mouse_forward");
    // 未知输入 / 空动作：返回 false 且不改原值
    assert!(!f.eval_bool(r#"bind_set("confirm", "not_a_key")"#));
    assert_eq!(f.eval_string(r#"bind_get("confirm")"#), "mouse_forward");
    assert!(!f.eval_bool(r#"bind_set("confirm", "mouse_99")"#));
    assert!(!f.eval_bool(r#"bind_set("", "f")"#));
    assert_eq!(f.eval_string(r#"bind_get("confirm")"#), "mouse_forward");
}

#[test]
fn actions_follow_keyboard_binding_edges() {
    let mut f = fixture();
    assert!(f.eval_bool(r#"bind_set("confirm", "f")"#));
    {
        let mut input = f.input.borrow_mut();
        input.keyboard.set(KeyCode::Enter, true);
    }
    // 旧键 enter 已解绑：不再触发 confirm
    assert!(!f.eval_bool(r#"action_pressed("confirm")"#));
    {
        let mut input = f.input.borrow_mut();
        input.keyboard.set(KeyCode::F, true);
    }
    assert!(f.eval_bool(r#"action_pressed("confirm")"#));
    assert!(f.eval_bool(r#"action_down("confirm")"#));
    assert!(!f.eval_bool(r#"action_released("confirm")"#));
    // 帧末清边沿：仍按住 → down 为真、pressed 为假
    f.input.borrow_mut().end_frame();
    assert!(!f.eval_bool(r#"action_pressed("confirm")"#));
    assert!(f.eval_bool(r#"action_down("confirm")"#));
    // 松开 → released 只在翻转帧为真
    f.input.borrow_mut().keyboard.set(KeyCode::F, false);
    assert!(f.eval_bool(r#"action_released("confirm")"#));
    assert!(!f.eval_bool(r#"action_down("confirm")"#));
}

#[test]
fn actions_follow_mouse_binding_edges() {
    let mut f = fixture();
    assert!(f.eval_bool(r#"bind_set("confirm", "mouse_left")"#));
    f.input.borrow_mut().set_mouse_button(0, true);
    assert!(f.eval_bool(r#"action_pressed("confirm")"#));
    assert!(f.eval_bool(r#"action_down("confirm")"#));
    assert!(!f.eval_bool(r#"action_released("confirm")"#));
    f.input.borrow_mut().end_frame();
    f.input.borrow_mut().set_mouse_button(0, false);
    assert!(f.eval_bool(r#"action_released("confirm")"#));
    assert!(!f.eval_bool(r#"action_down("confirm")"#));
    // 右键不影响左键绑定
    f.input.borrow_mut().set_mouse_button(1, true);
    assert!(!f.eval_bool(r#"action_pressed("confirm")"#));
}

#[test]
fn input_capture_returns_canonical_pressed_input() {
    let mut f = fixture();
    assert_eq!(f.eval_string("input_capture()"), "");
    {
        let mut input = f.input.borrow_mut();
        input.keyboard.set(KeyCode::F, true);
    }
    assert_eq!(f.eval_string("input_capture()"), "f");
    // 边沿清掉后不再捕获
    f.input.borrow_mut().end_frame();
    assert_eq!(f.eval_string("input_capture()"), "");
    // 鼠标优先于键盘
    {
        let mut input = f.input.borrow_mut();
        input.keyboard.set(KeyCode::G, true);
        input.set_mouse_button(1, true);
    }
    assert_eq!(f.eval_string("input_capture()"), "mouse_right");
    // 边沿只在本帧有效：帧末清掉后需要重新按下才会再捕获
    f.input.borrow_mut().end_frame();
    assert_eq!(f.eval_string("input_capture()"), "");
    {
        let mut input = f.input.borrow_mut();
        input.set_mouse_button(1, false);
        input.keyboard.set(KeyCode::G, false);
        input.keyboard.set(KeyCode::G, true);
    }
    assert_eq!(f.eval_string("input_capture()"), "g");
    // 方向键的规范名就是 up / down / left / right（不是 mouse_*）
    f.input.borrow_mut().end_frame();
    f.input.borrow_mut().keyboard.set(KeyCode::ArrowLeft, true);
    assert_eq!(f.eval_string("input_capture()"), "left");
}

#[test]
fn escape_exit_and_world_pause_control_engine() {
    let mut f = fixture();
    // 默认 Esc 仍由引擎快捷键直接退出
    assert!(f.host.escape_exit_enabled());
    assert!(f.eval_bool("set_escape_exit(false)"));
    assert!(!f.host.escape_exit_enabled());
    assert!(f.eval_bool("set_escape_exit(true)"));
    assert!(f.host.escape_exit_enabled());
    // 重载脚本后恢复默认（脚本需在 on_start 重新声明接管 Esc）
    assert!(f.eval_bool("set_escape_exit(false)"));
    f.host
        .load_str("fn on_start() {}\nfn on_update(dt) {}\n", "escape.rhai")
        .expect("重载脚本应成功");
    assert!(f.host.escape_exit_enabled());
    // 暂停菜单：set_world_paused 走场景命令队列
    assert!(f.eval_bool("set_world_paused(true)"));
    assert_eq!(
        f.host.take_scene_command(),
        Some(r3e_core::SceneCommand::world_set_paused(true))
    );
    assert!(f.eval_bool("set_world_paused(false)"));
    assert_eq!(
        f.host.take_scene_command(),
        Some(r3e_core::SceneCommand::world_set_paused(false))
    );
}

#[test]
fn bindings_survive_script_reload() {
    let mut f = fixture();
    assert!(f.eval_bool(r#"bind_set("confirm", "f")"#));
    assert!(f.eval_bool(r#"bind_set("back", "mouse_right")"#));
    f.host
        .load_str("fn on_start() {}\nfn on_update(dt) {}\n", "reload.rhai")
        .expect("重载脚本应成功");
    assert_eq!(f.eval_string(r#"bind_get("confirm")"#), "f");
    assert_eq!(f.eval_string(r#"bind_get("back")"#), "mouse_right");
    // 未改过的动作仍是默认值
    assert_eq!(f.eval_string(r#"bind_get("up")"#), "up");
}
