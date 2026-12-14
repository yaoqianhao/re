//! 关节脚本 API（D-1b 判据 9）：`create_joint` / `destroy_joint` / `joint_count`。
//!
//! 锁三件事：
//! ① 三个函数都注册，空场景直接调用不 panic；
//! ② 物理未启用时：`joint_count() == 0`，`create_joint` 返回 false（节点无刚体，
//!    与「物理关着」落同一分支），`destroy_joint` 同理——脚本不需要先判 enabled；
//! ③ 参数校验在脚本边界：未知 kind / 对端缺失 / 无刚体都打印原因并回 false。

use std::cell::RefCell;
use std::rc::Rc;

use r3e_core::host::{NullCharacterHost, SilentAudioHost};
use r3e_core::{InputState, Scene};
use r3e_doc::Document;
use r3e_physics::{Physics, PhysicsFacade};
use r3e_script::ScriptHost;

fn fixture() -> ScriptHost {
    let scene = Rc::new(RefCell::new(Document::new(Scene::new())));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    ScriptHost::new_with_full(
        scene,
        PhysicsFacade::wrap(physics),
        input,
        Rc::new(SilentAudioHost::new("测试静默音频")),
        Rc::new(NullCharacterHost::new()),
        Rc::new(r3e_core::host::NullTerrainHost::new()),
    )
}

fn eval(host: &mut ScriptHost, src: &str) -> rhai::Dynamic {
    host.eval(src)
        .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"))
}

fn run(host: &mut ScriptHost, src: &str) {
    let _ = eval(host, src);
}

#[test]
fn joint_script_api_safe_when_disabled() {
    let mut host = fixture();

    // 空场景下 joint_count 可调且为 0（物理未启用，走 NullPhysicsHost / 门禁双保险）
    assert_eq!(eval(&mut host, "joint_count()").as_int().unwrap(), 0);

    // create_joint：节点不存在 → false，不 panic
    assert!(!eval(&mut host, r#"create_joint("a", "b", "fixed")"#)
        .as_bool()
        .unwrap());

    // destroy_joint：无刚体 → false
    assert!(!eval(&mut host, r#"destroy_joint("a")"#).as_bool().unwrap());

    // 未知 kind：节点齐备但类型非法 → false（在脚本边界拦截，不进后端）
    run(
        &mut host,
        r#"create_node_at_origin("pend", "cube"); create_node_at_origin("anchor", "cube");"#,
    );
    assert!(
        !eval(&mut host, r#"create_joint("pend", "anchor", "helical")"#)
            .as_bool()
            .unwrap(),
        "未知 kind 必须被脚本边界拒绝"
    );

    // 关节计数始终为 0：上面所有失败路径都不得虚增计数
    assert_eq!(eval(&mut host, "joint_count()").as_int().unwrap(), 0);
}

#[test]
fn joint_script_api_reports_missing_bodies_individually() {
    let mut host = fixture();
    // 两个节点都在但没有刚体（物理未启用 attach 不到）——对端缺失要分别指名
    run(
        &mut host,
        r#"create_node_at_origin("pend", "cube"); create_node_at_origin("anchor", "cube");"#,
    );
    assert!(
        !eval(&mut host, r#"create_joint("pend", "anchor", "fixed")"#)
            .as_bool()
            .unwrap(),
        "两端无刚体时 create_joint 必须回 false"
    );
    assert_eq!(eval(&mut host, "joint_count()").as_int().unwrap(), 0);
}
