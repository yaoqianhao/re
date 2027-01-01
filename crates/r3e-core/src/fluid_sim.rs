//! 介质模拟配置（Phase 3）：解析波（analytic）或 CPU 网格求解（grid）。
//!
//! 缺省 `analytic` 与 Phase 2 行为逐位一致（旧场景零迁移）；只有显式声明
//! `simulation.mode = "grid"` 的水体才进入 `r3e-physics` 的浅水网格求解器。

use serde::{Deserialize, Serialize};

/// 模拟模式：`analytic` = 程序正弦波（默认）；`grid` = CPU 浅水网格求解。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum FluidSimMode {
    #[default]
    Analytic,
    Grid,
}

impl FluidSimMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Analytic => "analytic",
            Self::Grid => "grid",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "analytic" => Some(Self::Analytic),
            "grid" => Some(Self::Grid),
            _ => None,
        }
    }
}

/// 单个介质体积的模拟配置（Phase 3）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct FluidSimulation {
    /// 模拟模式：`analytic`（默认）/ `grid`（网格求解，仅 Box 水体生效）。
    #[serde(default)]
    pub mode: FluidSimMode,
    /// 网格每边格数（8..=128，默认 32）。
    #[serde(default = "default_resolution")]
    pub resolution: u32,
    /// 速度阻尼（0..=0.5，默认 0.04；越大波纹越快平息）。
    #[serde(default = "default_damping")]
    pub damping: f32,
    /// 浅水波动重力加速度（0..=50，默认 9.81 m/s²）。
    #[serde(default = "default_gravity")]
    pub gravity: f32,
    /// 风应力系数（0..=8，默认 0 = 不耦合）：网格水体表层流速向风洞体积速度松弛的速率（1/s）。
    /// 大于 0 时，求解器逐格在自由水面处采样 `kind = wind` 体积，把水面流速吹向下风方向。
    #[serde(default)]
    pub wind_stress: f32,
}

fn default_resolution() -> u32 {
    32
}
fn default_damping() -> f32 {
    0.04
}
fn default_gravity() -> f32 {
    9.81
}

impl Default for FluidSimulation {
    fn default() -> Self {
        Self {
            mode: FluidSimMode::Analytic,
            resolution: default_resolution(),
            damping: default_damping(),
            gravity: default_gravity(),
            wind_stress: 0.0,
        }
    }
}

impl FluidSimulation {
    /// 收敛到合法区间：分辨率夹到 `8..=128`，阻尼 `0..=0.5`，重力 `0..=50`，非有限值回落缺省。
    pub fn sanitized(self) -> Self {
        let d = Self::default();
        Self {
            mode: self.mode,
            resolution: self.resolution.clamp(8, 128),
            damping: if self.damping.is_finite() {
                self.damping.clamp(0.0, 0.5)
            } else {
                d.damping
            },
            gravity: if self.gravity.is_finite() {
                self.gravity.clamp(0.0, 50.0)
            } else {
                d.gravity
            },
            wind_stress: if self.wind_stress.is_finite() {
                self.wind_stress.clamp(0.0, 8.0)
            } else {
                0.0
            },
        }
    }

    /// 是否为网格求解模式。
    pub fn is_grid(&self) -> bool {
        self.mode == FluidSimMode::Grid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_analytic_zero_migration() {
        let s = FluidSimulation::default();
        assert_eq!(s.mode, FluidSimMode::Analytic);
        assert!(!s.is_grid());
        assert_eq!(s.resolution, 32);
        assert!((s.damping - 0.04).abs() < 1e-6);
        assert!((s.gravity - 9.81).abs() < 1e-5);
        assert_eq!(s.wind_stress, 0.0);
    }

    #[test]
    fn sanitize_clamps_and_fixes_nan() {
        let s = FluidSimulation {
            mode: FluidSimMode::Grid,
            resolution: 999,
            damping: f32::NAN,
            gravity: -5.0,
            wind_stress: 99.0,
        }
        .sanitized();
        assert_eq!(s.mode, FluidSimMode::Grid);
        assert_eq!(s.resolution, 128);
        assert!((s.damping - 0.04).abs() < 1e-6);
        assert_eq!(s.gravity, 0.0);
        assert_eq!(s.wind_stress, 8.0);
        let low = FluidSimulation {
            mode: FluidSimMode::Analytic,
            resolution: 1,
            damping: 4.0,
            gravity: f32::INFINITY,
            wind_stress: f32::NAN,
        }
        .sanitized();
        assert_eq!(low.resolution, 8);
        assert_eq!(low.damping, 0.5);
        assert!((low.gravity - 9.81).abs() < 1e-5);
        assert_eq!(low.wind_stress, 0.0);
    }

    #[test]
    fn serde_uses_lowercase_mode() {
        let s = FluidSimulation {
            mode: FluidSimMode::Grid,
            resolution: 48,
            damping: 0.1,
            gravity: 9.0,
            wind_stress: 2.0,
        };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"mode\":\"grid\""), "{json}");
        assert!(json.contains("\"resolution\":48"), "{json}");
        let back: FluidSimulation = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
        assert_eq!(FluidSimMode::parse("GRID"), Some(FluidSimMode::Grid));
        assert_eq!(
            FluidSimMode::parse("analytic"),
            Some(FluidSimMode::Analytic)
        );
        assert_eq!(FluidSimMode::parse("nope"), None);
    }
}
