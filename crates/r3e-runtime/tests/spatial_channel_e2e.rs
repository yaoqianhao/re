//! P7 端到端：脚本设置听者频道覆盖 → 频道过滤探针 + 声源淡入淡出，全链路串联
//! `r3e-script`（脚本 API）、`r3e-audio`（空间化状态）与 `r3e-runtime::acoustics`
//! （频道感知射线 / 材质反射 / 时间平滑）。

use std::cell::RefCell;
use std::rc::Rc;

use glam::Vec3;
use r3e_audio::{Audio, AudioFacade, ListenerPose, SpatialSettings};
use r3e_core::{AcousticsMaterial, InputState, ObjectDesc, Scene};
use r3e_doc::Document;
use r3e_physics::{Physics, PhysicsFacade};
use r3e_runtime::acoustics::{
    channel_filtered_cast, probe_acoustics, smooth_acoustics, AcousticResult, SurfaceHit,
};
use r3e_script::ScriptHost;

fn spawn(scene: &mut Scene, name: &str, channels: Option<Vec<String>>) -> r3e_core::NodeId {
    scene
        .spawn(ObjectDesc {
            name: name.to_string(),
            channels,
            ..Default::default()
        })
        .expect("测试节点应能生成")
}

fn apply_listener_channels(
    audio: &Rc<RefCell<Audio>>,
    scene: &Scene,
    bindings: &[(&str, r3e_core::NodeId)],
) {
    let registry = scene.channel_registry();
    let mask = match audio.borrow().listener_channel_override() {
        Some(names) => r3e_core::channel_mask_lenient(&names, &registry),
        None => r3e_core::ChannelMask::DEFAULT,
    };
    for (key, node) in bindings {
        let in_channel = scene
            .get(*node)
            .is_some_and(|n| r3e_core::channels_visible(&n.channels, mask, &registry));
        audio
            .borrow_mut()
            .set_spatial_channel_active(key, in_channel);
    }
}

#[test]
fn script_listener_channel_switches_audible_source_and_probe_filtering() {
    let mut scene = Scene::new();
    let main_node = spawn(&mut scene, "emitter_main", None);
    let ghost_node = spawn(&mut scene, "emitter_ghost", Some(vec!["other".to_string()]));
    let wall_node = scene
        .spawn(ObjectDesc {
            name: "blue_wall".to_string(),
            channels: Some(vec!["blue".to_string()]),
            acoustics: Some(AcousticsMaterial {
                absorption: 0.85,
                reflection: 0.6,
            }),
            ..Default::default()
        })
        .expect("墙体应能生成");
    let registry = scene.channel_registry();

    // 1) 频道感知探针：听者 default 时 blue 墙不可见 → 无遮挡；
    //    听者切到 blue 时墙体可见 → 完全遮挡，且材质进入命中结果。
    let listener = Vec3::new(0.0, 0.0, 0.0);
    let source = Vec3::new(0.0, 0.0, -4.0);
    let wall_p = Vec3::new(0.0, 0.0, -1.5);
    let raw_wall = |o: Vec3, d: Vec3, m: f32| -> Option<(r3e_core::NodeId, f32, Vec3)> {
        let denom = d.dot(Vec3::Z);
        if denom.abs() < 1e-6 {
            return None;
        }
        let t = (wall_p - o).dot(Vec3::Z) / denom;
        (t > 0.0 && t <= m).then_some((wall_node, t, Vec3::Z))
    };
    let mut cast_default = channel_filtered_cast(
        &scene,
        &registry,
        r3e_core::ChannelMask::DEFAULT,
        ghost_node,
        raw_wall,
    );
    let p_default = probe_acoustics(listener, source, &mut cast_default);
    assert_eq!(p_default.occlusion, 0.0, "异频道墙不应遮挡");
    assert_eq!(p_default.reflection, 0.0);

    let mut cast_blue = channel_filtered_cast(
        &scene,
        &registry,
        registry.mask_of("blue"),
        ghost_node,
        raw_wall,
    );
    let p_blue = probe_acoustics(listener, source, &mut cast_blue);
    assert!(
        p_blue.occlusion >= 0.99,
        "同频道墙应完全遮挡：{}",
        p_blue.occlusion
    );
    let hit = SurfaceHit::with_material(
        1.0,
        Vec3::Z,
        AcousticsMaterial {
            absorption: 0.85,
            reflection: 0.6,
        },
    );
    assert_eq!(hit.acoustics.absorption, 0.85);

    // 时间平滑：从无遮挡到完全遮挡逐帧逼近，一帧不会瞬跳满
    let one = smooth_acoustics(AcousticResult::default(), p_blue, 1.0 / 60.0);
    assert!(
        one.occlusion > 0.0 && one.occlusion < 1.0,
        "{}",
        one.occlusion
    );

    // 2) 音频 + 脚本：脚本覆盖听者频道 → 运行时按频道过滤声源 → 淡入淡出
    let audio = Rc::new(RefCell::new(Audio::silent("单测不碰音频设备")));
    {
        let mut a = audio.borrow_mut();
        a.set_listener(ListenerPose::from_position([0.0, 0.0, 0.0]));
        assert!(a.attach_spatial("ghost", SpatialSettings::new(1.0, 30.0)));
        assert!(a.attach_spatial("main", SpatialSettings::new(1.0, 30.0)));
        a.set_source_position("ghost", [0.0, 0.0, 3.0]);
        a.set_source_position("main", [0.0, 0.0, 3.0]);
        a.tick_spatial(0.016);
    }
    let bindings = [("ghost", ghost_node), ("main", main_node)];
    apply_listener_channels(&audio, &scene, &bindings);
    for _ in 0..16 {
        audio.borrow_mut().tick_spatial(0.016);
    }
    assert!(
        audio.borrow().spatial_gain("main") > 0.05,
        "默认频道下主声源应可闻"
    );
    assert_eq!(
        audio.borrow().spatial_gain("ghost"),
        0.0,
        "异频道演示声源默认应淡出至静音"
    );
    assert!(audio.borrow().spatial_debug("ghost").contains("频道 关"));

    // 脚本覆盖听者频道为 other
    let doc = Rc::new(RefCell::new(Document::new(Scene::new())));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    let mut host = ScriptHost::new_with_audio(
        doc,
        PhysicsFacade::wrap(physics),
        input,
        AudioFacade::wrap(audio.clone()),
    );
    let _ = host
        .eval(r#"audio_spatial_set_listener_channel("other")"#)
        .expect("脚本应能设置听者频道");
    assert_eq!(audio.borrow().listener_channel_text(), "other");
    apply_listener_channels(&audio, &scene, &bindings);
    for _ in 0..16 {
        audio.borrow_mut().tick_spatial(0.016);
    }
    assert!(
        audio.borrow().spatial_gain("ghost") > 0.05,
        "切到 other 频道后异频道声源应可闻"
    );
    assert_eq!(
        audio.borrow().spatial_gain("main"),
        0.0,
        "主声源不在 other 频道应淡出静音"
    );
    assert!(audio.borrow().spatial_debug("ghost").contains("频道 开"));

    // 脚本清除覆盖 → 回退默认听者频道
    let _ = host
        .eval(r#"audio_spatial_set_listener_channel("")"#)
        .expect("脚本应能清除听者频道覆盖");
    assert_eq!(audio.borrow().listener_channel_text(), "default");
    apply_listener_channels(&audio, &scene, &bindings);
    for _ in 0..16 {
        audio.borrow_mut().tick_spatial(0.016);
    }
    assert!(audio.borrow().spatial_gain("main") > 0.05);
    assert_eq!(audio.borrow().spatial_gain("ghost"), 0.0);
}
