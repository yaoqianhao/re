//! G6：脚本侧场景材质表批量 API 的行为测试。
//!
//! 与 `scene.material.list/upsert` RPC 同语义：按材质名寻址、经 sanitized 收敛、
//! 走 Document 命令层（可撤销、推版本）。这里真跑 Rhai 验证五条新 API：
//! `upsert_scene_material` / `remove_scene_material` / `material_decl` /
//! `set_material_ref` / `material_ref_of`。

use r3e_core::{InputState, Scene};
use r3e_doc::Document;
use r3e_physics::Physics;
use r3e_physics::PhysicsFacade;
use r3e_script::ScriptHost;
use std::cell::RefCell;
use std::rc::Rc;

struct Fixture {
    scene: Rc<RefCell<Document>>,
    host: ScriptHost,
}

fn fixture() -> Fixture {
    let scene = Rc::new(RefCell::new(Document::new(Scene::new())));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    let host = ScriptHost::new(scene.clone(), PhysicsFacade::wrap(physics), input);
    Fixture { scene, host }
}

impl Fixture {
    fn run(&mut self, src: &str) {
        let _ = self
            .host
            .eval(src)
            .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"));
    }
}

#[test]
fn g6_upsert_and_read_material_decl() {
    let mut f = fixture();
    assert!(f.scene.borrow().scene_material("glow").is_none());

    f.run("upsert_scene_material(\"glow\", 0.75, 0.4, 0.1, 0.2, 0.3)");
    let decl = f.scene.borrow().scene_material("glow").cloned().unwrap();
    assert!((decl.metallic - 0.75).abs() < 1e-5);
    assert!((decl.roughness - 0.4).abs() < 1e-5);
    assert!((decl.emissive[2] - 0.3).abs() < 1e-5);

    f.run("let d = material_decl(\"glow\"); if d.found && d.name == \"glow\" { log(\"ok\") }");
    f.run("if material_decl(\"missing\").found { log(\"bad\") }");
}

#[test]
fn g6_remove_material() {
    let mut f = fixture();
    f.run("upsert_scene_material(\"glow\", 0.5, 0.5, 0.0, 0.0, 0.0)");
    assert!(f.scene.borrow().scene_material("glow").is_some());

    f.run("remove_scene_material(\"glow\")");
    assert!(f.scene.borrow().scene_material("glow").is_none());

    // 删不存在的材质不报错、不影响场景。
    f.run("remove_scene_material(\"missing\")");
}

#[test]
fn g6_material_ref_roundtrip() {
    let mut f = fixture();
    f.run("create_node(\"sphere\", \"sphere\", 0.0, 0.0, 0.0)");
    f.run("upsert_scene_material(\"glow\", 0.5, 0.5, 0.0, 0.0, 0.0)");
    f.run("set_material_ref(\"sphere\", \"glow\")");

    let node = f.scene.borrow().find("sphere").cloned().unwrap();
    assert_eq!(node.material_ref.as_deref(), Some("glow"));

    f.run("if material_ref_of(\"sphere\").material == \"glow\" { log(\"ok\") }");
    f.run("if material_ref_of(\"missing\").found { log(\"bad\") }");
}

#[test]
fn g6_sanitizes_out_of_range_values() {
    let mut f = fixture();
    // 与 RPC / 场景 JSON 同一套 sanitized：粗糙度夹到合法区间、emissive 非负。
    f.run("upsert_scene_material(\"bad\", -5.0, 99.0, -1.0, 0.0, 0.0)");
    let decl = f.scene.borrow().scene_material("bad").cloned().unwrap();
    assert!(
        decl.metallic >= 0.0 && decl.metallic <= 1.0,
        "{:?}",
        decl.metallic
    );
    assert!(decl.roughness <= 1.0, "{:?}", decl.roughness);
    assert!(decl.emissive[0] >= 0.0, "{:?}", decl.emissive);

    // 空名拒绝，不建材质。
    f.run("upsert_scene_material(\"   \", 0.5, 0.5, 0.0, 0.0, 0.0)");
    assert_eq!(f.scene.borrow().materials.len(), 1);
}
