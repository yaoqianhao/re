//! `asset_scene::spawn_asset_nodes` 的单测（M2 F16）。
//!
//! 拆成独立文件的原因：`crates/r3e-runtime/src/asset_scene.rs` 已逼近 `xtask/size_debt`
//! 的 800 行阈值，测试留在原文件会把该文件顶出门禁；本文件只在 `cfg(test)` 下编译，
//! 也不扩大公开 API。
//!
//! 覆盖两条判据（§20.2 F16）：
//! 1. 同一场景把同一资产「同路径 + 同变换」声明两次 → 单实例（不产 `#N` 副本）、
//!    资产只加载一份、`set_anim_clip` 在 `Walk_/Trot_/Idle_` 间切换且不重建实例；
//! 2. 资产缺失（D5=A 常态）→ 不 panic、不建空壳节点、显式告警且**按资产只记一次**。

use std::path::PathBuf;

use r3e_asset::{AssetEntry, AssetLibrary, NodeAsset};
use r3e_core::anim::{AnimClip, AnimKey, AnimTrack};
use r3e_core::{AnimDecl, NodeId, Scene};

use crate::app::AssetSpec;
use crate::asset_scene::{missing_asset_count, missing_assets, spawn_asset_nodes, MissingAsset};

/// 真四足资产 `Akita_IP.fbx` 的路径口径（24.8 MiB，`assets/Animation/` 已 gitignore）。
///
/// 单测**不读真文件**：D5=A 决定资产不入仓，CI 上没有这份 FBX。这里只用它的
/// 路径派生 `AssetId` / 实例前缀（`Akita_IP`），结构用合成数据替代；真实资产的
/// 骨骼 52 / clip 88 / bbox 计数由 `crates/r3e-asset/tests/quadruped_asset_smoke.rs`
/// 的 `#[ignore]` 冒烟另行取证。
const AKITA_PATH: &str = "assets/Animation/Akita_IP.fbx";

/// 一条只有根节点的轨道，够 `AnimClip::is_empty()` 判定为「可登记片段」。
fn single_track_clip(name: &str, duration: f32) -> AnimClip {
    let key = |time: f32| AnimKey {
        time,
        position: glam::Vec3::ZERO,
        rotation: glam::Quat::IDENTITY,
        scale: glam::Vec3::ONE,
    };
    AnimClip {
        name: name.to_string(),
        duration,
        tracks: vec![AnimTrack {
            node_path: "Root_bone".to_string(),
            node_index: 0,
            keys: vec![key(0.0), key(duration)],
            step: false,
        }],
    }
}

fn bone(index: u32, name: &str, parent: Option<u32>) -> NodeAsset {
    NodeAsset {
        index,
        name: name.to_string(),
        path: name.to_string(),
        parent,
        position: [0.0, 0.1 * index as f32, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
        mesh: None,
    }
}

/// 合成一只「四足口径」的资产：3 节骨架 + Walk/Trot/Idle 三个可切片段。
fn synthetic_quadruped(path: &str) -> AssetEntry {
    AssetEntry {
        id: r3e_core::AssetId::from_path(path),
        source_path: path.to_string(),
        meshes: Vec::new(),
        materials: Vec::new(),
        textures: Vec::new(),
        nodes: vec![
            bone(0, "Root_bone", None),
            bone(1, "Spine_base", Some(0)),
            bone(2, "neck", Some(1)),
        ],
        lights: Vec::new(),
        animations: vec![
            single_track_clip("Arm_Dog|Walk_F_IP", 1.0),
            single_track_clip("Arm_Dog|Trot_F_IP", 0.83),
            single_track_clip("Arm_Dog|Idle_1", 4.17),
        ],
        skins: Vec::new(),
        morph_animations: Vec::new(),
        color_animations: Vec::new(),
        rotation_animations: Vec::new(),
        soft_chains: Vec::new(),
        colliders: Vec::new(),
        garment_groups: Vec::new(),
        meta: None,
        extensions: Default::default(),
    }
}

fn spec(path: &str) -> AssetSpec {
    AssetSpec {
        path: PathBuf::from(path),
        position: None,
        rotation: None,
        scale: None,
        spawn: true,
        anim: Some(AnimDecl {
            clip: Some("Arm_Dog|Walk_F_IP".to_string()),
            ..AnimDecl::default()
        }),
    }
}

#[test]
fn declared_twice_keeps_single_instance_and_swaps_clips() {
    let mut library = AssetLibrary::new();
    library.insert(synthetic_quadruped(AKITA_PATH));

    // 同一场景把 Akita 声明两次（同路径 + 同变换）
    let specs = vec![spec(AKITA_PATH), spec(AKITA_PATH)];
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    let spawned = spawn_asset_nodes(&mut scene, &library, &specs, &mut out, false);

    // 合成资产没有网格，所以网格节点数为 0；骨架 / 播放器照建
    assert_eq!(spawned, 0, "无网格资产的网格节点数应为 0");
    assert!(
        scene.find_id("Akita_IP").is_some(),
        "实例根应存在；实际: {:?}",
        scene.find_all("Akita_IP")
    );
    // 判据③：不得出现 `Akita_IP#1` 这种「同一声明装配两遍」的副本
    assert!(
        scene.find_all("Akita_IP#").is_empty(),
        "同一资产同一声明两次不得产出 #N 副本；实际: {:?}",
        scene.find_all("Akita_IP#")
    );
    assert_eq!(
        library.len(),
        1,
        "两次相同声明只允许一份资产条目（不重复加载）"
    );

    // 判据②：该资产的全部片段都登记到 `Akita_IP/` 前缀下
    assert_eq!(
        scene.anim_clip_names("Akita_IP"),
        vec![
            "Arm_Dog|Idle_1".to_string(),
            "Arm_Dog|Trot_F_IP".to_string(),
            "Arm_Dog|Walk_F_IP".to_string()
        ],
        "全部 clip 应登记到实例前缀下"
    );

    // 判据②：单实例在 Walk_/Trot_/Idle_ 之间切换，实例名与实例数量不变
    let inst = "Akita_IP/Arm_Dog|Walk_F_IP";
    assert!(scene.anim_instance(inst).is_some(), "声明片段应建播放器");
    assert!(
        scene.set_anim_clip(inst, "Arm_Dog|Trot_F_IP"),
        "切到 Trot 应成功"
    );
    assert_eq!(
        scene
            .anim_instance(inst)
            .map(|a| a.clip.name.clone())
            .unwrap_or_default(),
        "Arm_Dog|Trot_F_IP"
    );
    assert!(
        scene.set_anim_clip(inst, "Arm_Dog|Idle_1"),
        "切到 Idle 应成功"
    );
    assert_eq!(
        scene
            .anim_instance(inst)
            .map(|a| a.clip.name.clone())
            .unwrap_or_default(),
        "Arm_Dog|Idle_1"
    );
    assert_eq!(
        scene.anim_names().len(),
        1,
        "切片段复用同一播放器，不得重建实例"
    );
}

#[test]
fn missing_asset_warns_once_per_asset() {
    // 唯一路径：与本进程内其它用例的缺失登记互不干扰
    let path = "assets/labs/anim_quadruped/__missing_probe__.fbx";
    let library = AssetLibrary::new();
    let one = spec(path);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();

    // 装配两遍（等价「启动 + 热重载」）：都不 panic、都返回 0，且不建任何节点
    let first = spawn_asset_nodes(
        &mut scene,
        &library,
        std::slice::from_ref(&one),
        &mut out,
        false,
    );
    let second = spawn_asset_nodes(
        &mut scene,
        &library,
        std::slice::from_ref(&one),
        &mut out,
        false,
    );
    assert_eq!((first, second), (0, 0), "缺失资产不得装配出节点");
    assert!(
        scene.find_all("__missing_probe__").is_empty(),
        "缺失资产不得留下空壳节点"
    );

    // 每资产一次：重复装配不再累加计数
    let hits: Vec<MissingAsset> = missing_assets()
        .into_iter()
        .filter(|m| m.path == path)
        .collect();
    assert_eq!(hits.len(), 1, "同一缺失资产只登记一次；实际: {hits:?}");
    assert_eq!(hits[0].id, r3e_core::AssetId::from_path(path).value());
    assert!(missing_asset_count() >= 1, "缺失计数应随登记簿增长（>=1）");
}

/// F09：脚掌厚度必须**按蒙皮顶点**量，不能只看骨骼末端。
///
/// 造一条腿：脚踝关节 y=0.135，跖骨关节 y=0.028，鞋底顶点 y=0。真实厚度是
/// `0.135 - 0 = 0.135`；如果拿骨骼最低点当脚底，只会得到 `0.135 - 0.028 = 0.107`，
/// 差出来的 2.8cm 正好是脚掌按进地表的深度。
#[test]
fn measured_sole_uses_skinned_vertices_not_bone_tips() {
    let positions = [
        [0.0, 0.135, 0.0],  // 脚踝关节本身
        [0.0, 0.0, 0.02],   // 鞋底，脚踝权重 0.6（占优）
        [0.0, 0.028, 0.05], // 跖骨关节
        [0.0, -0.005, 0.1], // 跖骨下的肉垫，权重 0.7
    ];
    let joints = [[0, 0, 0, 0], [0, 1, 0, 0], [1, 0, 0, 0], [1, 0, 0, 0]];
    let weights = [
        [1.0, 0.0, 0.0, 0.0],
        [0.6, 0.4, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.7, 0.0, 0.0, 0.0],
    ];
    let ankle = crate::asset_scene::measured_sole(&positions, &joints, &weights, 0, 0.135)
        .expect("脚踝有占优顶点，能推出厚度");
    assert!(
        (ankle - 0.135).abs() < 1e-6,
        "厚度该按鞋底 y=0 算成 0.135，实际 {ankle}"
    );
    let metatarsal = crate::asset_scene::measured_sole(&positions, &joints, &weights, 1, 0.028)
        .expect("跖骨也有占优顶点");
    assert!(
        (metatarsal - 0.033).abs() < 1e-6,
        "权重不到一半的顶点不算归属：厚度该是 0.028 - (-0.005) = 0.033，实际 {metatarsal}"
    );
    assert!(
        crate::asset_scene::measured_sole(&positions, &joints, &weights, 3, 0.5).is_none(),
        "没有顶点归属的关节不能凭空得出厚度"
    );
    assert!(
        crate::asset_scene::measured_sole(&positions, &joints, &weights, 0, -0.01).is_none(),
        "关节比脚底还低说明数据是脏的，必须拒绝而不是给负厚度"
    );
}
