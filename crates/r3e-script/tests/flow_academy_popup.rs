//! P8：演示场景新手引导「声学材质推导表」弹窗（scripts/flow_opening.rhai）。
//!
//! 锁四件事：
//! ① 进入演示场景（assets/scene.json）默认弹出，正文从引擎材质表实时生成（含显式 / 推导来源）；
//! ② G / 回车可关闭，再按 G 重新打开；
//! ③ Esc 打开暂停菜单时弹窗自动收起；
//! ④ 材质表数值与光学推导公式一致（brushed_metal → 0% / 100%）。

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use r3e_core::{InputState, KeyCode};
use r3e_doc::Document;
use r3e_physics::{Physics, PhysicsFacade};
use r3e_script::ScriptHost;

struct Fixture {
    host: ScriptHost,
    input: Rc<RefCell<InputState>>,
    time: f64,
    frame: u64,
}

impl Fixture {
    fn new() -> Self {
        let src = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/scene.json"
        ))
        .expect("读取演示场景");
        let scene = r3e_doc::parse_scene(&src).expect("演示场景应能解析");
        let doc = Rc::new(RefCell::new(Document::new(scene)));
        let physics = Rc::new(RefCell::new(Physics::new()));
        let input = Rc::new(RefCell::new(InputState::default()));
        let mut host = ScriptHost::new(doc, PhysicsFacade::wrap(physics), input.clone());
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/flow_opening.rhai");
        host.load_file(&path).expect("生成脚本应能载入");
        Fixture {
            host,
            input,
            time: 0.0,
            frame: 0,
        }
    }

    fn tick(&mut self) {
        self.frame += 1;
        self.time += 1.0 / 60.0;
        self.host.tick(1.0 / 60.0, self.time, self.frame, 60.0);
    }

    fn press(&mut self, key: KeyCode) {
        self.input.borrow_mut().keyboard.set(key, true);
        self.tick();
        self.input.borrow_mut().end_frame();
        self.input.borrow_mut().keyboard.set(key, false);
        self.input.borrow_mut().end_frame();
    }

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
fn academy_derivation_popup_opens_on_scene_and_toggles_with_g() {
    let mut f = Fixture::new();
    f.tick();
    assert_eq!(f.eval_string("scene_id"), "game", "应进入演示场景节点");
    assert!(f.eval_bool("academy_open"), "进入场景默认弹出推导表");

    let body = f.eval_string(r#"text_content("flow_ac_body")"#);
    for needle in [
        "concrete",
        "stone_pillar",
        "brushed_metal",
        "matte_wood",
        "gloss_ceramic",
        "材质定义",
        "光学自动推导",
        "方案一 auto：光学自动推导",
        "12% / 95%",
        "25% / 75%",
        "0% / 100%",
        "节点 ground 生效声学来源：材质定义",
    ] {
        assert!(body.contains(needle), "推导表应包含 `{needle}`：\n{body}");
    }
    assert!(
        f.eval_bool(r#"text_exists("flow_ac_title") && text_exists("flow_ac_hint")"#),
        "弹窗标题 / 提示文本应存在"
    );

    // G 关闭，再按 G 重新打开
    f.press(KeyCode::G);
    assert!(!f.eval_bool("academy_open"), "按 G 应关闭推导表");
    f.press(KeyCode::G);
    assert!(f.eval_bool("academy_open"), "再按 G 应重新打开推导表");

    // 回车关闭
    f.press(KeyCode::Enter);
    assert!(!f.eval_bool("academy_open"), "回车应关闭推导表");

    // G 重新打开后按 Esc 打开暂停菜单：弹窗自动收起
    f.press(KeyCode::G);
    assert!(f.eval_bool("academy_open"));
    f.press(KeyCode::Escape);
    assert!(f.eval_bool("pause_open"), "Esc 应打开暂停菜单");
    assert!(!f.eval_bool("academy_open"), "打开暂停菜单时推导表应收起");
}
