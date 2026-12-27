//! AIR 资产接入装配测试（P1 G2 前缀 / G3 canonical 片段 ID / P1b notify 自动事件）。

use r3e_asset::{AnimNotifyClip, AssetEntry, AssetLibrary};
use r3e_core::{AnimDecl, AnimEventDecl, NodeId, Scene};

use crate::app::AssetSpec;
use crate::asset_scene::spawn_asset_nodes;
use crate::asset_scene_tests::{single_track_clip, synthetic_quadruped};

const AIR_PATH: &str = "assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin";

fn air_spec(clip: &str) -> AssetSpec {
    AssetSpec {
        path: std::path::PathBuf::from(AIR_PATH),
        position: None,
        rotation: None,
        scale: None,
        spawn: true,
        anim: Some(AnimDecl {
            clip: Some(clip.to_string()),
            ..AnimDecl::default()
        }),
    }
}

fn air_library(animations: Vec<r3e_core::anim::AnimClip>) -> AssetLibrary {
    let mut asset: AssetEntry = synthetic_quadruped(AIR_PATH);
    asset.animations = animations;
    let mut library = AssetLibrary::new();
    library.insert(asset);
    library
}

#[test]
fn air_bin_prefix_drops_ext_and_canonical_clip_ids_resolve() {
    let library = air_library(vec![
        single_track_clip("GreatSword_Common_Idle", 2.0),
        single_track_clip("GreatSword_Common_Run_Loop", 0.8),
        single_track_clip("GreatSword_Walk (2)", 0.8),
    ]);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    let spawned = spawn_asset_nodes(
        &mut scene,
        &library,
        &[air_spec("GreatSword_Common_Idle")],
        &mut out,
        false,
    );
    assert_eq!(spawned, 0, "合成资产没有网格，骨架照建");

    // G2：`.air.bin` 的前缀是去 `.air` 尾巴的 file stem
    assert!(
        scene.find_id("WeaponMaster_GreatSword").is_some(),
        "实例根应使用去 `.air` 的前缀；实际: {:?}",
        scene.find_all("WeaponMaster_GreatSword")
    );
    assert!(
        scene.find_all("WeaponMaster_GreatSword.").is_empty(),
        "不得残留 `WeaponMaster_GreatSword.air` 前缀"
    );
    assert_eq!(
        scene.anim_clip_names("WeaponMaster_GreatSword"),
        vec![
            "GreatSword_Common_Idle".to_string(),
            "GreatSword_Common_Run_Loop".to_string(),
            "GreatSword_Walk (2)".to_string(),
        ],
        "片段按原始名登记到去 `.air` 的前缀下"
    );

    // G3：实例名沿用前缀 + 声明片段名（原始名）→ canonical 查询可切换
    let inst = "WeaponMaster_GreatSword/GreatSword_Common_Idle";
    assert!(scene.anim_instance(inst).is_some(), "声明片段应建播放器");
    let clip_of = |scene: &Scene| {
        scene
            .anim_instance(inst)
            .map(|a| a.clip.name.clone())
            .unwrap_or_default()
    };
    assert!(
        scene.set_anim_clip(inst, "Common_Run_Loop"),
        "canonical ID 应命中"
    );
    assert_eq!(clip_of(&scene), "GreatSword_Common_Run_Loop");
    assert!(
        scene.set_anim_clip(inst, "Common_Idle"),
        "canonical ID 应命中"
    );
    assert_eq!(clip_of(&scene), "GreatSword_Common_Idle");
    assert!(
        scene.set_anim_clip(inst, "GreatSword_Walk (2)"),
        "` (2)` Root 副本只能靠原始名直达"
    );
    assert_eq!(clip_of(&scene), "GreatSword_Walk (2)");
    assert!(!scene.set_anim_clip(inst, "Missing_Action"));
}

fn hand_event(frame: u32, name: &str) -> AnimEventDecl {
    AnimEventDecl {
        clip: None,
        frame,
        name: name.to_string(),
        payload: None,
        mode: None,
    }
}

#[test]
fn air_notifies_merge_into_scene_events_and_hand_written_win() {
    let mut asset: AssetEntry = synthetic_quadruped(AIR_PATH);
    asset.animations = vec![
        single_track_clip("GreatSword_Common_Idle", 2.0),
        single_track_clip("GreatSword_Common_Run_Loop", 1.0),
    ];
    asset.extensions.anim_notifies = vec![
        // canonical 写法也应解析到基础名（不选 `(2)`）
        AnimNotifyClip {
            clip: "Common_Idle".into(),
            time: 0.5,
            name: "footstep".into(),
            payload: None,
        },
        AnimNotifyClip {
            clip: "Common_Run_Loop".into(),
            time: 0.2,
            name: "footstep".into(),
            payload: Some("run".into()),
        },
    ];
    let mut library = AssetLibrary::new();
    library.insert(asset);

    let mut spec = air_spec("GreatSword_Common_Idle");
    {
        let anim = spec.anim.as_mut().unwrap();
        // 手写：与 Idle 自动通知同帧（0.5 s × 30 fps = 第 15 帧）同名 → 应压掉自动那条
        anim.events = vec![hand_event(15, "footstep"), hand_event(3, "custom")];
    }
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    assert_eq!(
        spawn_asset_nodes(&mut scene, &library, &[spec], &mut out, false),
        0
    );

    let inst_name = "WeaponMaster_GreatSword/GreatSword_Common_Idle";
    let events = &scene.anim_instance(inst_name).expect("实例应存在").events;
    assert_eq!(
        events.len(),
        3,
        "2 条手写 + 1 条 Run 自动（Idle 自动被手写去重）: {events:?}"
    );
    assert_eq!(events[0].frame, 15, "手写事件保持声明序与优先权");
    assert_eq!(events[0].clip, None);
    assert_eq!(events[1].name, "custom");
    let auto = events
        .iter()
        .find(|e| e.clip.as_deref() == Some("GreatSword_Common_Run_Loop"))
        .expect("Run 片段的自动事件应覆盖资产内全部片段");
    assert_eq!(auto.frame, 6, "0.2 s × 30 fps（缺省）= 第 6 帧");
    assert_eq!(auto.name, "footstep");
    assert_eq!(auto.payload.as_deref(), Some("run"));
    assert_eq!(auto.mode, None);
}

#[test]
fn air_notify_frames_follow_decl_fps() {
    let mut asset: AssetEntry = synthetic_quadruped(AIR_PATH);
    asset.animations = vec![single_track_clip("GreatSword_Common_Idle", 2.0)];
    asset.extensions.anim_notifies = vec![AnimNotifyClip {
        clip: "GreatSword_Common_Idle".into(),
        time: 0.5,
        name: "footstep".into(),
        payload: None,
    }];
    let mut library = AssetLibrary::new();
    library.insert(asset);

    let mut spec = air_spec("GreatSword_Common_Idle");
    spec.anim.as_mut().unwrap().fps = Some(24);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    assert_eq!(
        spawn_asset_nodes(&mut scene, &library, &[spec], &mut out, false),
        0
    );
    let events = &scene
        .anim_instance("WeaponMaster_GreatSword/GreatSword_Common_Idle")
        .expect("实例应存在")
        .events;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].frame, 12, "0.5 s × 24 fps = 第 12 帧");
    assert_eq!(events[0].clip.as_deref(), Some("GreatSword_Common_Idle"));
}

#[test]
fn second_air_pack_prefix_switches_by_canonical_id() {
    const OTHER_PATH: &str = "assets/anim/LongSword/WeaponMaster_LongSword.air.bin";
    let mut library = AssetLibrary::new();
    for (path, clips) in [
        (
            AIR_PATH,
            vec!["GreatSword_Common_Idle", "GreatSword_Common_Run_Loop"],
        ),
        (
            OTHER_PATH,
            vec![
                "WeaponMaster_LongSword_Common_Idle",
                "WeaponMaster_LongSword_Common_Run_Loop",
            ],
        ),
    ] {
        let mut asset: AssetEntry = synthetic_quadruped(path);
        asset.animations = clips
            .into_iter()
            .map(|name| single_track_clip(name, 1.0))
            .collect();
        library.insert(asset);
    }

    let mut other = air_spec("WeaponMaster_LongSword_Common_Idle");
    other.path = std::path::PathBuf::from(OTHER_PATH);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    assert_eq!(
        spawn_asset_nodes(
            &mut scene,
            &library,
            &[air_spec("GreatSword_Common_Idle"), other],
            &mut out,
            false
        ),
        0
    );

    let first = "WeaponMaster_GreatSword/GreatSword_Common_Idle";
    let second = "WeaponMaster_LongSword/WeaponMaster_LongSword_Common_Idle";
    assert!(scene.set_anim_clip(first, "Common_Run_Loop"));
    assert!(scene.set_anim_clip(second, "Common_Run_Loop"));
    let clip_name = |inst: &str| {
        scene
            .anim_instance(inst)
            .map(|a| a.clip.name.clone())
            .unwrap_or_default()
    };
    assert_eq!(clip_name(first), "GreatSword_Common_Run_Loop");
    assert_eq!(clip_name(second), "WeaponMaster_LongSword_Common_Run_Loop");
}
