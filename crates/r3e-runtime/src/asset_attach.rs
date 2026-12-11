//! 无蒙皮网格挂到骨架节点时的**补偿矩阵**计算（从 `asset_scene` 拆出，控制文件行数）。
//!
//! 无蒙皮资产的顶点在导入期已经烘焙了资产世界变换（`gltf_import` 的
//! `bake_transform`），网格节点自己是独立根、TRS 为单位。为了节点动画能驱动它，
//! `asset_scene` 会把网格节点挂到对应骨架节点下 —— 但骨架节点本身带着同一份 TRS，
//! 直接挂上去会把变换施加两次（实测 `DiffuseTransmissionPlant` 的 `dirt`/`leaves`
//! 整体飘到花盆左上方，位移量正好等于节点 `translation`）。
//!
//! 局部 TRS 取「关节世界⁻¹ × 挂载前网格世界」：静止时两者相消、画面与不挂载逐位
//! 一致；动画推进时网格仍随关节移动。
//!
//! 这里只**算**、不写：写回需要 `&mut Scene`，留在 `asset_scene` 里做，
//! 免得把一个可变场景借用暴露成本 crate 的公开面（doc-gate 规则 2）。

use r3e_asset::AssetEntry;
use r3e_core::{NodeId, Scene, Transform};

/// 一条挂载计划：把 `mesh_node` 挂到 `joint` 下，局部变换取 `local`。
pub(crate) struct AttachPlan {
    pub mesh_node: NodeId,
    pub joint: NodeId,
    pub local: Transform,
}

/// 算出所有需要挂载的网格。调用前 `scene` 必须已经刷过世界矩阵（`update_world_transforms`）。
///
/// 有蒙皮资产不走这里：网格顶点由 skin 变形，独立根 + 补偿矩阵链路保持逐位不变；
/// 带形变目标的网格同理（TRS 由资产/spec 直接给定）。
pub(crate) fn plan_unskinned_attach(
    scene: &Scene,
    entry: &AssetEntry,
    mesh_nodes: &[NodeId],
    ids: &[Option<NodeId>],
) -> Vec<AttachPlan> {
    if entry
        .meshes
        .iter()
        .any(|m| m.skin.is_some() || !m.morph.is_empty())
    {
        return Vec::new();
    }
    let mut plans = Vec::new();
    for (mi, mesh) in entry.meshes.iter().enumerate() {
        let Some(&mesh_node) = mesh_nodes.get(mi) else {
            continue;
        };
        // 按 node_path 找到资产内节点下标（NodeAsset.mesh 是反向索引，这里用路径对齐）
        let Some(na) = entry.nodes.iter().find(|n| n.path == mesh.node_path) else {
            continue;
        };
        let Some(Some(joint)) = ids.get(na.index as usize) else {
            continue;
        };
        if *joint == mesh_node {
            continue;
        }
        // 网格此刻的世界 = 实例摆放（顶点已含资产世界变换），挂上之后要保持不变，
        // 所以局部变换要把关节那一段「除回去」。
        let (Some(joint_world), Some(mesh_world)) = (
            scene.get(*joint).map(|n| n.world),
            scene.get(mesh_node).map(|n| n.world),
        ) else {
            continue;
        };
        let local = joint_world.inverse() * mesh_world;
        let (scale, rotation, position) = local.to_scale_rotation_translation();
        plans.push(AttachPlan {
            mesh_node,
            joint: *joint,
            local: Transform {
                position,
                rotation,
                scale,
            },
        });
    }
    plans
}

/// 挂载完成后的日志（单独拿出来，写回循环里就不必再关心数量）。
pub(crate) fn log_attached(count: usize) {
    if count > 0 {
        log::info!("无蒙皮节点动画：{count} 个网格节点挂到骨架树，动画将直接驱动可见网格");
    }
}
