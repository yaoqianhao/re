//! `KHR_animation_pointer` 逐贴图 UV 变换动画的运行时注册。
//!
//! 从 `AssetEntry::uv_animations` 建 `Scene::uv_anims` 实例。与颜色轨道同构，
//! 但一条轨道只作用于**一个贴图槽**（`UvTrack::slot`），因此实例里除了
//! `material_index` 还要记槽位——渲染侧靠这两个下标定位 `tex_uv` 里的 32 字节。

use r3e_core::Scene;

/// 为一次资产实例注册全部逐贴图 UV 轨道。
pub(crate) fn register_uv_anims(
    scene: &mut Scene,
    asset: r3e_core::AssetId,
    entry: &r3e_asset::AssetEntry,
    prefix: &str,
    decl: &r3e_core::AnimDecl,
) {
    if entry.uv_animations.is_empty() {
        return;
    }
    for track in &entry.uv_animations {
        // 名字里带槽位：同一材质的底色与金属粗糙度各有一条轨道，只写材质下标会重名，
        // 脚本按键取轨道时就会互相顶掉。
        let name = format!(
            "{prefix}/material#{}/tex#{}/uv",
            track.material_index, track.slot
        );
        scene.uv_anims.push(r3e_core::anim::UvAnimInstance {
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
            "逐贴图 UV 动画实例 `{name}`：{} 关键帧 / {:.2}s",
            track.keys.len(),
            track.duration()
        );
    }
}
