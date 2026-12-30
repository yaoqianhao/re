//! 源资产的只读快照：节点/网格/材质/皮肤/morph 元数据。
//!
//! `air` 保留完整 `AirDoc`，编译回 AIR 时直接以它为底（几何不重建）。

use std::collections::HashMap;

use r3e_anim_core::doc::{MaterialId, MeshId, NodeId};

use asset3d_core::air::AirDoc;

/// 一个节点的只读元数据。
#[derive(Debug, Clone, PartialEq)]
pub struct NodeMeta {
    pub id: NodeId,
    pub path: String,
    pub parent: Option<NodeId>,
    pub bind_translation: [f32; 3],
    pub bind_rotation: [f32; 4],
    pub bind_scale: [f32; 3],
    pub mesh: Option<MeshId>,
    pub skin: Option<u32>,
}

/// 一个网格的只读元数据。
#[derive(Debug, Clone, PartialEq)]
pub struct MeshMeta {
    pub id: MeshId,
    pub name: String,
    pub node_path: String,
    pub vertex_count: usize,
    /// morph target 名，按 AIR 的 target 下标顺序。
    pub morph_targets: Vec<String>,
}

/// 材质元数据。
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialMeta {
    pub id: MaterialId,
    pub name: String,
}

/// 骨骼表元数据。
#[derive(Debug, Clone, PartialEq)]
pub struct SkinMeta {
    pub index: u32,
    pub name: String,
    pub joint_count: usize,
}

/// 源资产的只读视图。
#[derive(Debug, Clone)]
pub struct AssetSnapshot {
    /// 完整 AIR；编译回 AIR 时以它为底。
    pub air: AirDoc,
    pub nodes: Vec<NodeMeta>,
    pub meshes: Vec<MeshMeta>,
    pub materials: Vec<MaterialMeta>,
    pub skins: Vec<SkinMeta>,
    /// 网格下标 -> morph target 名（按 target 下标）。
    pub morph_targets: HashMap<u32, Vec<String>>,
}

impl AssetSnapshot {
    /// 从 AIR 提取快照。
    #[must_use]
    pub fn from_air(air: AirDoc) -> Self {
        let mut morph_targets: HashMap<u32, Vec<String>> = HashMap::new();
        for set in &air.morph_sets {
            morph_targets.insert(
                set.mesh,
                set.targets
                    .iter()
                    .map(|target| target.name.clone())
                    .collect(),
            );
        }

        let nodes = air
            .nodes
            .iter()
            .map(|node| NodeMeta {
                id: NodeId(u64::from(node.index)),
                path: node.path.clone(),
                parent: node.parent.map(|parent| NodeId(u64::from(parent))),
                bind_translation: node.position,
                bind_rotation: node.rotation,
                bind_scale: node.scale,
                mesh: node.mesh.map(|mesh| MeshId(u64::from(mesh))),
                skin: node.skin,
            })
            .collect();

        let meshes = air
            .meshes
            .iter()
            .enumerate()
            .map(|(index, mesh)| MeshMeta {
                id: MeshId(index as u64),
                name: mesh.name.clone(),
                node_path: mesh.node.clone(),
                vertex_count: mesh.positions.len(),
                morph_targets: morph_targets
                    .get(&(index as u32))
                    .cloned()
                    .unwrap_or_default(),
            })
            .collect();

        let materials = air
            .materials
            .iter()
            .map(|material| MaterialMeta {
                id: MaterialId(u64::from(material.index)),
                name: material.name.clone(),
            })
            .collect();

        let skins = air
            .skins
            .iter()
            .map(|skin| SkinMeta {
                index: skin.index,
                name: skin.name.clone(),
                joint_count: skin.joints.len(),
            })
            .collect();

        Self {
            air,
            nodes,
            meshes,
            materials,
            skins,
            morph_targets,
        }
    }

    /// 按 ID 找节点。
    #[must_use]
    pub fn node(&self, id: NodeId) -> Option<&NodeMeta> {
        self.nodes.get(usize::try_from(id.get()).ok()?)
    }

    /// 按 ID 找网格。
    #[must_use]
    pub fn mesh(&self, id: MeshId) -> Option<&MeshMeta> {
        self.meshes.get(usize::try_from(id.get()).ok()?)
    }

    /// 按 ID 找材质。
    #[must_use]
    pub fn material(&self, id: MaterialId) -> Option<&MaterialMeta> {
        self.materials.iter().find(|material| material.id == id)
    }

    /// 网格的 morph target 名。
    #[must_use]
    pub fn morph_target(&self, mesh: MeshId, target: u32) -> Option<&str> {
        let targets = self.morph_targets.get(&u32::try_from(mesh.get()).ok()?)?;
        targets.get(target as usize).map(String::as_str)
    }
}
