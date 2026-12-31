//! 预览期形变驱动：按名字改 morph 权重 + 按骨骼名叠加局部 TRS 偏移。
//!
//! 角色工作台（neohuman-studio）的捏脸面板要把参数**实时**反映到引擎视口，
//! 而 `FaceShapeOutput` 给出的正是「各骨骼的局部偏移 + 各形态键的权重」。
//! 这两个口子都属于**运行期视图状态**（不进落盘、不进 `state_hash`、无撤销语义，
//! 与 [`crate::preview_host::PreviewHost::set_lights`] 同口径），所以直写场景。
//!
//! 骨骼偏移以「装配时的 rest 局部 TRS」为基线复合：每次写入都从 rest 重新算
//! `rest ∘ delta`，而不是在上一帧结果上叠加——否则拖动滑块会累积漂移，
//! 参数归零时也回不到原姿势。被移出偏移表的骨骼会恢复 rest。

use std::collections::HashMap;

use glam::{Quat, Vec3};
use r3e_asset::AssetLibrary;
use r3e_core::{MeshRef, NodeId, Scene};

use crate::preview_host::PreviewHost;

/// 单根骨骼的局部偏移（带默认单位值：零平移、单位旋转、单位缩放）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoneDelta {
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

impl Default for BoneDelta {
    fn default() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        }
    }
}

impl BoneDelta {
    pub fn is_identity(&self) -> bool {
        self.translation.iter().all(|v| *v == 0.0)
            && self.rotation[0] == 0.0
            && self.rotation[1] == 0.0
            && self.rotation[2] == 0.0
            && self.rotation[3] == 1.0
            && self.scale.iter().all(|v| *v == 1.0)
    }
}

/// 一次形变下发的回执：实际命中的形态键数与骨骼数。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeformReport {
    pub morph_targets: usize,
    pub bones: usize,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct RestTrs {
    position: Vec3,
    rotation: Quat,
    scale: Vec3,
}

/// 预览端持有的骨骼 rest 基线（首次碰某根骨时记录，还原时清掉）。
///
/// 由宿主侧（`ToolViewport`）持有并传进 `apply_deform`：基线是**视图状态**，
/// 不随模型资产走；模型重载时调用方丢掉它即可。
#[derive(Debug, Default)]
pub struct DeformState {
    pub(crate) base: HashMap<NodeId, RestTrs>,
}

impl PreviewHost {
    /// 下发捏脸/表情的形变状态：`morphs` 按形态键名给**全量**权重（未列出的清零），
    /// `bones` 按骨骼名给局部偏移（未列出的恢复 rest）。
    ///
    /// 只写一次场景：先清/写权重，再复合骨骼局部 TRS，最后补算世界矩阵与蒙皮矩阵。
    pub fn apply_deform(
        &mut self,
        morphs: &[(String, f32)],
        bones: &[(String, BoneDelta)],
        state: &mut DeformState,
    ) -> DeformReport {
        let library = std::sync::Arc::clone(&self.library);
        let document = std::rc::Rc::clone(&self.document);
        let had_base = !state.base.is_empty();
        #[allow(clippy::let_and_return)]
        let report = document.borrow_mut().write(|scene| {
            let morph_targets = apply_morph_names(scene, &library, morphs);
            let bones_applied = apply_bone_deltas(scene, &mut state.base, bones);
            if morph_targets > 0 || bones_applied > 0 || had_base {
                scene.update_world_transforms();
            }
            DeformReport {
                morph_targets,
                bones: bones_applied,
            }
        });
        report
    }
}

/// 按名字把形态键权重写进所有带形变绑定的网格节点；未列出的形状权重清零。
fn apply_morph_names(
    scene: &mut Scene,
    library: &AssetLibrary,
    weights: &[(String, f32)],
) -> usize {
    let bindings: Vec<(NodeId, MeshRef)> = scene
        .morphs
        .iter()
        .filter_map(|instance| {
            let node = scene.get(instance.mesh_node)?;
            Some((instance.mesh_node, node.mesh))
        })
        .collect();
    let mut matched = 0usize;
    for (node, mesh_ref) in bindings {
        let MeshRef::Asset { asset, mesh } = mesh_ref else {
            continue;
        };
        let Some(entry) = library.get(asset) else {
            continue;
        };
        let Some(mesh_asset) = entry.meshes.get(mesh as usize) else {
            continue;
        };
        let morph = &mesh_asset.morph;
        if morph.is_empty() {
            continue;
        }
        let Some(instance) = scene
            .morphs
            .iter_mut()
            .find(|instance| instance.mesh_node == node)
        else {
            continue;
        };
        let count = instance.target_count.min(morph.len());
        for weight in instance.weights.iter_mut().take(count) {
            *weight = 0.0;
        }
        for (name, value) in weights {
            let Some(index) = morph.targets.iter().position(|target| target.name == *name) else {
                continue;
            };
            if index >= count {
                continue;
            }
            let weight = if value.is_finite() { *value } else { 0.0 };
            instance.weights[index] = weight;
            matched += 1;
        }
    }
    matched
}

/// 按骨骼名（节点名最后一段，或完整节点名）把局部偏移从 rest 重新复合。
fn apply_bone_deltas(
    scene: &mut Scene,
    base_map: &mut HashMap<NodeId, RestTrs>,
    deltas: &[(String, BoneDelta)],
) -> usize {
    let nodes: Vec<(NodeId, String)> = scene
        .iter()
        .map(|node| (node.id, node.name.clone()))
        .collect();
    let mut touched: HashMap<NodeId, ()> = HashMap::new();
    let mut matched = 0usize;
    for (id, name) in nodes {
        let last = name.rsplit('/').next().unwrap_or(name.as_str());
        let Some((_, delta)) = deltas
            .iter()
            .find(|(bone, _)| bone == last || bone == &name)
        else {
            continue;
        };
        let Some(node) = scene.get_mut(id) else {
            continue;
        };
        let state = node.transform;
        let rest = *base_map.entry(id).or_insert(RestTrs {
            position: state.position,
            rotation: state.rotation,
            scale: state.scale,
        });
        let d_translation = Vec3::from_array(delta.translation);
        let d_rotation = Quat::from_array(delta.rotation).normalize();
        let d_scale = Vec3::from_array(delta.scale);
        // 与 `nh_core::Transform::composed` 同公式：rest ∘ delta。
        node.transform.position = rest.position + rest.rotation * (rest.scale * d_translation);
        node.transform.rotation = (rest.rotation * d_rotation).normalize();
        node.transform.scale = rest.scale * d_scale;
        touched.insert(id, ());
        matched += 1;
    }
    // 不再被驱动的骨骼恢复 rest（参数归零 / 撤销偏移时不能让姿势停在上一帧）。
    let restore: Vec<(NodeId, RestTrs)> = base_map
        .iter()
        .filter(|(id, _)| !touched.contains_key(id))
        .map(|(id, rest)| (*id, *rest))
        .collect();
    for (id, rest) in restore {
        if let Some(node) = scene.get_mut(id) {
            node.transform.position = rest.position;
            node.transform.rotation = rest.rotation;
            node.transform.scale = rest.scale;
        }
        base_map.remove(&id);
    }
    matched
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bone_delta_default_is_identity() {
        assert!(BoneDelta::default().is_identity());
        let delta = BoneDelta {
            translation: [0.1, 0.0, 0.0],
            ..BoneDelta::default()
        };
        assert!(!delta.is_identity());
    }
}
