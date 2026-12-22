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
use crate::asset_missing::{missing_asset_count, missing_assets, MissingAsset};
use crate::asset_scene::spawn_asset_nodes;

/// 真四足资产 `Akita_IP.fbx` 的路径口径（24.8 MiB，`assets/Animation/` 已 gitignore）。
///
/// 单测**不读真文件**：D5=A 决定资产不入仓，CI 上没有这份 FBX。这里只用它的
/// 路径派生 `AssetId` / 实例前缀（`Akita_IP`），结构用合成数据替代；真实资产的
/// 骨骼 52 / clip 88 / bbox 计数由 `crates/r3e-asset/tests/quadruped_asset_smoke.rs`
/// 的 `#[ignore]` 冒烟另行取证。
const AKITA_PATH: &str = "assets/Animation/Akita_IP.fbx";

/// 一条只有根节点的轨道，够 `AnimClip::is_empty()` 判定为「可登记片段」。
pub(crate) fn single_track_clip(name: &str, duration: f32) -> AnimClip {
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
        visible: true,
    }
}

/// 合成一只「四足口径」的资产：3 节骨架 + Walk/Trot/Idle 三个可切片段。
pub(crate) fn synthetic_quadruped(path: &str) -> AssetEntry {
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
        cameras: Vec::new(),
        material_variants: Vec::new(),
        animations: vec![
            single_track_clip("Arm_Dog|Walk_F_IP", 1.0),
            single_track_clip("Arm_Dog|Trot_F_IP", 0.83),
            single_track_clip("Arm_Dog|Idle_1", 4.17),
        ],
        skins: Vec::new(),
        morph_animations: Vec::new(),
        morph_stats: Default::default(),
        color_animations: Vec::new(),
        uv_animations: Vec::new(),
        visibility_animations: Vec::new(),
        intensity_animations: Vec::new(),
        camera_animations: Vec::new(),
        soft_chains: Vec::new(),
        colliders: Vec::new(),
        garment_groups: Vec::new(),
        meta: None,
        extensions: Default::default(),
    }
}

pub(crate) fn spec(path: &str) -> AssetSpec {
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

/// 最小三顶点网格 —— 只为让 `spawn_asset_nodes` 走到「挂网格」那条分支。
fn tri_mesh(name: &str, node_path: &str) -> r3e_asset::MeshAsset {
    r3e_asset::MeshAsset {
        name: name.to_string(),
        node_path: node_path.to_string(),
        positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        normals: vec![[0.0, 0.0, 1.0]; 3],
        uvs: vec![[0.0, 0.0]; 3],
        uvs1: Vec::new(),
        colors: Vec::new(),
        indices: vec![0, 1, 2],
        primitive_mode: 4,
        has_explicit_normals: true,
        instance_trs: Vec::new(),
        material_parts: Vec::new(),
        aabb_min: [0.0, 0.0, 0.0],
        aabb_max: [1.0, 1.0, 0.0],
        node_local_matrix: r3e_core::Mat4::IDENTITY.to_cols_array_2d(),
        source_path: "synthetic.gltf".to_string(),
        joints: Vec::new(),
        weights: Vec::new(),
        skin: None,
        morph: r3e_core::MorphSet::new(Vec::new()),
        morph_weights: Vec::new(),
        morph_frame_aabb: None,
        source_vertex_count: 3,
        source_face_count: 1,
        source_triangle_count: 1,
    }
}

#[test]
fn invisible_nodes_spawn_hidden_scene_meshes() {
    // `KHR_node_visibility`：网格挂在节点上，节点不可见 ⇒ 装配出来的物件也要
    // `visible: false`（渲染侧 `instancing.rs` 据此跳过，拾取 / 统计同理）。
    // 这是「导入算了有效可见性」与「装配用上了」之间的接缝：漏了这一处，
    // 导入侧的 `NodeAsset::visible` 就只是个没人读的字段。
    let path = "models/visibility.gltf";
    let mut asset = synthetic_quadruped(path);
    asset.animations.clear();
    asset.meshes = vec![
        tri_mesh("Cube", "VisibleCube"),
        tri_mesh("Cube", "HiddenCube"),
    ];
    asset.nodes = vec![
        NodeAsset {
            index: 0,
            name: "VisibleCube".to_string(),
            path: "VisibleCube".to_string(),
            parent: None,
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            mesh: Some(0),
            visible: true,
        },
        NodeAsset {
            index: 1,
            name: "HiddenCube".to_string(),
            path: "HiddenCube".to_string(),
            parent: None,
            position: [2.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            mesh: Some(1),
            visible: false,
        },
    ];

    let mut library = AssetLibrary::new();
    library.insert(asset);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    let spawned = spawn_asset_nodes(&mut scene, &library, &[spec(path)], &mut out, false);
    assert_eq!(spawned, 2, "两个网格节点各出一个物件");

    let hidden: Vec<String> = scene
        .iter()
        .filter(|n| !n.visible)
        .map(|n| n.name.clone())
        .collect();
    assert_eq!(
        hidden.len(),
        1,
        "只有 HiddenCube 那个物件该不可见：{hidden:?}"
    );
    assert!(
        hidden[0].contains("HiddenCube"),
        "不可见的应是 HiddenCube：{}",
        hidden[0]
    );
}

#[test]
fn visibility_tracks_bind_to_mesh_node_and_light_key() {
    // `KHR_node_visibility` 动画的注册口径：一个节点可能同时挂网格与灯
    // （`CubeVisibility` 是网格、`LightVisibility` 是灯），注册时两条出口都要接上。
    use r3e_asset::{LightAsset, LightAssetKind};
    use r3e_core::visibility_anim::{VisibilityKey, VisibilityTrack};

    let path = "models/animated_visibility.gltf";
    let mut asset = synthetic_quadruped(path);
    asset.animations.clear();
    asset.meshes = vec![tri_mesh("Cube", "AnimatedVisibility")];
    asset.nodes = vec![NodeAsset {
        index: 5,
        name: "AnimatedVisibility".to_string(),
        path: "AnimatedVisibility".to_string(),
        parent: None,
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        mesh: Some(0),
        visible: true,
    }];
    asset.lights = vec![LightAsset {
        name: "A_Point".to_string(),
        kind: LightAssetKind::Point,
        color: [1.0; 3],
        intensity: 25.0,
        range: None,
        inner_deg: 0.0,
        outer_deg: 0.0,
        position: [0.0, 1.0, 0.0],
        direction: [0.0, -1.0, 0.0],
        node_index: 5,
        light_index: 0,
    }];
    asset.visibility_animations = vec![VisibilityTrack {
        node_index: 5,
        keys: vec![
            VisibilityKey {
                time: 0.0,
                visible: true,
            },
            VisibilityKey {
                time: 0.5,
                visible: false,
            },
        ],
    }];

    let mut library = AssetLibrary::new();
    library.insert(asset);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    let spawned = spawn_asset_nodes(&mut scene, &library, &[spec(path)], &mut out, false);
    assert_eq!(spawned, 1, "一个网格节点");

    assert_eq!(scene.visibility_anims.len(), 1, "一条轨道一个实例");
    let inst = &scene.visibility_anims[0];
    assert!(inst.node.is_some(), "网格出口要解析到场景节点");
    assert!(
        inst.light_key
            .as_deref()
            .is_some_and(|k| k.contains("A_Point")),
        "灯出口要按装配 key 复原：{:?}",
        inst.light_key
    );
    // 基线取装配后的强度（这里没被 `sanitized()` 夹过，仍是 25）。
    assert!((inst.light_base - 25.0).abs() < 1e-4, "{}", inst.light_base);
    assert!(
        inst.name.contains("node#5"),
        "实例名带节点下标：{}",
        inst.name
    );
}

#[test]
fn intensity_track_binds_to_every_lamp_that_shares_the_definition() {
    // 一条强度轨道挂在**灯定义**上：同一个 `lights[0]` 被两个节点引用时，
    // 场景里两盏灯必须一起被驱动（漏掉一个就是「三盏灯只有一盏在闪」）。
    use r3e_asset::{LightAsset, LightAssetKind};
    use r3e_core::intensity_anim::{IntensityKey, IntensityTrack};

    let path = "models/lamp_intensity.gltf";
    let mut asset = synthetic_quadruped(path);
    asset.animations.clear();
    asset.meshes.clear();
    asset.nodes = vec![
        NodeAsset {
            index: 0,
            name: "lampA".to_string(),
            path: "lampA".to_string(),
            parent: None,
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            mesh: None,
            visible: true,
        },
        NodeAsset {
            index: 1,
            name: "lampB".to_string(),
            path: "lampB".to_string(),
            parent: None,
            position: [1.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            mesh: None,
            visible: true,
        },
    ];
    let lamp = |name: &str, node: u32| LightAsset {
        name: name.to_string(),
        kind: LightAssetKind::Point,
        color: [1.0; 3],
        intensity: 10.0,
        range: None,
        inner_deg: 0.0,
        outer_deg: 0.0,
        position: [0.0, 1.0, 0.0],
        direction: [0.0, -1.0, 0.0],
        node_index: node,
        light_index: 0, // 两盏灯引用**同一个**定义
    };
    asset.lights = vec![lamp("A_Point", 0), lamp("B_Point", 1)];
    asset.intensity_animations = vec![IntensityTrack {
        light_index: 0,
        step: false,
        keys: vec![
            IntensityKey {
                time: 0.0,
                intensity: 0.0,
            },
            IntensityKey {
                time: 1.0,
                intensity: 4.0,
            },
        ],
    }];

    let mut library = AssetLibrary::new();
    library.insert(asset);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    spawn_asset_nodes(&mut scene, &library, &[spec(path)], &mut out, false);

    assert_eq!(scene.lights.len(), 2, "两个节点各一盏灯");
    assert_eq!(scene.intensity_anims.len(), 1, "一条定义一个实例");
    let inst = &scene.intensity_anims[0];
    assert_eq!(
        inst.light_keys.len(),
        2,
        "两盏灯都要被驱动：{:?}",
        inst.light_keys
    );
    assert!(
        inst.name.contains("lights#0"),
        "实例名带灯定义下标：{}",
        inst.name
    );

    // 推进半秒：两盏灯都应是曲线中点的 2.0（不是静态的 10.0）
    scene.update_animations(0.5);
    let intensities: Vec<f32> = scene.lights.iter().map(|l| l.intensity).collect();
    assert!(
        intensities.iter().all(|v| (v - 2.0).abs() < 1e-4),
        "两盏灯都该被曲线驱动到 2.0：{intensities:?}"
    );
}

#[test]
fn asset_cameras_are_registered_but_not_applied() {
    // `cameras` 核心规范：资产相机只进「可选用清单」，**不自动接管**渲染相机 ——
    // 相机节点没有几何，自动套用会改掉所有带相机资产的构图（16 模型 / 32 变体）。
    use r3e_asset::{CameraAsset, CameraKind};

    let path = "models/cams.gltf";
    let mut asset = synthetic_quadruped(path);
    asset.animations.clear();
    asset.nodes.clear();
    asset.cameras = vec![CameraAsset {
        name: "CamA".to_string(),
        node_index: 0,
        kind: CameraKind::Perspective {
            yfov_deg: 40.0,
            aspect: Some(1.0),
            znear: 0.01,
            zfar: Some(100.0),
        },
        position: [1.0, 2.0, 3.0],
        direction: [0.0, 0.0, 1.0],
        up: [0.0, 1.0, 0.0],
        right: [1.0, 0.0, 0.0],
    }];

    let mut library = AssetLibrary::new();
    library.insert(asset);
    let mut scene = Scene::new();
    let before = scene.camera;
    let mut out: Vec<NodeId> = Vec::new();
    let spec = AssetSpec {
        path: PathBuf::from(path),
        position: Some([10.0, 0.0, 0.0]),
        rotation: None,
        scale: None,
        spawn: true,
        anim: None,
    };
    spawn_asset_nodes(&mut scene, &library, &[spec], &mut out, false);

    // 零迁移：装配完渲染相机一个字段都不能变。
    assert_eq!(scene.camera.position, before.position);
    assert_eq!(scene.camera.fov_deg, before.fov_deg);

    let names = scene.asset_camera_names();
    assert_eq!(names, vec!["cams/CamA".to_string()], "{names:?}");
    let cam = scene.asset_camera("cams/CamA").expect("相机应已登记");
    // 实例摆放 [10,0,0] 要叠到相机位置上（与网格 / 灯同一套 spec）。
    assert_eq!(cam.position, glam::Vec3::new(11.0, 2.0, 3.0));
    assert_eq!(
        cam.target,
        glam::Vec3::new(11.0, 2.0, 4.0),
        "target = pos + 朝向"
    );

    // 显式启用才生效。
    assert!(scene.apply_asset_camera("cams/CamA"));
    assert_eq!(scene.camera.position, glam::Vec3::new(11.0, 2.0, 3.0));
    assert!((scene.camera.fov_deg - 40.0).abs() < 1e-6);
}

#[test]
fn asset_material_variants_are_registered_but_not_selected() {
    // `KHR_materials_variants`：装配只登记名字表，**默认不选**任何一个变体。
    // 选中的话 32 个变体的像素基线会全变；不选则渲染仍读各分段的默认材质。
    let path = "models/variants.gltf";
    let mut asset = synthetic_quadruped(path);
    asset.animations.clear();
    asset.nodes.clear();
    asset.material_variants = vec!["night".to_string(), "day".to_string()];

    let mut library = AssetLibrary::new();
    library.insert(asset);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    let spec = AssetSpec {
        path: PathBuf::from(path),
        position: None,
        rotation: None,
        scale: None,
        spawn: true,
        anim: None,
    };
    spawn_asset_nodes(&mut scene, &library, &[spec], &mut out, false);

    assert_eq!(
        scene.material_variant_names(r3e_core::AssetId::from_path(path)),
        ["night", "day"],
        "名字表要按 glTF 声明顺序登记"
    );
    assert!(
        scene
            .selected_material_variant(r3e_core::AssetId::from_path(path))
            .is_none(),
        "默认不选 —— 零迁移的守卫"
    );
    assert!(scene.material_variant_selections().is_empty());
    // 显式选择才生效。
    assert!(scene.select_material_variant(r3e_core::AssetId::from_path(path), "day"));
    assert_eq!(
        scene.selected_material_variant(r3e_core::AssetId::from_path(path)),
        Some(1),
        "序号即声明顺序里的位置"
    );
}

/// 一张只有路径、没有任何顶点的网格：装配只读 `node_path` / 下标，不碰几何。
pub(crate) fn empty_mesh(node_path: &str) -> r3e_asset::MeshAsset {
    r3e_asset::MeshAsset {
        name: "Body".to_string(),
        node_path: node_path.to_string(),
        positions: Vec::new(),
        normals: Vec::new(),
        uvs: Vec::new(),
        uvs1: Vec::new(),
        colors: Vec::new(),
        indices: Vec::new(),
        primitive_mode: 4,
        has_explicit_normals: true,
        instance_trs: Vec::new(),
        material_parts: Vec::new(),
        aabb_min: [0.0; 3],
        aabb_max: [0.0; 3],
        node_local_matrix: glam::Mat4::IDENTITY.to_cols_array_2d(),
        source_path: node_path.to_string(),
        joints: Vec::new(),
        weights: Vec::new(),
        skin: None,
        morph: Default::default(),
        morph_weights: Default::default(),
        morph_frame_aabb: None,
        source_vertex_count: 0,
        source_face_count: 0,
        source_triangle_count: 0,
    }
}

/// D-3：`KHR_node_hoverability` / `KHR_node_selectability` 必须落到场景节点上。
///
/// 夹具刻意让**父节点写 false、子节点自己写 true**：资产层沿 glTF 父链解析出的
/// 有效值应当是 false，装配只负责搬运，不再重新解释扩展语义。可选中反向（父不写、子写 false），用来证明两个开关互不牵连。
#[test]
fn interaction_flags_land_on_spawned_mesh_nodes() {
    use r3e_asset::extensions::InteractionFlags;
    use r3e_asset::NodeAsset;

    let path = "assets/Animation/__interaction_probe__.fbx";
    let node = |index: u32, name: &str, parent: Option<u32>, mesh: Option<u32>| NodeAsset {
        index,
        name: name.to_string(),
        path: name.to_string(),
        parent,
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        mesh,
        visible: true,
    };
    let mut entry = synthetic_quadruped(path);
    entry.meshes = vec![empty_mesh("Group/Body")];
    entry.nodes = vec![
        node(0, "Group", None, None),
        node(1, "Group/Body", Some(0), Some(0)),
    ];
    entry.extensions.interaction =
        InteractionFlags::from_declarations(vec![Some(false), Some(true)], vec![None, Some(false)]);

    let mut library = AssetLibrary::new();
    library.insert(entry);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    let spawned = spawn_asset_nodes(&mut scene, &library, &[spec(path)], &mut out, false);
    assert_eq!(spawned, 1, "一个网格应装配成一个节点");

    let id = scene.find_id("Group/Body").expect("网格节点名取 node_path");
    let spawned_node = scene.get(id).expect("节点");
    assert!(
        !spawned_node.hoverable,
        "祖先写了 hoverable: false，有效值必须是 false（子节点自己写 true 也没用）"
    );
    assert!(!spawned_node.selectable, "子节点自己写了 selectable: false");
}

/// 没有交互扩展的资产：装配路径一行都不该改（零迁移守卫）。
#[test]
fn interaction_flags_default_true_without_extension() {
    let path = "assets/Animation/__interaction_plain__.fbx";
    let mut entry = synthetic_quadruped(path);
    entry.meshes = vec![empty_mesh("Group/Body")];
    entry.nodes = vec![r3e_asset::NodeAsset {
        index: 0,
        name: "Group/Body".to_string(),
        path: "Group/Body".to_string(),
        parent: None,
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        mesh: Some(0),
        visible: true,
    }];

    let mut library = AssetLibrary::new();
    library.insert(entry);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    spawn_asset_nodes(&mut scene, &library, &[spec(path)], &mut out, false);

    let id = scene.find_id("Group/Body").expect("网格节点");
    let n = scene.get(id).expect("节点");
    assert!(n.hoverable && n.selectable, "缺省都必须可交互");
}

/// B8-D2：`KHR_interactivity` 的图实例只能在这一刻建立映射。
///
/// 夹具刻意让**父节点没有网格、子节点有网格**：父的 glTF 下标在 `nodes` 表里必须是
/// `None`（本实现不支持无网格节点的指针读写），子节点必须正好指向装配出来的那个场景节点。随后真跑一帧 `tick_graphs`，证明图写的是这一个实例的节点。
#[test]
fn asset_graph_maps_mesh_nodes_and_writes_them() {
    use r3e_core::interactivity::Graph;

    let path = "assets/Animation/__graph_probe__.fbx";
    let mut entry = synthetic_quadruped(path);
    entry.meshes = vec![empty_mesh("Spine_base")];
    entry.nodes = vec![bone(0, "Root_bone", None), bone(1, "Spine_base", Some(0))];
    entry.nodes[1].mesh = Some(0);

    let mut library = AssetLibrary::new();
    library.insert(entry.clone());
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    spawn_asset_nodes(&mut scene, &library, &[spec(path)], &mut out, false);
    assert!(
        scene.graphs.is_empty(),
        "没有声明图的资产一条运行态都不该登记（零迁移）"
    );

    // 换一份带图的资产重装配：同一份合成资产 + 一张 onStart 改位移的图。
    let mut with_graph = entry;
    with_graph.extensions.graphs = vec![Graph::from_json(&serde_json::json!({
        "types": [{ "signature": "float3" }],
        "declarations": [{ "op": "event/onStart" }, { "op": "pointer/set" }],
        "nodes": [
            { "declaration": 0, "flows": { "out": { "node": 1 } } },
            { "declaration": 1,
              "configuration": { "pointer": "/nodes/1/translation" },
              "values": { "value": { "value": [1, 2, 3], "type": 0 } } }
        ]
    }))
    .expect("图应可解析")];
    let mut library = AssetLibrary::new();
    library.insert(with_graph);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    spawn_asset_nodes(&mut scene, &library, &[spec(path)], &mut out, false);

    assert_eq!(scene.graphs.len(), 1, "一份图运行态（每资产实例一份）");
    let g = &scene.graphs[0];
    assert_eq!(g.nodes.len(), 2);
    assert_eq!(g.nodes[0], None, "父节点没有网格，建不出映射");
    assert_eq!(g.nodes[1], Some(out[0]), "有网格的节点映射到装配出的物件");
    assert_eq!(g.parents[1], Some(0), "父链按 glTF 下标带过来");

    scene.tick_graphs(0.016);
    assert_eq!(
        scene.get(out[0]).expect("节点").transform.position,
        r3e_core::Vec3::new(1.0, 2.0, 3.0),
        "图写的必须是这一个实例的节点"
    );
}
