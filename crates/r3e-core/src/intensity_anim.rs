//! `KHR_animation_pointer` → `KHR_lights_punctual/lights/N/intensity` 的强度动画。
//!
//! 与可见性（`visibility_anim`）是同一条 pointer 通道家族，但取向相反：
//!
//! * 可见性是**布尔**，只能让灯在「基线 / 0」之间跳；
//! * 强度是**标量**，能直接表达「逐渐变亮 / 闪烁 / 脉冲」这类效果 ——
//!   此前只能用可见性表达亮灭，中间过程全都丢掉。
//!
//! **寻址是灯定义下标，不是节点下标**：pointer 指向扩展根部的 `lights[]` 条目，
//! 而一个定义可以被多个节点引用（`LightVisibility` 就把一盏灯挂到三个节点上）。
//! 所以一条轨道要驱动的是「所有挂了这盏灯的节点」—— 运行时按 `LightAsset::light_index`
//! 找到全部对应场景灯（见 `r3e_runtime::asset_intensity_anim`）。
//!
//! 采样：`STEP` 取左侧值，其余（`LINEAR` 与**已加密过的** `CUBICSPLINE`）走线性。
//! `CUBICSPLINE` 的切线装不进「一个时刻一个值」的结构，导入期已经按区间加密成
//! 密集关键帧（与 B5 的节点动画同一口径），所以这里只需认识两种模式。

/// 强度关键帧。单位随灯型（方向光 lux、点光 / 聚光 candela），与静态 `intensity` 同源。
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct IntensityKey {
    pub time: f32,
    pub intensity: f32,
}

/// 一条灯强度动画轨道。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct IntensityTrack {
    /// 被驱动的灯在 **`KHR_lights_punctual.lights[]`** 里的下标（不是节点下标）。
    pub light_index: u32,
    /// `true` 表示 STEP 采样（取不晚于 `t` 的最后一个关键帧），否则线性。
    pub step: bool,
    pub keys: Vec<IntensityKey>,
}

impl IntensityTrack {
    /// 轨道时长（最后一个关键帧的时刻）。
    pub fn duration(&self) -> f32 {
        self.keys.last().map_or(0.0, |k| k.time)
    }

    /// 采样：`STEP` 取左侧值，线性在两帧之间插值。
    ///
    /// 边界与其他轨道一致 —— 首帧之前取首值、末帧之后钳在末值（循环由实例回卷）。
    /// 负值钳到 0：灯强度是物理量，负值在渲染里等于反向着色，比 clamp 更糟。
    pub fn sample(&self, t: f32) -> Option<f32> {
        if self.keys.is_empty() {
            return None;
        }
        if t <= self.keys[0].time {
            return Some(self.keys[0].intensity.max(0.0));
        }
        let last = self.keys.len() - 1;
        if t >= self.keys[last].time {
            return Some(self.keys[last].intensity.max(0.0));
        }
        for i in 0..last {
            let (a, b) = (&self.keys[i], &self.keys[i + 1]);
            if t < b.time {
                if self.step || (b.time - a.time).abs() < 1e-9 {
                    return Some(a.intensity.max(0.0));
                }
                let w = (t - a.time) / (b.time - a.time);
                let value = a.intensity + (b.intensity - a.intensity) * w;
                return Some(value.max(0.0));
            }
        }
        Some(self.keys[last].intensity.max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(step: bool, values: &[(f32, f32)]) -> IntensityTrack {
        IntensityTrack {
            light_index: 0,
            step,
            keys: values
                .iter()
                .map(|(time, intensity)| IntensityKey {
                    time: *time,
                    intensity: *intensity,
                })
                .collect(),
        }
    }

    #[test]
    fn step_holds_the_left_value() {
        let t = track(true, &[(0.0, 1.0), (0.5, 4.0), (1.0, 2.0)]);
        assert_eq!(t.sample(0.0), Some(1.0));
        assert_eq!(t.sample(0.49), Some(1.0));
        // 左闭右开：0.5 这一刻已经是新值
        assert_eq!(t.sample(0.5), Some(4.0));
        assert_eq!(t.sample(0.99), Some(4.0));
        assert_eq!(t.sample(1.0), Some(2.0));
        assert_eq!(t.sample(9.0), Some(2.0), "末帧之后钳在末值");
        assert_eq!(t.duration(), 1.0);
    }

    #[test]
    fn linear_interpolates_between_keys() {
        let t = track(false, &[(0.0, 0.0), (1.0, 10.0)]);
        assert!((t.sample(0.25).unwrap() - 2.5).abs() < 1e-6);
        assert!((t.sample(0.75).unwrap() - 7.5).abs() < 1e-6);
        // 首帧之前取首值（不外插）
        let late = track(false, &[(2.0, 3.0), (4.0, 9.0)]);
        assert_eq!(late.sample(0.0), Some(3.0));
        assert_eq!(IntensityTrack::default().sample(0.0), None);
    }

    #[test]
    fn negative_values_are_clamped_to_zero() {
        // 负强度在渲染里等于反向着色，比「暗」错误得多 —— 一律钳到 0
        let t = track(false, &[(0.0, -5.0), (1.0, 5.0)]);
        assert_eq!(t.sample(0.0), Some(0.0));
        assert!((t.sample(0.5).unwrap() - 0.0).abs() < 1e-6);
        assert!((t.sample(1.0).unwrap() - 5.0).abs() < 1e-6);
    }
}
