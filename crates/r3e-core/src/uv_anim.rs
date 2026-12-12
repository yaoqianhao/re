//! 逐贴图的 UV 变换动画（`KHR_animation_pointer` → `KHR_texture_transform`）。
//!
//! 与 `rotation_anim`（材质级单标量）的区别是**寻址**：一条轨道只作用于
//! `/materials/N/<贴图段>/...` 指定的那**一个**贴图槽。`AnimationPointerUVs` 里
//! 同一材质的底色与金属粗糙度各转各的，按材质级施加会让两张图一起转 —— 看起来
//! 「动了」，但动错了对象。
//!
//! 三条通道（`offset` / `rotation` / `scale`）在文件里是三条独立 accessor，时间轴
//! 可以不同。这里在导入期就把它们**合成一条**：合并三条的时间、逐个时刻求值，
//! 缺值的那一路保留调用方给的静态值。运行时因此只做一次二分，拿到的是「该时刻
//! 这一槽完整的 UV 变换」。
//!
//! 缺省空表，旧资产零迁移。

use serde::{Deserialize, Serialize};

/// 单个 UV 动画关键帧：这一槽在这一刻的完整变换。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct UvKey {
    pub time: f32,
    /// `KHR_texture_transform.offset` —— **直接替换**静态值，不是叠加
    /// （动画化的是属性本身，见规范 `KHR_animation_pointer` 的 pointer 语义）。
    pub offset: [f32; 2],
    /// `KHR_texture_transform.rotation`（弧度）。
    pub rotation: f32,
    /// `KHR_texture_transform.scale`。
    pub scale: [f32; 2],
}

/// 一条贴图槽的 UV 动画轨道。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UvTrack {
    /// 目标材质在资产材质表中的下标。
    pub material_index: u32,
    /// 目标贴图槽（`r3e_core::uv_transform::UV_SLOT_*`）。
    pub slot: u8,
    pub keys: Vec<UvKey>,
}

impl UvTrack {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn duration(&self) -> f32 {
        self.keys.last().map_or(0.0, |k| k.time)
    }

    /// 线性采样（三个分量各走各的线性插值，端点钳制）。
    pub fn sample(&self, time: f32) -> Option<UvKey> {
        let first = self.keys.first()?;
        if time <= first.time {
            return Some(*first);
        }
        let last = self.keys.last()?;
        if time >= last.time {
            return Some(*last);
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
                let lerp = |x: f32, y: f32| x + (y - x) * t;
                // 旋转按**最短弧**插值：`offset` / `scale` 是线性量，角度不是。
                // 直接线性会让 0 → 350° 绕远路转 350°，而参考实现只转 10°。
                let mut angle = lerp(a.rotation, b.rotation);
                if (b.rotation - a.rotation).abs() > std::f32::consts::PI {
                    let turn = std::f32::consts::TAU;
                    let forward = b.rotation - a.rotation - turn;
                    let backward = b.rotation - a.rotation + turn;
                    let delta = if forward.abs() < backward.abs() {
                        forward
                    } else {
                        backward
                    };
                    angle = a.rotation + delta * t;
                }
                return Some(UvKey {
                    time,
                    offset: [
                        lerp(a.offset[0], b.offset[0]),
                        lerp(a.offset[1], b.offset[1]),
                    ],
                    rotation: angle,
                    scale: [lerp(a.scale[0], b.scale[0]), lerp(a.scale[1], b.scale[1])],
                });
            }
        }
        Some(*last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(keys: Vec<(f32, [f32; 2], f32, [f32; 2])>) -> UvTrack {
        UvTrack {
            material_index: 3,
            slot: 2,
            keys: keys
                .into_iter()
                .map(|(time, offset, rotation, scale)| UvKey {
                    time,
                    offset,
                    rotation,
                    scale,
                })
                .collect(),
        }
    }

    #[test]
    fn samples_all_three_components() {
        let t = track(vec![
            (0.0, [0.0, 0.0], 0.0, [1.0, 1.0]),
            (2.0, [1.0, 2.0], std::f32::consts::FRAC_PI_2, [3.0, 4.0]),
        ]);
        let mid = t.sample(1.0).unwrap();
        assert!((mid.offset[0] - 0.5).abs() < 1e-5);
        assert!((mid.offset[1] - 1.0).abs() < 1e-5);
        assert!((mid.rotation - std::f32::consts::FRAC_PI_4).abs() < 1e-5);
        assert!((mid.scale[1] - 2.5).abs() < 1e-5);
    }

    #[test]
    fn rotation_takes_the_short_arc() {
        // 350° → 10° 只该转 20°，不是 340°。
        let t = track(vec![
            (0.0, [0.0, 0.0], 350.0_f32.to_radians(), [1.0, 1.0]),
            (1.0, [0.0, 0.0], 10.0_f32.to_radians(), [1.0, 1.0]),
        ]);
        let mid = t.sample(0.5).unwrap();
        let expected = 360.0_f32.to_radians();
        assert!(
            (mid.rotation - expected).abs() < 1e-4,
            "中点应落在 360°（= 0°）而不是 180°，实际 {}",
            mid.rotation.to_degrees()
        );
    }

    #[test]
    fn clamps_at_both_ends() {
        let t = track(vec![
            (0.0, [0.0, 0.0], 0.0, [1.0, 1.0]),
            (1.0, [1.0, 1.0], 1.0, [2.0, 2.0]),
        ]);
        assert_eq!(t.sample(-1.0).unwrap().offset[0], 0.0);
        assert_eq!(t.sample(9.0).unwrap().offset[0], 1.0);
        assert!((t.duration() - 1.0).abs() < 1e-6);
    }
}
