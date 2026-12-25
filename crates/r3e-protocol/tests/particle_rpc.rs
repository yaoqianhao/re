//! `particle.*` 六条的传输层契约（阶段 3 T2b）。
//!
//! 协议层对这六条 RPC 的职责只有三件事，逐条锁死：
//!
//! 1. **参数形状**：`effect` 必填非空；`node` / `backend` 三态（省略 / `null` 走缺省，
//!    空串一律拒）；后五条必须给 `index`（缺省不是「默认第 0 个」）。
//! 2. **透传**：形状合法就原样交给宿主，协议层不替 `ParticleSystem` 判
//!    intensity / 溶解的范围——同一套规则抄两份必然静默失配。
//! 3. **失败码不合并**：序号越界 / 范围越界 / 文件不存在由宿主回 `INVALID_PARAMS`，
//!    协议层原样带回；本层自己判出的参数错误也用同一个码，调用方只需看 `data` / `message`。
//!
//! 方法名大小写不敏感（`Particle.Spawn` ≡ `particle.spawn`）由 `dispatch` 统一归一。

use r3e_protocol::*;
use serde_json::{json, Value};

/// 只关心 `particle.*` 的桩：记录收到的参数，可选地按指定错误码失败。
#[derive(Default)]
struct ParticleStub {
    seen_spawn: Option<(String, Option<String>, Option<String>)>,
    seen: Vec<(String, u32)>,
    seen_intensity: Option<(u32, f32)>,
    seen_dissolve: Option<(u32, f32, Option<f32>)>,
    seen_paused: Option<(u32, bool)>,
    fail_with: Option<RpcFailure>,
}

impl EngineApi for ParticleStub {
    fn info(&mut self) -> EngineInfo {
        unimplemented!("本测试不查 info")
    }
}

impl NavApi for ParticleStub {}
impl PrefabApi for ParticleStub {}
impl AnimApi for ParticleStub {}
impl AssetApi for ParticleStub {}

impl ParticleApi for ParticleStub {
    fn particle_spawn(
        &mut self,
        effect: &str,
        node: Option<&str>,
        backend: Option<&str>,
    ) -> Result<Value, RpcFailure> {
        self.seen_spawn = Some((
            effect.to_string(),
            node.map(str::to_string),
            backend.map(str::to_string),
        ));
        if let Some(failure) = self.fail_with.clone() {
            return Err(failure);
        }
        Ok(
            json!({ "index": 3, "effect": effect, "node": node, "backend": backend, "instances": 4 }),
        )
    }

    fn particle_stop(&mut self, index: u32) -> Result<Value, RpcFailure> {
        self.seen.push(("stop".to_string(), index));
        Ok(json!({ "index": index, "stopped": true, "instances": 1 }))
    }

    fn particle_destroy(&mut self, index: u32) -> Result<Value, RpcFailure> {
        self.seen.push(("destroy".to_string(), index));
        Ok(json!({ "index": index, "destroyed": true, "instances": 0 }))
    }

    fn particle_set_intensity(&mut self, index: u32, value: f32) -> Result<Value, RpcFailure> {
        self.seen_intensity = Some((index, value));
        if let Some(failure) = self.fail_with.clone() {
            return Err(failure);
        }
        Ok(json!({ "index": index, "intensity": value }))
    }

    fn particle_set_dissolve(
        &mut self,
        index: u32,
        amount: f32,
        edge: Option<f32>,
    ) -> Result<Value, RpcFailure> {
        self.seen_dissolve = Some((index, amount, edge));
        Ok(json!({ "index": index, "amount": amount, "edge": edge }))
    }

    fn particle_set_paused(&mut self, index: u32, paused: bool) -> Result<Value, RpcFailure> {
        self.seen_paused = Some((index, paused));
        Ok(json!({ "index": index, "paused": paused }))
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

fn error_code(res: &Response) -> Option<i32> {
    res.error.as_ref().map(|e| e.code)
}

/// `particle.spawn`：参数透传 + 三态 + 空串拒绝。
#[test]
fn particle_spawn_forwards_params_and_rejects_empty_names() {
    let mut api = ParticleStub::default();
    // 方法名大小写不敏感：归一后仍是 `particle.spawn`。
    let res = dispatch(
        &mut api,
        &request(
            "Particle.Spawn",
            json!({ "effect": "assets/fx/a.ron", "node": "root", "backend": "wgpu" }),
        ),
    );
    assert!(res.error.is_none(), "不应报错: {:?}", res.error);
    assert_eq!(
        api.seen_spawn,
        Some((
            "assets/fx/a.ron".to_string(),
            Some("root".to_string()),
            Some("wgpu".to_string())
        )),
        "三个字段应原样交给宿主"
    );
    assert_eq!(res.result.unwrap()["index"], json!(3), "宿主回包应原样带回");

    // 省略 `node` / `backend` = 走宿主缺省。
    let mut api = ParticleStub::default();
    let res = dispatch(
        &mut api,
        &request("particle.spawn", json!({ "effect": "a.ron" })),
    );
    assert!(res.error.is_none());
    assert_eq!(
        api.seen_spawn,
        Some(("a.ron".to_string(), None, None)),
        "缺省的两个可选参数应传 None"
    );

    // 缺 `effect` / 空串：都是调用错误。
    for params in [
        json!({}),
        json!({ "effect": "" }),
        json!({ "effect": "  " }),
    ] {
        let mut api = ParticleStub::default();
        let res = dispatch(&mut api, &request("particle.spawn", params.clone()));
        assert_eq!(
            error_code(&res),
            Some(INVALID_PARAMS),
            "`{params}` 应回参数错误"
        );
        assert!(api.seen_spawn.is_none(), "参数不合法时不该调到宿主");
    }

    // 显式空串的 `node` / `backend` 也要在协议层挡住。
    for params in [
        json!({ "effect": "a.ron", "node": "" }),
        json!({ "effect": "a.ron", "backend": "" }),
    ] {
        let mut api = ParticleStub::default();
        let res = dispatch(&mut api, &request("particle.spawn", params.clone()));
        assert_eq!(
            error_code(&res),
            Some(INVALID_PARAMS),
            "`{params}` 应回参数错误"
        );
    }
}

/// 序号寻址五条：`index` 必填且必须是整数，`value` / `amount` / `paused` 同理。
#[test]
fn particle_index_commands_require_integer_index() {
    let mut api = ParticleStub::default();
    let res = dispatch(&mut api, &request("particle.stop", json!({ "index": 2 })));
    assert!(res.error.is_none());
    assert_eq!(api.seen, vec![("stop".to_string(), 2)]);
    assert_eq!(res.result.unwrap()["stopped"], json!(true));

    let mut api = ParticleStub::default();
    dispatch(
        &mut api,
        &request("particle.destroy", json!({ "index": 0 })),
    );
    assert_eq!(api.seen, vec![("destroy".to_string(), 0)]);

    // 缺 `index` / 小数 / 负数 / 字符串：一律参数错误，且不落到宿主。
    for params in [
        json!({}),
        json!({ "index": 1.5 }),
        json!({ "index": -1 }),
        json!({ "index": "0" }),
    ] {
        let mut api = ParticleStub::default();
        let res = dispatch(&mut api, &request("particle.stop", params.clone()));
        assert_eq!(
            error_code(&res),
            Some(INVALID_PARAMS),
            "`{params}` 应回参数错误"
        );
        assert!(api.seen.is_empty(), "`{params}` 不该调到宿主");
    }
}

/// `particle.setintensity` / `setdissolve` / `setpaused`：数值与布尔形状。
#[test]
fn particle_value_commands_parse_numbers_and_flags() {
    let mut api = ParticleStub::default();
    let res = dispatch(
        &mut api,
        &request("particle.setintensity", json!({ "index": 1, "value": 2.5 })),
    );
    assert!(res.error.is_none(), "{:?}", res.error);
    assert_eq!(api.seen_intensity, Some((1, 2.5)));
    assert_eq!(res.result.unwrap()["intensity"], json!(2.5));

    // `value` 缺失 / 非数字：参数错误。
    for params in [
        json!({ "index": 1 }),
        json!({ "index": 1, "value": "high" }),
    ] {
        let mut api = ParticleStub::default();
        let res = dispatch(&mut api, &request("particle.setintensity", params.clone()));
        assert_eq!(error_code(&res), Some(INVALID_PARAMS), "`{params}`");
        assert!(api.seen_intensity.is_none(), "参数不合法时不该调到宿主");
    }

    // 溶解：`edge` 省略与显式 `null` 都表示「保留 RON 原值」。
    let mut api = ParticleStub::default();
    let res = dispatch(
        &mut api,
        &request("particle.setdissolve", json!({ "index": 0, "amount": 0.4 })),
    );
    assert!(res.error.is_none());
    assert_eq!(api.seen_dissolve, Some((0, 0.4, None)));
    assert_eq!(res.result.unwrap()["edge"], Value::Null);

    let mut api = ParticleStub::default();
    dispatch(
        &mut api,
        &request(
            "particle.setdissolve",
            json!({ "index": 0, "amount": 0.4, "edge": null }),
        ),
    );
    assert_eq!(
        api.seen_dissolve,
        Some((0, 0.4, None)),
        "显式 null 等同省略"
    );

    let mut api = ParticleStub::default();
    dispatch(
        &mut api,
        &request(
            "particle.setdissolve",
            json!({ "index": 0, "amount": 0.4, "edge": 0.15 }),
        ),
    );
    assert_eq!(api.seen_dissolve, Some((0, 0.4, Some(0.15))));

    // 暂停：缺 `paused` / 非布尔都拒。
    let mut api = ParticleStub::default();
    dispatch(
        &mut api,
        &request("particle.setpaused", json!({ "index": 3, "paused": true })),
    );
    assert_eq!(api.seen_paused, Some((3, true)));

    for params in [
        json!({ "index": 3 }),
        json!({ "index": 3, "paused": "yes" }),
    ] {
        let mut api = ParticleStub::default();
        let res = dispatch(&mut api, &request("particle.setpaused", params.clone()));
        assert_eq!(error_code(&res), Some(INVALID_PARAMS), "`{params}`");
        assert!(api.seen_paused.is_none());
    }
}

/// 宿主的拒绝码原样带回：协议层不把「序号越界」改写成别的错误。
#[test]
fn particle_host_failure_code_is_forwarded() {
    let mut api = ParticleStub {
        fail_with: Some(RpcFailure::invalid_params("particle index 9 out of range")),
        ..Default::default()
    };
    let res = dispatch(
        &mut api,
        &request("particle.setintensity", json!({ "index": 9, "value": 1.0 })),
    );
    assert_eq!(error_code(&res), Some(INVALID_PARAMS));
    let error = res.error.unwrap();
    assert!(
        error.message.contains("index 9"),
        "宿主的原因必须原样带出：{}",
        error.message
    );
}

/// 六条方法都登记在 `RPC_METHODS` 里（方法表是跨进程能力的权威清单）。
#[test]
fn particle_methods_are_declared() {
    for method in [
        "particle.spawn",
        "particle.stop",
        "particle.destroy",
        "particle.setintensity",
        "particle.setdissolve",
        "particle.setpaused",
    ] {
        assert!(
            RPC_METHODS.contains(&method),
            "`{method}` 必须登记进 RPC_METHODS"
        );
        assert!(is_known_method(method), "客户端本地校验应认 `{method}`");
    }
    // 反向：没有 `particle.set` 这种含糊入口，也没有带下划线的写法（归一化会把
    // 下划线删掉，带下划线的名字永远匹配不上）。
    assert!(!RPC_METHODS.contains(&"particle.set"));
    assert!(!RPC_METHODS.contains(&"particle_set_intensity"));
}
