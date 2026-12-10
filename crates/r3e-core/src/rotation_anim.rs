//! 关键帧驱动的纹理 UV 旋转动画（KHR_animation_pointer → KHR_texture_transform/rotation）。
//!
//! 与颜色轨道同构，但值是单个弧度标量。缺省空表，旧资产零迁移。

use serde::{Deserialize, Serialize};

/// 单个旋转关键帧（弧度）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RotationKey {
    pub time: f32,
    pub angle: f32,
}

/// 一条材质 UV 旋转轨道。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RotationTrack {
    /// 目标材质在资产材质表中的下标。
    pub material_index: u32,
    pub keys: Vec<RotationKey>,
}

impl RotationTrack {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn duration(&self) -> f32 {
        self.keys.last().map_or(0.0, |k| k.time)
    }

    /// 线性插值采样（端点钳制）。
    pub fn sample(&self, time: f32) -> Option<f32> {
        let first = self.keys.first()?;
        if time <= first.time {
            return Some(first.angle);
        }
        let last = self.keys.last()?;
        if time >= last.time {
            return Some(last.angle);
        }
        for pair in self.keys.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if time >= a.time && time <= b.time {
                let span = b.time - a.time;
                let t = if span.abs() < 1e-6 {
                    0.0
                } else {
                    (time - a.time) / span
                };
                return Some(a.angle + (b.angle - a.angle) * t);
            }
        }
        Some(last.angle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_rotation() {
        let t = RotationTrack {
            material_index: 0,
            keys: vec![
                RotationKey {
                    time: 0.0,
                    angle: 0.0,
                },
                RotationKey {
                    time: 2.0,
                    angle: std::f32::consts::PI,
                },
            ],
        };
        assert_eq!(t.sample(-1.0), Some(0.0));
        let mid = t.sample(1.0).unwrap();
        assert!((mid - std::f32::consts::PI / 2.0).abs() < 1e-5);
        assert_eq!(t.sample(3.0), Some(std::f32::consts::PI));
    }
}
