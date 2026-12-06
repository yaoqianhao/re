//! L3 场景雾：场景级深度雾 / 高度雾（渲染 pass 级，不进粒子系统）。
//!
//! 场景 JSON 里的 `fog` 段；缺省不写 = [`SceneFogMode::None`] = 画面与旧场景逐像素一致。
//! 公式以纯函数实现并单测，与 `r3e-render/src/shader.wgsl` 的 `scene_fog_factor`
//! 逐字对应：深度雾 Linear / Exp / Exp2 三选一，Height = 高度权重 × 距离累积。

use serde::{Deserialize, Serialize};

/// 场景雾模式。RON/JSON 用小写名，缺省 `none`。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum SceneFogMode {
    /// 关闭（缺省），旧场景零迁移。
    #[default]
    None,
    /// 线性深度雾：near 前全显，far 后全隐。
    Linear,
    /// 指数深度雾：`1 - exp(-density·dist)`。
    Exp,
    /// 平方指数深度雾：`1 - exp(-(density·dist)²)`。
    Exp2,
    /// 高度雾：`clamp((height - world_y)/falloff, 0, 1)` × 指数距离累积。
    /// `height` 是雾顶高度，`world_y` 低于它越多越浓；`falloff` 是过渡带厚度。
    Height,
}

impl SceneFogMode {
    /// 传给 WGSL 的模式编号。
    pub fn as_index(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Linear => 1,
            Self::Exp => 2,
            Self::Exp2 => 3,
            Self::Height => 4,
        }
    }

    pub fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Linear,
            2 => Self::Exp,
            3 => Self::Exp2,
            4 => Self::Height,
            _ => Self::None,
        }
    }
}

/// 场景 `fog` 段参数，全部带缺省值。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SceneFogSettings {
    #[serde(default)]
    pub mode: SceneFogMode,
    /// 雾的散射色（线性 RGB，远处物件趋向此色）。默认浅灰蓝。
    #[serde(default = "default_fog_color")]
    pub color: [f32; 3],
    /// 吸收色（线性 RGB，混进散射色做远处偏色）。默认黑 = 不偏色。
    #[serde(default = "default_extinction_color")]
    pub extinction_color: [f32; 3],
    /// 线性雾起点距离（世界单位）。
    #[serde(default = "default_near")]
    pub near: f32,
    /// 线性雾终点距离（世界单位）。
    #[serde(default = "default_far")]
    pub far: f32,
    /// Exp/Exp2/Height 的密度系数。
    #[serde(default = "default_density")]
    pub density: f32,
    /// Height 雾顶高度（世界 Y）。
    #[serde(default = "default_height")]
    pub height: f32,
    /// Height 雾过渡带厚度（世界单位）。
    #[serde(default = "default_falloff")]
    pub falloff: f32,
}

fn default_fog_color() -> [f32; 3] {
    [0.5, 0.6, 0.7]
}
fn default_extinction_color() -> [f32; 3] {
    [0.0, 0.0, 0.0]
}
fn default_near() -> f32 {
    3.0
}
fn default_far() -> f32 {
    60.0
}
fn default_density() -> f32 {
    0.025
}
fn default_height() -> f32 {
    0.0
}
fn default_falloff() -> f32 {
    2.0
}

impl Default for SceneFogSettings {
    fn default() -> Self {
        Self {
            mode: SceneFogMode::None,
            color: default_fog_color(),
            extinction_color: default_extinction_color(),
            near: default_near(),
            far: default_far(),
            density: default_density(),
            height: default_height(),
            falloff: default_falloff(),
        }
    }
}

impl SceneFogSettings {
    /// 收敛到合法区间：NaN 回落缺省，负值夹到 0，far > near。
    pub fn sanitized(self) -> Self {
        let finite3 = |v: [f32; 3], d: [f32; 3]| -> [f32; 3] {
            [
                if v[0].is_finite() {
                    v[0].max(0.0)
                } else {
                    d[0]
                },
                if v[1].is_finite() {
                    v[1].max(0.0)
                } else {
                    d[1]
                },
                if v[2].is_finite() {
                    v[2].max(0.0)
                } else {
                    d[2]
                },
            ]
        };
        let near = if self.near.is_finite() {
            self.near.max(0.0)
        } else {
            default_near()
        };
        let mut far = if self.far.is_finite() {
            self.far.max(0.0)
        } else {
            default_far()
        };
        if far <= near {
            far = near + 1.0;
        }
        Self {
            mode: self.mode,
            color: finite3(self.color, default_fog_color()),
            extinction_color: finite3(self.extinction_color, default_extinction_color()),
            near,
            far,
            density: if self.density.is_finite() {
                self.density.clamp(0.0, 4.0)
            } else {
                default_density()
            },
            height: if self.height.is_finite() {
                self.height
            } else {
                default_height()
            },
            falloff: if self.falloff.is_finite() {
                self.falloff.clamp(0.01, 100.0)
            } else {
                default_falloff()
            },
        }
    }

    /// 关闭状态：渲染层整段跳过（factor 恒 0）。
    pub fn is_neutral(&self) -> bool {
        self.mode == SceneFogMode::None
    }
}

/// 场景雾因子纯函数：返回 [0,1] 的雾混合权重。
///
/// `dist` = 视点到片元的世界距离；`world_y` = 片元世界高度。
/// 与 WGSL `scene_fog_factor(dist, world_y)` 逐字对应。
pub fn scene_fog_factor(settings: &SceneFogSettings, dist: f32, world_y: f32) -> f32 {
    match settings.mode {
        SceneFogMode::None => 0.0,
        SceneFogMode::Linear => {
            ((dist - settings.near) / (settings.far - settings.near).max(1e-4)).clamp(0.0, 1.0)
        }
        SceneFogMode::Exp => (1.0 - (-settings.density * dist).exp()).clamp(0.0, 1.0),
        SceneFogMode::Exp2 => {
            let d = settings.density * dist;
            (1.0 - (-d * d).exp()).clamp(0.0, 1.0)
        }
        SceneFogMode::Height => {
            let height_weight =
                ((settings.height - world_y) / settings.falloff.max(0.01)).clamp(0.0, 1.0);
            let dist_term = 1.0 - (-settings.density * dist).exp();
            (height_weight * dist_term).clamp(0.0, 1.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_indices_and_serde_round_trip() {
        for mode in [
            SceneFogMode::None,
            SceneFogMode::Linear,
            SceneFogMode::Exp,
            SceneFogMode::Exp2,
            SceneFogMode::Height,
        ] {
            assert_eq!(SceneFogMode::from_index(mode.as_index()), mode);
        }
        assert_eq!(
            serde_json::to_string(&SceneFogMode::Linear).unwrap(),
            "\"linear\""
        );
        assert_eq!(
            serde_json::from_str::<SceneFogMode>("\"height\"").unwrap(),
            SceneFogMode::Height
        );
    }

    #[test]
    fn default_settings_are_neutral() {
        let s = SceneFogSettings::default();
        assert!(s.is_neutral());
        for dist in [0.0, 1.0, 30.0, 1000.0] {
            assert_eq!(scene_fog_factor(&s, dist, 0.0), 0.0);
        }
    }

    #[test]
    fn linear_fades_between_near_and_far() {
        let s = SceneFogSettings {
            mode: SceneFogMode::Linear,
            near: 5.0,
            far: 25.0,
            ..SceneFogSettings::default()
        };
        assert_eq!(scene_fog_factor(&s, 3.0, 0.0), 0.0);
        assert_eq!(scene_fog_factor(&s, 5.0, 0.0), 0.0);
        assert_eq!(scene_fog_factor(&s, 25.0, 0.0), 1.0);
        let mid = scene_fog_factor(&s, 15.0, 0.0);
        assert!((mid - 0.5).abs() < 1e-5, "中点应为 0.5: {mid}");
    }

    #[test]
    fn exp_modes_are_monotonic_and_exp2_is_sharper() {
        let exp = SceneFogSettings {
            mode: SceneFogMode::Exp,
            density: 0.05,
            ..SceneFogSettings::default()
        };
        let exp2 = SceneFogSettings {
            mode: SceneFogMode::Exp2,
            ..exp
        };
        let mut prev = 0.0;
        for d in [0.0, 5.0, 10.0, 20.0, 40.0] {
            let f = scene_fog_factor(&exp, d, 0.0);
            assert!(f >= prev, "指数雾应单调: {f} vs {prev}");
            prev = f;
        }
        // 同一 dist 下 exp2 在近处更弱、远处更强（S 曲线）。
        assert!(scene_fog_factor(&exp2, 5.0, 0.0) < scene_fog_factor(&exp, 5.0, 0.0));
        assert!(scene_fog_factor(&exp2, 40.0, 0.0) > scene_fog_factor(&exp, 40.0, 0.0));
    }

    #[test]
    fn height_fog_uses_world_y_and_distance() {
        let s = SceneFogSettings {
            mode: SceneFogMode::Height,
            height: 1.0,
            falloff: 2.0,
            density: 0.05,
            ..SceneFogSettings::default()
        };
        // 雾顶之上无雾；雾顶之下越深越浓；同高度越远越浓。
        assert_eq!(scene_fog_factor(&s, 20.0, 3.0), 0.0);
        let low = scene_fog_factor(&s, 20.0, -1.0);
        let mid = scene_fog_factor(&s, 20.0, 0.0);
        assert!(low > mid, "越低越浓: {low} vs {mid}");
        let near = scene_fog_factor(&s, 4.0, 0.0);
        assert!(mid > near, "越远越浓: {mid} vs {near}");
    }

    #[test]
    fn sanitized_clamps_bad_values() {
        let s = SceneFogSettings {
            far: -5.0,
            density: f32::NAN,
            falloff: -1.0,
            color: [f32::NAN, -1.0, 0.3],
            ..SceneFogSettings::default()
        }
        .sanitized();
        assert!(s.far > s.near);
        assert!(s.density.is_finite() && s.density >= 0.0);
        assert!(s.falloff >= 0.01);
        assert!(s.color.iter().all(|v| v.is_finite() && *v >= 0.0));
    }
}
