//! 关键帧驱动的材质颜色动画（KHR_animation_pointer）。
//!
//! 与 `MaterialAnimations`（波形参数 base/amp/speed/phase）不同，这里存的是
//! glTF 导出的**逐帧 RGBA 采样**，用于 `/materials/N/pbrMetallicRoughness/baseColorFactor`
//! 这类 pointer 通道。默认空表，旧资产零迁移。

use serde::{Deserialize, Serialize};

/// 单个 RGBA 关键帧。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ColorKey {
    pub time: f32,
    pub color: [f32; 4],
}

/// 一条材质 base color 轨道：按时间升序的关键帧。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ColorTrack {
    /// 目标材质在资产材质表中的下标。
    pub material_index: u32,
    pub keys: Vec<ColorKey>,
}

impl ColorTrack {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// 片段时长 = 末帧时间。
    pub fn duration(&self) -> f32 {
        self.keys.last().map_or(0.0, |k| k.time)
    }

    /// 按时间线性插值采样 RGBA（未到首帧钳首值，超过末帧钳末值）。
    pub fn sample(&self, time: f32) -> Option<[f32; 4]> {
        if self.keys.is_empty() {
            return None;
        }
        let first = self.keys.first().unwrap();
        if time <= first.time {
            return Some(first.color);
        }
        let last = self.keys.last().unwrap();
        if time >= last.time {
            return Some(last.color);
        }
        // 关键帧数最多数百（glTF 通常 60fps），线性扫描足够；用 partition_point 也可。
        for pair in self.keys.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if time >= a.time && time <= b.time {
                let span = b.time - a.time;
                let t = if span.abs() < 1e-6 {
                    0.0
                } else {
                    (time - a.time) / span
                };
                let mut out = [0.0; 4];
                for i in 0..4 {
                    out[i] = a.color[i] + (b.color[i] - a.color[i]) * t;
                }
                return Some(out);
            }
        }
        Some(last.color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> ColorTrack {
        ColorTrack {
            material_index: 0,
            keys: vec![
                ColorKey {
                    time: 0.0,
                    color: [1.0, 0.0, 0.0, 1.0],
                },
                ColorKey {
                    time: 1.0,
                    color: [0.0, 1.0, 0.0, 1.0],
                },
                ColorKey {
                    time: 2.0,
                    color: [0.0, 0.0, 1.0, 1.0],
                },
            ],
        }
    }

    #[test]
    fn sample_endpoints_and_midpoint() {
        let t = track();
        assert_eq!(t.sample(-1.0), Some([1.0, 0.0, 0.0, 1.0]));
        assert_eq!(t.sample(3.0), Some([0.0, 0.0, 1.0, 1.0]));
        let mid = t.sample(0.5).unwrap();
        assert!((mid[0] - 0.5).abs() < 1e-5 && (mid[1] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn empty_track_samples_none() {
        assert_eq!(ColorTrack::default().sample(0.5), None);
    }
}
