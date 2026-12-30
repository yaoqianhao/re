//! 面骨权重迁移：把「项目标准面部权重」从捐赠资产搬到目标资产。
//!
//! ## 为什么不能只靠距离场自动刷
//!
//! `nh_face::reweight_face` 按面骨的**位置**做高斯核。它适用于「面骨已经按项目标准
//! 骨架摆在解剖位」的资产（男性基座、`female_base.glb`）。Tifa 原生骨架的面骨是
//! Blender 里摆的：`face_jaw` 在下颌铰链后方 6cm，牙齿离 `face_nose`/`face_lip_*`/
//! `face_tongue_*` 更近 —— 自动刷出来牙齿挂到鼻子/舌头骨上，下颌一动牙齿反而不动。
//!
//! 这里改用**权重迁移**：捐赠资产（`assets/default_male_wardrobe.glb`）的面部权重是
//! 按项目标准骨架标定的（牙齿 `face_jaw` 45%、口腔 `face_jaw` 37%…）。对目标资产
//! 每颗**面部顶点**，在捐赠资产里找最近的一颗面部顶点，把它的权重按**骨名**映射回
//! 目标骨架。这样「牙齿跟下颌」这类语义是照抄标准资产的，与 Tifa 自己的骨位置无关。
//!
//! ## 边界
//!
//! - 只改**面部部件**的 section（材质名命中 `face/teeth/mouth/eyebrow/eyelash/eyesocket`），
//!   头发、头皮、身体、眼睛一律不碰（头发贴近脸，按最近点迁移会把发丝绑到面骨上）。
//! - 捐赠资产里 3cm 内找不到面部顶点就保留原权重（记 `unmatched`），不硬套最近的错误顶点。
//! - 只写权重，不动顶点 / 骨骼 / 材质；权重归一化到 1，最多 4 个影响。

use std::collections::{HashMap, HashSet};

use glam::Vec3;
use nh_mesh::{SkeletalMesh, SkinWeights};
use nh_skeleton::Skeleton;

/// 迁移参数。
#[derive(Clone, Copy, Debug)]
pub struct FaceTransferOptions {
    /// 空间网格边长（米）。2cm 覆盖同一解剖点在不同脸型上的偏移。
    pub cell: f32,
    /// 最近捐赠顶点的接受半径（米）。超过就保留原权重。
    pub max_distance: f32,
    /// 每个顶点保留的影响数（与 UE 上限一致）。
    pub max_influences: usize,
    /// 参与迁移的目标材质名关键字（小写匹配）。
    pub material_keywords: &'static [&'static str],
    /// 这些材质名（小写包含）要保证下颌骨占比：牙齿/口腔跟着下颌走。
    pub jaw_keywords: &'static [&'static str],
    /// 下颌骨名。
    pub jaw_bone: &'static str,
    /// 牙齿/口腔的下颌权重下限（0 = 不保证）。标准男性基座牙齿是 `face_jaw` 45%，
    /// 这里取 0.5 略高一点，抵消 Tifa 面骨位置偏差带来的迁移损失。
    pub jaw_min: f32,
}

impl Default for FaceTransferOptions {
    fn default() -> Self {
        Self {
            cell: 0.02,
            max_distance: 0.03,
            max_influences: 4,
            material_keywords: &["face", "teeth", "mouth", "eyebrow", "eyelash", "eyesocket"],
            jaw_keywords: &["teeth", "mouth"],
            jaw_bone: "face_jaw",
            jaw_min: 0.5,
        }
    }
}

/// 迁移回执。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FaceTransferReport {
    /// 捐赠资产里带面骨权重的顶点数。
    pub donor_vertices: usize,
    /// 目标资产被纳入迁移的面部顶点数。
    pub selected_vertices: usize,
    /// 真的换掉权重的顶点数。
    pub replaced: usize,
    /// 3cm 内没有捐赠顶点、保留原权重的顶点数。
    pub unmatched: usize,
    /// 迁移后用到的目标骨数。
    pub target_bones: usize,
}

impl FaceTransferReport {
    pub fn summary(&self) -> String {
        format!(
            "面部权重迁移：{}/{} 顶点按标准面部权重重建（{} 个找不到对应点保持原样，命中 {} 根骨）",
            self.replaced, self.selected_vertices, self.unmatched, self.target_bones
        )
    }
}

/// 把捐赠资产的面部权重迁到目标资产。
pub fn transfer_face_weights(
    target: &mut SkeletalMesh,
    target_skeleton: &Skeleton,
    donor: &SkeletalMesh,
    donor_skeleton: &Skeleton,
    options: &FaceTransferOptions,
) -> FaceTransferReport {
    let mut report = FaceTransferReport::default();

    // ---- 1. 捐赠侧：只收带 face_* 权重的顶点，按骨名记录 ----
    let mut donor_skin_vertex = vec![false; donor.lod0().vertices.len()];
    for section in donor.lod0().sections.iter() {
        if donor
            .materials
            .get(section.material as usize)
            .is_some_and(|m| is_face_skin_material(&m.name))
        {
            for &index in &section.indices {
                if let Some(cell) = donor_skin_vertex.get_mut(index as usize) {
                    *cell = true;
                }
            }
        }
    }
    let mut entries: Vec<(Vec3, Vec<(String, f32)>, bool)> = Vec::new();
    let donor_bones = donor_skeleton.bones();
    let donor_lod = donor.lod0();
    for (index, (vertex, weights)) in donor_lod
        .vertices
        .iter()
        .zip(donor_lod.weights.iter())
        .enumerate()
    {
        let mut row: Vec<(String, f32)> = Vec::new();
        let mut has_face = false;
        for influence in weights.iter() {
            let Some(bone) = donor_bones.get(influence.bone as usize) else {
                continue;
            };
            if influence.weight <= 1e-5 {
                continue;
            }
            if bone.name.starts_with("face_") {
                has_face = true;
            }
            row.push((bone.name.clone(), influence.weight));
        }
        if has_face {
            entries.push((
                vertex.position,
                row,
                donor_skin_vertex.get(index).copied().unwrap_or(false),
            ));
        }
    }
    report.donor_vertices = entries.len();
    if entries.is_empty() {
        return report;
    }

    // ---- 2. 空间网格（全部面部点 + 仅皮肤点两套） ----
    let cell = options.cell.max(1e-4);
    let mut grid: HashMap<(i32, i32, i32), Vec<usize>> = HashMap::new();
    let mut skin_grid: HashMap<(i32, i32, i32), Vec<usize>> = HashMap::new();
    for (index, (position, _, skin)) in entries.iter().enumerate() {
        let cell_key = cell_of(*position, cell);
        grid.entry(cell_key).or_default().push(index);
        if *skin {
            skin_grid.entry(cell_key).or_default().push(index);
        }
    }
    let lookup_in = |use_grid: &HashMap<(i32, i32, i32), Vec<usize>>,
                     position: Vec3|
     -> Option<(usize, f32)> {
        let key = cell_of(position, cell);
        let mut best: Option<(usize, f32)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let Some(indices) = use_grid.get(&(key.0 + dx, key.1 + dy, key.2 + dz)) else {
                        continue;
                    };
                    for &index in indices {
                        let distance = entries[index].0.distance(position);
                        if best.is_none_or(|(_, current)| distance < current) {
                            best = Some((index, distance));
                        }
                    }
                }
            }
        }
        best
    };

    // ---- 3. 选定目标 section（只碰面部件，不碰头发/头皮/眼睛/身体） ----
    let materials = &target.materials;
    // (该 section 是否强制下颌权重, 是否皮肤目标, 顶点索引)
    let mut groups: Vec<(bool, bool, Vec<u32>)> = Vec::new();
    let mut selected: HashSet<usize> = HashSet::new();
    for section in target.lod0().sections.iter() {
        let Some(material) = materials.get(section.material as usize) else {
            continue;
        };
        let name = material.name.to_ascii_lowercase();
        if !options
            .material_keywords
            .iter()
            .any(|keyword| name.contains(keyword))
        {
            continue;
        }
        let force_jaw = options
            .jaw_keywords
            .iter()
            .any(|keyword| name.contains(keyword));
        let skin_target = is_face_skin_material(&name) || name.contains("eyesocket");
        for &index in &section.indices {
            selected.insert(index as usize);
        }
        groups.push((force_jaw, skin_target, section.indices.clone()));
    }
    report.selected_vertices = selected.len();

    // ---- 4. 逐顶点：最近捐赠点 → 按骨名映射回目标骨架 ----
    let target_names: Vec<&str> = target_skeleton
        .bones()
        .iter()
        .map(|b| b.name.as_str())
        .collect();
    let target_index: HashMap<&str, u16> = target_names
        .iter()
        .enumerate()
        .map(|(index, name)| (*name, index as u16))
        .collect();
    let max_influences = options.max_influences.max(1);
    let jaw_bone = target_index.get(options.jaw_bone).copied();
    // 两侧基座的面部骨命名可能是**镜像**的：男性 `face_eye_l` 在 −X，Tifa `face_eye_l`
    // 在 +X。权重按骨名迁移时，不换名就会把左脸顶点绑到右脸的骨上 —— 眼皮与眼球
    // 各跟一边，拖眼距/眼角时眼球和皮肤朝相反方向动。这里按 `face_eye_l` 的世界 x
    // 判断是否镜像，镜像时把 `face_*` 的 `_l/_r` 后缀互换再映射。
    let mirror = {
        let target_x = target_skeleton
            .find("face_eye_l")
            .map(|index| target_skeleton.rest_global_of(index).translation.x);
        let donor_x = donor_skeleton
            .find("face_eye_l")
            .map(|index| donor_skeleton.rest_global_of(index).translation.x);
        matches!((target_x, donor_x), (Some(t), Some(d)) if t * d < 0.0)
    };
    let map_name = |name: &str| -> String {
        if !mirror || !name.starts_with("face_") {
            return name.to_string();
        }
        if let Some(stem) = name.strip_suffix("_l") {
            format!("{stem}_r")
        } else if let Some(stem) = name.strip_suffix("_r") {
            format!("{stem}_l")
        } else {
            name.to_string()
        }
    };
    let mut used_bones: HashSet<u16> = HashSet::new();

    let lod = target.lod0_mut();
    let mut pending: Vec<(usize, SkinWeights)> = Vec::new();
    for (force_jaw, skin_target, indices) in &groups {
        for &vertex in indices {
            let vertex = vertex as usize;
            let Some(position) = lod.vertices.get(vertex).map(|v| v.position) else {
                continue;
            };
            // 皮肤目标优先找捐赠侧的皮肤顶点：否则女基座眼睑会就近匹配到捐赠侧的
            // 眼球/睫毛（它们只挂 `face_lid_upper` / `face_eye`，没有 `face_lid_lower`），
            // 导致迁移后下睑皮肤几乎没有下睑骨权重、下睑弧度拖了不动。
            let skin_match = skin_target
                .then(|| lookup_in(&skin_grid, position))
                .flatten();
            let picked = match skin_match {
                Some((entry, distance)) if distance <= options.max_distance => {
                    Some((entry, distance))
                }
                _ => lookup_in(&grid, position),
            };
            let Some((entry, distance)) = picked else {
                report.unmatched += 1;
                continue;
            };
            if distance > options.max_distance {
                report.unmatched += 1;
                continue;
            }
            let mut pairs: Vec<(u16, f32)> = entries[entry]
                .1
                .iter()
                .filter_map(|(name, weight)| {
                    let mapped = map_name(name);
                    target_index
                        .get(mapped.as_str())
                        .map(|&bone| (bone, *weight))
                })
                .collect();
            if pairs.is_empty() {
                report.unmatched += 1;
                continue;
            }
            let total: f32 = pairs.iter().map(|(_, weight)| *weight).sum();
            if !(total > 1e-6) {
                report.unmatched += 1;
                continue;
            }
            for (_, weight) in &mut pairs {
                *weight /= total;
            }
            pairs.sort_by(|a, b| b.1.total_cmp(&a.1));
            // 牙齿/口腔：保证下颌占比，不然 Tifa 的面骨位置偏差会把下颌权重让给鼻子。
            if *force_jaw {
                if let Some(jaw) = jaw_bone {
                    ensure_min_weight(&mut pairs, jaw, options.jaw_min);
                }
            }
            pairs.truncate(max_influences);
            let total: f32 = pairs.iter().map(|(_, weight)| *weight).sum();
            if !(total > 1e-6) {
                report.unmatched += 1;
                continue;
            }
            for (bone, weight) in &mut pairs {
                *weight /= total;
                used_bones.insert(*bone);
            }
            pending.push((vertex, SkinWeights::from_pairs(&pairs)));
        }
    }
    for (vertex, weights) in pending {
        if let Some(slot) = lod.weights.get_mut(vertex) {
            *slot = weights;
            report.replaced += 1;
        }
    }
    for section in &mut lod.sections {
        section.rebuild_bone_map(&lod.weights);
    }
    report.target_bones = used_bones.len();
    report
}

/// 捐赠/目标里的「脸皮」材质判定：含 face/skin 或标准男基座的 `lambert12`，
/// 排除睫毛/眉毛/眼球/牙齿/口腔/泪液/头发等面部小件。
fn is_face_skin_material(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let skin = lower.contains("face") || lower.contains("skin") || lower == "lambert12";
    let part = [
        "lash", "brow", "eye", "teeth", "mouth", "tear", "tongue", "hair",
    ]
    .iter()
    .any(|keyword| lower.contains(keyword));
    skin && !part
}

fn cell_of(position: Vec3, cell: f32) -> (i32, i32, i32) {
    (
        (position.x / cell).floor() as i32,
        (position.y / cell).floor() as i32,
        (position.z / cell).floor() as i32,
    )
}

/// 保证某根骨的权重不低于 `min`：从其余影响里按比例让权，总和仍为 1。
fn ensure_min_weight(pairs: &mut Vec<(u16, f32)>, bone: u16, min: f32) {
    let min = min.clamp(0.0, 1.0);
    if min <= 0.0 {
        return;
    }
    let current = pairs
        .iter()
        .find(|(slot, _)| *slot == bone)
        .map(|(_, weight)| *weight)
        .unwrap_or(0.0);
    if current >= min {
        return;
    }
    let rest: f32 = pairs
        .iter()
        .filter(|(slot, _)| *slot != bone)
        .map(|(_, weight)| *weight)
        .sum();
    match pairs.iter_mut().find(|(slot, _)| *slot == bone) {
        Some(slot) => slot.1 = min,
        None => pairs.push((bone, min)),
    }
    let scale = if rest > 1e-6 { (1.0 - min) / rest } else { 0.0 };
    for (slot, weight) in pairs.iter_mut() {
        if *slot != bone {
            *weight *= scale;
        }
    }
    pairs.retain(|(_, weight)| *weight > 1e-5);
    pairs.sort_by(|a, b| b.1.total_cmp(&a.1));
}

#[cfg(test)]
mod tests {
    use super::*;
    use nh_mesh::{Material, MeshSection, Vertex};
    use nh_skeleton::Skeleton;

    fn skeleton_with(names: &[&str]) -> Skeleton {
        let mut skeleton = Skeleton::new("rig");
        for (index, name) in names.iter().enumerate() {
            let parent = if index == 0 {
                None
            } else {
                Some((index - 1) as u16)
            };
            skeleton
                .add_bone(*name, parent, Default::default())
                .expect("加骨");
        }
        skeleton
    }

    fn mesh_with(
        section_material: u16,
        positions: &[Vec3],
        weights: &[Vec<(u16, f32)>],
    ) -> SkeletalMesh {
        let mut mesh = SkeletalMesh::new("target", "root");
        mesh.materials = vec![
            Material {
                name: "body".to_string(),
                ..Default::default()
            },
            Material {
                name: "flat_Tifa Teeth".to_string(),
                ..Default::default()
            },
        ];
        let lod = mesh.lod0_mut();
        for position in positions {
            lod.vertices.push(Vertex {
                position: *position,
                ..Default::default()
            });
        }
        for row in weights {
            lod.weights.push(SkinWeights::from_pairs(row));
        }
        lod.sections.push(MeshSection {
            material: section_material,
            indices: (0..positions.len() as u32).collect(),
            bone_map: Vec::new(),
        });
        mesh
    }

    #[test]
    fn donates_jaw_weights_to_teeth_vertices() {
        // 捐赠资产：两颗"面部"顶点，权重是标准 rig 的 head + face_jaw。
        let donor_skeleton = skeleton_with(&["head", "face_jaw"]);
        let donor = mesh_with(
            1,
            &[Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.2, 1.0, 0.0)],
            &[vec![(0, 0.4), (1, 0.6)], vec![(0, 0.5), (1, 0.5)]],
        );

        // 目标资产：同名骨 + 牙齿顶点（原来只绑 head，迁移后应拿到 face_jaw 权重）。
        let target_skeleton = skeleton_with(&["head", "neck_01", "face_jaw"]);
        let mut target = mesh_with(1, &[Vec3::new(0.0, 1.005, 0.0)], &[vec![(0, 1.0)]]);

        let report = transfer_face_weights(
            &mut target,
            &target_skeleton,
            &donor,
            &donor_skeleton,
            &FaceTransferOptions::default(),
        );
        assert_eq!(report.replaced, 1, "{}", report.summary());
        let weights = &target.lod0().weights[0];
        let jaw = target_skeleton.find("face_jaw").expect("jaw");
        let value: f32 = weights
            .iter()
            .filter(|influence| influence.bone == jaw)
            .map(|influence| influence.weight)
            .sum();
        assert!(
            (value - 0.6).abs() < 1e-3,
            "牙齿应继承捐赠侧的 face_jaw 权重：{value}"
        );
        let sum: f32 = weights.iter().map(|influence| influence.weight).sum();
        assert!((sum - 1.0).abs() < 1e-4, "权重必须归一：{sum}");
    }

    #[test]
    fn hair_materials_are_not_touched() {
        let donor_skeleton = skeleton_with(&["head", "face_jaw"]);
        let donor = mesh_with(1, &[Vec3::new(0.0, 1.0, 0.0)], &[vec![(0, 0.5), (1, 0.5)]]);
        let target_skeleton = skeleton_with(&["head", "face_jaw"]);
        // 目标里同一位置的顶点材质是头发：不应被迁移。
        let mut target = mesh_with(1, &[Vec3::new(0.0, 1.0, 0.0)], &[vec![(0, 1.0)]]);
        target.materials[1].name = "Tifa Hair Loose".to_string();
        let report = transfer_face_weights(
            &mut target,
            &target_skeleton,
            &donor,
            &donor_skeleton,
            &FaceTransferOptions::default(),
        );
        assert_eq!(report.replaced, 0);
        assert_eq!(target.lod0().weights[0].iter().next().unwrap().bone, 0);
    }
}
