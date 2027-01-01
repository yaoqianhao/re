//! P8：光学 ↔ 声学材质打通脚本 API（节点覆盖 / 材质表覆盖 / 解析来源查询）。

use r3e_audio::{Audio, AudioFacade};
use r3e_core::{InputState, ObjectDesc, Scene, SceneMaterialDecl};
use r3e_doc::Document;
use r3e_physics::{Physics, PhysicsFacade};
use r3e_script::ScriptHost;
use std::cell::RefCell;
use std::rc::Rc;

fn fixture() -> ScriptHost {
    let mut scene = Scene::new();
    scene
        .spawn(ObjectDesc {
            name: "wall".to_string(),
            ..Default::default()
        })
        .expect("spawn wall");
    scene.upsert_scene_material(SceneMaterialDecl {
        name: "matte".to_string(),
        metallic: 0.0,
        roughness: 0.1,
        ..Default::default()
    });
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
fn acoustics_material_api_precedence_and_source() {
    let mut host = fixture();
    // 缺省：无材质 → default
    assert!(eval_bool(
        &mut host,
        r#"acoustics_of("wall").found && acoustics_of("wall").source == "default""#
    ));
    assert!(eval_bool(
        &mut host,
        r#"acoustics_of("missing").found == false && material_acoustics("missing").found == false"#
    ));

    // 材质表显式覆盖：material_acoustics 反映显式值与来源
    assert!(eval_bool(
        &mut host,
        r#"set_material_acoustics("matte", 0.6, 0.4)"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"let m = material_acoustics("matte"); m.found && m.source == "material" && m.absorption > 0.59 && m.absorption < 0.61 && m.reflection > 0.39 && m.reflection < 0.41"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"material_acoustics("matte").sourceLabel == "材质定义""#
    ));
    // P9：两种声学方案显式切换——auto 强制光学推导，defined 使用材质定义
    assert!(eval_bool(
        &mut host,
        r#"set_material_acoustics_mode("matte", "auto") && material_acoustics("matte").mode == "auto" && material_acoustics("matte").modeLabel == "光学自动推导" && material_acoustics("matte").source == "material_derived" && material_acoustics("matte").absorption < 0.05"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"set_material_acoustics_mode("matte", "defined") && material_acoustics("matte").mode == "defined" && material_acoustics("matte").modeLabel == "材质定义" && material_acoustics("matte").source == "material" && material_acoustics("matte").absorption > 0.59"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"!set_material_acoustics_mode("matte", "bogus") && !set_material_acoustics_mode("missing", "auto")"#
    ));

    // 节点引用材质表 → 继承材质表显式声学
    assert!(eval_bool(&mut host, r#"set_material_ref("wall", "matte")"#));
    assert!(eval_bool(
        &mut host,
        r#"let a = acoustics_of("wall"); a.source == "material" && a.material == "matte" && a.absorption > 0.59"#
    ));

    // 节点显式覆盖优先级最高
    assert!(eval_bool(&mut host, r#"set_acoustics("wall", 0.9, 0.2)"#));
    assert!(eval_bool(
        &mut host,
        r#"let a = acoustics_of("wall"); a.source == "node" && a.absorption > 0.89 && a.reflection < 0.21"#
    ));

    // 清除节点覆盖 → 回退材质表显式
    assert!(eval_bool(&mut host, r#"clear_acoustics("wall")"#));
    assert!(eval_bool(
        &mut host,
        r#"acoustics_of("wall").source == "material""#
    ));

    // 清除材质表显式 → 回退光学推导（roughness 0.1 → absorption≈0）
    assert!(eval_bool(&mut host, r#"clear_material_acoustics("matte")"#));
    assert!(eval_bool(
        &mut host,
        r#"let a = acoustics_of("wall"); a.source == "material_derived" && a.absorption < 0.05 && a.reflection > 0.95"#
    ));
    assert!(eval_bool(
        &mut host,
        r#"material_acoustics("matte").source == "material_derived""#
    ));

    // 不存在的节点 / 材质返回 false
    assert!(eval_bool(
        &mut host,
        r#"!set_acoustics("missing", 0.5, 0.5) && !clear_acoustics("missing") && !set_material_acoustics("missing", 0.5, 0.5) && !clear_material_acoustics("missing")"#
    ));
}
