//! P4 legacy 退出：`character.*` 九条 RPC 已从协议表与派发链移除，
//! 调用一律落到 `METHOD_NOT_FOUND`（不触达宿主），同时脚本命令面无 legacy 入口。

use r3e_editor::*;
use serde_json::json;

const LEGACY_METHODS: [&str; 9] = [
    "character.create",
    "character.config",
    "character.step",
    "character.state",
    "character.teleport",
    "character.stats",
    "character.mode",
    "character.hover",
    "character.flight",
];

struct Stub;

impl EngineApi for Stub {
    fn info(&mut self) -> EngineInfo {
        unreachable!("未知方法不应触达宿主实现")
    }
}

impl NavApi for Stub {}
impl PrefabApi for Stub {}
impl AnimApi for Stub {}
impl AssetApi for Stub {}
impl ParticleApi for Stub {}

fn request(method: &str) -> Request {
    Request {
        jsonrpc: JSONRPC.to_string(),
        id: Some(json!(1)),
        method: method.to_string(),
        params: json!({}),
    }
}

fn assert_method_not_found(method: &str) {
    let mut api = Stub;
    let res: Response = dispatch(&mut api, &request(method));
    let err = res.error.expect("已移除的 legacy 方法必须回错误");
    assert_eq!(
        err.code, METHOD_NOT_FOUND,
        "{method} 应回 METHOD_NOT_FOUND，实际 {} / {}",
        err.code, err.message
    );
}

#[test]
fn legacy_character_methods_are_absent_from_rpc_table() {
    for method in LEGACY_METHODS {
        assert!(
            !RPC_METHODS.contains(&method),
            "RPC_METHODS 不得再登记 {method}"
        );
    }
    assert_eq!(RPC_METHODS.len(), 97, "RPC 方法表应为 97 条（106 - 9）");
}

#[test]
fn dispatch_rejects_legacy_character_create() {
    assert_method_not_found("character.create");
}

#[test]
fn dispatch_rejects_legacy_character_config() {
    assert_method_not_found("character.config");
}

#[test]
fn dispatch_rejects_legacy_character_step() {
    assert_method_not_found("character.step");
}

#[test]
fn dispatch_rejects_legacy_character_state() {
    assert_method_not_found("character.state");
}

#[test]
fn dispatch_rejects_legacy_character_teleport() {
    assert_method_not_found("character.teleport");
}

#[test]
fn dispatch_rejects_legacy_character_stats() {
    assert_method_not_found("character.stats");
}

#[test]
fn dispatch_rejects_legacy_character_mode() {
    assert_method_not_found("character.mode");
}

#[test]
fn dispatch_rejects_legacy_character_hover() {
    assert_method_not_found("character.hover");
}

#[test]
fn dispatch_rejects_legacy_character_flight() {
    assert_method_not_found("character.flight");
}
