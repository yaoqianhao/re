//! 资产相机的运行时登记（`cameras` 核心规范，B6）。
//!
//! 把导入层拿到的 [`CameraAsset`](r3e_asset::CameraAsset) 换成场景里的
//! [`SceneCamera`](r3e_core::camera::SceneCamera)：补上实例摆放变换（与网格、灯同一套
//! `spec.position` / `spec.rotation`），并把「位置 + 朝向」折成引擎相机的
//! `position` / `target` 口径（`target = position + direction`）。
//!
//! **只登记、不启用** —— 相机节点没有几何，自动接管会改掉所有带相机资产的构图
//! （样本 16 个模型 / 32 个变体）。启用由场景显式调用 `Scene::apply_asset_camera`。

use glam::{Mat3, Quat, Vec3};

use r3e_asset::CameraKind;
use r3e_core::camera::SceneCamera;
use r3e_core::Scene;

use crate::app::AssetSpec;

/// 把一份资产的相机全部登记进场景，返回登记条数。
pub(crate) fn spawn_asset_cameras(
    scene: &mut Scene,
    entry: &r3e_asset::AssetEntry,
    spec: &AssetSpec,
    path_str: &str,
) -> usize {
    if entry.cameras.is_empty() {
        return 0;
    }
    let rot = spec_rotation(spec);
    let offset = Vec3::from_array(spec.position.unwrap_or([0.0; 3]));
    let stem = stem(path_str);
    let mut n = 0usize;
    for cam in &entry.cameras {
        let position = rot * Vec3::from_array(cam.position) + offset;
        let direction = normalize_or(rot * Vec3::from_array(cam.direction), Vec3::NEG_Z);
        let up = normalize_or(rot * Vec3::from_array(cam.up), Vec3::Y);

        // 透视以外的一律只登记数据：正交相机引擎画不出来，套上去只会让取景「看着像但
        // 比例全错」，所以 `orthographic: Some` 会在 `apply_asset_camera` 里被拒绝。
        let (fov_deg, znear, zfar, aspect, ortho) = match cam.kind {
            CameraKind::Perspective {
                yfov_deg,
                aspect,
                znear,
                zfar,
            } => (
                yfov_deg,
                znear,
                // glTF 的 `zfar` 缺省 = 无限远；引擎必须有有限值，退回引擎默认远平面。
                zfar.unwrap_or(r3e_core::Camera::default().zfar),
                aspect,
                None,
            ),
            CameraKind::Orthographic {
                xmag,
                ymag,
                znear,
                zfar,
            } => (60.0, znear, zfar, None, Some((xmag, ymag))),
        };

        let name = scene.register_asset_camera(SceneCamera {
            name: format!("{stem}/{}", cam.name),
            asset: entry.id,
            position,
            target: position + direction,
            up,
            fov_deg,
            znear,
            zfar,
            aspect,
            orthographic: ortho,
        });
        log::info!("资产相机 `{name}`：{fov_deg:.1}° znear {znear} zfar {zfar}");
        n += 1;
    }
    n
}

/// 归一化；退化时退回给定方向（不留 NaN 给下游判空）。
fn normalize_or(v: Vec3, fallback: Vec3) -> Vec3 {
    if v.length_squared() > 1e-12 {
        v.normalize()
    } else {
        fallback
    }
}

/// 实例旋转矩阵（与网格 / 灯同一套 XYZ 欧拉角约定）。
fn spec_rotation(spec: &AssetSpec) -> Mat3 {
    let e = spec.rotation.unwrap_or([0.0; 3]);
    Mat3::from_quat(Quat::from_euler(glam::EulerRot::XYZ, e[0], e[1], e[2]))
}

/// 名字前缀：资产路径的 file stem。
fn stem(path_str: &str) -> String {
    std::path::Path::new(path_str)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("asset")
        .to_string()
}
