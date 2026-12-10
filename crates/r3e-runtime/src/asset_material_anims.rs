//! 材质动画（KHR_animation_pointer）的运行时注册入口。
//!
//! 独立于节点动画 / skin：有些资产只有 pointer 通道（颜色或纹理旋转），
//! 没有 TRS 片段，`spawn_asset_anim` 不会被调用。

use r3e_core::{AnimDecl, Scene};
use std::path::Path;

/// 注册一条资产实例的全部材质动画轨道。
pub(crate) fn register_material_anims(
    scene: &mut Scene,
    entry: &r3e_asset::AssetEntry,
    mesh_nodes: &[r3e_core::NodeId],
    path_str: &str,
    anim_decl: Option<&AnimDecl>,
) {
    let default_decl = AnimDecl::default();
    let decl = anim_decl.unwrap_or(&default_decl);
    let prefix = Path::new(path_str)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("asset")
        .to_string();
    crate::asset_color_anim::register_color_anims(scene, entry, mesh_nodes, &prefix, decl);
    crate::asset_rotation_anim::register_rotation_anims(scene, entry.id, entry, &prefix, decl);
}
