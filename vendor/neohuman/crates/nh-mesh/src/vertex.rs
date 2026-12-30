use glam::{Vec2, Vec3, Vec4};
use nh_core::{BoneIndex, MAX_INFLUENCES};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Vertex {
    pub position: Vec3,
    pub normal: Vec3,
    /// xyz = 切线方向，w = 副切线手性（与 glTF 一致）。
    pub tangent: Vec4,
    pub uv: Vec2,
}

impl Default for Vertex {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            normal: Vec3::Y,
            tangent: Vec4::new(1.0, 0.0, 0.0, 1.0),
            uv: Vec2::ZERO,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct SkinInfluence {
    pub bone: BoneIndex,
    pub weight: f32,
}

/// 固定 4 影响的蒙皮权重，与 UE 默认 SkinWeightProfile 对齐。
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct SkinWeights {
    influences: [SkinInfluence; MAX_INFLUENCES],
    count: u8,
}

impl Default for SkinWeights {
    fn default() -> Self {
        Self {
            influences: [SkinInfluence {
                bone: 0,
                weight: 0.0,
            }; MAX_INFLUENCES],
            count: 0,
        }
    }
}

impl SkinWeights {
    pub fn none() -> Self {
        Self::default()
    }

    /// 从原始影响列表构建：取权重最大的 4 个、丢弃 < 1e-4 的噪声、重新归一化。
    pub fn from_pairs(pairs: &[(BoneIndex, f32)]) -> Self {
        let mut buf: [(BoneIndex, f32); MAX_INFLUENCES] = [(0, 0.0); MAX_INFLUENCES];
        let mut count = 0usize;
        for &(bone, weight) in pairs {
            if !weight.is_finite() || weight <= 1e-4 {
                continue;
            }
            if count < MAX_INFLUENCES {
                buf[count] = (bone, weight);
                count += 1;
            } else {
                // 找当前最小项，若新权重更大则替换
                let (mut min_i, mut min_w) = (0, buf[0].1);
                for (i, item) in buf.iter().enumerate() {
                    if item.1 < min_w {
                        min_i = i;
                        min_w = item.1;
                    }
                }
                if weight > min_w {
                    buf[min_i] = (bone, weight);
                }
            }
        }
        if count == 0 {
            return Self::default();
        }
        let sum: f32 = buf[..count].iter().map(|v| v.1).sum();
        if sum <= 0.0 {
            return Self::default();
        }
        let mut influences = [SkinInfluence {
            bone: 0,
            weight: 0.0,
        }; MAX_INFLUENCES];
        for i in 0..count {
            influences[i] = SkinInfluence {
                bone: buf[i].0,
                weight: buf[i].1 / sum,
            };
        }
        Self {
            influences,
            count: count as u8,
        }
    }

    /// 按「旧骨骼索引 → 新骨骼索引」映射就地重排影响（骨架删骨后用）。
    ///
    /// 指向已删除骨骼（映射为 `None`）的影响直接丢弃，其余保持原顺序与权重值 ——
    /// 不走 [`SkinWeights::from_pairs`]，避免重排/再归一化让逐字节对比出现无意义差异。
    /// 返回是否真的丢弃了影响（调用方据此判断权重和是否已不足 1）。
    pub fn remap_bones(&mut self, map: &[Option<BoneIndex>]) -> bool {
        let mut dropped = false;
        let old: [SkinInfluence; MAX_INFLUENCES] = self.influences;
        let count = self.count as usize;
        let mut kept = 0usize;
        for inf in old.iter().take(count) {
            match map.get(inf.bone as usize).copied().flatten() {
                Some(new_bone) => {
                    self.influences[kept] = SkinInfluence {
                        bone: new_bone,
                        weight: inf.weight,
                    };
                    kept += 1;
                }
                None => dropped = true,
            }
        }
        if kept != count {
            for slot in self.influences.iter_mut().skip(kept) {
                *slot = SkinInfluence {
                    bone: 0,
                    weight: 0.0,
                };
            }
            self.count = kept as u8;
        }
        dropped
    }

    pub fn iter(&self) -> impl Iterator<Item = SkinInfluence> + '_ {
        self.influences[..self.count as usize].iter().copied()
    }

    pub fn count(&self) -> usize {
        self.count as usize
    }

    pub fn sum(&self) -> f32 {
        self.iter().map(|i| i.weight).sum()
    }

    pub fn dominant(&self) -> Option<BoneIndex> {
        self.iter()
            .max_by(|a, b| a.weight.partial_cmp(&b.weight).unwrap())
            .map(|i| i.bone)
    }

    pub fn is_rigid(&self) -> bool {
        self.count == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_top_four_and_normalizes() {
        let w = SkinWeights::from_pairs(&[(1, 0.1), (2, 0.5), (3, 0.2), (4, 0.15), (5, 0.05)]);
        assert_eq!(w.count(), 4);
        assert!((w.sum() - 1.0).abs() < 1e-5);
        let bones: Vec<u16> = w.iter().map(|i| i.bone).collect();
        assert!(!bones.contains(&5));
    }

    #[test]
    fn empty_is_safe() {
        let w = SkinWeights::from_pairs(&[]);
        assert_eq!(w.count(), 0);
        assert_eq!(w.dominant(), None);
    }
}
