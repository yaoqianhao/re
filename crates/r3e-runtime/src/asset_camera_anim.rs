//! 相机投影动画的运行时注册（`KHR_animation_pointer` → `cameras/*/…`，C-8）。
//!
//! 与灯强度那条（`asset_intensity_anim`）同构，但寻址更简单：灯的定义下标要经
//! 「定义 → 引用节点」二次展开成 key，而相机导入层（B6）已经按节点展开成多个
//! `CameraAsset`（每个带自己的 `node_index`），这里的 `camera_index` 直接对位
//! `entry.cameras[camera_index]`，再用装配时登记的清单名（`{stem}/{相机名}`，
//! 重名加 `#N`）落到 `Scene::asset_cameras`。
//!
//! **只驱动已接管的相机语义由推进循环保证**：本模块把清单名登记进实例；
//! `Scene::update_animations` 采样后先写清单条目，再同步到
//! `applied_asset_camera` 指向的渲染相机（见 `scene/anim.rs`）。未接管的相机
//! 只更新清单——与「登记不启用」的零迁移口径一致。

use r3e_core::Scene;

use crate::app::AssetSpec;

/// 为一次资产实例注册全部相机投影轨道。
pub(crate) fn register_camera_anims(
    scene: &mut Scene,
    entry: &r3e_asset::AssetEntry,
    _spec: &AssetSpec,
    path_str: &str,
    decl: &r3e_core::AnimDecl,
) {
    if entry.camera_animations.is_empty() || entry.cameras.is_empty() {
        return;
    }
    let stem = std::path::Path::new(path_str)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("asset")
        .to_string();
    let mut dangling = 0usize;
    for track in &entry.camera_animations {
        // camera_index 对位导入层按节点展开的相机表；越界按坏数据处理
        let Some(cam) = entry.cameras.get(track.camera_index as usize) else {
            dangling += 1;
            continue;
        };
        // 装配时的清单名（与 asset_cameras.rs 的构造同源）；重名时
        // register_asset_camera 加过 #N，这里按「前缀匹配最后一个」兜不住
        // 理论上的多实例重名——直接要求前缀存在，找不到记 dangling。
        let base = format!("{stem}/{}", cam.name);
        let names: Vec<String> = scene
            .asset_cameras
            .iter()
            .map(|c| c.name.clone())
            .filter(|name| name == &base || name.strip_prefix(&format!("{base}#")).is_some())
            .collect();
        if names.is_empty() {
            dangling += 1;
            continue;
        }
        let name = format!("{stem}/cameras#{}/{}", track.camera_index, cam.name);
        log::info!(
            "相机动画实例 `{name}`：{} 关键帧 / {:.2}s（驱动 {} 台相机）",
            track.keys.len(),
            track.duration(),
            names.len()
        );
        scene.camera_anims.push(r3e_core::anim::CameraAnimInstance {
            name,
            track: std::sync::Arc::new(track.clone()),
            camera_names: names,
            time: decl.time.unwrap_or(0.0),
            speed: decl.speed.unwrap_or(1.0),
            looping: decl.looping.unwrap_or(true),
            playing: decl.play.unwrap_or(true),
        });
    }
    if dangling > 0 {
        log::warn!(
            "资产 `{path_str}` 有 {dangling} 条相机轨道没有落到任何已登记相机（下标越界 / 相机没装配），未建实例"
        );
    }
}
