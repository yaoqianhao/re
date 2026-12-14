//! 相机投影动画（C-8）注册与驱动的单测。
//!
//! 拆成独立文件的原因：`crates/r3e-runtime/src/asset_scene_tests.rs` 已到
//! `xtask/size_debt` 的 800 行阈值，新测试留在原文件会把该文件顶出门禁；
//! 本文件只在 `cfg(test)` 下编译，也不扩大公开 API。
//!
//! 覆盖判据（C8_PLAN §2）：接管后才驱动渲染相机；未接管的资产只有清单实例、
//! 渲染相机零变化（零迁移）。

use std::path::PathBuf;

use r3e_asset::{AssetLibrary, CameraAsset, CameraKind};
use r3e_core::camera_anim::{CameraKey, CameraProp, CameraTrack};
use r3e_core::{AnimDecl, NodeId, Scene};

use crate::app::AssetSpec;
use crate::asset_scene::spawn_asset_nodes;
use crate::asset_scene_tests::synthetic_quadruped;

#[test]
fn camera_anim_registers_and_drives_applied_cameras() {
    let path = "models/cams_anim.gltf";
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
    asset.camera_animations = vec![CameraTrack {
        camera_index: 0,
        prop: CameraProp::YFov,
        step: false,
        keys: vec![
            CameraKey {
                time: 0.0,
                value: 30.0,
            },
            CameraKey {
                time: 1.0,
                value: 70.0,
            },
        ],
    }];

    let mut library = AssetLibrary::new();
    library.insert(asset);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    spawn_asset_nodes(
        &mut scene,
        &library,
        &[AssetSpec {
            path: PathBuf::from(path),
            position: None,
            rotation: None,
            scale: None,
            spawn: true,
            // 相机实例的播放状态跟 AnimDecl 走；资产节点动画已清空，无干扰源
            anim: Some(AnimDecl::default()),
        }],
        &mut out,
        false,
    );

    // 实例建好、指向清单名
    assert_eq!(scene.camera_anims.len(), 1, "一条定义一个实例");
    assert_eq!(scene.camera_anims[0].camera_names, vec!["cams_anim/CamA"]);

    // 未接管：推进半秒，渲染相机不动（默认 60°），清单条目跟曲线走
    scene.update_animations(0.5);
    assert_eq!(scene.applied_asset_camera, None, "装配期不得自动接管");
    assert!((scene.camera.fov_deg - 60.0).abs() < 1e-5, "渲染相机零迁移");
    assert!(
        (scene.asset_cameras[0].fov_deg - 50.0).abs() < 1e-5,
        "清单条目应被驱动到中点 50，实际 {}",
        scene.asset_cameras[0].fov_deg
    );

    // 接管之后再推进：循环轨道 1.0s 处回卷到 0，渲染相机跟回首值
    assert!(scene.apply_asset_camera("cams_anim/CamA"));
    scene.update_animations(0.5);
    assert!(
        (scene.camera.fov_deg - 30.0).abs() < 1e-5,
        "循环轨道在 1.0s 处回卷到首值 30，实际 {}",
        scene.camera.fov_deg
    );
}
