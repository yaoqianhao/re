//! B6 L3 雾体积：场景级局部雾（Box / Sphere），进入体积才生效。
//!
//! 场景 JSON 里的 `fog_volumes[]`；空数组 = 没有体积，画面与旧场景逐像素一致。
//! 纯函数 [`fog_volume_factor`] 与 `r3e-render/shader.wgsl::fog_volume_factor`
//! 以及 `r3e-render/gpu_particle.wgsl::fog_volume_factor` 逐字对应：
//! 归一化径向距离 `edge` 从中心 0 到边界 1，边缘 `feather` 比例内平滑淡出。

use serde::{Deserialize, Serialize};

/// 单帧最多同时生效的雾体积数（shader uniform 定长数组）。
pub const MAX_FOG_VOLUMES: usize = 4;

/// 雾体积形状。JSON 用小写名，缺省 `none`。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum FogVolumeShape {
    /// 不生效（缺省）。
    #[default]
    None,
    /// 轴对齐盒体，`extents` 为三轴半尺寸。
    Box,
    /// 球体，`extents.x` 为半径。
    Sphere,
}

impl FogVolumeShape {
    pub fn as_index(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Box => 1,
            Self::Sphere => 2,
        }
    }
    pub fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Box,
            2 => Self::Sphere,
            _ => Self::None,
        }
    }
}

/// 单个雾体积，全部字段带缺省值。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FogVolume {
    #[serde(default)]
    pub shape: FogVolumeShape,
    /// 世界空间中心。
    #[serde(default = "default_center")]
    pub center: [f32; 3],
    /// Box = 三轴半尺寸；Sphere = x 分量半径。
    #[serde(default = "default_extents")]
    pub extents: [f32; 3],
    /// 边缘羽化比例（相对半尺寸/半径，0..=1）。
    #[serde(default = "default_feather")]
    pub feather: f32,
    /// 体积内最大雾权重（0..=1，0=关闭）。
    #[serde(default = "default_density")]
    pub density: f32,
    /// 体积散射色（线性 RGB）。
    #[serde(default = "default_color")]
    pub color: [f32; 3],
}

fn default_center() -> [f32; 3] {
    [0.0; 3]
}
fn default_extents() -> [f32; 3] {
    [1.0; 3]
}
fn default_feather() -> f32 {
    0.25
}
fn default_density() -> f32 {
    0.0
}
fn default_color() -> [f32; 3] {
    [0.6, 0.65, 0.72]
}

impl Default for FogVolume {
    fn default() -> Self {
        Self {
            shape: FogVolumeShape::None,
            center: default_center(),
            extents: default_extents(),
            feather: default_feather(),
            density: default_density(),
            color: default_color(),
        }
    }
}

impl FogVolume {
    /// 收敛到合法区间：NaN 回落缺省，负值夹到 0，feather/density ∈ [0,1]，
    /// extents 至少 1e-3。`shape=None` 或 `density=0` 保持原样（渲染层早退）。
    pub fn sanitized(self) -> Self {
        let finite3 = |v: [f32; 3], d: [f32; 3]| -> [f32; 3] {
            [
                if v[0].is_finite() { v[0] } else { d[0] },
                if v[1].is_finite() { v[1] } else { d[1] },
                if v[2].is_finite() { v[2] } else { d[2] },
            ]
        };
        let center = finite3(self.center, default_center());
        let extents = finite3(self.extents, default_extents()).map(|v| v.abs().max(1.0e-3));
        let color = finite3(self.color, default_color()).map(|v| v.max(0.0));
        Self {
            shape: self.shape,
            center,
            extents,
            feather: if self.feather.is_finite() {
                self.feather.clamp(0.0, 1.0)
            } else {
                default_feather()
            },
            density: if self.density.is_finite() {
                self.density.clamp(0.0, 1.0)
            } else {
                default_density()
            },
            color,
        }
    }

    /// 关闭态：形状 `none` 或密度为 0，渲染层应跳过。
    pub fn is_neutral(&self) -> bool {
        self.shape == FogVolumeShape::None || self.density <= 0.0
    }
}

/// 雾体积权重纯函数：体积外 0，体积内从 `density` 经边缘羽化平滑降到 0。
/// `world_position` = 世界空间采样点（片元或粒子中心）。
/// 与两端 WGSL 同源；旧资产零迁移（空体积表 / density=0 → 0）。
pub fn fog_volume_factor(volume: &FogVolume, world_position: [f32; 3]) -> f32 {
    if volume.is_neutral() {
        return 0.0;
    }
    let feather = volume.feather.clamp(0.0, 1.0);
    let edge = match volume.shape {
        FogVolumeShape::Box => {
            let mut m = 0.0_f32;
            for axis in 0..3 {
                let half = volume.extents[axis].abs().max(1.0e-4);
                m = m.max((world_position[axis] - volume.center[axis]).abs() / half);
            }
            m
        }
        FogVolumeShape::Sphere => {
            let radius = volume.extents[0].abs().max(1.0e-4);
            let dx = world_position[0] - volume.center[0];
            let dy = world_position[1] - volume.center[1];
            let dz = world_position[2] - volume.center[2];
            dx.hypot(dy).hypot(dz) / radius
        }
        FogVolumeShape::None => return 0.0,
    };
    let inner = (1.0 - feather).max(0.0);
    let fade = 1.0 - smoothstep(inner, 1.0, edge);
    (volume.density.clamp(0.0, 1.0) * fade).clamp(0.0, 1.0)
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1.0e-5)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_indices_and_serde_round_trip() {
        for s in [
            FogVolumeShape::None,
            FogVolumeShape::Box,
            FogVolumeShape::Sphere,
        ] {
            assert_eq!(FogVolumeShape::from_index(s.as_index()), s);
        }
        assert_eq!(
            serde_json::to_string(&FogVolumeShape::Box).unwrap(),
            "\"box\""
        );
        assert_eq!(
            serde_json::from_str::<FogVolumeShape>("\"sphere\"").unwrap(),
            FogVolumeShape::Sphere
        );
    }

    #[test]
    fn default_volume_is_neutral() {
        let v = FogVolume::default();
        assert!(v.is_neutral());
        assert_eq!(fog_volume_factor(&v, [0.0, 0.0, 0.0]), 0.0);
    }

    #[test]
    fn box_volume_fades_at_edges() {
        let v = FogVolume {
            shape: FogVolumeShape::Box,
            center: [0.0, 1.0, 0.0],
            extents: [2.0, 1.0, 1.0],
            feather: 0.25,
            density: 0.8,
            ..FogVolume::default()
        };
        assert!((fog_volume_factor(&v, [0.0, 1.0, 0.0]) - 0.8).abs() < 1e-5);
        assert_eq!(fog_volume_factor(&v, [3.0, 1.0, 0.0]), 0.0);
        let edge = fog_volume_factor(&v, [1.9, 1.0, 0.0]);
        assert!(edge > 0.0 && edge < 0.8);
        assert_eq!(fog_volume_factor(&v, [0.0, 2.5, 0.0]), 0.0);
    }

    #[test]
    fn sphere_volume_uses_radius() {
        let v = FogVolume {
            shape: FogVolumeShape::Sphere,
            center: [1.0, 2.0, 3.0],
            extents: [2.0, 0.0, 0.0],
            feather: 0.2,
            density: 1.0,
            ..FogVolume::default()
        };
        assert_eq!(fog_volume_factor(&v, [1.0, 2.0, 3.0]), 1.0);
        assert_eq!(fog_volume_factor(&v, [5.0, 2.0, 3.0]), 0.0);
        assert!(fog_volume_factor(&v, [2.9, 2.0, 3.0]) > 0.0);
    }

    #[test]
    fn sanitized_clamps_bad_values() {
        let v = FogVolume {
            center: [f32::NAN, -1.0, 2.0],
            extents: [-2.0, f32::NAN, 0.0],
            feather: 3.0,
            density: -1.0,
            color: [f32::NAN, -0.5, 0.3],
            shape: FogVolumeShape::Box,
        }
        .sanitized();
        assert!(v.center.iter().all(|x| x.is_finite()));
        assert!(v.extents.iter().all(|x| *x >= 1.0e-3));
        assert!(v.color.iter().all(|x| x.is_finite() && *x >= 0.0));
        assert_eq!(v.feather, 1.0);
        assert_eq!(v.density, 0.0);
    }
}
