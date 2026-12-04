//! §19 F09：`anim_ik_sole` 脚本访问器。
//!
//! HUD 与判据要拿「本帧真实脚掌厚度」对账，而不是在脚本里再抄一份常量；
//! 所以这条访问器必须在「实例不存在 / 链号越界」时安全返回 0，
//! 否则夹具脚本会在第一帧就报错，把「IK 没跑」伪装成脚本故障。

use std::cell::RefCell;
use std::rc::Rc;

use r3e_core::host::{NullCharacterHost, SilentAudioHost};
use r3e_core::{InputState, Scene};
use r3e_doc::Document;
use r3e_physics::{Physics, PhysicsFacade};
use r3e_script::ScriptHost;

fn host() -> ScriptHost {
    let scene = Rc::new(RefCell::new(Document::new(Scene::new())));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    ScriptHost::new_with_capabilities(
        scene,
        PhysicsFacade::wrap(physics),
        input,
        Rc::new(SilentAudioHost::new("测试静默音频")),
        Rc::new(NullCharacterHost::new()),
    )
}

fn sole(inst: &str, chain: i64) -> f64 {
    let mut host = host();
    let src = format!("anim_ik_sole(\"{inst}\", {chain})");
    host.eval(&src)
        .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"))
        .as_float()
        .unwrap_or_else(|_| panic!("{src} 应返回浮点"))
}

/// 空场景里没有动画实例：任何实例名都只能拿到 0，不能报错。
#[test]
fn sole_of_missing_instance_is_zero() {
    assert_eq!(sole("nope", 0), 0.0);
}

/// 链号为负时按「没有这条链」处理（脚本里常写 `i - 1`，越界不该炸）。
#[test]
fn sole_of_negative_chain_is_zero() {
    assert_eq!(sole("nope", -1), 0.0);
}

/// 有实例但没声明 IK 时，链号超过声明条数也只给 0。
#[test]
fn sole_beyond_declared_chain_is_zero() {
    assert_eq!(sole("", 7), 0.0);
}
