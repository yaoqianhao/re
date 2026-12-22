//! C3 / `EXT_mesh_gpu_instancing`：实例 TRS 与资产摆放的复合口径。
//!
//! 拆成独立文件：`asset_scene_tests.rs` 已逼近 lint-size 的 800 行阈值。

use r3e_asset::AssetLibrary;
use r3e_core::{NodeId, Scene};

use crate::asset_scene::spawn_asset_nodes;
use crate::asset_scene_tests::{empty_mesh, spec, synthetic_quadruped};

/// 实例 TRS 必须真的落到节点上，且旋转是**角度制**。
///
/// `ObjectDesc.rotation` 走 `Transform::set_euler_deg`（角度制），而
/// `Quat::to_euler` 给的是弧度 —— 直接把弧度写进去，实例旋转会被当成「零点几度」的
/// 微倾：SimpleInstancing 的 125 个方块于是全部立正，与参考渲染器
/// （`node.js` 里 `mat4.fromRotationTranslationScale` 直接吃四元数）的随机朝向不符。
/// 顺带钉住取景用的 `instanced_aabb`：它必须按 `T·R·S` 铺开后求并集。
#[test]
fn instance_trs_lands_on_nodes_with_degrees() {
    let path = "models/instancing.gltf";
    let mut asset = synthetic_quadruped(path);
    asset.animations.clear();
    asset.nodes.clear();
    let mut mesh = empty_mesh("node0");
    // 单位方块的两个对角点：绕 Z 转 90° 后 (1,1,1) → (-1,1,1)，缩放 2 倍并平移 → (4,2,2)。
    mesh.positions = vec![[0.0, 0.0, 0.0], [1.0, 1.0, 1.0]];
    let z90 = glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    mesh.instance_trs = vec![
        ([0.0, 0.0, 0.0], z90.to_array(), [1.0, 1.0, 1.0]),
        ([2.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [2.0, 2.0, 2.0]),
    ];
    asset.meshes = vec![mesh];

    let mut library = AssetLibrary::new();
    library.insert(asset.clone());
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    spawn_asset_nodes(&mut scene, &library, &[spec(path)], &mut out, false);

    assert_eq!(out.len(), 2, "每个实例一个节点");
    let first = scene.get(out[0]).expect("第一个实例").transform;
    assert!(
        first.rotation.dot(z90).abs() > 0.999_999,
        "实例旋转必须是 90°（角度制换算），实际 {:?}",
        first.rotation
    );
    let second = scene.get(out[1]).expect("第二个实例").transform;
    assert_eq!(second.position, glam::Vec3::new(2.0, 0.0, 0.0));
    assert_eq!(second.scale, glam::Vec3::splat(2.0), "实例缩放要生效");

    let (min, max) = asset.instanced_aabb().expect("实例化资产应给出实例 AABB");
    for (got, want) in min.iter().zip([-1.0, 0.0, 0.0]) {
        assert!((got - want).abs() < 1e-5, "实例 AABB min {min:?}");
    }
    for (got, want) in max.iter().zip([4.0, 2.0, 2.0]) {
        assert!((got - want).abs() < 1e-5, "实例 AABB max {max:?}");
    }
}

/// 资产摆放必须乘在实例**外层**（参考：`worldTransform · instanceMatrix`）。
///
/// 原实现用实例 TRS 顶替节点变换，`spec.scale` / `spec.position` 整条丢失 ——
/// 抓图工具正是靠「单位化 AABB + 资产缩放」摆位，丢掉缩放后相机落进实例云内部，
/// 125 个方块只剩 1 个进画面。
#[test]
fn spec_placement_composes_outside_instances() {
    let path = "models/placed_instancing.gltf";
    let mut asset = synthetic_quadruped(path);
    asset.animations.clear();
    asset.nodes.clear();
    let mut mesh = empty_mesh("node0");
    mesh.instance_trs = vec![(
        [1.0, 2.0, 3.0],
        glam::Quat::IDENTITY.to_array(),
        [1.0, 1.0, 1.0],
    )];
    asset.meshes = vec![mesh];

    let mut library = AssetLibrary::new();
    library.insert(asset);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    let placed = crate::app::AssetSpec {
        path: std::path::PathBuf::from(path),
        position: Some([10.0, 0.0, 0.0]),
        rotation: None,
        // 2 倍缩放：实例平移也要被它放大（`T_spec · S_spec · T_inst`）。
        scale: Some([2.0, 2.0, 2.0]),
        spawn: true,
        anim: None,
    };
    spawn_asset_nodes(&mut scene, &library, &[placed], &mut out, false);

    let node = scene.get(out[0]).expect("实例节点").transform;
    assert_eq!(
        node.position,
        glam::Vec3::new(12.0, 4.0, 6.0),
        "spec 的平移 + 缩放必须叠在实例平移上"
    );
    assert_eq!(node.scale, glam::Vec3::splat(2.0), "spec 的缩放必须生效");
}

/// 资产摆放的旋转是**角度制**（与 `ObjectDesc.rotation` 同一口径，见 `Scene::spawn`）。
///
/// 逆变换的写法（拿 `spec.rotation` 直接喂 `Quat::from_euler`）把 `[0, 0, 90]`
/// 读成 90 弧度 = 5156°，节点会疯转；这条用例钉住「先换成弧度再进四元数」。
#[test]
fn spec_rotation_is_degrees() {
    let path = "models/rotated_instancing.gltf";
    let mut asset = synthetic_quadruped(path);
    asset.animations.clear();
    asset.nodes.clear();
    let mut mesh = empty_mesh("node0");
    mesh.instance_trs = vec![(
        [1.0, 0.0, 0.0],
        glam::Quat::IDENTITY.to_array(),
        [1.0, 1.0, 1.0],
    )];
    asset.meshes = vec![mesh];

    let mut library = AssetLibrary::new();
    library.insert(asset);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    let placed = crate::app::AssetSpec {
        path: std::path::PathBuf::from(path),
        position: None,
        // 绕 Z 转 90°（角度制）。
        rotation: Some([0.0, 0.0, 90.0]),
        scale: None,
        spawn: true,
        anim: None,
    };
    spawn_asset_nodes(&mut scene, &library, &[placed], &mut out, false);

    let node = scene.get(out[0]).expect("实例节点").transform;
    let z90 = glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    assert!(
        node.rotation.dot(z90).abs() > 0.999_999,
        "spec 旋转 90° 必须是角度制，实际 {:?}",
        node.rotation
    );
    let want = glam::Vec3::new(0.0, 1.0, 0.0);
    assert!(
        (node.position - want).length() < 1e-5,
        "实例平移要跟着 spec 旋转变向：期望 {want:?}，实际 {:?}",
        node.position
    );
}
