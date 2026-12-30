//! 眼球随眼形同步：把「捏脸」页眼部滑块的眼睑开口变化传给眼球。
//!
//! 背景：Tifa 的眼球是独立材质（100% 绑 `face_eye_*` 骨），而眼部捏脸是**顶点 morph**
//! （`shape_eye_position/size/depth/tilt/bag/double_eyelid`）。morph 只改脸皮与眼睑，
//! 眼球顶点上没有这些目标的位移，于是眼睑收窄/上移时虹膜不跟，出现「眼白露出、虹膜被
//! 眼皮压住」的错位。
//!
//! 做法：对每个眼部形态键，用**眼睑开口**（上下睑缘）反算一个「平移 + 等比缩放」：
//! 开口中心位移当平移、开口高度比当缩放，套到眼球顶点上。只加在眼部形态键上，
//! 眨眼 / 视线等 ARKit 通道不动（眨眼本来就只该动眼皮）。

use glam::Vec3;
use nh_mesh::{Material, MeshLod, MorphTarget};

/// 同步回执。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EyeSyncReport {
    /// 识别到的眼球顶点数。
    pub eyeball_vertices: usize,
    /// 被改写的形态键数。
    pub morphs: usize,
    /// 每侧的缩放（左 / 右，×1000 取整后记录，仅用于回执）。
    pub scale_per_mille: [u16; 2],
}

impl EyeSyncReport {
    pub fn summary(&self) -> String {
        format!(
            "眼球随眼形同步：{} 个眼球顶点 / {} 条眼部形态键（缩放 {}‰ / {}‰）",
            self.eyeball_vertices, self.morphs, self.scale_per_mille[0], self.scale_per_mille[1]
        )
    }
}

/// 眼部形态键：`shape_` 开头且名字带 `eye`（不含 ARKit 的 `eyeBlink/eyeLook/...`）。
fn is_eye_shape_target(name: &str) -> bool {
    name.starts_with("shape_") && name.to_ascii_lowercase().contains("eye")
}

/// 给 `mesh` 里所有眼部形态键补上眼球位移（就地改 morph target）。
pub fn sync_eyeball_shape_morphs(mesh: &mut MeshLod, materials: &[Material]) -> EyeSyncReport {
    let mut report = EyeSyncReport::default();
    let vertex_count = mesh.vertices.len();
    if vertex_count == 0 || mesh.morph_targets.is_empty() {
        return report;
    }

    // ---- 1. 按材质分：眼球 / 驱动（脸皮、眼窝） ----
    let mut eyeball: Vec<usize> = Vec::new();
    let mut driver: Vec<usize> = Vec::new();
    for section in &mesh.sections {
        let name = materials
            .get(section.material as usize)
            .map(|material| material.name.to_ascii_lowercase())
            .unwrap_or_default();
        let indices: Vec<usize> = section
            .indices
            .iter()
            .map(|index| *index as usize)
            .collect();
        if name.contains("eye")
            && !name.contains("socket")
            && !name.contains("lash")
            && !name.contains("brow")
        {
            let (lo, hi) = bounds(mesh, &indices);
            if (hi - lo).max_element() >= 0.03 {
                eyeball.extend(indices);
            }
        } else if name.contains("face") || name.contains("eyesocket") {
            driver.extend(indices);
        }
    }
    if eyeball.is_empty() || driver.len() < 32 {
        return report;
    }
    eyeball.sort_unstable();
    eyeball.dedup();
    report.eyeball_vertices = eyeball.len();

    // 左右眼按 x 分侧（以眼球整体的 x 中心为界）
    let eye_center_x = eyeball
        .iter()
        .map(|index| mesh.vertices[*index].position.x)
        .sum::<f32>()
        / eyeball.len() as f32;
    let sides: [Vec<usize>; 2] = {
        let left: Vec<usize> = eyeball
            .iter()
            .copied()
            .filter(|index| mesh.vertices[*index].position.x < eye_center_x)
            .collect();
        let right: Vec<usize> = eyeball
            .iter()
            .copied()
            .filter(|index| mesh.vertices[*index].position.x >= eye_center_x)
            .collect();
        [left, right]
    };
    if sides[0].is_empty() || sides[1].is_empty() {
        return report;
    }
    let centers: [Vec3; 2] = [centroid(mesh, &sides[0]), centroid(mesh, &sides[1])];
    let driver_sides: [Vec<usize>; 2] = {
        let left: Vec<usize> = driver
            .iter()
            .copied()
            .filter(|index| mesh.vertices[*index].position.x < eye_center_x)
            .collect();
        let right: Vec<usize> = driver
            .iter()
            .copied()
            .filter(|index| mesh.vertices[*index].position.x >= eye_center_x)
            .collect();
        [left, right]
    };

    // ---- 2. 逐形态键算开口变换 ----
    let mut scales = [1.0f32; 2];
    let mut morphs = 0usize;
    for target_index in 0..mesh.morph_targets.len() {
        if !is_eye_shape_target(&mesh.morph_targets[target_index].name) {
            continue;
        }
        // 先把该目标在驱动顶点上的位移取出来，再算每侧的开口变化
        let mut pose: [Option<(f32, Vec3)>; 2] = [None, None];
        for (side, eye_center) in centers.iter().enumerate() {
            let mut upper = Vec::new();
            let mut lower = Vec::new();
            for &index in &driver_sides[side] {
                let rest = mesh.vertices[index].position;
                if rest.distance(*eye_center) > 0.025 {
                    continue;
                }
                let posed = rest + delta(&mesh.morph_targets[target_index], index);
                if posed.y > eye_center.y + 0.004 {
                    upper.push(posed.y);
                } else if posed.y < eye_center.y - 0.004 {
                    lower.push(posed.y);
                }
            }
            if upper.len() < 8 || lower.len() < 8 {
                continue;
            }
            let up = average(&upper);
            let lo = average(&lower);
            let center_y = (up + lo) * 0.5;
            let rest_up = average(&upper_rest(mesh, &driver_sides[side], *eye_center, true));
            let rest_lo = average(&upper_rest(mesh, &driver_sides[side], *eye_center, false));
            let rest_center = (rest_up + rest_lo) * 0.5;
            let height = (rest_up - rest_lo).max(1e-4);
            let scale = ((up - lo) / height).clamp(0.5, 2.0);
            let shift = Vec3::new(0.0, center_y - rest_center, 0.0);
            pose[side] = Some((scale, shift));
            scales[side] = scale;
        }

        let mut changed = false;
        for (side, eye_center) in centers.iter().enumerate() {
            let Some((scale, shift)) = pose[side] else {
                continue;
            };
            if (scale - 1.0).abs() < 1e-4 && shift.length() < 1e-5 {
                continue;
            }
            for &index in &sides[side] {
                let rest = mesh.vertices[index].position;
                let extra = (rest - *eye_center) * (scale - 1.0) + shift;
                add_delta(&mut mesh.morph_targets[target_index], index, extra);
                changed = true;
            }
        }
        if changed {
            morphs += 1;
        }
    }
    report.morphs = morphs;
    report.scale_per_mille = [
        (scales[0] * 1000.0).round() as u16,
        (scales[1] * 1000.0).round() as u16,
    ];
    report
}

fn bounds(mesh: &MeshLod, indices: &[usize]) -> (Vec3, Vec3) {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for &index in indices {
        if let Some(vertex) = mesh.vertices.get(index) {
            lo = lo.min(vertex.position);
            hi = hi.max(vertex.position);
        }
    }
    (lo, hi)
}

fn centroid(mesh: &MeshLod, indices: &[usize]) -> Vec3 {
    let mut sum = Vec3::ZERO;
    for &index in indices {
        sum += mesh.vertices[index].position;
    }
    sum / indices.len().max(1) as f32
}

fn delta(target: &MorphTarget, index: usize) -> Vec3 {
    target
        .deltas
        .get(index)
        .map(|delta| delta.position)
        .unwrap_or(Vec3::ZERO)
}

fn add_delta(target: &mut MorphTarget, index: usize, extra: Vec3) {
    if let Some(delta) = target.deltas.get_mut(index) {
        delta.position += extra;
    }
}

fn upper_rest(mesh: &MeshLod, driver: &[usize], eye_center: Vec3, upper: bool) -> Vec<f32> {
    driver
        .iter()
        .filter_map(|index| {
            let position = mesh.vertices[*index].position;
            if position.distance(eye_center) > 0.025 {
                return None;
            }
            let above = position.y > eye_center.y + 0.004;
            let below = position.y < eye_center.y - 0.004;
            ((upper && above) || (!upper && below)).then_some(position.y)
        })
        .collect()
}

fn average(values: &[f32]) -> f32 {
    if values.is_empty() {
        0.0
    } else {
        values.iter().sum::<f32>() / values.len() as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nh_mesh::{Material, MeshSection, SkinWeights, Vertex};

    /// 两只眼，每只 4 颗眼球顶点 + 24 颗眼睑驱动顶点（上 12 / 下 12）。
    fn skeleton_mesh() -> (MeshLod, Vec<Material>) {
        let mut mesh = MeshLod::default();
        for side in [-1.0f32, 1.0] {
            for index in 0..4 {
                mesh.vertices.push(Vertex {
                    position: Vec3::new(side * (0.035 + index as f32 * 0.0005), 1.713, 0.104),
                    ..Default::default()
                });
                mesh.weights.push(SkinWeights::none());
            }
            for index in 0..24 {
                let y = if index < 12 { 1.722 } else { 1.704 };
                mesh.vertices.push(Vertex {
                    position: Vec3::new(side * (0.034 + (index % 12) as f32 * 0.0005), y, 0.104),
                    ..Default::default()
                });
                mesh.weights.push(SkinWeights::none());
            }
        }
        let eyeball_indices: Vec<u32> = (0..4).chain(28..32).collect();
        let driver_indices: Vec<u32> = (4..28).chain(32..56).collect();
        mesh.sections.push(MeshSection {
            material: 0,
            indices: eyeball_indices,
            bone_map: Vec::new(),
        });
        mesh.sections.push(MeshSection {
            material: 1,
            indices: driver_indices,
            bone_map: Vec::new(),
        });
        let materials = vec![
            Material {
                name: "Tifa_Eyes_Simple".to_string(),
                ..Default::default()
            },
            Material {
                name: "flat_Tifa Face".to_string(),
                ..Default::default()
            },
        ];
        (mesh, materials)
    }

    #[test]
    fn eye_shape_morph_scales_and_shifts_the_eyeball() {
        let (mut mesh, materials) = skeleton_mesh();
        // 形态键：上睑下移 0.5mm、下睑上移 0.5mm（开口 18→17mm 收窄）→ 眼球应按比例缩小。
        let mut target = MorphTarget::new("shape_eye_size", mesh.vertices.len());
        for &start in &[4usize, 32] {
            for i in 0..24 {
                target.deltas[start + i].position =
                    Vec3::new(0.0, if i < 12 { -0.0005 } else { 0.0005 }, 0.0);
            }
        }
        mesh.morph_targets.push(target);
        let report = sync_eyeball_shape_morphs(&mut mesh, &materials);
        assert_eq!(report.eyeball_vertices, 8);
        assert_eq!(report.morphs, 1);
        let scale = report.scale_per_mille[0] as f32 / 1000.0;
        assert!(
            (scale - 0.944).abs() < 0.005,
            "开口高度 18→17mm，缩放应≈0.944，实际 {scale}"
        );
        // 眼球顶点相对眼心收缩：靠外的顶点应朝眼心移动
        let eye_center = centroid(&mesh, &[0, 1, 2, 3]);
        let vertex = mesh.vertices[3].position;
        let expected = (vertex - eye_center) * (scale - 1.0);
        let moved = mesh.morph_targets[0].deltas[3].position;
        assert!(
            (moved - expected).length() < 1e-5,
            "眼球位移应等于相对眼心的缩放：期望 {expected:?}，实际 {moved:?}"
        );
        assert!(moved.length() > 1e-6, "眼球顶点必须拿到位移");
    }

    #[test]
    fn blink_targets_are_left_alone() {
        let (mut mesh, materials) = skeleton_mesh();
        let mut target = MorphTarget::new("eyeBlinkLeft", mesh.vertices.len());
        for index in 8..56 {
            target.deltas[index].position = Vec3::new(0.0, -0.002, 0.0);
        }
        mesh.morph_targets.push(target);
        let report = sync_eyeball_shape_morphs(&mut mesh, &materials);
        assert_eq!(report.morphs, 0);
        assert_eq!(mesh.morph_targets[0].deltas[0].position, Vec3::ZERO);
    }
}
