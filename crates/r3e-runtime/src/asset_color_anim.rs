//! glTF KHR_animation_pointer 材质颜色动画的运行时注册。
//!
//! 从 `AssetEntry::color_animations` 建 `Scene::color_anims` 实例：
//! 按材质下标找到挂载该材质的网格节点，逐帧采样后写回节点 color
//! （渲染侧把 node.color 乘进 base color，故实例记录材质静态色用于抵消）。

use r3e_core::{AnimDecl, NodeId, Scene};

/// 为一次资产实例注册全部颜色动画轨道。
pub(crate) fn register_color_anims(
    scene: &mut Scene,
    entry: &r3e_asset::AssetEntry,
    mesh_nodes: &[NodeId],
    prefix: &str,
    decl: &AnimDecl,
) {
    if entry.color_animations.is_empty() {
        return;
    }
    for track in &entry.color_animations {
        let mut nodes_for_mat: Vec<Option<NodeId>> = vec![None; entry.meshes.len()];
        for (mi, mesh) in entry.meshes.iter().enumerate() {
            let uses = mesh
                .material_parts
                .iter()
                .any(|p| p.material_index == Some(track.material_index));
            if uses {
                nodes_for_mat[mi] = mesh_nodes.get(mi).copied();
            }
        }
        let base_color = entry
            .materials
            .get(track.material_index as usize)
            .map(|m| m.base_color)
            .unwrap_or([1.0, 1.0, 1.0, 1.0]);
        let name = format!("{prefix}/material#{}/baseColorFactor", track.material_index);
        scene.color_anims.push(r3e_core::anim::ColorAnimInstance {
            name: name.clone(),
            track: std::sync::Arc::new(track.clone()),
            mesh_nodes: nodes_for_mat,
            base_color,
            time: decl.time.unwrap_or(0.0),
            speed: decl.speed.unwrap_or(1.0),
            looping: decl.looping.unwrap_or(true),
            playing: decl.play.unwrap_or(true),
        });
        log::info!(
            "材质颜色动画实例 `{name}`：{} 关键帧 / {:.2}s",
            track.keys.len(),
            track.duration()
        );
    }
}
