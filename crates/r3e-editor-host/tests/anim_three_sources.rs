//! 动画诊断面「三源一致」的契约（M2-F05）。
//!
//! 三源指：①`cmd_spec` 的 `rpc` 字段（命令表）；②`RPC_METHODS`（跨进程方法表）；
//! ③`dispatch` 里的 `anim.*` 臂（真正把 JSON 参数解成 trait 调用的那一层）。
//! 三者任缺一处，能力清单就会漂：①有而②无 = 命令表吹牛；②有而③无 = 方法永远
//! 落到 `_` 兜底；③有而①②无 = 隐藏入口。本文件在**同一个 crate** 里断言三者对齐
//! ——`r3e-core` 与 `r3e-protocol` 各自都不允许依赖对方（`xtask/dep_rules.json`），
//! 只有宿主侧能同时看到两边。
//!
//! 桩宿主只点亮 `anim_*` 两条，其余一律走 trait 缺省实现：`dispatch` 若没有对应臂，
//! 调用会落到兜底并返回 `METHOD_NOT_FOUND`，`called` 保持为空，断言当场失败。

use r3e_core::cmd_spec;
use r3e_editor::{
    dispatch, AnimApi, AssetApi, EngineApi, EngineInfo, NavApi, ParticleApi, PrefabApi, Request,
    RpcFailure, INVALID_PARAMS, JSONRPC, RPC_METHODS,
};
use serde_json::{json, Value};

/// 记录「被 dispatch 真正调到过」的次数与参数。
#[derive(Default)]
struct Stub {
    events: usize,
    ik_instances: Vec<String>,
}

impl EngineApi for Stub {
    fn info(&mut self) -> EngineInfo {
        unimplemented!("本测试不查 info")
    }
}

impl NavApi for Stub {}
impl PrefabApi for Stub {}
impl AssetApi for Stub {}
impl ParticleApi for Stub {}

impl AnimApi for Stub {
    fn anim_events(
        &mut self,
        instance: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Value, RpcFailure> {
        self.events += 1;
        Ok(json!({
            "count": 0,
            "overflow": 0,
            "events": [],
            "seen_instance": instance,
            "seen_limit": limit,
        }))
    }

    fn anim_ik(&mut self, instance: &str) -> Result<Value, RpcFailure> {
        self.ik_instances.push(instance.to_string());
        Ok(json!({ "instance": instance, "chains": [], "stats": {} }))
    }
}

fn request(method: &str, params: Value) -> Request {
    Request {
        jsonrpc: JSONRPC.to_string(),
        id: Some(json!(1)),
        method: method.to_string(),
        params,
    }
}

/// 三源一致：命令表的 `rpc` 集合 = 方法表新增项 = dispatch 真有臂。
#[test]
fn anim_rpc_sources_agree_with_dispatch() {
    // ① 命令表：F05 六条的 `rpc` 恰两条。
    let spec_rpcs: Vec<&str> = cmd_spec::all()
        .filter(|spec| spec.since == "M2-F05")
        .filter_map(|spec| spec.rpc)
        .collect();
    assert_eq!(
        spec_rpcs,
        vec!["anim.events", "anim.ik"],
        "命令表的 rpc 字段应与 anim 两条对齐"
    );

    // ② 方法表：两条都在 `RPC_METHODS`（点分小写，不能带下划线）。
    for method in &spec_rpcs {
        assert!(
            RPC_METHODS.contains(method),
            "`{method}` 在命令表登记了 rpc，却不在 RPC_METHODS 里"
        );
    }

    // ③ dispatch 臂：两条都真的路由到 `AnimApi`（而不是落到 `_` 兜底）。
    let mut api = Stub::default();

    let res = dispatch(&mut api, &request("anim.events", json!({ "limit": 3 })));
    assert!(
        res.error.is_none(),
        "`anim.events` 应派发成功，实得 {:?}",
        res.error
    );
    assert_eq!(api.events, 1, "`anim.events` 应打到宿主实现");
    let result = res.result.expect("应有回包");
    assert_eq!(
        result["seen_limit"],
        json!(3),
        "`limit` 应解成 usize 传给宿主"
    );

    let res = dispatch(
        &mut api,
        &request("anim.ik", json!({ "instance": "demo/walk" })),
    );
    assert!(
        res.error.is_none(),
        "`anim.ik` 应派发成功，实得 {:?}",
        res.error
    );
    assert_eq!(
        api.ik_instances,
        vec!["demo/walk".to_string()],
        "`instance` 应原样传给宿主"
    );

    // `anim.ik` 的 `instance` 是必填：缺了在 dispatch 层就拒，不惊动宿主。
    let res = dispatch(&mut api, &request("anim.ik", json!({})));
    let err = res.error.expect("缺 `instance` 应报错");
    assert_eq!(err.code, INVALID_PARAMS);
    assert_eq!(api.ik_instances.len(), 1, "参数非法时不应再调宿主实现");
}
