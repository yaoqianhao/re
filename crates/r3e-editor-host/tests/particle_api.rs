//! `particle.*` 宿主层语义（阶段 3 T2b）。
//!
//! 协议层已经验过「请求被路由到 `ParticleApi`」（`r3e-protocol/tests/particle_rpc.rs`），
//! 但路由到了不等于宿主侧语义正确。本文件用**真宿主** `LocalEngineApi` + 真
//! `ParticleSystem` 验四件事：
//!
//! 1. **序号口径**：spawn 回 0 基创建序号，后五条按序号寻址；
//! 2. **范围纪律**：intensity `0..=3`、溶解 `0..=1` 越界回 `INVALID_PARAMS` 而不是
//!    静默夹取；序号越界同样回参数错误并带序号；
//! 3. **stop 与 destroy 的差别**：stop 不缩表、destroy 缩表；
//! 4. **没有粒子系统时**（`particles: None`）回 `ENGINE_ERROR` 说明「未接入」，
//!    绝不假装 spawn 成功。
//!
//! 用真宿主而不是给 `ParticleApi` 写假实现：宿主层最容易出错的是「场景读借用 +
//! 粒子表写借用」同时存在的那段，假实现把这些全绕过了，测了个寂寞。

use std::cell::RefCell;
use std::rc::Rc;

use r3e_audio::Audio;
use r3e_core::{InputState, ObjectDesc, Scene};
use r3e_doc::Document;
use r3e_editor::{ParticleApi, ENGINE_ERROR, INVALID_PARAMS};
use r3e_editor_host::LocalEngineApi;
use r3e_physics::{Physics, PhysicsFacade};
use r3e_runtime::particle::ParticleSystem;
use r3e_runtime::time::FrameTimeStats;
use r3e_script::ScriptHost;
use serde_json::{json, Value};

/// 仓库里真实存在的效果资产（`docs/已完成/DISSOLVE_ACCEPTANCE.md` 用的同一份）。
const EFFECT: &str = "../../assets/quality/stage2/dissolve/dissolve_manual.ron";

fn effect_path() -> String {
    format!("{}/{}", env!("CARGO_MANIFEST_DIR"), EFFECT)
}

/// 宿主四件套 + 粒子系统（headless：无渲染器 / 无导航 / 无角色）。
struct Harness {
    scene: Rc<RefCell<Document>>,
    physics: Rc<RefCell<Physics>>,
    audio: Rc<RefCell<Audio>>,
    scripts: ScriptHost,
    particles: ParticleSystem,
}

impl Harness {
    fn new() -> Self {
        Self::with_scene(Scene::new())
    }

    /// 带一个名为 `emitter` 节点的场景（验「绑定节点」用）。
    fn with_emitter_node() -> Self {
        let mut scene = Scene::new();
        scene
            .spawn(ObjectDesc {
                name: "emitter".to_string(),
                mesh: Some("cube".to_string()),
                ..Default::default()
            })
            .expect("测试场景 spawn 不应失败");
        Self::with_scene(scene)
    }

    fn with_scene(scene: Scene) -> Self {
        let scene = Rc::new(RefCell::new(Document::new(scene)));
        let physics = Rc::new(RefCell::new(Physics::new()));
        let scripts = ScriptHost::new(
            scene.clone(),
            PhysicsFacade::wrap(physics.clone()),
            Rc::new(RefCell::new(InputState::default())),
        );
        Self {
            scene,
            physics,
            audio: Rc::new(RefCell::new(Audio::silent("粒子宿主单测不接音频设备"))),
            scripts,
            particles: ParticleSystem::default(),
        }
    }

    fn api(&mut self) -> LocalEngineApi<'_> {
        LocalEngineApi {
            scene: &self.scene,
            physics: &self.physics,
            audio: &self.audio,
            nav: None,
            character: None,
            scripts: &mut self.scripts,
            meshes: None,
            assets: None,
            renderer: None,
            particles: Some(&mut self.particles),
            frame_ms: FrameTimeStats {
                samples: 2,
                last_ms: 16.0,
                p50_ms: 16.0,
                p95_ms: 18.0,
                p99_ms: 20.0,
                max_ms: 20.0,
            },
            capture_dir: std::path::PathBuf::from("assets/captures"),
            scene_label: "assets/scene.json".to_string(),
            script_label: "scripts/main.rhai".to_string(),
            frames: 0,
            fps: 60.0,
            uptime_ms: 0,
            paused: false,
        }
    }

    /// 没有粒子系统的宿主（headless 装配）。
    fn api_without_particles(&mut self) -> LocalEngineApi<'_> {
        let mut api = self.api();
        api.particles = None;
        api
    }

    fn spawn(&mut self, node: Option<&str>) -> Result<Value, r3e_editor::RpcFailure> {
        // 效果路径是仓库内的绝对路径：`resolve_request_path` 对绝对路径照用。
        let path = effect_path();
        self.api().particle_spawn(&path, node, None)
    }
}

fn code_of(failure: &r3e_editor::RpcFailure) -> i32 {
    failure.code
}

/// 序号口径：spawn 回 0 基创建序号，第二个实例是 1，`instances` 同步增长。
#[test]
fn spawn_returns_creation_index() {
    let mut harness = Harness::new();
    let first = harness.spawn(None).expect("CPU 路径 spawn 应成功");
    assert_eq!(first["index"], json!(0), "首个实例序号应为 0：{first}");
    assert_eq!(first["instances"], json!(1));
    assert_eq!(first["backend"], json!("cpu"), "缺省后端应是 cpu");

    let second = harness.spawn(None).expect("第二个实例也应成功");
    assert_eq!(second["index"], json!(1));
    assert_eq!(second["instances"], json!(2));
    assert_eq!(harness.particles.len(), 2);
}

/// 绑定节点：名字存在即带上，拼错回参数错误（不静默改成「不绑」）。
#[test]
fn spawn_binds_existing_node_only() {
    let mut harness = Harness::with_emitter_node();

    let reply = harness.spawn(Some("emitter")).expect("节点存在应绑定成功");
    assert_eq!(reply["node"], json!("emitter"));
    assert_eq!(harness.particles.len(), 1);

    let failure = harness
        .spawn(Some("no_such_node"))
        .expect_err("节点不存在应报错");
    assert_eq!(code_of(&failure), INVALID_PARAMS);
    assert!(
        failure.message.contains("no_such_node"),
        "报错要带节点名：{}",
        failure.message
    );
    assert_eq!(harness.particles.len(), 1, "失败不许留下半个实例");
}

/// spawn 的失败口径：文件不存在 / 后端名不认识都是参数错误。
#[test]
fn spawn_rejects_missing_effect_and_unknown_backend() {
    let mut harness = Harness::new();
    let missing = format!("{}/nope.ron", env!("CARGO_MANIFEST_DIR"));
    let failure = harness
        .api()
        .particle_spawn(&missing, None, None)
        .expect_err("文件不存在应报错");
    assert_eq!(code_of(&failure), INVALID_PARAMS);
    assert!(
        failure.message.contains("nope.ron"),
        "报错要带路径：{}",
        failure.message
    );

    let failure = harness
        .api()
        .particle_spawn(&effect_path(), None, Some("vulkan"))
        .expect_err("未知后端应报错");
    assert_eq!(code_of(&failure), INVALID_PARAMS);
    assert!(
        failure.message.contains("vulkan"),
        "报错要带后端名：{}",
        failure.message
    );
    assert!(harness.particles.is_empty(), "失败不许留下实例");
}

/// 强度：`0..=3` 内成功，越界与序号越界都回参数错误（不夹取）。
#[test]
fn set_intensity_enforces_range_and_index() {
    let mut harness = Harness::new();
    harness.spawn(None).expect("spawn 应成功");

    let reply = harness
        .api()
        .particle_set_intensity(0, 2.5)
        .expect("范围内的强度应成功");
    assert_eq!(reply["intensity"], json!(2.5));

    let failure = harness
        .api()
        .particle_set_intensity(0, 5.0)
        .expect_err("超范围应报错");
    assert_eq!(code_of(&failure), INVALID_PARAMS);
    assert!(
        failure.message.contains("0 and 3"),
        "报错要说明范围：{}",
        failure.message
    );

    let failure = harness
        .api()
        .particle_set_intensity(9, 1.0)
        .expect_err("序号越界应报错");
    assert_eq!(code_of(&failure), INVALID_PARAMS);
    assert!(
        failure.message.contains("index 9"),
        "报错要带序号：{}",
        failure.message
    );
}

/// 溶解：`0..=1` 内成功，`edge` 省略时回包为 `null`，越界同样拒绝。
#[test]
fn set_dissolve_accepts_optional_edge_and_enforces_range() {
    let mut harness = Harness::new();
    harness.spawn(None).expect("spawn 应成功");

    let reply = harness
        .api()
        .particle_set_dissolve(0, 0.5, None)
        .expect("省略 edge 应成功");
    assert_eq!(reply["amount"], json!(0.5));
    assert_eq!(reply["edge"], Value::Null, "省略 edge 时回包应为 null");

    let reply = harness
        .api()
        .particle_set_dissolve(0, 0.5, Some(0.15))
        .expect("带 edge 应成功");
    // f32 → JSON 会带出 0.15000000596…：按近似判等，不跟尾差较劲。
    let edge = reply["edge"].as_f64().expect("回包应带 edge");
    assert!((edge - 0.15).abs() < 1e-6, "回包 edge 应为 0.15：{edge}");

    let failure = harness
        .api()
        .particle_set_dissolve(0, 1.5, None)
        .expect_err("阈值越界应报错");
    assert_eq!(code_of(&failure), INVALID_PARAMS);
    assert!(
        failure.message.contains("between 0 and 1"),
        "报错要说明范围：{}",
        failure.message
    );
}

/// 暂停 / 恢复。
#[test]
fn set_paused_round_trips() {
    let mut harness = Harness::new();
    harness.spawn(None).expect("spawn 应成功");

    let reply = harness
        .api()
        .particle_set_paused(0, true)
        .expect("暂停应成功");
    assert_eq!(reply["paused"], json!(true));
    let reply = harness
        .api()
        .particle_set_paused(0, false)
        .expect("恢复应成功");
    assert_eq!(reply["paused"], json!(false));
}

/// stop 不缩表、destroy 缩表；对已销毁的序号再操作回参数错误。
#[test]
fn stop_keeps_table_and_destroy_shrinks_it() {
    let mut harness = Harness::new();
    harness.spawn(None).expect("spawn 应成功");
    harness.spawn(None).expect("spawn 应成功");

    let reply = harness.api().particle_stop(0).expect("stop 应成功");
    assert_eq!(reply["stopped"], json!(true));
    assert_eq!(reply["instances"], json!(2), "stop 不缩表");
    assert_eq!(harness.particles.len(), 2);

    let reply = harness.api().particle_destroy(1).expect("destroy 应成功");
    assert_eq!(reply["destroyed"], json!(true));
    assert_eq!(reply["instances"], json!(1), "destroy 要缩表");
    assert_eq!(harness.particles.len(), 1);

    let failure = harness
        .api()
        .particle_destroy(1)
        .expect_err("已销毁的序号应报错");
    assert_eq!(code_of(&failure), INVALID_PARAMS);
    assert!(
        failure.message.contains("index 1"),
        "报错要带序号：{}",
        failure.message
    );
}

/// 没挂粒子系统的宿主：六条都回 `ENGINE_ERROR`，并说明「未接入」。
#[test]
fn missing_particle_system_reports_unavailable() {
    let mut harness = Harness::new();
    let path = effect_path();
    let failure = harness
        .api_without_particles()
        .particle_spawn(&path, None, None)
        .expect_err("没有粒子系统应报错");
    assert_eq!(
        code_of(&failure),
        ENGINE_ERROR,
        "缺系统是宿主装配问题，不是参数问题"
    );
    assert!(
        failure.message.contains("未接入"),
        "报错要说明原因：{}",
        failure.message
    );

    let failure = harness
        .api_without_particles()
        .particle_stop(0)
        .expect_err("没有粒子系统应报错");
    assert_eq!(code_of(&failure), ENGINE_ERROR);
}
