use crate::morph::MorphTarget;
use crate::vertex::{SkinWeights, Vertex};
use nh_core::BoneIndex;
use serde::{Deserialize, Serialize};

/// UE `FSkelMeshSection` 等价物：一段共享材质的索引区间 + 独立骨骼映射表。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MeshSection {
    pub material: u16,
    pub indices: Vec<u32>,
    /// 该 section 实际引用到的骨骼集合（对应 UE `BoneMap`），用于 GPU 蒙皮常量槽压缩。
    pub bone_map: Vec<BoneIndex>,
}

impl MeshSection {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// 由索引反推 bone_map（仅保留实际被引用到的骨骼）。
    pub fn rebuild_bone_map(&mut self, weights: &[SkinWeights]) {
        let mut used = vec![false; 0];
        let mut set = std::collections::BTreeSet::new();
        for &idx in &self.indices {
            if let Some(w) = weights.get(idx as usize) {
                for inf in w.iter() {
                    set.insert(inf.bone);
                }
            }
        }
        let _ = &mut used;
        self.bone_map = set.into_iter().collect();
    }
}

/// 按 morph 权重把一组 target 叠到给定顶点上，返回形变副本。
///
/// 与 [`MeshLod::apply_morphs`] 的唯一区别是**target 由调用方给**：预览要在不改动
/// 资产原始目标的前提下换一套等价目标（例如清掉「只该作用在面部」的通道在后脑的位移），
/// 如果只能走 `MeshLod`，那就得克隆整份 mesh 或者破坏性地改资产。
pub fn apply_morph_targets(
    base: &[Vertex],
    targets: &[MorphTarget],
    weights: &[f32],
) -> Vec<Vertex> {
    let mut out = base.to_vec();
    for (i, mt) in targets.iter().enumerate() {
        if let Some(w) = weights.get(i) {
            mt.apply(*w, &mut out);
        }
    }
    out
}

/// 一个 LOD 的完整几何。
#[derive(Clone, Debug, Default)]
pub struct MeshLod {
    pub vertices: Vec<Vertex>,
    pub weights: Vec<SkinWeights>,
    pub sections: Vec<MeshSection>,
    pub morph_targets: Vec<MorphTarget>,
}

impl MeshLod {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    pub fn triangle_count(&self) -> usize {
        self.sections.iter().map(|s| s.triangle_count()).sum()
    }

    /// 应用一组 morph 权重，返回形变后的顶点副本（不动原数据）。
    pub fn apply_morphs(&self, weights: &[f32]) -> Vec<Vertex> {
        apply_morph_targets(&self.vertices, &self.morph_targets, weights)
    }

    pub fn morph_index(&self, name: &str) -> Option<usize> {
        self.morph_targets
            .iter()
            .position(|m| m.name.eq_ignore_ascii_case(name))
    }

    pub fn morph_names(&self) -> Vec<&str> {
        self.morph_targets.iter().map(|m| m.name.as_str()).collect()
    }

    /// 所有 section 引用到的骨骼并集（升序）。
    pub fn referenced_bones(&self) -> Vec<BoneIndex> {
        let mut set = std::collections::BTreeSet::new();
        for s in &self.sections {
            set.extend(s.bone_map.iter().copied());
        }
        set.into_iter().collect()
    }
}

/// 材质槽。贴图以「图片索引」引用，具体解码留给渲染后端。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Material {
    pub name: String,
    pub base_color_factor: [f32; 4],
    pub base_color_texture: Option<usize>,
    pub normal_texture: Option<usize>,
    pub metallic_roughness_texture: Option<usize>,
    pub specular_texture: Option<usize>,
    pub specular_factor: f32,
    pub double_sided: bool,
}

/// UE `USkeletalMesh` 等价物。
#[derive(Clone, Debug, Default)]
pub struct SkeletalMesh {
    pub name: String,
    /// 绑定的骨架名（UE 是 Skeleton 资产引用）。
    pub skeleton_name: String,
    pub lods: Vec<MeshLod>,
    pub materials: Vec<Material>,
}

impl SkeletalMesh {
    pub fn new(name: impl Into<String>, skeleton_name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            skeleton_name: skeleton_name.into(),
            lods: vec![MeshLod::new()],
            materials: Vec::new(),
        }
    }

    pub fn lod(&self, index: usize) -> Option<&MeshLod> {
        self.lods.get(index)
    }

    pub fn lod0(&self) -> &MeshLod {
        &self.lods[0]
    }

    /// LOD0 的可变访问：补面骨权重这类"就地改写蒙皮"的操作只应该动主 LOD，
    /// 低 LOD 是派生产物，调用方要重烘时再自行决定（见 `nh-face::install_face_weights`）。
    pub fn lod0_mut(&mut self) -> &mut MeshLod {
        &mut self.lods[0]
    }

    pub fn vertex_count(&self) -> usize {
        self.lods.first().map(|l| l.vertex_count()).unwrap_or(0)
    }

    pub fn triangle_count(&self) -> usize {
        self.lods.first().map(|l| l.triangle_count()).unwrap_or(0)
    }

    pub fn morph_names(&self) -> Vec<&str> {
        self.lods
            .first()
            .map(|l| l.morph_names())
            .unwrap_or_default()
    }

    pub fn morph_index(&self, name: &str) -> Option<usize> {
        self.lods.first().and_then(|l| l.morph_index(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vertex::Vertex;

    #[test]
    fn bone_map_from_indices() {
        let weights = vec![
            SkinWeights::from_pairs(&[(3, 1.0)]),
            SkinWeights::from_pairs(&[(1, 0.5), (2, 0.5)]),
        ];
        let mut section = MeshSection {
            material: 0,
            indices: vec![0, 1, 0],
            bone_map: vec![],
        };
        section.rebuild_bone_map(&weights);
        assert_eq!(section.bone_map, vec![1, 2, 3]);
    }

    #[test]
    fn morph_application_changes_positions() {
        let mut lod = MeshLod::new();
        lod.vertices = vec![Vertex::default()];
        let mut mt = MorphTarget::new("smile", 1);
        mt.deltas[0].position = glam::Vec3::new(0.0, 1.0, 0.0);
        lod.morph_targets.push(mt);
        let out = lod.apply_morphs(&[0.5]);
        assert!((out[0].position.y - 0.5).abs() < 1e-6);
    }
}
