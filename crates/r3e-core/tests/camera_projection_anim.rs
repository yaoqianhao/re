//! 相机投影动画在运行期的落点（`KHR_animation_pointer` → `cameras/*/…`，C-8）。
//!
//! 守四条语义：
//!
//! 1. **已接管的相机被真驱动**：yfov 轨道推进后 `scene.camera.fov_deg` 跟着变，
//!    `asset_cameras` 清单条目同步更新；
//! 2. **正交半尺寸**：xmag/ymag 轨道只动 `Projection::Orthographic` 的对应字段；
//! 3. **未接管的相机不动渲染相机**：清单条目照常更新，`scene.camera` 保持原样
//!    ——「登记不启用」的零迁移口径在动画侧同样成立；
//! 4. **接管记账**：`apply_asset_camera` 记 `applied_asset_camera`，从未接管为 None。

use std::sync::Arc;

use r3e_core::anim::CameraAnimInstance;
use r3e_core::camera::Projection;
use r3e_core::camera::SceneCamera;
use r3e_core::camera_anim::{CameraKey, CameraProp, CameraTrack};
use r3e_core::Scene;

const CAM: &str = "cam_asset/CamA";

fn camera_track(prop: CameraProp, values: &[(f32, f32)], step: bool) -> Arc<CameraTrack> {
    Arc::new(CameraTrack {
        camera_index: 0,
        prop,
        step,
        keys: values
            .iter()
            .map(|&(time, value)| CameraKey { time, value })
            .collect(),
    })
}

fn instance(track: Arc<CameraTrack>, names: &[&str]) -> CameraAnimInstance {
    CameraAnimInstance {
        name: "cam_asset/cameras#0/CamA".to_string(),
        track,
        camera_names: names.iter().map(|n| n.to_string()).collect(),
        time: 0.0,
        speed: 1.0,
        looping: true,
        playing: true,
    }
}

fn perspective_camera() -> SceneCamera {
    SceneCamera {
        name: CAM.to_string(),
        asset: r3e_core::AssetId::from_path("cam_asset"),
        position: r3e_core::Vec3::new(0.0, 1.0, 5.0),
        target: r3e_core::Vec3::ZERO,
        up: r3e_core::Vec3::Y,
        fov_deg: 50.0,
        znear: 0.1,
        zfar: 100.0,
        aspect: None,
        orthographic: None,
    }
}

fn ortho_camera() -> SceneCamera {
    let mut cam = perspective_camera();
    cam.orthographic = Some((2.0, 1.5));
    cam
}

#[test]
fn camera_anim_drives_applied_camera_fov() {
    let mut scene = Scene::new();
    let name = scene.register_asset_camera(perspective_camera());
    assert_eq!(name, CAM);
    assert!(scene.apply_asset_camera(&name));
    assert_eq!(scene.camera.fov_deg, 50.0);

    scene.camera_anims.push(instance(
        camera_track(CameraProp::YFov, &[(0.0, 40.0), (1.0, 80.0)], false),
        &[CAM],
    ));

    scene.update_animations(0.5);
    // 线性中点：50 → 60
    assert!(
        (scene.camera.fov_deg - 60.0).abs() < 1e-5,
        "已接管的相机 fov 应被驱动到 60，实际 {}",
        scene.camera.fov_deg
    );
    // 清单条目同步更新（真源）
    assert!((scene.asset_cameras[0].fov_deg - 60.0).abs() < 1e-5);
}

#[test]
fn camera_anim_drives_orthographic_mags() {
    let mut scene = Scene::new();
    let name = scene.register_asset_camera(ortho_camera());
    assert!(scene.apply_asset_camera(&name));
    assert_eq!(
        scene.camera.projection,
        Projection::Orthographic {
            xmag: 2.0,
            ymag: 1.5
        }
    );

    // xmag 轨道：0.5s 处线性中点 2 → 3
    scene.camera_anims.push(instance(
        camera_track(CameraProp::XMag, &[(0.0, 2.0), (1.0, 4.0)], false),
        &[name.as_str()],
    ));
    scene.update_animations(0.5);
    assert_eq!(
        scene.camera.projection,
        Projection::Orthographic {
            xmag: 3.0,
            ymag: 1.5
        },
        "xmag 被驱动（线性中点），ymag 保持"
    );
    // 清单条目同步
    assert_eq!(scene.asset_cameras[0].orthographic, Some((3.0, 1.5)));
}

#[test]
fn camera_anim_leaves_unapplied_camera_alone() {
    let mut scene = Scene::new();
    let name = scene.register_asset_camera(perspective_camera());
    // 登记 + 建实例，但**不** apply
    assert_eq!(scene.applied_asset_camera, None);

    scene.camera_anims.push(instance(
        camera_track(CameraProp::YFov, &[(0.0, 40.0), (1.0, 80.0)], false),
        &[name.as_str()],
    ));
    let before = scene.camera;

    scene.update_animations(0.5);
    // 清单条目照常更新
    assert!((scene.asset_cameras[0].fov_deg - 60.0).abs() < 1e-5);
    // 渲染相机一动不动
    assert_eq!(scene.camera.fov_deg, before.fov_deg, "未接管不得动渲染相机");
    assert_eq!(scene.camera.position, before.position);
}

#[test]
fn applied_camera_bookkeeping() {
    let mut scene = Scene::new();
    let name = scene.register_asset_camera(perspective_camera());
    assert_eq!(scene.applied_asset_camera, None, "从未接管时为 None");
    assert!(scene.apply_asset_camera(&name));
    assert_eq!(
        scene.applied_asset_camera.as_deref(),
        Some(CAM),
        "接管后记下清单名"
    );
}

#[test]
fn old_scenes_without_camera_anims_are_untouched() {
    let mut scene = Scene::new();
    let name = scene.register_asset_camera(perspective_camera());
    assert!(scene.apply_asset_camera(&name));
    // 没有任何相机动画实例：推进一帧，相机零变化（判据 5 的场景侧半边）
    let before = scene.camera;
    scene.update_animations(1.0 / 60.0);
    assert_eq!(scene.camera.fov_deg, before.fov_deg);
    assert_eq!(scene.camera.znear, before.znear);
    assert_eq!(scene.camera.zfar, before.zfar);
}
