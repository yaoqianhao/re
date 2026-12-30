use crate::vertex::Vertex;
use glam::Vec3;

/// 单个顶点在某个 morph target 下的增量（对应 UE `FMorphTargetDelta`）。
#[derive(Clone, Copy, Debug, Default)]
pub struct MorphDelta {
    pub position: Vec3,
    pub normal: Vec3,
    /// 切线增量只取 xyz，w（手性）不参与形变。
    pub tangent: Vec3,
}

/// 与 `MeshLod::vertices` 一一对应的稠密 morph target。
///
/// UE 侧用稀疏 delta 存储，这里用稠密数组，理由是：
/// 面部 morph 数量多（数十个）、单帧要按权重合成，稠密数组可直接做 SIMD/GPU 常量缓冲上传，
/// 代价是内存 ×顶点数；对 5 万顶点级角色可接受。
#[derive(Clone, Debug)]
pub struct MorphTarget {
    pub name: String,
    pub deltas: Vec<MorphDelta>,
}

impl MorphTarget {
    pub fn new(name: impl Into<String>, vertex_count: usize) -> Self {
        Self {
            name: name.into(),
            deltas: vec![MorphDelta::default(); vertex_count],
        }
    }

    pub fn len(&self) -> usize {
        self.deltas.len()
    }

    pub fn is_empty(&self) -> bool {
        self.deltas.is_empty()
    }

    /// 把该 morph 按权重叠加到已拷贝的顶点缓冲上。
    pub fn apply(&self, weight: f32, vertices: &mut [Vertex]) {
        if weight.abs() < 1e-6 {
            return;
        }
        let n = vertices.len().min(self.deltas.len());
        for (v, d) in vertices.iter_mut().zip(self.deltas.iter()).take(n) {
            if d.position == Vec3::ZERO && d.normal == Vec3::ZERO && d.tangent == Vec3::ZERO {
                continue;
            }
            v.position += d.position * weight;
            v.normal = (v.normal + d.normal * weight).normalize_or_zero();
            let t = v.tangent;
            let t3 = (Vec3::new(t.x, t.y, t.z) + d.tangent * weight).normalize_or_zero();
            v.tangent = glam::Vec4::new(t3.x, t3.y, t3.z, t.w);
        }
    }
}
