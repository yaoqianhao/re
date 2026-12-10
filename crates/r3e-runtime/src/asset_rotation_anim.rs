//! KHR_texture_transform/rotation 动画的运行时注册。
//!
//! 从 AssetEntry::rotation_animations 建 Scene::rotation_anims 实例。

use r3e_core::Scene;

/// 为一次资产实例注册全部 UV 旋转轨道。
pub(crate) fn register_rotation_anims(
    scene: &mut Scene,
    asset: r3e_core::AssetId,
    entry: &r3e_asset::AssetEntry,
    prefix: &str,
    decl: &r3e_core::AnimDecl,
) {
    if entry.rotation_animations.is_empty() {
        return;
    }
    for track in &entry.rotation_animations {
        let name = format!("{prefix}/material#{}/uvRotation", track.material_index);
        scene
            .rotation_anims
            .push(r3e_core::anim::RotationAnimInstance {
                name: name.clone(),
                track: std::sync::Arc::new(track.clone()),
                asset,
                material_index: track.material_index,
                time: decl.time.unwrap_or(0.0),
                speed: decl.speed.unwrap_or(1.0),
                looping: decl.looping.unwrap_or(true),
                playing: decl.play.unwrap_or(true),
            });
        log::info!(
            "UV 旋转动画实例 `{name}`：{} 关键帧 / {:.2}s",
            track.keys.len(),
            track.duration()
        );
    }
}
