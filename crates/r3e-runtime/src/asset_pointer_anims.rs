//! `KHR_animation_pointer` 三条非 TRS 轨道（材质颜色 / 逐贴图 UV / 可见性 + 灯强度）
//! 的**注册入口**。
//!
//! 只做编排，不搬实现：颜色与 UV 在装配网格时按材质登记，可见性与灯强度则必须等
//! **灯落地之后**才能算基线 / 确认 key 存在。三个域的参数完全相同（`scene` / `entry` /
//! `spec` / `path_str` / `decl`，可见性多一个 `mesh_nodes`），所以合成一个入口，
//! 让 `asset_scene.rs` 不必为每加一条 pointer 轨道就多写一段调用。
//!
//! 顺序有意固定为「可见性 → 灯强度」之外的**各自独立**：两者写的是同一盏灯的
//! `intensity`，但组合语义在 `Scene::update_animations` 里统一处理（强度先算、
//! 可见性再乘），与这里的注册顺序无关。

use r3e_core::Scene;

use crate::app::AssetSpec;

/// 为一个刚装配完的资产实例注册全部 pointer 轨道。
///
/// 调用时机：网格、灯、相机都落地之后（`spawn_asset_nodes` 里），因为可见性要取
/// 装配后的灯强度基线、灯强度要按 key 确认灯真的在场景里。
pub(crate) fn register_pointer_anims(
    scene: &mut Scene,
    entry: &r3e_asset::AssetEntry,
    spec: &AssetSpec,
    path_str: &str,
    mesh_nodes: &[r3e_core::NodeId],
    decl: &r3e_core::AnimDecl,
) {
    crate::asset_visibility_anim::register_visibility_anims(
        scene, entry, spec, path_str, mesh_nodes, decl,
    );
    crate::asset_intensity_anim::register_intensity_anims(scene, entry, spec, path_str, decl);
    // 相机投影轨道（C-8）：相机在装配序里已落地（spawn_asset_cameras 在前），这里
    // 只按清单名对位登记；驱动落点由推进循环按 applied_asset_camera 决定。
    crate::asset_camera_anim::register_camera_anims(scene, entry, spec, path_str, decl);
}
