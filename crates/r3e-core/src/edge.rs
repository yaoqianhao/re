//! 造边后处理参数（P9）：基于单采样深度的描边与遮挡高亮。
//!
//! 数值权威：边缘检测函数 E7 在 r3e-render/edge_common.wgsl，
//! 本模块只负责参数的收敛与缺省口径，与渲染层 `EdgeSettings` 逐字段对应。

use serde::{Deserialize, Serialize};

/// 造边设置。缺省全 0 = 两效果都关，旧场景逐像素一致。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct EdgeSettings {
    /// 描边颜色（线性 HDR）。
    pub outline_tint: [f32; 3],
    /// 描边强度，0 = 关闭。夹到 [0,1]。
    pub outline_intensity: f32,
    /// 深度梯度阈值：相邻深度差低于它视为同面。夹到 [0,0.5]。
    pub depth_threshold: f32,
    /// 描边采样宽度（像素）。夹到 [0,8]。
    pub outline_width: f32,
    /// 遮挡高亮颜色（线性 HDR）。
    pub occlude_tint: [f32; 3],
    /// 遮挡高亮强度，0 = 关闭。夹到 [0,1]。
    pub occlude_intensity: f32,
    /// 遮挡深度阈值。夹到 [0,0.5]。
    pub occlude_threshold: f32,
}

impl Default for EdgeSettings {
    fn default() -> Self {
        Self {
            outline_tint: [1.0, 1.0, 1.0],
            outline_intensity: 0.0,
            depth_threshold: 0.01,
            outline_width: 1.0,
            occlude_tint: [1.0, 0.3, 0.1],
            occlude_intensity: 0.0,
            occlude_threshold: 0.01,
        }
    }
}

impl EdgeSettings {
    /// 收敛到合法区间，非法值回到缺省（NaN 不会进 GPU）。
    pub fn sanitized(self) -> Self {
        let clamp01 = |v: f32, default: f32| {
            if !v.is_finite() {
                default
            } else {
                v.clamp(0.0, 1.0)
            }
        };
        let positive = |v: f32, default: f32, max: f32| {
            if !v.is_finite() || v < 0.0 {
                default
            } else {
                v.min(max)
            }
        };
        Self {
            outline_tint: self.outline_tint,
            outline_intensity: clamp01(self.outline_intensity, 0.0),
            depth_threshold: positive(self.depth_threshold, 0.01, 0.5),
            outline_width: positive(self.outline_width, 1.0, 8.0),
            occlude_tint: self.occlude_tint,
            occlude_intensity: clamp01(self.occlude_intensity, 0.0),
            occlude_threshold: positive(self.occlude_threshold, 0.01, 0.5),
        }
    }

    pub fn is_neutral(&self) -> bool {
        self.outline_intensity <= 0.0 && self.occlude_intensity <= 0.0
    }
}
