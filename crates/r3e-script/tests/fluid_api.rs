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
