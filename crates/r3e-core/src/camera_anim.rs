//! `KHR_animation_pointer` → `cameras/N/<prop>` 的相机投影参数动画（C-8）。
//!
//! 与灯强度（[`crate::intensity_anim`]）是同一条 pointer 通道家族：寻址都是
//! **定义表下标**（`cameras[]` / `lights[]`），不是节点下标——一个定义可以被多个
//! 节点引用，但相机导入层（B6）已经按节点展开成多个 [`crate::camera::SceneCamera`]，
//! 所以运行时按名字展开即可，不需要灯那种「定义 → 引用节点」的二次寻址。
//!
//! 可驱动的属性只有六个投影标量：`yfov`（角度制）/ `znear` / `zfar` / `aspectRatio`
//! / `xmag` / `ymag`。相机**位置与朝向**不在这条通道里——那由节点 TRS 动画覆盖
//! （相机挂在节点上，节点动了相机跟着动）。
//!
//! 采样：`STEP` 取左侧值，其余（`LINEAR` 与已加密的 `CUBICSPLINE`）走线性。
//! 与强度轨道同一口径；边界首帧之前取首值、末帧之后钳在末值（循环由实例回卷）。

/// 被驱动的相机投影属性。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum CameraProp {
    /// 透视垂直视场角（glTF 弧度 → 导入期已换算成角度制）。
    YFov,
    ZNear,
    ZFar,
    Aspect,
    /// 正交半宽。
    XMag,
    /// 正交半高。
    YMag,
}

impl CameraProp {
    /// pointer 路径的最后一段 → 属性。
    pub fn parse(segment: &str) -> Option<Self> {
        match segment {
            // perspective 组
            "yfov" => Some(Self::YFov),
            "znear" => Some(Self::ZNear),
            "zfar" => Some(Self::ZFar),
            "aspectRatio" => Some(Self::Aspect),
            // orthographic 组（znear/zfar 两组共用）
            "xmag" => Some(Self::XMag),
            "ymag" => Some(Self::YMag),
            _ => None,
        }
    }
}

/// 相机投影参数关键帧：一时刻一标量。
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CameraKey {
    pub time: f32,
    pub value: f32,
}

/// 一条相机投影动画轨道。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CameraTrack {
    /// 被驱动的相机在 **`cameras[]` 定义表**里的下标（不是节点下标）。
    pub camera_index: u32,
    pub prop: CameraProp,
    /// `true` 表示 STEP 采样（取不晚于 `t` 的最后一个关键帧），否则线性。
    pub step: bool,
    pub keys: Vec<CameraKey>,
}

impl CameraTrack {
    /// 轨道时长（最后一个关键帧的时刻）。
    pub fn duration(&self) -> f32 {
        self.keys.last().map_or(0.0, |k| k.time)
    }

    /// 采样：`STEP` 取左侧值，线性在两帧之间插值。
    ///
    /// 边界与强度 / 可见性轨道一致——首帧之前取首值、末帧之后钳在末值。
    /// 不做值域钳制：znear/yfov 的合法范围是相机自己的事，坏值交给接管处兜底。
    pub fn sample(&self, t: f32) -> Option<f32> {
        if self.keys.is_empty() {
            return None;
        }
        if t <= self.keys[0].time {
            return Some(self.keys[0].value);
        }
        let last = self.keys.len() - 1;
        if t >= self.keys[last].time {
            return Some(self.keys[last].value);
        }
        for i in 0..last {
            let (a, b) = (&self.keys[i], &self.keys[i + 1]);
            if t < b.time {
                if self.step || (b.time - a.time).abs() < 1e-9 {
                    return Some(a.value);
                }
                let w = (t - a.time) / (b.time - a.time);
                return Some(a.value + (b.value - a.value) * w);
            }
        }
        Some(self.keys[last].value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(step: bool, keys: &[(f32, f32)]) -> CameraTrack {
        CameraTrack {
            camera_index: 0,
            prop: CameraProp::YFov,
            step,
            keys: keys
                .iter()
                .map(|&(time, value)| CameraKey { time, value })
                .collect(),
        }
    }

    #[test]
    fn prop_parses_the_six_projection_scalars() {
        assert_eq!(CameraProp::parse("yfov"), Some(CameraProp::YFov));
        assert_eq!(CameraProp::parse("znear"), Some(CameraProp::ZNear));
        assert_eq!(CameraProp::parse("zfar"), Some(CameraProp::ZFar));
        assert_eq!(CameraProp::parse("aspectRatio"), Some(CameraProp::Aspect));
        assert_eq!(CameraProp::parse("xmag"), Some(CameraProp::XMag));
        assert_eq!(CameraProp::parse("ymag"), Some(CameraProp::YMag));
        // 不存在的属性 / 节点侧路径不能被认成投影标量
        assert_eq!(CameraProp::parse("color"), None);
        assert_eq!(CameraProp::parse("translation"), None);
    }

    #[test]
    fn sampling_matches_step_and_linear_semantics() {
        let linear = track(false, &[(0.0, 40.0), (1.0, 80.0)]);
        assert_eq!(linear.sample(-1.0), Some(40.0), "首帧之前钳首值");
        assert_eq!(linear.sample(2.0), Some(80.0), "末帧之后钳末值");
        assert!((linear.sample(0.5).unwrap() - 60.0).abs() < 1e-5);

        let step = track(true, &[(0.0, 40.0), (1.0, 80.0)]);
        assert_eq!(step.sample(0.99), Some(40.0), "STEP 取左侧值");
        assert_eq!(step.sample(1.0), Some(80.0));
    }
}
