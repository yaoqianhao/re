//! 环境介质体积（Phase 1：风 / 水）：场景 JSON 的 `fluids[]`。
//!
//! 与 [`crate::fog_volume::FogVolume`] 同构：Box / Sphere 体积 + 边缘羽化，只是这里
//! 描述的是**介质**（速度 / 密度 / 阻力 / 浮力 / 粘性），供物理刚体受力与脚本查询使用。
//! 空数组 = 没有介质，旧场景零迁移。

use serde::{Deserialize, Serialize};

use crate::fog_volume::FogVolumeShape;

/// 介质类型：风（空气流动）或水（含浮力）。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum FluidKind {
    #[default]
    Wind,
    Water,
}

impl FluidKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wind => "wind",
            Self::Water => "water",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "wind" => Some(Self::Wind),
            "water" => Some(Self::Water),
            _ => None,
        }
    }
}

/// 介质光学参数（Phase 2）：水面着色与水下效果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct FluidOptical {
    /// 水体染色（线性 RGB）。
    pub tint: [f32; 3],
    /// 消光系数（越大越浑浊、远处越暗）。
    pub extinction: f32,
    /// 相机在水下时的整屏雾化强度（0..=1）。
    pub underwater_fog: f32,
    /// 水面折射扰动强度（屏幕 UV 偏移比例）。
    pub refraction: f32,
    /// 水面波高（米）。
    pub wave_height: f32,
    /// 水面波纹频率缩放。
    pub wave_scale: f32,
    /// 浪尖泡沫强度（0..=1）。
    pub foam: f32,
    /// Phase 4：池底焦散强度（0..=1.5，0 = 关闭）。
    pub caustics: f32,
    /// Phase 4：水下体积光柱强度（0..=1.5，0 = 关闭）。
    pub light_shafts: f32,
    /// Phase 4：折射色散强度（0..=0.05，RGB 偏移比例，0 = 单次采样）。
    pub dispersion: f32,
    /// Phase 4：入水水花粒子强度（0..=1.5，0 = 不产生水花粒子）。
    pub spray: f32,
    /// Phase 4：水位线湿边强度（0..=1.5，0 = 关闭）。
    pub shoreline: f32,
}

impl Default for FluidOptical {
    fn default() -> Self {
        Self {
            tint: [0.10, 0.34, 0.52],
            extinction: 0.35,
            underwater_fog: 0.45,
            refraction: 0.025,
            wave_height: 0.08,
            wave_scale: 1.6,
            foam: 0.45,
            caustics: 0.0,
            light_shafts: 0.0,
            dispersion: 0.0,
            spray: 0.0,
            shoreline: 0.0,
        }
    }
}

impl FluidOptical {
    pub fn sanitized(self) -> Self {
        let d = Self::default();
        let finite = |v: f32, fallback: f32| if v.is_finite() { v } else { fallback };
        Self {
            tint: [
                finite(self.tint[0], d.tint[0]).clamp(0.0, 4.0),
                finite(self.tint[1], d.tint[1]).clamp(0.0, 4.0),
                finite(self.tint[2], d.tint[2]).clamp(0.0, 4.0),
            ],
            extinction: finite(self.extinction, d.extinction).clamp(0.0, 20.0),
            underwater_fog: finite(self.underwater_fog, d.underwater_fog).clamp(0.0, 1.0),
            refraction: finite(self.refraction, d.refraction).clamp(0.0, 0.2),
            wave_height: finite(self.wave_height, d.wave_height).clamp(0.0, 2.0),
            wave_scale: finite(self.wave_scale, d.wave_scale).clamp(0.05, 16.0),
            foam: finite(self.foam, d.foam).clamp(0.0, 1.0),
            caustics: finite(self.caustics, d.caustics).clamp(0.0, 1.5),
            light_shafts: finite(self.light_shafts, d.light_shafts).clamp(0.0, 1.5),
            dispersion: finite(self.dispersion, d.dispersion).clamp(0.0, 0.05),
            spray: finite(self.spray, d.spray).clamp(0.0, 1.5),
            shoreline: finite(self.shoreline, d.shoreline).clamp(0.0, 1.5),
        }
    }
}

/// 介质声学参数（Phase 2）：吸收 / 低通 / 声速 / 水下调音。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct FluidAcoustic {
    /// 每米吸收系数（1/m），按路径长度指数衰减。
    pub absorption_per_m: f32,
    /// 介质低通截止频率 Hz；`0` = 不启用。
    pub lowpass_hz: f32,
    /// 介质声速 m/s；`0` = 使用引擎默认空气声速。
    pub speed_of_sound: f32,
    /// 水下调音量（0..=1，额外闷化与衰减）。
    pub muffle: f32,
}

impl Default for FluidAcoustic {
    fn default() -> Self {
        Self {
            absorption_per_m: 0.0,
            lowpass_hz: 0.0,
            speed_of_sound: 0.0,
            muffle: 0.0,
        }
    }
}

impl FluidAcoustic {
    pub fn sanitized(self) -> Self {
        let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
        let lowpass = finite(self.lowpass_hz);
        Self {
            absorption_per_m: finite(self.absorption_per_m).clamp(0.0, 10.0),
            lowpass_hz: if lowpass <= 0.0 {
                0.0
            } else {
                lowpass.clamp(200.0, 20_000.0)
            },
            speed_of_sound: {
                let c = finite(self.speed_of_sound);
                if c <= 1.0 {
                    0.0
                } else {
                    c.clamp(1.0, 10_000.0)
                }
            },
            muffle: finite(self.muffle).clamp(0.0, 1.0),
        }
    }
}

/// 单个介质体积，全部字段带缺省值。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct FluidVolume {
    /// 可选名字（脚本 / 调试标识；不要求唯一）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 所属频道（C20 口径，缺省 `["default"]`，`"*"` 全频道共享）。
    #[serde(
        default = "crate::channel::default_channels",
        skip_serializing_if = "crate::channel::is_default_channels"
    )]
    pub channels: Vec<String>,
    /// 介质类型：`wind` / `water`。
    #[serde(default)]
    pub kind: FluidKind,
    /// 体积形状：`none` / `box` / `sphere`；缺省 `none` 表示不生效。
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
    /// 介质流速（世界空间，米/秒）。
    #[serde(default)]
    pub velocity: [f32; 3],
    /// 介质密度（浮力用，相对值；水可取 1.0，风可取 0.0）。
    #[serde(default = "default_density")]
    pub density: f32,
    /// 阻力系数：`F_drag = drag * area * |v_rel| * v_rel`。
    #[serde(default)]
    pub drag: f32,
    /// 浮力系数：`F_buoy = -gravity * density * buoyancy * volume`。
    #[serde(default)]
    pub buoyancy: f32,
    /// 粘性系数：`F_visc = -viscosity * area * v_body`。
    #[serde(default)]
    pub viscosity: f32,
    /// 光学参数（Phase 2）：水面颜色/波动/折射/水下雾。
    #[serde(default)]
    pub optical: FluidOptical,
    /// 声学参数（Phase 2）：吸收/低通/声速/水下调音。
    #[serde(default)]
    pub acoustic: FluidAcoustic,
    /// 模拟配置（Phase 3）：解析波 / CPU 网格求解。
    #[serde(default)]
    pub simulation: crate::fluid_sim::FluidSimulation,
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
    1.0
}

impl Default for FluidVolume {
    fn default() -> Self {
        Self {
            name: String::new(),
            channels: crate::channel::default_channels(),
            kind: FluidKind::Wind,
            shape: FogVolumeShape::None,
            center: default_center(),
            extents: default_extents(),
            feather: default_feather(),
            velocity: [0.0; 3],
            density: default_density(),
            drag: 0.0,
            buoyancy: 0.0,
            viscosity: 0.0,
            optical: FluidOptical::default(),
            acoustic: FluidAcoustic::default(),
            simulation: crate::fluid_sim::FluidSimulation::default(),
        }
    }
}

impl FluidVolume {
    /// 收敛到合法区间：NaN 回落缺省，负的系数夹到 0，feather ∈ [0,1]，extents 至少 1e-3。
    pub fn sanitized(self) -> Self {
        let finite3 = |v: [f32; 3], d: [f32; 3]| -> [f32; 3] {
            [
                if v[0].is_finite() { v[0] } else { d[0] },
                if v[1].is_finite() { v[1] } else { d[1] },
                if v[2].is_finite() { v[2] } else { d[2] },
            ]
        };
        let nonneg = |v: f32, d: f32| -> f32 {
            if v.is_finite() {
                v.max(0.0)
            } else {
                d
            }
        };
        Self {
            name: self.name.trim().to_string(),
            channels: crate::channel::resolve_node_channels(Some(&self.channels)),
            kind: self.kind,
            shape: self.shape,
            center: finite3(self.center, default_center()),
            extents: finite3(self.extents, default_extents()).map(|v| v.abs().max(1.0e-3)),
            feather: if self.feather.is_finite() {
                self.feather.clamp(0.0, 1.0)
            } else {
                default_feather()
            },
            velocity: finite3(self.velocity, [0.0; 3]),
            density: nonneg(self.density, default_density()),
            drag: nonneg(self.drag, 0.0),
            buoyancy: nonneg(self.buoyancy, 0.0),
            viscosity: nonneg(self.viscosity, 0.0),
            optical: self.optical.sanitized(),
            acoustic: self.acoustic.sanitized(),
            simulation: self.simulation.sanitized(),
        }
    }

    /// 关闭态：形状 `none`（不生效）。
    pub fn is_neutral(&self) -> bool {
        self.shape == FogVolumeShape::None
    }

    /// 是否走 CPU 网格求解器（Phase 3）：仅 Box 水体 + `simulation.mode = grid`。
    pub fn uses_grid_solver(&self) -> bool {
        self.kind == FluidKind::Water
            && self.shape == FogVolumeShape::Box
            && !self.is_neutral()
            && self.simulation.is_grid()
    }
}

/// 介质采样结果（多个体积重叠时按权重平均）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FluidSample {
    /// 总权重（0..=1，边缘羽化与重叠体积共同决定）。
    pub weight: f32,
    /// 有效流速（世界空间）。
    pub velocity: [f32; 3],
    /// 有效密度。
    pub density: f32,
    /// 有效阻力系数。
    pub drag: f32,
    /// 有效浮力系数。
    pub buoyancy: f32,
    /// 有效粘性系数。
    pub viscosity: f32,
    /// 权重最大的体积类型。
    pub kind: FluidKind,
}

/// 介质体积权重：体积外 0，体积内从 1 经边缘羽化平滑降到 0。
pub fn fluid_volume_factor(volume: &FluidVolume, world_position: [f32; 3]) -> f32 {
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
    (1.0 - smoothstep(inner, 1.0, edge)).clamp(0.0, 1.0)
}

/// 在给定世界坐标采样介质；不在任何体积内返回 `None`。
pub fn sample_fluid(volumes: &[FluidVolume], world_position: [f32; 3]) -> Option<FluidSample> {
    let mut total = 0.0_f32;
    let mut velocity = [0.0_f32; 3];
    let mut density = 0.0_f32;
    let mut drag = 0.0_f32;
    let mut buoyancy = 0.0_f32;
    let mut viscosity = 0.0_f32;
    let mut kind = FluidKind::Wind;
    let mut best_weight = 0.0_f32;
    for v in volumes {
        let w = fluid_volume_factor(v, world_position);
        if w <= 1.0e-6 {
            continue;
        }
        total += w;
        for i in 0..3 {
            velocity[i] += v.velocity[i] * w;
        }
        density += v.density * w;
        drag += v.drag * w;
        buoyancy += v.buoyancy * w;
        viscosity += v.viscosity * w;
        if w > best_weight {
            best_weight = w;
            kind = v.kind;
        }
    }
    if total <= 1.0e-6 {
        return None;
    }
    Some(FluidSample {
        weight: total.min(1.0),
        velocity: velocity.map(|c| c / total),
        density: density / total,
        drag: drag / total,
        buoyancy: buoyancy / total,
        viscosity: viscosity / total,
        kind,
    })
}

/// 介质声学采样结果（Phase 2；多体积按权重平均）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FluidAcousticSample {
    pub weight: f32,
    pub absorption_per_m: f32,
    pub lowpass_hz: f32,
    pub speed_of_sound: f32,
    pub muffle: f32,
    pub kind: FluidKind,
}

/// 介质光学采样结果（Phase 2；多体积按权重平均）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FluidOpticalSample {
    pub weight: f32,
    pub tint: [f32; 3],
    pub extinction: f32,
    pub underwater_fog: f32,
    pub refraction: f32,
    pub wave_height: f32,
    pub wave_scale: f32,
    pub foam: f32,
    /// Phase 4：焦散强度（0..=1.5）。
    pub caustics: f32,
    /// Phase 4：水下体积光柱强度（0..=1.5）。
    pub light_shafts: f32,
    /// Phase 4：色散强度（0..=0.05）。
    pub dispersion: f32,
    /// Phase 4：水花粒子强度（0..=1.5）。
    pub spray: f32,
    /// Phase 4：水位线湿边强度（0..=1.5）。
    pub shoreline: f32,
    pub kind: FluidKind,
}

/// 在给定世界坐标采样介质声学参数；不在任何体积内返回 `None`。
pub fn sample_fluid_acoustic(
    volumes: &[FluidVolume],
    world_position: [f32; 3],
) -> Option<FluidAcousticSample> {
    let mut total = 0.0_f32;
    let mut absorption_per_m = 0.0_f32;
    let mut lowpass_sum = 0.0_f32;
    let mut lowpass_weight = 0.0_f32;
    let mut speed_sum = 0.0_f32;
    let mut speed_weight = 0.0_f32;
    let mut muffle = 0.0_f32;
    let mut kind = FluidKind::Wind;
    let mut best_weight = 0.0_f32;
    for v in volumes {
        let w = fluid_volume_factor(v, world_position);
        if w <= 1.0e-6 {
            continue;
        }
        total += w;
        absorption_per_m += v.acoustic.absorption_per_m * w;
        muffle += v.acoustic.muffle * w;
        if v.acoustic.lowpass_hz > 0.0 {
            lowpass_sum += v.acoustic.lowpass_hz * w;
            lowpass_weight += w;
        }
        if v.acoustic.speed_of_sound > 1.0 {
            speed_sum += v.acoustic.speed_of_sound * w;
            speed_weight += w;
        }
        if w > best_weight {
            best_weight = w;
            kind = v.kind;
        }
    }
    if total <= 1.0e-6 {
        return None;
    }
    Some(FluidAcousticSample {
        weight: total.min(1.0),
        absorption_per_m: absorption_per_m / total,
        lowpass_hz: if lowpass_weight > 1.0e-6 {
            lowpass_sum / lowpass_weight
        } else {
            0.0
        },
        speed_of_sound: if speed_weight > 1.0e-6 {
            speed_sum / speed_weight
        } else {
            0.0
        },
        muffle: muffle / total,
        kind,
    })
}

/// 在给定世界坐标采样介质光学参数；不在任何体积内返回 `None`。
pub fn sample_fluid_optical(
    volumes: &[FluidVolume],
    world_position: [f32; 3],
) -> Option<FluidOpticalSample> {
    let mut total = 0.0_f32;
    let mut tint = [0.0_f32; 3];
    let mut extinction = 0.0_f32;
    let mut underwater_fog = 0.0_f32;
    let mut refraction = 0.0_f32;
    let mut wave_height = 0.0_f32;
    let mut wave_scale = 0.0_f32;
    let mut foam = 0.0_f32;
    let mut caustics = 0.0_f32;
    let mut light_shafts = 0.0_f32;
    let mut dispersion = 0.0_f32;
    let mut spray = 0.0_f32;
    let mut shoreline = 0.0_f32;
    let mut kind = FluidKind::Wind;
    let mut best_weight = 0.0_f32;
    for v in volumes {
        let w = fluid_volume_factor(v, world_position);
        if w <= 1.0e-6 {
            continue;
        }
        total += w;
        for i in 0..3 {
            tint[i] += v.optical.tint[i] * w;
        }
        extinction += v.optical.extinction * w;
        underwater_fog += v.optical.underwater_fog * w;
        refraction += v.optical.refraction * w;
        wave_height += v.optical.wave_height * w;
        wave_scale += v.optical.wave_scale * w;
        foam += v.optical.foam * w;
        caustics += v.optical.caustics * w;
        light_shafts += v.optical.light_shafts * w;
        dispersion += v.optical.dispersion * w;
        spray += v.optical.spray * w;
        shoreline += v.optical.shoreline * w;
        if w > best_weight {
            best_weight = w;
            kind = v.kind;
        }
    }
    if total <= 1.0e-6 {
        return None;
    }
    Some(FluidOpticalSample {
        weight: total.min(1.0),
        tint: tint.map(|c| c / total),
        extinction: extinction / total,
        underwater_fog: underwater_fog / total,
        refraction: refraction / total,
        wave_height: wave_height / total,
        wave_scale: wave_scale / total,
        foam: foam / total,
        caustics: caustics / total,
        light_shafts: light_shafts / total,
        dispersion: dispersion / total,
        spray: spray / total,
        shoreline: shoreline / total,
        kind,
    })
}

/// 介质体积在当前活动频道下是否可见（与节点 / 灯光同一套 C20 规则）。
pub fn fluid_volume_visible(
    volume: &FluidVolume,
    active_channels: crate::channel::ChannelMask,
    registry: &crate::channel::ChannelRegistry,
) -> bool {
    crate::channel::channels_visible(&volume.channels, active_channels, registry)
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1.0e-5)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wind_box() -> FluidVolume {
        FluidVolume {
            name: "wind".into(),
            kind: FluidKind::Wind,
            shape: FogVolumeShape::Box,
            center: [0.0, 1.0, 0.0],
            extents: [2.0, 1.0, 1.0],
            feather: 0.25,
            velocity: [4.0, 0.0, 0.0],
            density: 0.0,
            drag: 1.0,
            buoyancy: 0.0,
            viscosity: 0.0,
            ..FluidVolume::default()
        }
    }

    #[test]
    fn default_volume_is_neutral() {
        let v = FluidVolume::default();
        assert!(v.is_neutral());
        assert_eq!(fluid_volume_factor(&v, [0.0; 3]), 0.0);
        assert!(sample_fluid(&[v], [0.0; 3]).is_none());
    }

    #[test]
    fn box_volume_samples_velocity_and_fades() {
        let v = wind_box();
        let s = sample_fluid(std::slice::from_ref(&v), [0.0, 1.0, 0.0]).expect("inside");
        assert!((s.weight - 1.0).abs() < 1e-5);
        assert!((s.velocity[0] - 4.0).abs() < 1e-5);
        assert_eq!(s.kind, FluidKind::Wind);
        assert!(fluid_volume_factor(&v, [2.0, 1.0, 0.0]) < 1.0);
        assert_eq!(fluid_volume_factor(&v, [3.0, 1.0, 0.0]), 0.0);
        assert!(sample_fluid(&[v], [3.0, 1.0, 0.0]).is_none());
    }

    #[test]
    fn overlapping_volumes_blend_by_weight() {
        let a = wind_box();
        let mut b = wind_box();
        b.name = "water".into();
        b.kind = FluidKind::Water;
        b.velocity = [0.0, 2.0, 0.0];
        b.buoyancy = 1.5;
        let s = sample_fluid(&[a, b], [0.0, 1.0, 0.0]).unwrap();
        assert!((s.velocity[0] - 2.0).abs() < 1e-4);
        assert!((s.velocity[1] - 1.0).abs() < 1e-4);
        assert!((s.buoyancy - 0.75).abs() < 1e-4);
    }

    #[test]
    fn sanitize_clamps_and_fixes_nan() {
        let v = FluidVolume {
            shape: FogVolumeShape::Sphere,
            center: [f32::NAN, 1.0, 2.0],
            extents: [0.0, -1.0, 0.5],
            feather: 2.0,
            velocity: [f32::INFINITY, 1.0, -2.0],
            density: -1.0,
            drag: -3.0,
            buoyancy: f32::NAN,
            viscosity: 0.5,
            ..FluidVolume::default()
        }
        .sanitized();
        assert_eq!(v.center, [0.0, 1.0, 2.0]);
        assert_eq!(v.extents, [1.0e-3, 1.0, 0.5]);
        assert_eq!(v.feather, 1.0);
        assert_eq!(v.velocity, [0.0, 1.0, -2.0]);
        assert_eq!(v.density, 0.0);
        assert_eq!(v.drag, 0.0);
        assert_eq!(v.buoyancy, 0.0);
        assert_eq!(v.viscosity, 0.5);
    }

    #[test]
    fn serde_round_trip_uses_lowercase_kind() {
        let v = wind_box();
        let json = serde_json::to_string(&v).unwrap();
        assert!(json.contains("\"kind\":\"wind\""));
        assert!(json.contains("\"shape\":\"box\""));
        let back: FluidVolume = serde_json::from_str(&json).unwrap();
        assert_eq!(back, v);
    }

    #[test]
    fn optical_and_acoustic_sanitize_clamps() {
        let o = FluidOptical {
            tint: [f32::NAN, -1.0, 9.0],
            extinction: -2.0,
            underwater_fog: 2.0,
            refraction: 1.0,
            wave_height: -1.0,
            wave_scale: 0.0,
            foam: 3.0,
            caustics: 9.0,
            light_shafts: -1.0,
            dispersion: 1.0,
            spray: f32::NAN,
            shoreline: 2.0,
        }
        .sanitized();
        assert_eq!(o.tint, [0.10, 0.0, 4.0]);
        assert_eq!(o.extinction, 0.0);
        assert_eq!(o.underwater_fog, 1.0);
        assert_eq!(o.refraction, 0.2);
        assert_eq!(o.wave_height, 0.0);
        assert_eq!(o.wave_scale, 0.05);
        assert_eq!(o.foam, 1.0);
        assert_eq!(o.caustics, 1.5);
        assert_eq!(o.light_shafts, 0.0);
        assert_eq!(o.dispersion, 0.05);
        assert_eq!(o.spray, 0.0);
        assert_eq!(o.shoreline, 1.5);

        let a = FluidAcoustic {
            absorption_per_m: f32::NAN,
            lowpass_hz: -5.0,
            speed_of_sound: 0.5,
            muffle: 2.0,
        }
        .sanitized();
        assert_eq!(
            a,
            FluidAcoustic {
                absorption_per_m: 0.0,
                lowpass_hz: 0.0,
                speed_of_sound: 0.0,
                muffle: 1.0,
            }
        );
        let b = FluidAcoustic {
            absorption_per_m: 99.0,
            lowpass_hz: 50.0,
            speed_of_sound: 20_000.0,
            muffle: -1.0,
        }
        .sanitized();
        assert_eq!(b.absorption_per_m, 10.0);
        assert_eq!(b.lowpass_hz, 200.0);
        assert_eq!(b.speed_of_sound, 10_000.0);
        assert_eq!(b.muffle, 0.0);
    }

    #[test]
    fn optical_and_acoustic_sample_inside_volume() {
        let mut water = wind_box();
        water.kind = FluidKind::Water;
        water.optical = FluidOptical {
            tint: [0.2, 0.4, 0.6],
            extinction: 0.5,
            underwater_fog: 0.4,
            refraction: 0.03,
            wave_height: 0.1,
            wave_scale: 2.0,
            foam: 0.6,
            caustics: 0.8,
            light_shafts: 0.6,
            dispersion: 0.02,
            spray: 1.0,
            shoreline: 0.7,
        };
        water.acoustic = FluidAcoustic {
            absorption_per_m: 0.5,
            lowpass_hz: 800.0,
            speed_of_sound: 1480.0,
            muffle: 0.7,
        };
        let volumes = [water];
        let o = sample_fluid_optical(&volumes, [0.0, 1.0, 0.0]).expect("inside");
        assert_eq!(o.kind, FluidKind::Water);
        assert!((o.tint[1] - 0.4).abs() < 1e-5);
        assert!((o.extinction - 0.5).abs() < 1e-5);
        assert!((o.wave_scale - 2.0).abs() < 1e-5);
        assert!((o.caustics - 0.8).abs() < 1e-5);
        assert!((o.light_shafts - 0.6).abs() < 1e-5);
        assert!((o.dispersion - 0.02).abs() < 1e-5);
        assert!((o.spray - 1.0).abs() < 1e-5);
        assert!((o.shoreline - 0.7).abs() < 1e-5);
        assert!(sample_fluid_optical(&volumes, [10.0, 1.0, 0.0]).is_none());

        let a = sample_fluid_acoustic(&volumes, [0.0, 1.0, 0.0]).expect("inside");
        assert_eq!(a.kind, FluidKind::Water);
        assert!((a.absorption_per_m - 0.5).abs() < 1e-5);
        assert!((a.lowpass_hz - 800.0).abs() < 1e-5);
        assert!((a.speed_of_sound - 1480.0).abs() < 1e-5);
        assert!((a.muffle - 0.7).abs() < 1e-5);
        assert!(sample_fluid_acoustic(&volumes, [10.0, 1.0, 0.0]).is_none());
    }

    #[test]
    fn channels_follow_c20_and_register_into_scene() {
        let mut water = wind_box();
        water.channels = vec!["default".into(), "zone_b".into()];
        let mut scene = crate::Scene::new();
        scene.fluids.push(water.clone());
        let scene_registry = crate::ChannelRegistry::from_scene(&scene);
        assert!(scene_registry.contains("zone_b"));
        let registry = crate::ChannelRegistry::from_names(["zone_a", "zone_b"]).unwrap();
        let default_mask = crate::ChannelMask::DEFAULT;
        assert!(fluid_volume_visible(&water, default_mask, &registry));
        let zone_a = registry.mask_of("zone_a");
        assert!(!fluid_volume_visible(&water, zone_a, &registry));
        let zone_b = registry.mask_of("zone_b");
        assert!(fluid_volume_visible(&water, zone_b, &registry));
        assert!(fluid_volume_visible(&water, default_mask, &scene_registry));
        // "*" 全频道共享
        water.channels = vec!["*".into()];
        assert!(fluid_volume_visible(&water, zone_a, &registry));
        // 缺省 ["default"]
        let plain = FluidVolume::default();
        assert_eq!(plain.channels, vec!["default".to_string()]);
    }
}
