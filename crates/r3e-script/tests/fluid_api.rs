//! Phase 1：环境介质（风 / 水）脚本 API 与场景加载测试。

use r3e_audio::{Audio, AudioFacade};
use r3e_core::InputState;
use r3e_doc::Document;
use r3e_physics::{Physics, PhysicsFacade};
use r3e_script::ScriptHost;
use std::cell::RefCell;
use std::rc::Rc;

const SCENE_JSON: &str = r#"{
  "name": "fluid_test",
  "fluids": [
    {
      "name": "wind",
      "kind": "wind",
      "shape": "box",
      "center": [0.0, 1.0, 0.0],
      "extents": [4.0, 2.0, 4.0],
      "feather": 0.25,
      "velocity": [5.0, 0.0, 0.0],
      "density": 0.0,
      "drag": 1.2,
      "viscosity": 0.1
    },
    {
      "name": "pool",
      "kind": "water",
      "shape": "box",
      "center": [0.0, 1.0, 8.0],
      "extents": [3.0, 1.5, 3.0],
      "feather": 0.1,
      "velocity": [0.0, 0.0, -1.5],
      "density": 1.0,
      "drag": 0.8,
      "buoyancy": 1.6,
      "viscosity": 0.2
    }
  ],
  "objects": []
}"#;

fn fixture() -> ScriptHost {
    let scene = r3e_doc::parse_scene(SCENE_JSON).expect("parse scene");
    let doc = Rc::new(RefCell::new(Document::new(scene)));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    let audio = Rc::new(RefCell::new(Audio::silent("单测不碰音频设备")));
    ScriptHost::new_with_audio(
        doc,
        PhysicsFacade::wrap(physics),
        input,
        AudioFacade::wrap(audio),
    )
}

fn eval_bool(host: &mut ScriptHost, src: &str) -> bool {
    host.eval(src)
        .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"))
        .as_bool()
        .unwrap_or_else(|_| panic!("{src} 应返回 bool"))
}

#[test]
fn fluid_scene_loads_and_round_trips() {
    let scene = r3e_doc::parse_scene(SCENE_JSON).expect("parse");
    assert_eq!(scene.fluids.len(), 2);
    assert_eq!(scene.fluids[0].name, "wind");
    assert_eq!(scene.fluids[1].kind.as_str(), "water");
    let file = scene.to_scene_file();
    assert_eq!(file.fluids.len(), 2);
    let again = r3e_doc::parse_scene(&scene.to_json_string().unwrap()).unwrap();
    assert_eq!(again.fluids, scene.fluids);
    // 旧场景（没有 fluids 段）不长出 fluids
    let old = r3e_doc::parse_scene(r#"{"name":"old","objects":[]}"#).unwrap();
    assert!(old.fluids.is_empty());
    assert!(old.to_scene_file().fluids.is_empty());
}

#[test]
fn fluid_api_count_info_sample_and_set_velocity() {
    let mut host = fixture();
    assert!(eval_bool(&mut host, r#"fluid_count() == 2"#));
    assert!(eval_bool(
        &mut host,
        r#"let v = fluid_volume_info(0); v.found && v.name == "wind" && v.kind == "wind" && v.shape == "box" && v.velocity[0] > 4.9 && v.drag > 1.1"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let w = fluid_volume_info(1); w.found && w.name == "pool" && w.kind == "water" && w.buoyancy > 1.5 && w.velocity[2] < -1.4"#
    ));
    assert!(eval_bool(&mut host, r#"!fluid_volume_info(9).found"#));
    // Phase 2：频道 / 光学 / 声学字段可读，缺省频道为 ["default"]
    assert!(eval_bool(
        &mut host,
        r#"let w = fluid_volume_info(1); w.channels.len() == 1 && w.channels[0] == "default" && w.optical.tint.len() == 3 && w.optical.extinction > 0.0 && w.acoustic.absorptionPerM == 0.0 && w.acoustic.lowpassHz == 0.0"#
    ));
    // 采样：风洞中心读到 5 m/s，外部读到 0 / found=false
    assert!(eval_bool(
        &mut host,
        r#"let s = fluid_sample_velocity(0.0, 1.0, 0.0); s.found && s.kind == "wind" && s.x > 4.9 && s.weight > 0.99"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let s = fluid_sample_velocity(20.0, 1.0, 0.0); !s.found && s.x == 0.0 && s.kind == "none""#
    ));
    // 修改流速：成功并立即可读回；越界索引 / 非法值返回 false
    assert!(eval_bool(
        &mut host,
        r#"fluid_set_velocity(0, -3.0, 0.0, 0.0)"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let s = fluid_sample_velocity(0.0, 1.0, 0.0); s.found && s.x < -2.9"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"!fluid_set_velocity(5, 1.0, 0.0, 0.0)"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"!fluid_set_velocity(-1, 1.0, 0.0, 0.0)"#
    ));
}

#[test]
fn fluid_phase2_sample_and_set_optical_acoustic_channels() {
    let mut host = fixture();
    // 采样：水池中心读到默认光学/声学参数，外部读到 found=false
    assert!(eval_bool(
        &mut host,
        r#"let o = fluid_sample_optical(0.0, 1.0, 8.0); o.found && o.kind == "water" && o.weight > 0.99 && o.tint[2] > 0.5 && o.extinction > 0.3 && o.waveHeight > 0.0"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let o = fluid_sample_optical(20.0, 1.0, 8.0); !o.found && o.kind == "none" && o.weight == 0.0"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let a = fluid_sample_acoustic(0.0, 1.0, 8.0); a.found && a.kind == "water" && a.absorptionPerM == 0.0 && a.muffle == 0.0"#
    ));
    // 点在水池内 → underwater；风洞内 / 外部 → false
    assert!(eval_bool(
        &mut host,
        r#"fluid_is_underwater(0.0, 1.0, 8.0)"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"!fluid_is_underwater(0.0, 1.0, 0.0)"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"!fluid_is_underwater(20.0, 1.0, 8.0)"#
    ));

    // 写入光学：只更新给出的字段，其余保持缺省
    assert!(eval_bool(
        &mut host,
        r#"fluid_set_optical(1, #{ tint: [0.2, 0.4, 0.6], extinction: 0.75, waveHeight: 0.15, foam: 0.9 })"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let w = fluid_volume_info(1); w.optical.tint[1] > 0.39 && w.optical.tint[1] < 0.41 && w.optical.extinction > 0.74 && w.optical.extinction < 0.76 && w.optical.waveHeight > 0.14 && w.optical.waveHeight < 0.16 && w.optical.foam > 0.89 && w.optical.foam < 0.91 && w.optical.refraction > 0.0"#
    ));
    // 写入声学：吸收 / 低通 / 声速 / 闷化
    assert!(eval_bool(
        &mut host,
        r#"fluid_set_acoustic(1, #{ absorptionPerM: 0.6, lowpassHz: 850.0, speedOfSound: 1480.0, muffle: 0.7 })"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let a = fluid_sample_acoustic(0.0, 1.0, 8.0); a.found && a.absorptionPerM > 0.59 && a.absorptionPerM < 0.61 && a.lowpassHz == 850.0 && a.speedOfSound == 1480.0 && a.muffle > 0.69 && a.muffle < 0.71"#
    ));
    // 非法值 / 越界索引拒绝写入，已有值不被破坏
    assert!(eval_bool(
        &mut host,
        r#"!fluid_set_optical(1, #{ extinction: "bad" }) && !fluid_set_optical(9, #{ foam: 0.2 }) && !fluid_set_acoustic(1, #{ muffle: [1.0] })"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let w = fluid_volume_info(1); w.optical.extinction > 0.74 && w.optical.extinction < 0.76 && w.acoustic.muffle > 0.69 && w.acoustic.muffle < 0.71"#
    ));
    // 频道：合法写入并去重；非法名 / 越界拒绝；空数组回退 ["default"]；"*" 全频道
    assert!(eval_bool(
        &mut host,
        r#"fluid_set_channels(1, ["default", "zone_b", "zone_b"])"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let w = fluid_volume_info(1); w.channels.len() == 2 && w.channels[1] == "zone_b""#
    ));
    assert!(eval_bool(
        &mut host,
        r#"!fluid_set_channels(1, ["bad name"]) && !fluid_set_channels(9, ["zone_a"])"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let w = fluid_volume_info(1); w.channels.len() == 2"#
    ));
    assert!(eval_bool(&mut host, r#"fluid_set_channels(1, [])"#));
    assert!(eval_bool(
        &mut host,
        r#"let w = fluid_volume_info(1); w.channels.len() == 1 && w.channels[0] == "default""#
    ));
    assert!(eval_bool(&mut host, r#"fluid_set_channels(1, ["*"])"#));
    assert!(eval_bool(
        &mut host,
        r#"let w = fluid_volume_info(1); w.channels.len() == 1 && w.channels[0] == "*""#
    ));
}

#[test]
fn demo_scene_has_wind_and_water_volumes() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scenes/fluid_wind_water_demo.r3e.json");
    let src = std::fs::read_to_string(&path).expect("读取样例场景");
    let scene = r3e_doc::parse_scene(&src).expect("样例场景应可解析");
    assert_eq!(scene.fluids.len(), 2);
    assert_eq!(scene.fluids[0].kind.as_str(), "wind");
    assert_eq!(scene.fluids[1].kind.as_str(), "water");
    assert!(scene.fluids[0].drag > 0.0);
    assert!(scene.fluids[1].buoyancy > 0.0);
    // Phase 2：频道与光声参数进入样例场景
    assert!(scene.fluids[0].channels.iter().any(|c| c == "zone_a"));
    assert!(scene.fluids[1].channels.iter().any(|c| c == "zone_b"));
    let pool = &scene.fluids[1];
    assert!(pool.optical.extinction > 0.0);
    assert!(pool.optical.wave_height > 0.0);
    assert!(pool.acoustic.absorption_per_m > 0.0);
    assert!(pool.acoustic.lowpass_hz > 0.0);
    assert!(pool.acoustic.speed_of_sound > 0.0);
}

#[test]
fn fluid_phase3_simulation_config_and_grid_field_sampling() {
    let mut host = fixture();
    // Phase 3：默认 analytic，fluid_volume_info 带 simulation 段；fluid_sim_info 在未求解时 active=false
    assert!(eval_bool(
        &mut host,
        r#"let w = fluid_volume_info(1); w.simulation.mode == "analytic" && w.simulation.resolution == 32 && w.simulation.damping > 0.0 && w.simulation.gravity > 9.0"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let s = fluid_sim_info(1); s.found && s.name == "pool" && s.mode == "analytic" && !s.gridCapable && !s.active && s.cells == 0"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"!fluid_sim_info(9).found && !fluid_sim_info(-1).found"#
    ));
    // 分析模式采样带 source 标记
    assert!(eval_bool(
        &mut host,
        r#"let s = fluid_sample_velocity(0.0, 1.0, 0.0); s.found && s.source == "analytic" && s.kind == "wind""#
    ));
    // 注入网格求解场：脚本读到实时高度 / 流速，fluid_sample_velocity 优先走模拟场
    let field = r3e_core::FluidField::new(1, 8, 8, [-1.5, 6.5], [0.4286, 0.4286], 2.5, 0.0);
    let mut field = field;
    field.eta.fill(0.05);
    field.vx.fill(1.25);
    field.vz.fill(-0.5);
    field.vy.fill(0.25);
    host.fluid_fields_handle().borrow_mut().push(field);
    assert!(eval_bool(
        &mut host,
        r#"let s = fluid_sim_info(1); s.found && s.active && s.cols == 8 && s.rows == 8 && s.cells == 64 && s.maxEta > 0.049 && s.maxEta < 0.051 && s.maxSpeed > 1.3 && s.maxSpeed < 1.4 && s.baseSurfaceY > 2.4 && s.bottomY < 0.01"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let v = fluid_sample_velocity(0.0, 1.0, 8.0); v.found && v.source == "grid" && v.kind == "water" && v.x > 1.24 && v.x < 1.26 && v.y > 0.24 && v.y < 0.26 && v.z < -0.49"#
    ));
    // 水面上方（y=5）不在模拟场内，回退到分析采样（水池 box 顶面 2.5 → 也不在 → found=false）
    assert!(eval_bool(
        &mut host,
        r#"let v = fluid_sample_velocity(0.0, 5.0, 8.0); !v.found && v.source == "none""#
    ));
}

#[test]
fn fluid_phase4_optical_vfx_fields_and_set_optical() {
    let mut host = fixture();
    // 缺省全部为 0（旧场景零迁移）
    assert!(eval_bool(
        &mut host,
        r#"let o = fluid_volume_info(1).optical; o.caustics == 0.0 && o.lightShafts == 0.0 && o.dispersion == 0.0 && o.spray == 0.0 && o.shoreline == 0.0"#
    ));
    // 部分写入：只改给定字段
    assert!(eval_bool(
        &mut host,
        r#"fluid_set_optical(1, #{ caustics: 1.0, lightShafts: 0.8, dispersion: 0.02, spray: 1.2, shoreline: 0.7 })"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let o = fluid_volume_info(1).optical; o.caustics > 0.99 && o.lightShafts > 0.79 && o.dispersion > 0.019 && o.spray > 1.19 && o.shoreline > 0.69 && o.extinction > 0.0"#
    ));
    // 越界收敛：caustics 夹到 1.5、dispersion 夹到 0.05、负值夹到 0
    assert!(eval_bool(
        &mut host,
        r#"fluid_set_optical(1, #{ caustics: 9.0, dispersion: 1.0, lightShafts: -2.0 }) && fluid_volume_info(1).optical.caustics == 1.5 && fluid_volume_info(1).optical.dispersion > 0.049 && fluid_volume_info(1).optical.dispersion < 0.051 && fluid_volume_info(1).optical.lightShafts == 0.0"#
    ));
    // 非法类型整条拒绝，不改动已写入字段
    assert!(eval_bool(
        &mut host,
        r#"!fluid_set_optical(1, #{ caustics: "bad" }) && fluid_volume_info(1).optical.caustics == 1.5"#
    ));
}

#[test]
fn grid_solver_demo_scene_parses_with_grid_water() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scenes/fluid_grid_solver_demo.r3e.json");
    let src = std::fs::read_to_string(&path).expect("读取 Phase 3 样例场景");
    let scene = r3e_doc::parse_scene(&src).expect("Phase 3 样例场景应可解析");
    let water = scene
        .fluids
        .iter()
        .find(|f| f.uses_grid_solver())
        .expect("样例场景应包含网格水体");
    assert_eq!(water.simulation.mode, r3e_core::FluidSimMode::Grid);
    assert!(water.simulation.resolution >= 16);
    assert!(water.buoyancy > 0.0 && water.drag > 0.0);
    // Phase 4 验证样例应开启全部高级视觉表现
    assert!(water.optical.caustics > 0.0);
    assert!(water.optical.light_shafts > 0.0);
    assert!(water.optical.dispersion > 0.0);
    assert!(water.optical.spray > 0.0);
    assert!(water.optical.shoreline > 0.0);
    assert!(scene.iter().any(|n| n.physics.is_some()));
}

#[test]
fn fluid_phase5_smoke_info_and_set_smoke_coupling() {
    let mut host = fixture();
    // 缺省场景没有 volumetric_fog：present=false，烟雾与耦合参数回落缺省。
    assert!(eval_bool(
        &mut host,
        r#"let s = fluid_smoke_info(); !s.present && !s.active && !s.enabled && s.resolution == 24 && s.windCoupling == 0.0 && s.particleCoupling == 0.0 && s.particleEmitRate == 0.0 && s.couplingCells == 0"#
    ));
    // 写入部分字段：自动创建 volumetric_fog，其余保持缺省。
    assert!(eval_bool(
        &mut host,
        r#"fluid_set_smoke(#{ enabled: true, resolution: 16, buoyancy: 2.5, windCoupling: 2.0, particleCoupling: 1.5, particleEmitRate: 30.0, emitterCenter: [0.0, 1.0, 0.0], emitterRadius: 0.8 })"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let s = fluid_smoke_info(); s.present && s.active && s.enabled && s.resolution == 16 && s.buoyancy > 2.4 && s.buoyancy < 2.6 && s.windCoupling > 1.99 && s.particleCoupling > 1.49 && s.particleEmitRate > 29.9 && s.emitterCenter[1] > 0.99 && s.emitterRadius > 0.79 && s.sourceMode == "programmatic""#
    ));
    // 越界收敛：resolution 夹到 40、耦合夹到 8、负发射率夹到 0。
    assert!(eval_bool(
        &mut host,
        r#"fluid_set_smoke(#{ resolution: 999, windCoupling: 99.0, particleEmitRate: -5.0 })"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let s = fluid_smoke_info(); s.resolution == 40 && s.windCoupling == 8.0 && s.particleEmitRate == 0.0"#
    ));
    // sourceMode 合法 / 非法；非法类型整条拒绝且不破坏已写入字段。
    assert!(eval_bool(
        &mut host,
        r#"fluid_set_smoke(#{ sourceMode: "particles" }) && fluid_smoke_info().sourceMode == "particles""#
    ));
    assert!(eval_bool(
        &mut host,
        r#"!fluid_set_smoke(#{ sourceMode: "nope" }) && !fluid_set_smoke(#{ enabled: "yes" }) && !fluid_set_smoke(#{ windCoupling: "bad" }) && !fluid_set_smoke(#{ emitterCenter: [1.0, 2.0] })"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let s = fluid_smoke_info(); s.enabled && s.resolution == 40 && s.sourceMode == "particles""#
    ));
    // 关闭烟雾：active=false（配置仍保留，可再次开启）。
    assert!(eval_bool(
        &mut host,
        r#"fluid_set_smoke(#{ enabled: false }) && !fluid_smoke_info().active && !fluid_smoke_info().enabled"#
    ));
    // 运行时耦合统计共享槽：脚本直接读到 app 写入的值。
    *host.fluid_coupling_handle().borrow_mut() = r3e_core::FluidCouplingStats {
        dim: 16,
        cells: 4096,
        active_wind_cells: 1000,
        max_wind_speed: 5.0,
        mean_wind_speed: 2.5,
        particle_density: 12.0,
    };
    assert!(eval_bool(
        &mut host,
        r#"let s = fluid_smoke_info(); s.couplingDim == 16 && s.couplingCells == 4096 && s.activeWindCells == 1000 && s.maxWindSpeed > 4.99 && s.meanWindSpeed > 2.49 && s.particleDensity > 11.99"#
    ));
}

#[test]
fn smoke_coupling_demo_scene_parses_with_phase5_fields() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scenes/fluid_smoke_coupling_demo.r3e.json");
    let src = std::fs::read_to_string(&path).expect("读取 Phase 5 样例场景");
    let scene = r3e_doc::parse_scene(&src).expect("Phase 5 样例场景应可解析");
    let fog = scene.volumetric_fog.expect("样例应包含 volumetric_fog");
    assert!(fog.fluid.enabled);
    assert!(fog.fluid.wind_coupling > 0.0);
    assert!(fog.fluid.particle_coupling > 0.0);
    assert!(fog.fluid.particle_emit_rate > 0.0);
    assert!(fog.fluid.particle_life > 0.0 && fog.fluid.particle_size > 0.0);
    assert!(scene
        .fluids
        .iter()
        .any(|f| f.kind == r3e_core::FluidKind::Wind && f.velocity[0] > 0.0));
    // 往返保持 Phase 5 字段（不漏字段、不回落缺省）。
    let again = r3e_doc::parse_scene(&scene.to_json_string().unwrap()).unwrap();
    assert_eq!(again.volumetric_fog.unwrap().fluid, fog.fluid);
}

#[test]
fn fluid_phase6_set_volume_and_simulation() {
    let mut host = fixture();
    // 体积基础字段部分更新：kind / shape / center / extents / feather / 系数
    assert!(eval_bool(
        &mut host,
        r#"fluid_set_volume(0, #{ name: "gale", kind: "water", shape: "sphere", center: [1.0, 2.0, 3.0], extents: [2.5, 0.5, 0.5], feather: 0.4, density: 0.8, drag: 0.5, buoyancy: 0.3, viscosity: 0.2 })"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let v = fluid_volume_info(0); v.name == "gale" && v.kind == "water" && v.shape == "sphere" && v.center[2] > 2.9 && v.extents[0] > 2.4 && v.feather > 0.39 && v.density > 0.79 && v.drag > 0.49 && v.buoyancy > 0.29 && v.viscosity > 0.19"#
    ));
    // 越界收敛（负系数夹 0、feather 夹 1、extents 取绝对值）
    assert!(eval_bool(
        &mut host,
        r#"fluid_set_volume(0, #{ feather: 9.0, density: -2.0, extents: [-3.0, 1.0, 1.0] })"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let v = fluid_volume_info(0); v.feather == 1.0 && v.density == 0.0 && v.extents[0] > 2.99 && v.name == "gale""#
    ));
    // 非法类型 / 未知枚举整条拒绝且不改场景
    assert!(eval_bool(
        &mut host,
        r#"!fluid_set_volume(0, #{ feather: "bad" }) && !fluid_set_volume(0, #{ kind: "plasma" }) && !fluid_set_volume(0, #{ shape: "cone" }) && !fluid_set_volume(0, #{ center: [1.0, 2.0] }) && !fluid_set_volume(9, #{ feather: 0.1 })"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"fluid_volume_info(0).feather == 1.0 && fluid_volume_info(0).kind == "water""#
    ));
    // 模拟配置部分更新：mode / resolution / damping / gravity / windStress
    assert!(eval_bool(
        &mut host,
        r#"fluid_set_simulation(1, #{ mode: "grid", resolution: 24, damping: 0.1, gravity: 12.5, windStress: 0.5 })"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let s = fluid_sim_info(1); s.mode == "grid" && s.gridCapable && s.resolution == 24 && s.damping > 0.09 && s.gravity > 12.4 && s.windStress > 0.49 && s.windStress < 0.51"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"fluid_set_simulation(1, #{ resolution: 999, windStress: 99.0, damping: -1.0, gravity: 100.0 })"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let s = fluid_sim_info(1); s.resolution == 128 && s.windStress == 8.0 && s.damping == 0.0 && s.gravity == 50.0"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"!fluid_set_simulation(1, #{ mode: "nope" }) && !fluid_set_simulation(1, #{ windStress: "bad" }) && !fluid_set_simulation(9, #{ damping: 0.1 })"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"fluid_sim_info(1).mode == "grid" && fluid_sim_info(1).windStress == 8.0"#
    ));
}

#[test]
fn fluid_phase6_add_remove_clear() {
    let mut host = fixture();
    // fluid_add：默认值 + 基础字段 + 嵌套 optical/acoustic/simulation/channels
    assert!(eval_bool(
        &mut host,
        r#"let i = fluid_add(#{ name: "smoke_wind", kind: "wind", shape: "box", center: [0.0, 4.0, 0.0], extents: [6.0, 2.0, 4.0], velocity: [4.0, 0.0, 0.0], density: 0.0, drag: 0.2, channels: ["default", "zone_a"], optical: #{ waveHeight: 0.3, foam: 0.6 }, acoustic: #{ muffle: 0.4 }, simulation: #{ mode: "grid", resolution: 16, windStress: 0.2 } }); i == 2 && fluid_count() == 3"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let v = fluid_volume_info(2); v.found && v.name == "smoke_wind" && v.kind == "wind" && v.shape == "box" && v.velocity[0] > 3.99 && v.channels.len() == 2 && v.channels[1] == "zone_a" && v.optical.waveHeight > 0.29 && v.optical.foam > 0.59 && v.acoustic.muffle > 0.39 && v.simulation.mode == "grid" && v.simulation.resolution == 16 && v.simulation.windStress > 0.19 && v.simulation.windStress < 0.21"#
    ));
    // 缺省字段（shape 缺省 none、kind 缺省 wind、channels 缺省 default）
    assert!(eval_bool(
        &mut host,
        r#"let i = fluid_add(#{}); i == 3 && fluid_volume_info(3).shape == "none" && fluid_volume_info(3).kind == "wind" && fluid_volume_info(3).channels[0] == "default""#
    ));
    // 非法字段整条拒绝且不追加
    assert!(eval_bool(
        &mut host,
        r#"fluid_add(#{ kind: "plasma" }) == -1 && fluid_add(#{ simulation: #{ mode: "nope" } }) == -1 && fluid_add(#{ optical: 5 }) == -1 && fluid_add(#{ channels: ["bad name"] }) == -1 && fluid_count() == 4"#
    ));
    // fluid_remove：删除后后续下标前移；越界返回 false
    assert!(eval_bool(
        &mut host,
        r#"fluid_remove(3) && fluid_count() == 3 && fluid_volume_info(2).name == "smoke_wind" && !fluid_remove(9) && !fluid_remove(-1)"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"fluid_remove(2) && fluid_count() == 2 && fluid_volume_info(1).name == "pool""#
    ));
    // fluid_clear：清空并返回删除数量
    assert!(eval_bool(
        &mut host,
        r#"fluid_clear() == 2 && fluid_count() == 0 && fluid_clear() == 0 && !fluid_volume_info(0).found"#
    ));
}

#[test]
fn fluid_phase6_script_write_demo_scene_starts_empty() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scenes/fluid_script_write_demo.r3e.json");
    let src = std::fs::read_to_string(&path).expect("读取 Phase 6 样例场景");
    let scene = r3e_doc::parse_scene(&src).expect("Phase 6 样例场景应可解析");
    assert!(
        scene.fluids.is_empty(),
        "脚本写入样例的场景文件不应预置 fluids[]（全部由脚本 fluid_add 构建）"
    );
    let fog = scene.volumetric_fog.expect("样例应包含示踪粒子 / 薄雾配置");
    assert!(fog.fluid.enabled && fog.fluid.particle_emit_rate > 0.0);
    let script_path = path.with_file_name("fluid_script_write_demo.rhai");
    let script = std::fs::read_to_string(&script_path).expect("读取样例脚本");
    assert!(script.contains("fluid_add(") && script.contains("fluid_clear("));
    assert!(script.contains("fluid_set_simulation(") && script.contains("fluid_set_volume("));
}

#[test]
fn wind_over_water_demo_scene_parses_wind_stress_and_tracers() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scenes/wind_over_water_demo.r3e.json");
    let src = std::fs::read_to_string(&path).expect("读取风吹水面样例场景");
    let scene = r3e_doc::parse_scene(&src).expect("风吹水面样例场景应可解析");
    assert_eq!(scene.fluids.len(), 2);
    let wind = &scene.fluids[0];
    assert_eq!(wind.kind, r3e_core::FluidKind::Wind);
    assert!(wind.velocity[0] > 0.0 && wind.shape == r3e_core::FogVolumeShape::Box);
    let pool = &scene.fluids[1];
    assert_eq!(pool.kind, r3e_core::FluidKind::Water);
    assert!(pool.uses_grid_solver());
    assert!(pool.simulation.wind_stress > 0.0);
    assert!(pool.optical.wave_height > 0.0 && pool.optical.foam > 0.0);
    let fog = scene.volumetric_fog.expect("样例应包含示踪粒子 / 薄雾配置");
    assert!(fog.fluid.enabled);
    assert!(fog.fluid.particle_emit_rate > 0.0);
    // 示踪粒子同时喂出随风薄雾（非中性体积雾才不会被场景归一化丢弃）。
    assert!(fog.fluid.density_scale > 0.0);
    assert!(fog.fluid.wind_coupling > 0.0);
    assert!(fog.fluid.particle_coupling > 0.0);
    assert!(fog.fluid.emitter_strength == 0.0);
    // 往返保持 windStress。
    let again = r3e_doc::parse_scene(&scene.to_json_string().unwrap()).unwrap();
    assert_eq!(
        again.fluids[1].simulation.wind_stress,
        pool.simulation.wind_stress
    );
}
