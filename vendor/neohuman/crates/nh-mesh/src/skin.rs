use crate::mesh::MeshLod;
use crate::vertex::Vertex;
use glam::{Mat3, Mat4, Vec2, Vec3, Vec4};
use nh_core::Transform;
use nh_skeleton::Skeleton;

#[derive(Clone, Copy, Debug)]
pub struct SkinnedVertex {
    pub position: Vec3,
    pub normal: Vec3,
    pub tangent: Vec4,
    /// 资产自带的 `TEXCOORD_0`。
    ///
    /// 蒙皮只动位置不动 UV，这里原样透传即可；带上它是为了让渲染端拿到
    /// "和当前顶点一一对应"的 UV —— 顶点数组经 morph 重算后仍与来源顶点同序，
    /// 但若渲染端另存一张 UV 表，一旦有人换了顶点来源（子集蒙皮），
    /// 就会把贴图贴到错位的部位上。
    pub uv: Vec2,
}

/// 蒙皮矩阵：`global_pose * inverse_bind`，与 UE
/// `ComposeSkeletalMeshPoseAndSkinTransforms` 的语义一致。
pub fn skin_matrices(skeleton: &Skeleton, globals: &[Transform]) -> Vec<Mat4> {
    let inv = skeleton.inverse_bind();
    globals
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let inv_bind = inv.get(i).copied().unwrap_or(Mat4::IDENTITY);
            g.to_mat4() * inv_bind
        })
        .collect()
}

/// CPU 线性混合蒙皮（4 影响）。无影响的顶点原样返回。
pub fn skin_lod(lod: &MeshLod, matrices: &[Mat4]) -> Vec<SkinnedVertex> {
    skin_lod_with_vertices(lod, &lod.vertices, matrices)
}

/// 先做 morph 形变再蒙皮的版本。
///
/// 顶点数超过阈值时按核数分块并行（每块输出顺序不变，结果与串行逐位一致）。
/// 预览播放动作包时每帧都要重蒙几十万~上百万顶点，单线程一帧要数百毫秒，
/// 分块后动作预览才跟得上播放时间轴。
pub fn skin_lod_with_vertices(
    lod: &MeshLod,
    vertices: &[Vertex],
    matrices: &[Mat4],
) -> Vec<SkinnedVertex> {
    let normal_mats = normal_matrices(matrices);

    const PARALLEL_MIN_VERTICES: usize = 24_000;
    let workers = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .min(16);
    if vertices.len() < PARALLEL_MIN_VERTICES || workers <= 1 {
        return vertices
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let w = lod.weights.get(i).copied().unwrap_or_default();
                skin_one(v, w, matrices, &normal_mats)
            })
            .collect();
    }

    let chunk = vertices.len().div_ceil(workers);
    let weights = lod.weights.as_slice();
    let mut parts: Vec<Vec<SkinnedVertex>> = Vec::with_capacity(workers);
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for (chunk_index, chunk_vertices) in vertices.chunks(chunk).enumerate() {
            let start = chunk_index * chunk;
            let matrices = &matrices;
            let normal_mats = &normal_mats;
            handles.push(scope.spawn(move || {
                chunk_vertices
                    .iter()
                    .enumerate()
                    .map(|(offset, v)| {
                        let w = weights.get(start + offset).copied().unwrap_or_default();
                        skin_one(v, w, matrices, normal_mats)
                    })
                    .collect::<Vec<_>>()
            }));
        }
        for handle in handles {
            if let Ok(part) = handle.join() {
                parts.push(part);
            }
        }
    });
    let mut out = Vec::with_capacity(vertices.len());
    for part in parts {
        out.extend(part);
    }
    out
}

/// 只蒙 `indices` 列出的顶点，返回按 `indices` 顺序**压紧**的顶点表。
///
/// 渲染时隐藏的换装件（长裙 / 披风 / 备选服装）整段 section 被剔除，其顶点不会被任何
/// 可见 section 引用。女基座 139 万顶点里实际绘制的只有 ~15 万；掩码占位版仍要分配并
/// 清零整张 78MB 数组，这里直接只产出被引用顶点（调用方按同一映射重写 section 索引），
/// 从根上省掉隐藏件的蒙皮、内存清零与后续打包。与完整版共用 [`skin_one`]，逐顶点结果一致。
pub fn skin_lod_subset(
    lod: &MeshLod,
    vertices: &[Vertex],
    matrices: &[Mat4],
    indices: &[u32],
) -> Vec<SkinnedVertex> {
    if indices.is_empty() {
        return Vec::new();
    }
    let normal_mats = normal_matrices(matrices);
    let weights = lod.weights.as_slice();
    const PARALLEL_MIN_VERTICES: usize = 24_000;
    let workers = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .min(16);
    if indices.len() < PARALLEL_MIN_VERTICES || workers <= 1 {
        let mut out = Vec::with_capacity(indices.len());
        for &index in indices {
            let i = index as usize;
            if let Some(vertex) = vertices.get(i) {
                let weight = weights.get(i).copied().unwrap_or_default();
                out.push(skin_one(vertex, weight, matrices, &normal_mats));
            }
        }
        return out;
    }
    // 各线程直接写预分配输出的互不重叠槽位（不再每线程收集临时 Vec 再整块拷贝）。
    struct OutPtr(*mut SkinnedVertex);
    unsafe impl Send for OutPtr {}
    unsafe impl Sync for OutPtr {}
    let mut out: Vec<SkinnedVertex> = Vec::with_capacity(indices.len());
    let out_ptr = OutPtr(out.as_mut_ptr());
    let chunk = indices.len().div_ceil(workers);
    std::thread::scope(|scope| {
        for (chunk_index, chunk_indices) in indices.chunks(chunk).enumerate() {
            let base = chunk_index * chunk;
            let vertices = vertices;
            let matrices = &matrices;
            let normal_mats = &normal_mats;
            let out_ptr = &out_ptr;
            scope.spawn(move || {
                for (offset, &index) in chunk_indices.iter().enumerate() {
                    let i = index as usize;
                    // 调用方（压紧映射）只传入 < vertices.len() 的下标；越界槽写零保证安全。
                    let skinned = match vertices.get(i) {
                        Some(vertex) => {
                            let weight = weights.get(i).copied().unwrap_or_default();
                            skin_one(vertex, weight, matrices, normal_mats)
                        }
                        None => SkinnedVertex {
                            position: Vec3::ZERO,
                            normal: Vec3::ZERO,
                            tangent: Vec4::ZERO,
                            uv: Vec2::ZERO,
                        },
                    };
                    // SAFETY: chunk 覆盖 0..indices.len() 且槽位互不重叠，均在容量内。
                    unsafe {
                        out_ptr.0.add(base + offset).write(skinned);
                    }
                }
            });
        }
    });
    // SAFETY: 0..indices.len() 每个槽位都已写入且 SkinnedVertex 无 Drop。
    unsafe {
        out.set_len(indices.len());
    }
    out
}

/// 法线矩阵：蒙皮矩阵的逆转置（奇异时退回单位阵）。
fn normal_matrices(matrices: &[Mat4]) -> Vec<Mat3> {
    let mut normal_mats: Vec<Mat3> = Vec::with_capacity(matrices.len());
    for m in matrices {
        let m3 = Mat3::from_mat4(*m);
        normal_mats.push(if m3.determinant().abs() > 1e-8 {
            m3.inverse().transpose()
        } else {
            Mat3::IDENTITY
        });
    }
    normal_mats
}

/// 单顶点线性混合蒙皮（串行 / 并行共用的唯一实现，避免两条路分叉）。
fn skin_one(
    v: &Vertex,
    w: crate::vertex::SkinWeights,
    matrices: &[Mat4],
    normal_mats: &[Mat3],
) -> SkinnedVertex {
    if w.count() == 0 {
        return SkinnedVertex {
            position: v.position,
            normal: v.normal,
            tangent: v.tangent,
            uv: v.uv,
        };
    }
    let mut pos = Vec3::ZERO;
    let mut nrm = Vec3::ZERO;
    let mut tan = Vec3::ZERO;
    for inf in w.iter() {
        let mi = inf.bone as usize;
        let Some(&m) = matrices.get(mi) else { continue };
        let nm = normal_mats[mi];
        pos += m.transform_point3(v.position) * inf.weight;
        nrm += (nm * v.normal) * inf.weight;
        tan += (nm * Vec3::new(v.tangent.x, v.tangent.y, v.tangent.z)) * inf.weight;
    }
    SkinnedVertex {
        position: pos,
        normal: nrm.normalize_or_zero(),
        tangent: Vec4::new(tan.x, tan.y, tan.z, v.tangent.w).normalize_or_zero_tangent(),
        uv: v.uv,
    }
}

trait NormalizeTangent {
    fn normalize_or_zero_tangent(self) -> Vec4;
}

impl NormalizeTangent for Vec4 {
    fn normalize_or_zero_tangent(self) -> Vec4 {
        let v3 = Vec3::new(self.x, self.y, self.z);
        let n = v3.normalize_or_zero();
        Vec4::new(n.x, n.y, n.z, self.w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::MeshSection;
    use crate::vertex::{SkinWeights, Vertex};
    use glam::Quat;
    use nh_core::Transform;

    #[test]
    fn rigid_vertex_follows_bone() {
        let mut skeleton = Skeleton::new("s");
        skeleton
            .add_bone("root", None, Transform::IDENTITY)
            .unwrap();
        skeleton
            .add_bone(
                "child",
                Some(0),
                Transform::from_translation(Vec3::new(10.0, 0.0, 0.0)),
            )
            .unwrap();

        let mut lod = MeshLod::new();
        lod.vertices = vec![Vertex {
            // 顶点位于骨骼原点沿 +X 偏移 10 处：(10,0,0) 骨位 + 局部 (10,0,0)
            position: Vec3::new(20.0, 0.0, 0.0),
            ..Vertex::default()
        }];
        lod.weights = vec![SkinWeights::from_pairs(&[(1, 1.0)])];
        lod.sections = vec![MeshSection {
            material: 0,
            indices: vec![0],
            bone_map: vec![1],
        }];

        let mut pose = vec![Transform::IDENTITY; 2];
        pose[1] = Transform::from_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2));
        let globals = skeleton.compute_globals(&pose);
        let mats = skin_matrices(&skeleton, &globals);
        let out = skin_lod(&lod, &mats);
        // 骨位从 (10,0,0) 转到原点并绕 Z 转 90°：顶点 (20,0,0) 的绑定空间偏移
        // 为 (10,0,0)，旋转后变 (0,10,0) → 世界坐标 (0,10,0)
        assert!((out[0].position - Vec3::new(0.0, 10.0, 0.0)).length() < 1e-4);
    }

    #[test]
    fn subset_skinning_matches_full_skin_in_requested_order() {
        // 35000 顶点、取一半下标（跨过并行阈值），压紧输出必须按请求顺序与完整蒙皮一致。
        let count = 35_000usize;
        let mut skeleton = Skeleton::new("s");
        skeleton
            .add_bone("root", None, Transform::IDENTITY)
            .unwrap();
        skeleton
            .add_bone(
                "root2",
                None,
                Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)),
            )
            .unwrap();
        let mut lod = MeshLod::new();
        lod.vertices = (0..count)
            .map(|i| Vertex {
                position: Vec3::new(i as f32 * 0.001, (i % 7) as f32, 0.0),
                ..Vertex::default()
            })
            .collect();
        lod.weights = vec![SkinWeights::from_pairs(&[(1, 1.0)]); count];
        let mut pose = vec![Transform::IDENTITY; 2];
        pose[1] = Transform::from_translation(Vec3::new(2.5, 1.5, -0.5));
        let globals = skeleton.compute_globals(&pose);
        let mats = skin_matrices(&skeleton, &globals);
        let full = skin_lod_with_vertices(&lod, &lod.vertices, &mats);
        let used: Vec<u32> = (0..count)
            .filter(|i| i % 2 == 0)
            .map(|i| i as u32)
            .collect();
        let subset = skin_lod_subset(&lod, &lod.vertices, &mats, &used);
        assert_eq!(subset.len(), used.len());
        for (slot, &original) in used.iter().enumerate() {
            assert!(
                (subset[slot].position - full[original as usize].position).length() < 1e-6,
                "压紧槽 {slot}（原顶点 {original}）与完整蒙皮不一致"
            );
            assert!((subset[slot].normal - full[original as usize].normal).length() < 1e-6);
        }
    }

    #[test]
    fn parallel_skinning_preserves_order_and_offsets() {
        // 超过并行阈值（24000）的顶点数，验证分块拼接顺序与权重下标偏移都不串位。
        let count = 30_000usize;
        let mut skeleton = Skeleton::new("s");
        skeleton
            .add_bone("root", None, Transform::IDENTITY)
            .unwrap();
        skeleton
            .add_bone(
                "child",
                Some(0),
                Transform::from_translation(Vec3::new(10.0, 0.0, 0.0)),
            )
            .unwrap();

        let mut lod = MeshLod::new();
        lod.vertices = (0..count)
            .map(|i| Vertex {
                position: Vec3::new(i as f32, 0.0, 0.0),
                ..Vertex::default()
            })
            .collect();
        lod.weights = vec![SkinWeights::from_pairs(&[(1, 1.0)]); count];

        // 子骨从 (10,0,0) 上移 5：绑定空间偏移 (10,0,0) 被抵消，只剩 +Y 5，
        // 第 i 个顶点应落在 (i, 5, 0) —— 任何块乱序 / 权重错位都会立刻对不上。
        let mut pose = vec![Transform::IDENTITY; 2];
        pose[1] = Transform::from_translation(Vec3::new(10.0, 5.0, 0.0));
        let globals = skeleton.compute_globals(&pose);
        let mats = skin_matrices(&skeleton, &globals);
        let out = skin_lod(&lod, &mats);
        assert_eq!(out.len(), count);
        for (i, vertex) in out.iter().enumerate() {
            let expected = Vec3::new(i as f32, 5.0, 0.0);
            assert!(
                (vertex.position - expected).length() < 1e-4,
                "顶点 {i} 位置错位：{:?}",
                vertex.position
            );
        }
    }
}
