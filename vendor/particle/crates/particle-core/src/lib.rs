use glam::{Vec3, Vec4};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

mod beam;
pub use beam::{validate_beam_groups, BeamEndpoint, BeamGroup, BeamMode};
mod burst_layout;
pub use burst_layout::{BurstLayout, BurstLayoutKind, BurstLayoutPoint};
mod distortion;
pub use distortion::{validate_distortion_layers, DistortionLayer, DistortionSource};
mod fog;
pub use fog::{
    default_distance_fade, default_fog_aspect, default_fog_axis, default_fog_bottom,
    default_fog_cone_angle, default_fog_density, default_fog_exponent, default_fog_feather,
    default_fog_gobo_scale, default_fog_gobo_scroll, default_fog_gobo_strength,
    default_fog_inner_radius, default_fog_light_ambient, default_fog_light_color,
    default_fog_light_dir, default_fog_light_strength, default_fog_noise_scale,
    default_fog_noise_strength, default_fog_overlap_suppression, default_fog_pulse_amplitude,
    default_fog_pulse_frequency, default_fog_pulse_speed, default_fog_shadow_strength,
    default_fog_top, fog_density_alpha, fog_gobo_pattern, fog_gobo_rgb, fog_lighting_rgb,
    fog_noise_alpha, fog_pulse_brightness, fog_shadow_alpha, fog_shape_alpha,
    fog_shape_alpha_animated, fog_shape_alpha_world, fog_volume_factor, height_band_at,
    is_default_distance_fade, is_default_fog_aspect, is_default_fog_axis, is_default_fog_bottom,
    is_default_fog_cone_angle, is_default_fog_density, is_default_fog_exponent,
    is_default_fog_feather, is_default_fog_gobo_scale, is_default_fog_gobo_scroll,
    is_default_fog_gobo_strength, is_default_fog_inner_radius, is_default_fog_light_ambient,
    is_default_fog_light_color, is_default_fog_light_dir, is_default_fog_light_strength,
    is_default_fog_noise_scale, is_default_fog_noise_strength, is_default_fog_overlap_suppression,
    is_default_fog_pulse_amplitude, is_default_fog_pulse_frequency, is_default_fog_pulse_speed,
    is_default_fog_shadow_strength, is_default_fog_top, FogMode, FogShapeParams, FogVolumeParams,
    FogVolumeShape,
};
mod mesh_reconstruction;
pub use mesh_reconstruction::{
    MeshReconstruction, ReconstructionScatter, MAX_RECONSTRUCTION_PARTICLES,
};
mod spline;
pub use spline::{
    SplineConstraint, SplineInterpolation, SplineMotion, SplinePoint, MAX_SPLINE_POINTS,
};
mod weapon_trail;
pub use weapon_trail::{TrailAxis, TrailKeyframe, TrailMotion, TrailPreview, WeaponTrail};
mod particle_trail;
pub use particle_trail::{
    ParticleTrailAsset, RibbonPoint, TrailEmitPoint, TrailSample, TrailWorld,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum EmitterTrack {
    Gpu,
    Cpu,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ModuleStage {
    SystemSpawn,
    SystemUpdate,
    EmitterSpawn,
    EmitterUpdate,
    ParticleSpawn,
    ParticleUpdate,
    Render,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UserParameter {
    pub default: f32,
    pub range: [f32; 2],
}

impl Default for UserParameter {
    fn default() -> Self {
        Self {
            default: 1.0,
            range: [0.0, 3.0],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModuleAsset {
    pub id: String,
    pub enabled: bool,
    pub stage: ModuleStage,
    pub parameters: BTreeMap<String, f32>,
    #[serde(default)]
    pub curve: Option<String>,
    #[serde(default)]
    pub color_gradient: Option<String>,
    #[serde(default)]
    pub curve_is_absolute: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force_region: Option<ForceRegion>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ForceRegionKind {
    #[default]
    Global,
    Sphere,
    Box,
    Mesh,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ForceRegion {
    pub kind: ForceRegionKind,
    pub position: [f32; 3],
    pub radius: f32,
    pub half_extents: [f32; 3],
    pub rotation_degrees: [f32; 3],
    pub scale: [f32; 3],
    pub mesh_path: Option<String>,
}

impl Default for ForceRegion {
    fn default() -> Self {
        Self {
            kind: ForceRegionKind::Global,
            position: [0.0; 3],
            radius: 1.0,
            half_extents: [1.0; 3],
            rotation_degrees: [0.0; 3],
            scale: [1.0; 3],
            mesh_path: None,
        }
    }
}

impl ForceRegion {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.kind == ForceRegionKind::Global {
            return Ok(());
        }
        if self.position.iter().any(|value| !value.is_finite()) {
            return Err("position must be finite");
        }
        match self.kind {
            ForceRegionKind::Global => {}
            ForceRegionKind::Sphere if !self.radius.is_finite() || self.radius <= 0.0 => {
                return Err("sphere radius must be positive and finite");
            }
            ForceRegionKind::Box
                if self
                    .half_extents
                    .iter()
                    .any(|value| !value.is_finite() || *value <= 0.0) =>
            {
                return Err("box half extents must be positive and finite");
            }
            ForceRegionKind::Mesh => {
                if self.mesh_path.as_deref().is_none_or(str::is_empty) {
                    return Err("mesh region requires an OBJ path");
                }
                if self.rotation_degrees.iter().any(|value| !value.is_finite())
                    || self
                        .scale
                        .iter()
                        .any(|value| !value.is_finite() || value.abs() < 0.00001)
                {
                    return Err("mesh rotation and scale must be finite and scale must be nonzero");
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CurvePoint {
    pub time: f32,
    pub value: f32,
}

impl CurvePoint {
    pub fn new(time: f32, value: f32) -> Self {
        Self { time, value }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CurveAsset {
    pub points: Vec<CurvePoint>,
}

impl CurveAsset {
    pub fn evaluate(&self, time: f32) -> f32 {
        if self.points.is_empty() {
            return 0.0;
        }
        if self.points.len() == 1 {
            return self.points[0].value;
        }

        let time = time.clamp(0.0, 1.0);
        let mut left = &self.points[0];
        if time <= left.time {
            return left.value;
        }
        for right in &self.points[1..] {
            if time <= right.time {
                let span = (right.time - left.time).max(f32::EPSILON);
                let t = ((time - left.time) / span).clamp(0.0, 1.0);
                return left.value + (right.value - left.value) * t;
            }
            left = right;
        }
        self.points.last().map(|point| point.value).unwrap_or(0.0)
    }
}

impl Default for CurveAsset {
    fn default() -> Self {
        Self {
            points: vec![CurvePoint::new(0.0, 1.0), CurvePoint::new(1.0, 0.0)],
        }
    }
}

impl CurveAsset {
    /// 序列化省略辅助：点集与默认形状一致（两端点 1→0）时视为默认。
    pub fn is_default_shape(&self) -> bool {
        self.points.len() == 2
            && self.points[0].time == 0.0
            && self.points[0].value == 1.0
            && self.points[1].time == 1.0
            && self.points[1].value == 0.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ColorGradientPoint {
    pub time: f32,
    pub color: [f32; 4],
}

impl ColorGradientPoint {
    pub fn new(time: f32, color: [f32; 4]) -> Self {
        Self { time, color }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ColorGradientAsset {
    #[serde(default)]
    pub points: Vec<ColorGradientPoint>,
    #[serde(default)]
    pub red: Option<CurveAsset>,
    #[serde(default)]
    pub green: Option<CurveAsset>,
    #[serde(default)]
    pub blue: Option<CurveAsset>,
    #[serde(default)]
    pub alpha: Option<CurveAsset>,
    #[serde(default)]
    pub absolute_channels: bool,
}

impl ColorGradientAsset {
    pub fn evaluate(&self, time: f32) -> [f32; 4] {
        if let (Some(red), Some(green), Some(blue), Some(alpha)) =
            (&self.red, &self.green, &self.blue, &self.alpha)
        {
            return [
                red.evaluate(time),
                green.evaluate(time),
                blue.evaluate(time),
                alpha.evaluate(time),
            ];
        }
        if self.points.is_empty() {
            return [1.0; 4];
        }
        let time = time.clamp(0.0, 1.0);
        let Some(right_index) = self.points.iter().position(|point| point.time >= time) else {
            return self
                .points
                .last()
                .map(|point| point.color)
                .unwrap_or([1.0; 4]);
        };
        if right_index == 0 {
            return self.points[0].color;
        }
        let left = &self.points[right_index - 1];
        let right = &self.points[right_index];
        let span = (right.time - left.time).max(f32::EPSILON);
        let mix = ((time - left.time) / span).clamp(0.0, 1.0);
        std::array::from_fn(|channel| {
            left.color[channel] + (right.color[channel] - left.color[channel]) * mix
        })
    }

    pub fn materialize_channel_curves(&mut self) {
        if self.red.is_some() && self.green.is_some() && self.blue.is_some() && self.alpha.is_some()
        {
            for curve in [
                &mut self.red,
                &mut self.green,
                &mut self.blue,
                &mut self.alpha,
            ]
            .into_iter()
            .flatten()
            {
                curve
                    .points
                    .sort_by(|left, right| left.time.total_cmp(&right.time));
            }
            return;
        }

        let legacy_points = self.points.clone();
        let mut channels: [CurveAsset; 4] = std::array::from_fn(|channel| {
            let points = if legacy_points.is_empty() {
                vec![
                    CurvePoint::new(0.0, 1.0),
                    CurvePoint::new(1.0, if channel == 3 { 0.0 } else { 1.0 }),
                ]
            } else {
                legacy_points
                    .iter()
                    .map(|point| CurvePoint::new(point.time, point.color[channel]))
                    .collect()
            };
            CurveAsset { points }
        });
        if let Some(curve) = &self.red {
            channels[0] = curve.clone();
        }
        if let Some(curve) = &self.green {
            channels[1] = curve.clone();
        }
        if let Some(curve) = &self.blue {
            channels[2] = curve.clone();
        }
        if let Some(curve) = &self.alpha {
            channels[3] = curve.clone();
        }
        for curve in &mut channels {
            curve
                .points
                .sort_by(|left, right| left.time.total_cmp(&right.time));
        }
        self.red = Some(channels[0].clone());
        self.green = Some(channels[1].clone());
        self.blue = Some(channels[2].clone());
        self.alpha = Some(channels[3].clone());
        self.points.clear();
    }

    pub fn from_start_color(color: [f32; 4]) -> Self {
        let constant = |value| CurveAsset {
            points: vec![CurvePoint::new(0.0, value), CurvePoint::new(1.0, value)],
        };
        Self {
            points: Vec::new(),
            red: Some(constant(color[0])),
            green: Some(constant(color[1])),
            blue: Some(constant(color[2])),
            alpha: Some(CurveAsset {
                points: vec![CurvePoint::new(0.0, color[3]), CurvePoint::new(1.0, 0.0)],
            }),
            absolute_channels: true,
        }
    }

    pub fn channel_curve_mut(&mut self, channel: usize) -> Option<&mut CurveAsset> {
        self.materialize_channel_curves();
        match channel {
            0 => self.red.as_mut(),
            1 => self.green.as_mut(),
            2 => self.blue.as_mut(),
            3 => self.alpha.as_mut(),
            _ => None,
        }
    }

    /// 序列化省略辅助：无 keyframe 点且四条通道曲线都未物化时视为默认形状。
    pub fn is_default_shape(&self) -> bool {
        self.points.is_empty()
            && self.red.is_none()
            && self.green.is_none()
            && self.blue.is_none()
            && self.alpha.is_none()
            && !self.absolute_channels
    }
}

impl Default for ColorGradientAsset {
    fn default() -> Self {
        Self::from_start_color([1.0, 0.35, 0.08, 1.0])
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MaterialAsset {
    pub texture_path: Option<String>,
    pub tint: [f32; 4],
    pub blend_mode: String,
    pub soft_particle: bool,
    /// 雾形状模式。旧资产没有此字段时，由 `soft_particle` 映射为 Soft。
    #[serde(default, skip_serializing_if = "FogMode::is_none")]
    pub fog_mode: FogMode,
    /// 定向雾幕的渐变轴（屏幕/局部空间，默认向上）。
    #[serde(
        default = "default_fog_axis",
        skip_serializing_if = "is_default_fog_axis"
    )]
    pub fog_axis: [f32; 2],
    /// Anisotropic 椭圆宽高比（长轴沿 fog_axis，>=1，默认 1 = 圆）。
    #[serde(
        default = "default_fog_aspect",
        skip_serializing_if = "is_default_fog_aspect"
    )]
    pub fog_aspect: f32,
    /// Ring 模式内透明半径比（0..0.95，默认 0.5）。
    #[serde(
        default = "default_fog_inner_radius",
        skip_serializing_if = "is_default_fog_inner_radius"
    )]
    pub fog_inner_radius: f32,
    /// Anisotropic / Ring 的衰减幂（1 近似线性，越大越聚焦，默认 2）。
    #[serde(
        default = "default_fog_exponent",
        skip_serializing_if = "is_default_fog_exponent"
    )]
    pub fog_exponent: f32,
    /// 近相机淡出 (near, far)：视深 < near 全隐，> far 全显；(0,0) = 关闭。
    /// 引擎按视深实现；编辑器预览无深度概念，不预览此项。
    #[serde(
        default = "default_distance_fade",
        skip_serializing_if = "is_default_distance_fade"
    )]
    pub distance_fade: [f32; 2],
    /// Height 高度带下界（世界 Y，默认 0）。
    #[serde(
        default = "default_fog_bottom",
        skip_serializing_if = "is_default_fog_bottom"
    )]
    pub fog_bottom: f32,
    /// Height 高度带上界（世界 Y，默认 3）。
    #[serde(
        default = "default_fog_top",
        skip_serializing_if = "is_default_fog_top"
    )]
    pub fog_top: f32,
    /// Height 带边缘羽化宽度（世界单位，默认 0.35）。
    #[serde(
        default = "default_fog_feather",
        skip_serializing_if = "is_default_fog_feather"
    )]
    pub fog_feather: f32,
    /// Conical 聚光锥半角（度，默认 30）。
    #[serde(
        default = "default_fog_cone_angle",
        skip_serializing_if = "is_default_fog_cone_angle"
    )]
    pub fog_cone_angle: f32,
    /// NoiseCarved 噪声频率（默认 4）。
    #[serde(
        default = "default_fog_noise_scale",
        skip_serializing_if = "is_default_fog_noise_scale"
    )]
    pub fog_noise_scale: f32,
    /// NoiseCarved 侵蚀强度（默认 0.6，0=不侵蚀）。
    #[serde(
        default = "default_fog_noise_strength",
        skip_serializing_if = "is_default_fog_noise_strength"
    )]
    pub fog_noise_strength: f32,
    /// 呼吸脉动幅度（默认 0=关闭）。
    #[serde(
        default = "default_fog_pulse_amplitude",
        skip_serializing_if = "is_default_fog_pulse_amplitude"
    )]
    pub fog_pulse_amplitude: f32,
    /// 呼吸脉动频率（每粒子年龄秒周期数，默认 1）。
    #[serde(
        default = "default_fog_pulse_frequency",
        skip_serializing_if = "is_default_fog_pulse_frequency"
    )]
    pub fog_pulse_frequency: f32,
    /// 呼吸脉动时间速度（每世界时间秒周期数，默认 1）。
    #[serde(
        default = "default_fog_pulse_speed",
        skip_serializing_if = "is_default_fog_pulse_speed"
    )]
    pub fog_pulse_speed: f32,
    /// B4 点光方向（billboard 局部空间，默认 [0,0,1] 正对观察者）。
    #[serde(
        default = "default_fog_light_dir",
        skip_serializing_if = "is_default_fog_light_dir"
    )]
    pub fog_light_dir: [f32; 3],
    /// B4 点光颜色（默认白）。
    #[serde(
        default = "default_fog_light_color",
        skip_serializing_if = "is_default_fog_light_color"
    )]
    pub fog_light_color: [f32; 3],
    /// B4 点光强度（默认 0 = 关闭受光）。
    #[serde(
        default = "default_fog_light_strength",
        skip_serializing_if = "is_default_fog_light_strength"
    )]
    pub fog_light_strength: f32,
    /// B4 环境光基底（默认 1）。
    #[serde(
        default = "default_fog_light_ambient",
        skip_serializing_if = "is_default_fog_light_ambient"
    )]
    pub fog_light_ambient: f32,
    /// B6 L2 雾受引擎阴影强度（默认 0 = 关闭，旧资产零迁移）。
    /// 引擎采样方向光级联阴影图，按粒子世界位置取可见度削弱雾 alpha；
    /// 编辑器无阴影图，仅在对比预览中模拟可见度 0/1 两端。
    #[serde(
        default = "default_fog_shadow_strength",
        skip_serializing_if = "is_default_fog_shadow_strength"
    )]
    pub fog_shadow_strength: f32,
    /// B7b Gobo 投影强度（默认 0 = 关闭，旧资产零迁移）。
    /// 引擎按方向光光空间 uv 采样程序化棋盘图案，只调制雾 RGB。
    #[serde(
        default = "default_fog_gobo_strength",
        skip_serializing_if = "is_default_fog_gobo_strength"
    )]
    pub fog_gobo_strength: f32,
    /// B7b Gobo 棋盘平铺频率（默认 3）。
    #[serde(
        default = "default_fog_gobo_scale",
        skip_serializing_if = "is_default_fog_gobo_scale"
    )]
    pub fog_gobo_scale: f32,
    /// B7b Gobo 滚动速度（默认 [0,0]）。
    #[serde(
        default = "default_fog_gobo_scroll",
        skip_serializing_if = "is_default_fog_gobo_scroll"
    )]
    pub fog_gobo_scroll: [f32; 2],
    /// B12 emitter 级密度预算（alpha 乘子，默认 1 = 旧资产零迁移）。
    #[serde(
        default = "default_fog_density",
        skip_serializing_if = "is_default_fog_density"
    )]
    pub fog_density: f32,
    /// B12 超叠抑制强度（默认 0 = 关闭，>0 对每片 alpha 做有理软上限）。
    #[serde(
        default = "default_fog_overlap_suppression",
        skip_serializing_if = "is_default_fog_overlap_suppression"
    )]
    pub fog_overlap_suppression: f32,
    pub emissive_intensity: f32,
    pub soft_distance: f32,
    pub sub_uv_tiles: [u32; 2],
    pub uv_scroll: [f32; 2],
    pub dissolve_amount: f32,
    pub dissolve_edge: f32,
}

impl Default for MaterialAsset {
    fn default() -> Self {
        Self {
            texture_path: None,
            tint: [1.0; 4],
            blend_mode: "alpha".to_owned(),
            soft_particle: false,
            fog_mode: FogMode::None,
            fog_axis: default_fog_axis(),
            fog_aspect: default_fog_aspect(),
            fog_inner_radius: default_fog_inner_radius(),
            fog_exponent: default_fog_exponent(),
            distance_fade: default_distance_fade(),
            fog_bottom: default_fog_bottom(),
            fog_top: default_fog_top(),
            fog_feather: default_fog_feather(),
            fog_cone_angle: default_fog_cone_angle(),
            fog_noise_scale: default_fog_noise_scale(),
            fog_noise_strength: default_fog_noise_strength(),
            fog_pulse_amplitude: default_fog_pulse_amplitude(),
            fog_pulse_frequency: default_fog_pulse_frequency(),
            fog_pulse_speed: default_fog_pulse_speed(),
            fog_light_dir: default_fog_light_dir(),
            fog_light_color: default_fog_light_color(),
            fog_light_strength: default_fog_light_strength(),
            fog_light_ambient: default_fog_light_ambient(),
            fog_shadow_strength: default_fog_shadow_strength(),
            fog_gobo_strength: default_fog_gobo_strength(),
            fog_gobo_scale: default_fog_gobo_scale(),
            fog_gobo_scroll: default_fog_gobo_scroll(),
            fog_density: default_fog_density(),
            fog_overlap_suppression: default_fog_overlap_suppression(),
            emissive_intensity: 1.0,
            soft_distance: 0.5,
            sub_uv_tiles: [1, 1],
            uv_scroll: [0.0, 0.0],
            dissolve_amount: 0.0,
            dissolve_edge: 0.08,
        }
    }
}

impl MaterialAsset {
    /// 实际生效的雾模式：显式 `fog_mode` 优先，旧资产的 `soft_particle` 等价 Soft。
    pub fn effective_fog_mode(&self) -> FogMode {
        if !self.fog_mode.is_none() {
            self.fog_mode
        } else if self.soft_particle {
            FogMode::Soft
        } else {
            FogMode::None
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RendererAsset {
    #[serde(default = "new_renderer_id")]
    pub id: String,
    pub kind: String,
    pub enabled: bool,
    pub material: String,
    #[serde(skip_serializing, default)]
    pub soft_particle: bool,
    #[serde(skip_serializing, default = "default_blend_mode")]
    pub blend_mode: String,
    pub size_multiplier: f32,
    pub mesh_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sprite_material: Option<MaterialAsset>,
    // ---- FX-22 单粒子拖尾（kind == "trail" 专用；其他 kind 忽略） ----
    /// 样本寿命（秒）；粒子死亡后样本独立淡出至此（决策 B）。
    #[serde(
        default = "default_trail_lifetime",
        skip_serializing_if = "is_default_trail_lifetime"
    )]
    pub trail_lifetime: f32,
    /// 最小采样间隔（秒）：慢速兜底记点。
    #[serde(
        default = "default_trail_sample_interval",
        skip_serializing_if = "is_default_trail_sample_interval"
    )]
    pub trail_sample_interval: f32,
    /// 最小采样位移（世界单位）：快速运动加密采样。
    #[serde(
        default = "default_trail_min_distance",
        skip_serializing_if = "is_default_trail_min_distance"
    )]
    pub trail_min_distance: f32,
    /// 每粒子环形缓冲上限（1..=4096）。
    #[serde(
        default = "default_trail_max_samples",
        skip_serializing_if = "is_default_trail_max_samples"
    )]
    pub trail_max_samples: usize,
    /// age_norm → size 倍率（头宽尾细）。
    #[serde(default, skip_serializing_if = "CurveAsset::is_default_shape")]
    pub trail_width_curve: CurveAsset,
    /// age_norm → RGBA 渐变（与粒子颜色相乘；absolute_channels 语义同 color_gradient）。
    #[serde(default, skip_serializing_if = "ColorGradientAsset::is_default_shape")]
    pub trail_color_gradient: ColorGradientAsset,
    /// 沿丝相位亮度调制深度（0 = 关闭，默认）。亮度波沿轨迹传播
    /// （FX-21A 参考帧"沿丝亮暗流动"观感）。
    #[serde(default, skip_serializing_if = "is_default_trail_pulse_amplitude")]
    pub trail_pulse_amplitude: f32,
    /// 沿丝波长（世界单位弧长）；全程波峰数 ≈ 轨迹总长 / 波长。
    #[serde(
        default = "default_trail_pulse_wavelength",
        skip_serializing_if = "is_default_trail_pulse_wavelength"
    )]
    pub trail_pulse_wavelength: f32,
    /// 相位传播速度（相位/秒）：波沿丝向丝尾流动的速率。
    #[serde(
        default = "default_trail_pulse_speed",
        skip_serializing_if = "is_default_trail_pulse_speed"
    )]
    pub trail_pulse_speed: f32,
    /// 每粒子相位偏移种子：0 = 用 random_seed 自动打散；>0 = 固定全局相位。
    #[serde(default, skip_serializing_if = "is_default_trail_pulse_seed")]
    pub trail_pulse_seed: f32,
    /// 世界 Y 高度白热增益（0 = 关闭，缺省）：在 trail 样本上按高斯权重
    /// 抬亮指定高度带，做 FX-21A 参考帧的「底部白热弧」空间锚定。
    #[serde(default, skip_serializing_if = "is_default_trail_height_glow_gain")]
    pub trail_height_glow_gain: f32,
    /// 白热弧中心的世界 Y（gain=0 时忽略）。
    #[serde(
        default = "default_trail_height_glow_center",
        skip_serializing_if = "is_default_trail_height_glow_center"
    )]
    pub trail_height_glow_center: f32,
    /// 白热弧半高（世界单位，gain=0 时忽略）。
    #[serde(
        default = "default_trail_height_glow_half",
        skip_serializing_if = "is_default_trail_height_glow_half"
    )]
    pub trail_height_glow_half: f32,
    /// 丝段方向低通 `[0,0.95)`（0 = 关闭，缺省）：平滑 curl 噪声的切向抖动。
    #[serde(default, skip_serializing_if = "is_default_trail_direction_smoothing")]
    pub trail_direction_smoothing: f32,
    /// 方案 C：用连续三角带（ribbon）替代拉伸胶囊 sprite 串（缺省 false，零迁移）。
    /// 打开时消费方把 `collect_ribbons` 的点连成带，消除胶囊端部衰减的珠子感。
    #[serde(default, skip_serializing_if = "is_false")]
    pub trail_ribbon: bool,
    /// 方案 C 宽度起伏幅度 `[0,0.8]`（0 = 关闭，缺省）：沿累计弧长的
    /// 双频确定性噪声让 ribbon 呈宽窄起伏飘带；不影响胶囊 sprite 路径。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub trail_ribbon_width_variance: f32,
    /// 起伏主波长（世界单位弧长，缺省 1.0；高频分量波长 = 0.37×此值）。
    #[serde(
        default = "default_trail_ribbon_width_wavelength",
        skip_serializing_if = "is_default_trail_ribbon_width_wavelength"
    )]
    pub trail_ribbon_width_wavelength: f32,
    /// 起伏相位传播速度（相位/秒，缺省 0）。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub trail_ribbon_width_speed: f32,
    /// 每粒子/每层的额外相位偏移（0..1，缺省 0）。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub trail_ribbon_width_seed: f32,
    /// 白热带半宽收窄系数 `[0,0.8]`（0 = 关闭，缺省）：在已有 height_glow
    /// 高斯权重处收窄 ribbon，集中能量成细亮弧。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub trail_ribbon_width_height_focus: f32,
    /// 纯拖尾模式（kind == "trail" 专用）：为 true 时抑制本 emitter 的粒子本体
    /// （sprite/mesh/ribbon/light 光点），只保留 trail renderer 的轨迹样本。
    /// 编辑器预览与引擎 CPU 收集同口径；旧资产缺字段默认 false，零迁移。
    #[serde(default, skip_serializing_if = "is_false")]
    pub trail_only: bool,
    /// 旧格式兼容（只进不出）：早期版本把拖尾挂在 sprite renderer 的此字段，
    /// 反序列化时读取、EmitterAsset 迁移拆成独立 trail renderer，永不序列化回盘。
    #[serde(skip_serializing, default)]
    particle_trail: Option<particle_trail::ParticleTrailAsset>,
}

fn default_trail_lifetime() -> f32 {
    1.2
}

fn is_default_trail_lifetime(value: &f32) -> bool {
    *value == 1.2
}

fn default_trail_sample_interval() -> f32 {
    0.03
}

fn is_default_trail_sample_interval(value: &f32) -> bool {
    *value == 0.03
}

fn default_trail_min_distance() -> f32 {
    0.05
}

fn is_default_trail_min_distance(value: &f32) -> bool {
    *value == 0.05
}

fn default_trail_max_samples() -> usize {
    64
}

fn is_default_trail_max_samples(value: &usize) -> bool {
    *value == 64
}

fn default_trail_pulse_wavelength() -> f32 {
    1.0
}

fn is_default_trail_pulse_wavelength(value: &f32) -> bool {
    *value == 1.0
}

fn default_trail_pulse_speed() -> f32 {
    1.0
}

fn is_default_trail_pulse_speed(value: &f32) -> bool {
    *value == 1.0
}

fn is_default_trail_pulse_amplitude(value: &f32) -> bool {
    *value == 0.0
}

fn is_default_trail_pulse_seed(value: &f32) -> bool {
    *value == 0.0
}

fn default_trail_height_glow_center() -> f32 {
    0.0
}

fn is_default_trail_height_glow_center(value: &f32) -> bool {
    *value == 0.0
}

fn default_trail_height_glow_half() -> f32 {
    0.5
}

fn is_default_trail_height_glow_half(value: &f32) -> bool {
    *value == 0.5
}

fn is_default_trail_height_glow_gain(value: &f32) -> bool {
    *value == 0.0
}

fn is_default_trail_direction_smoothing(value: &f32) -> bool {
    *value == 0.0
}

fn default_trail_ribbon_width_wavelength() -> f32 {
    1.0
}

fn is_default_trail_ribbon_width_wavelength(value: &f32) -> bool {
    *value == 1.0
}

fn is_zero_f32(value: &f32) -> bool {
    *value == 0.0
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl RendererAsset {
    /// FX-22：把本 renderer 的 trail 字段组转成采样器资产（kind == "trail" 时
    /// 由消费方调用；字段校验跟随 [`ParticleTrailAsset::validate`]）。
    pub fn trail_asset(&self) -> Option<particle_trail::ParticleTrailAsset> {
        if self.kind != "trail" || !self.enabled {
            return None;
        }
        Some(particle_trail::ParticleTrailAsset {
            enabled: true,
            lifetime: self.trail_lifetime,
            sample_interval: self.trail_sample_interval,
            min_distance: self.trail_min_distance,
            max_samples: self.trail_max_samples,
            width_curve: self.trail_width_curve.clone(),
            color_gradient: self.trail_color_gradient.clone(),
            pulse_amplitude: self.trail_pulse_amplitude,
            pulse_wavelength: self.trail_pulse_wavelength,
            pulse_speed: self.trail_pulse_speed,
            pulse_seed: self.trail_pulse_seed,
            height_glow_gain: self.trail_height_glow_gain,
            height_glow_center: self.trail_height_glow_center,
            height_glow_half: self.trail_height_glow_half,
            direction_smoothing: self.trail_direction_smoothing,
            ribbon_width_variance: self.trail_ribbon_width_variance,
            ribbon_width_wavelength: self.trail_ribbon_width_wavelength,
            ribbon_width_speed: self.trail_ribbon_width_speed,
            ribbon_width_seed: self.trail_ribbon_width_seed,
            ribbon_width_height_focus: self.trail_ribbon_width_height_focus,
        })
    }
}

fn default_blend_mode() -> String {
    "alpha".to_owned()
}

fn new_asset_id(prefix: &str) -> String {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{timestamp:032x}-{sequence:016x}")
}

fn new_emitter_id() -> String {
    new_asset_id("emitter")
}

fn new_renderer_id() -> String {
    new_asset_id("renderer")
}

impl Default for RendererAsset {
    fn default() -> Self {
        Self {
            id: new_renderer_id(),
            kind: "sprite".to_owned(),
            enabled: true,
            material: String::new(),
            soft_particle: false,
            blend_mode: "alpha".to_owned(),
            size_multiplier: 1.0,
            mesh_path: None,
            sprite_material: None,
            trail_lifetime: default_trail_lifetime(),
            trail_sample_interval: default_trail_sample_interval(),
            trail_min_distance: default_trail_min_distance(),
            trail_max_samples: default_trail_max_samples(),
            trail_width_curve: CurveAsset::default(),
            trail_color_gradient: ColorGradientAsset::default(),
            trail_pulse_amplitude: 0.0,
            trail_pulse_wavelength: default_trail_pulse_wavelength(),
            trail_pulse_speed: default_trail_pulse_speed(),
            trail_pulse_seed: 0.0,
            trail_height_glow_gain: 0.0,
            trail_height_glow_center: default_trail_height_glow_center(),
            trail_height_glow_half: default_trail_height_glow_half(),
            trail_direction_smoothing: 0.0,
            trail_ribbon: false,
            trail_ribbon_width_variance: 0.0,
            trail_ribbon_width_wavelength: default_trail_ribbon_width_wavelength(),
            trail_ribbon_width_speed: 0.0,
            trail_ribbon_width_seed: 0.0,
            trail_ribbon_width_height_focus: 0.0,
            trail_only: false,
            particle_trail: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum MeshSampling {
    #[default]
    Surface,
    Vertex,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum EmitterSourceKind {
    #[default]
    Point,
    Sphere,
    Box,
    Mesh,
    /// 方案 C：从父 emitter 的 trail 采样点出生（逐点吐雾/粒）。
    Trail,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EmitterSource {
    #[serde(default)]
    pub kind: EmitterSourceKind,
    #[serde(default)]
    pub mesh_path: Option<String>,
    #[serde(default)]
    pub sampling: MeshSampling,
    #[serde(default = "default_source_radius")]
    pub radius: f32,
    #[serde(default = "default_box_extents")]
    pub box_extents: [f32; 3],
    /// 方案 C：kind == Trail 时生效的外部出生源配置。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trail: Option<TrailEmitSettings>,
}

fn default_source_radius() -> f32 {
    1.0
}

fn default_box_extents() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

impl EmitterSource {
    pub fn is_mesh(&self) -> bool {
        self.kind == EmitterSourceKind::Mesh || self.mesh_path.is_some()
    }
}

impl Default for EmitterSource {
    fn default() -> Self {
        Self {
            kind: EmitterSourceKind::Point,
            mesh_path: None,
            sampling: MeshSampling::Surface,
            radius: default_source_radius(),
            box_extents: default_box_extents(),
            trail: None,
        }
    }
}

/// 方案 C `emit_from_trail` 的采样模式。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum TrailEmitMode {
    /// 取每条父轨迹最新的采样点（最贴近丝头）。
    #[default]
    Newest,
    /// 按世界弧长均匀取点（采样密度变化不改点位）。
    ArcStride,
    /// 用确定性随机数在候选点里选点。
    Random,
}

/// 方案 C `emit_from_trail` 的速度来源。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum TrailEmitVelocity {
    /// 保持 `initialize_particle` 的 cone 方向（零迁移默认）。
    #[default]
    Cone,
    /// 用父丝采样点的切向替换 cone 方向。
    Tangent,
    /// cone 方向 + 切向 × inherit_speed。
    Additive,
}

/// 方案 C：子 emitter 从父丝轨迹采样点出生的配置。
///
/// 只决定「在哪生、朝哪飞」，不决定「生多少」——后者仍由 `spawn_rate` 负责。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TrailEmitSettings {
    /// 父 emitter 的 id（按 id 引用而非下标，改名即加载期报错）。
    pub parent_emitter: String,
    pub mode: TrailEmitMode,
    /// 参与采样的弧长窗口（相对父丝全程归一化弧长）。
    pub arc_start: f32,
    pub arc_end: f32,
    /// ArcStride 模式：每隔多少世界单位弧长取一个点。
    pub arc_stride: f32,
    /// 每条父轨迹每帧最多取几个点（硬预算）。
    pub max_points_per_track: usize,
    /// 出生位置抖动半径（世界单位）。
    pub jitter: f32,
    pub velocity_mode: TrailEmitVelocity,
    /// Tangent/Additive 时切向速度倍率。
    pub inherit_speed: f32,
}

impl Default for TrailEmitSettings {
    fn default() -> Self {
        Self {
            parent_emitter: String::new(),
            mode: TrailEmitMode::default(),
            arc_start: 0.0,
            arc_end: 1.0,
            arc_stride: 0.25,
            max_points_per_track: 4,
            jitter: 0.03,
            velocity_mode: TrailEmitVelocity::default(),
            inherit_speed: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum WormholeDirection {
    AToB,
    BToA,
    #[default]
    Both,
    Block,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum WormholeBlock {
    PassThrough,
    #[default]
    Reflect,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum WormholeVelocity {
    #[default]
    Preserve,
    Random,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum WormholeDecay {
    #[default]
    Proportional,
    Fixed,
    SpeedDependent,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum WormholeShape {
    #[default]
    Sphere,
    Mesh,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WormholeEndpoint {
    pub shape: WormholeShape,
    pub position: [f32; 3],
    pub rotation_degrees: [f32; 3],
    pub scale: [f32; 3],
    pub radius: f32,
    pub mesh_path: Option<String>,
}

impl Default for WormholeEndpoint {
    fn default() -> Self {
        Self {
            shape: WormholeShape::Sphere,
            position: [0.0; 3],
            rotation_degrees: [0.0; 3],
            scale: [1.0; 3],
            radius: 1.0,
            mesh_path: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WormholePair {
    pub id: String,
    pub enabled: bool,
    pub a: WormholeEndpoint,
    pub b: WormholeEndpoint,
    pub direction: WormholeDirection,
    pub block: WormholeBlock,
    pub velocity: WormholeVelocity,
    pub decay_mode: WormholeDecay,
    pub decay: f32,
    pub restitution: f32,
    pub rate: f32,
}

impl Default for WormholePair {
    fn default() -> Self {
        Self {
            id: new_asset_id("wormhole"),
            enabled: true,
            a: WormholeEndpoint {
                position: [-2.0, 0.0, 0.0],
                ..WormholeEndpoint::default()
            },
            b: WormholeEndpoint {
                position: [2.0, 0.0, 0.0],
                ..WormholeEndpoint::default()
            },
            direction: WormholeDirection::Both,
            block: WormholeBlock::Reflect,
            velocity: WormholeVelocity::Preserve,
            decay_mode: WormholeDecay::Proportional,
            decay: 0.1,
            restitution: 1.0,
            rate: 100.0,
        }
    }
}

impl WormholePair {
    pub fn validate_response(&self) -> Result<(), &'static str> {
        validate_collision_response(self.restitution, self.decay_mode, self.decay)
    }
}

fn validate_collision_response(
    restitution: f32,
    decay_mode: WormholeDecay,
    decay: f32,
) -> Result<(), &'static str> {
    if !decay.is_finite()
        || decay < 0.0
        || (decay_mode == WormholeDecay::Proportional && decay > 1.0)
    {
        return Err("invalid velocity decay coefficient");
    }
    if !restitution.is_finite() || !(0.0..=1.0).contains(&restitution) {
        return Err("restitution must be between 0 and 1");
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ObstacleAsset {
    pub id: String,
    pub enabled: bool,
    pub surface: WormholeEndpoint,
    pub restitution: f32,
    pub decay_mode: WormholeDecay,
    pub decay: f32,
}

impl Default for ObstacleAsset {
    fn default() -> Self {
        Self {
            id: new_asset_id("obstacle"),
            enabled: true,
            surface: WormholeEndpoint::default(),
            restitution: 1.0,
            decay_mode: WormholeDecay::Proportional,
            decay: 0.1,
        }
    }
}

pub const DEFAULT_MAX_COLLISIONS: u32 = 8;
pub const DEFAULT_MAX_FRAME_CONTACTS: u32 = 32;
pub const MAX_FRAME_CONTACTS: u32 = 256;
pub const UNLIMITED_COLLISIONS: u32 = 0;
pub const UNLIMITED_FRAME_CONTACTS: u32 = 0;

fn default_max_collisions() -> u32 {
    DEFAULT_MAX_COLLISIONS
}

fn is_default_max_collisions(value: &u32) -> bool {
    *value == default_max_collisions()
}

fn default_max_frame_contacts() -> u32 {
    DEFAULT_MAX_FRAME_CONTACTS
}

fn is_default_max_frame_contacts(value: &u32) -> bool {
    *value == default_max_frame_contacts()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct EmitterAsset {
    pub id: String,
    pub name: String,
    pub track: EmitterTrack,
    pub capacity: u32,
    pub modules: Vec<ModuleAsset>,
    pub source: EmitterSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_reconstruction: Option<MeshReconstruction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spline: Option<SplineConstraint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub beam_groups: Vec<BeamGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wormholes: Vec<WormholePair>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub obstacles: Vec<ObstacleAsset>,
    #[serde(
        default = "default_max_collisions",
        skip_serializing_if = "is_default_max_collisions"
    )]
    /// Maximum collisions over a particle's lifetime, or zero for unlimited.
    pub max_collisions: u32,
    #[serde(
        default = "default_max_frame_contacts",
        skip_serializing_if = "is_default_max_frame_contacts"
    )]
    /// Maximum contacts per particle and frame, or zero for unlimited.
    pub max_frame_contacts: u32,
    pub renderers: Vec<RendererAsset>,
    #[serde(default = "default_initial_color")]
    pub initial_color: [f32; 4],
    #[serde(default = "default_initial_size")]
    pub initial_size: f32,
}

fn default_initial_color() -> [f32; 4] {
    [1.0, 0.35, 0.08, 1.0]
}

fn default_initial_size() -> f32 {
    0.08
}

impl EmitterAsset {
    /// 是否抑制本 emitter 的粒子本体（光点），只留 trail renderer 的轨迹样本。
    ///
    /// 两个等价口径：
    /// 1. 任一启用的 `trail` renderer 显式打开 `trail_only`（模块级开关）；
    /// 2. emitter 没有启用的本体 renderer——此时「只有拖尾」是资产的自然语义，
    ///    编辑器不应再凭空补画一层粒子本体。
    /// 引擎 CPU sprite 收集与编辑器预览共用本判定，避免两端观感分叉。
    pub fn hides_particle_body(&self) -> bool {
        let has_body = self.renderers.iter().any(|renderer| {
            renderer.enabled
                && matches!(
                    renderer.kind.as_str(),
                    "sprite" | "mesh" | "ribbon" | "light"
                )
        });
        let trail_only = self
            .renderers
            .iter()
            .any(|renderer| renderer.enabled && renderer.kind == "trail" && renderer.trail_only);
        trail_only || !has_body
    }
}

#[derive(Deserialize)]
struct EmitterAssetData {
    #[serde(default = "new_emitter_id")]
    id: String,
    name: String,
    track: EmitterTrack,
    capacity: u32,
    #[serde(default, deserialize_with = "deserialize_emitter_modules")]
    modules: Vec<ModuleAsset>,
    #[serde(default)]
    source: EmitterSource,
    #[serde(default)]
    mesh_reconstruction: Option<MeshReconstruction>,
    #[serde(default)]
    spline: Option<SplineConstraint>,
    #[serde(default)]
    beam_groups: Vec<BeamGroup>,
    #[serde(default)]
    wormholes: Vec<WormholePair>,
    #[serde(default)]
    obstacles: Vec<ObstacleAsset>,
    #[serde(default = "default_max_collisions")]
    max_collisions: u32,
    #[serde(default = "default_max_frame_contacts")]
    max_frame_contacts: u32,
    #[serde(default = "default_initial_color")]
    initial_color: [f32; 4],
    #[serde(default = "default_initial_size")]
    initial_size: f32,
    #[serde(default, deserialize_with = "deserialize_present_renderers")]
    renderers: Option<Vec<RendererAsset>>,
    #[serde(default, deserialize_with = "deserialize_present_renderer")]
    renderer: Option<RendererAsset>,
}

fn deserialize_emitter_modules<'de, D>(deserializer: D) -> Result<Vec<ModuleAsset>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut modules = Vec::<ModuleAsset>::deserialize(deserializer)?;
    for module in &mut modules {
        if module.id == "repulsor" {
            module.id = "attractor".to_owned();
            let strength = module.parameters.get("strength").copied().unwrap_or(1.0);
            module.parameters.insert("strength".to_owned(), -strength);
        }
    }
    Ok(modules)
}

fn deserialize_present_renderer<'de, D>(deserializer: D) -> Result<Option<RendererAsset>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    RendererAsset::deserialize(deserializer).map(Some)
}

fn deserialize_present_renderers<'de, D>(
    deserializer: D,
) -> Result<Option<Vec<RendererAsset>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Vec::<RendererAsset>::deserialize(deserializer).map(Some)
}

impl<'de> Deserialize<'de> for EmitterAsset {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let data = EmitterAssetData::deserialize(deserializer)?;
        let legacy_render_kind = data
            .modules
            .iter()
            .rev()
            .find(|module| {
                module.enabled
                    && module.stage == ModuleStage::Render
                    && matches!(module.id.as_str(), "sprite" | "mesh" | "ribbon" | "light")
            })
            .map(|module| module.id.clone());
        let renderers = data.renderers.unwrap_or_else(|| {
            let mut renderer = data.renderer.unwrap_or_default();
            if renderer.kind == "sprite" {
                if let Some(kind) = legacy_render_kind {
                    renderer.kind = kind;
                }
            }
            vec![renderer]
        });
        // FX-22 资产迁移：旧格式把拖尾挂在 sprite renderer 的 particle_trail
        // 字段上；新格式是独立 kind=="trail" renderer。这里把残留的旧字段
        // 拆出来追加（同一 emitter 可同时保留 sprite 本体 + trail）。
        let mut renderers = renderers;
        let mut legacy_trails = Vec::new();
        for renderer in renderers.iter_mut() {
            if let Some(trail) = renderer.particle_trail.take() {
                let mut trail_renderer = RendererAsset::default();
                trail_renderer.id = format!("{}-trail", renderer.id);
                trail_renderer.kind = "trail".to_owned();
                trail_renderer.size_multiplier = renderer.size_multiplier;
                trail_renderer.trail_lifetime = trail.lifetime;
                trail_renderer.trail_sample_interval = trail.sample_interval;
                trail_renderer.trail_min_distance = trail.min_distance;
                trail_renderer.trail_max_samples = trail.max_samples;
                trail_renderer.trail_width_curve = trail.width_curve;
                trail_renderer.trail_color_gradient = trail.color_gradient;
                trail_renderer.trail_pulse_amplitude = trail.pulse_amplitude;
                trail_renderer.trail_pulse_wavelength = trail.pulse_wavelength;
                trail_renderer.trail_pulse_speed = trail.pulse_speed;
                trail_renderer.trail_pulse_seed = trail.pulse_seed;
                legacy_trails.push(trail_renderer);
            }
        }
        renderers.extend(legacy_trails);
        Ok(Self {
            id: data.id,
            name: data.name,
            track: data.track,
            capacity: data.capacity,
            modules: data
                .modules
                .into_iter()
                .filter(|module| module.stage != ModuleStage::Render)
                .collect(),
            source: data.source,
            mesh_reconstruction: data.mesh_reconstruction,
            spline: data.spline,
            beam_groups: data.beam_groups,
            wormholes: data.wormholes,
            obstacles: data.obstacles,
            max_collisions: data.max_collisions,
            max_frame_contacts: data.max_frame_contacts,
            renderers,
            initial_color: data.initial_color,
            initial_size: data.initial_size,
        })
    }
}

impl Default for EmitterAsset {
    fn default() -> Self {
        Self {
            id: new_emitter_id(),
            name: "Emitter".to_owned(),
            track: EmitterTrack::Gpu,
            capacity: 10_000,
            modules: vec![
                ModuleAsset {
                    id: "spawn_rate".to_owned(),
                    enabled: true,
                    stage: ModuleStage::EmitterUpdate,
                    parameters: BTreeMap::from([("rate".to_owned(), 150.0)]),
                    curve: None,
                    color_gradient: None,
                    curve_is_absolute: false,
                    force_region: None,
                },
                ModuleAsset {
                    id: "initialize_particle".to_owned(),
                    enabled: true,
                    stage: ModuleStage::ParticleSpawn,
                    parameters: BTreeMap::from([
                        ("speed".to_owned(), 3.0),
                        ("life".to_owned(), 2.0),
                        ("direction_x".to_owned(), 0.0),
                        ("direction_y".to_owned(), 1.0),
                        ("direction_z".to_owned(), 0.0),
                        ("cone_angle".to_owned(), 90.0),
                    ]),
                    curve: None,
                    color_gradient: None,
                    curve_is_absolute: false,
                    force_region: None,
                },
                ModuleAsset {
                    id: "gravity".to_owned(),
                    enabled: true,
                    stage: ModuleStage::ParticleUpdate,
                    parameters: BTreeMap::from([("amount".to_owned(), -1.5)]),
                    curve: None,
                    color_gradient: None,
                    curve_is_absolute: false,
                    force_region: None,
                },
            ],
            source: EmitterSource::default(),
            mesh_reconstruction: None,
            spline: None,
            beam_groups: Vec::new(),
            wormholes: Vec::new(),
            obstacles: Vec::new(),
            max_collisions: default_max_collisions(),
            max_frame_contacts: default_max_frame_contacts(),
            renderers: vec![RendererAsset::default()],
            initial_color: default_initial_color(),
            initial_size: default_initial_size(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EffectAsset {
    pub name: String,
    pub seed: u64,
    pub user_params: BTreeMap<String, UserParameter>,
    #[serde(default)]
    pub curves: BTreeMap<String, CurveAsset>,
    #[serde(default)]
    pub color_gradients: BTreeMap<String, ColorGradientAsset>,
    #[serde(default)]
    pub materials: BTreeMap<String, MaterialAsset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub distortion_layers: Vec<DistortionLayer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weapon_trail: Option<WeaponTrail>,
    #[serde(
        rename = "lightning",
        default,
        skip_serializing,
        deserialize_with = "reject_removed_lightning"
    )]
    removed_lightning: (),
    pub emitters: Vec<EmitterAsset>,
}

impl Default for EffectAsset {
    fn default() -> Self {
        Self {
            name: "FireSystem".to_owned(),
            seed: 1,
            user_params: BTreeMap::from([(
                "Intensity".to_owned(),
                UserParameter {
                    default: 1.0,
                    range: [0.0, 3.0],
                },
            )]),
            curves: BTreeMap::from([("life_fade".to_owned(), CurveAsset::default())]),
            color_gradients: BTreeMap::from([(
                "life_tint".to_owned(),
                ColorGradientAsset::from_start_color(default_initial_color()),
            )]),
            materials: BTreeMap::new(),
            distortion_layers: Vec::new(),
            weapon_trail: None,
            removed_lightning: (),
            emitters: vec![EmitterAsset::default()],
        }
    }
}

fn reject_removed_lightning<'de, D: serde::Deserializer<'de>>(
    _deserializer: D,
) -> Result<(), D::Error> {
    Err(serde::de::Error::custom(
        "Lightning prototype was removed; remove the lightning field from this asset before loading",
    ))
}

impl EffectAsset {
    pub fn migrate_legacy_materials(&mut self) {
        let previous_materials = std::mem::take(&mut self.materials);
        let mut renderer_materials = BTreeMap::new();
        for emitter in &mut self.emitters {
            for renderer in &mut emitter.renderers {
                if renderer.kind != "mesh" {
                    renderer.material.clear();
                    continue;
                }
                let material = previous_materials
                    .get(&renderer.material)
                    .cloned()
                    .unwrap_or_else(|| MaterialAsset {
                        blend_mode: renderer.blend_mode.clone(),
                        soft_particle: renderer.soft_particle,
                        ..MaterialAsset::default()
                    });
                renderer.material = format!("renderer_{}_{}", emitter.id, renderer.id);
                renderer_materials.insert(renderer.material.clone(), material);
            }
        }
        self.materials = renderer_materials;
    }
}

#[derive(Debug, Error)]
pub enum AssetError {
    #[error("unknown module '{module}'")]
    UnknownModule { module: String },
    #[error("module '{module}' is not valid in {stage:?}")]
    InvalidStage { module: String, stage: ModuleStage },
    #[error("invalid burst on emitter '{emitter}': {reason}")]
    InvalidBurst { emitter: String, reason: String },
    #[error("invalid line spawn on emitter '{emitter}': {reason}")]
    InvalidLineSpawn { emitter: String, reason: String },
    #[error("invalid force region on emitter '{emitter}': {reason}")]
    InvalidForceRegion { emitter: String, reason: String },
    #[error("invalid chaos force on emitter '{emitter}': {reason}")]
    InvalidChaosForce { emitter: String, reason: String },
    #[error("invalid {module} on emitter '{emitter}': {reason}")]
    InvalidForce {
        module: String,
        emitter: String,
        reason: String,
    },
    #[error("invalid beam on emitter '{emitter}': {reason}")]
    InvalidBeam { emitter: String, reason: String },
    #[error("invalid distortion layer '{id}': {reason}")]
    InvalidDistortion { id: String, reason: String },
    #[error("invalid weapon trail: {reason}")]
    InvalidWeaponTrail { reason: String },
    #[error("invalid mesh reconstruction on emitter '{emitter}': {reason}")]
    InvalidMeshReconstruction { emitter: String, reason: String },
    #[error("invalid spline on emitter '{emitter}': {reason}")]
    InvalidSpline { emitter: String, reason: String },
    #[error("duplicate emitter id '{id}'")]
    DuplicateEmitterId { id: String },
    #[error("duplicate renderer id '{id}' in emitter '{emitter}'")]
    DuplicateRendererId { emitter: String, id: String },
    #[error("invalid wormhole '{id}': {reason}")]
    InvalidWormhole { id: String, reason: String },
    #[error("invalid obstacle '{id}': {reason}")]
    InvalidObstacle { id: String, reason: String },
    #[error("emitter '{emitter}' must allow at least one collision")]
    InvalidMaxCollisions { emitter: String },
    #[error("emitter '{emitter}' frame contact limit must be 0 (unlimited) or between 1 and 256")]
    InvalidFrameContactLimit { emitter: String },
    #[error("unsupported renderer kind '{kind}'")]
    UnknownRenderer { kind: String },
    #[error("invalid particle trail on renderer '{renderer}': {reason}")]
    InvalidTrail { renderer: String, reason: String },
    #[error("invalid emit_from_trail on emitter '{emitter}': {reason}")]
    InvalidTrailEmit { emitter: String, reason: String },
    #[error("emit_from_trail cycle detected at emitter '{emitter}'")]
    TrailEmitCycle { emitter: String },
    #[error("emitter '{emitter}' uses emit_from_trail but runs on the GPU track")]
    TrailEmitGpuUnsupported { emitter: String },
    #[error("renderer references unknown material '{material}'")]
    UnknownMaterial { material: String },
    #[error("invalid material '{material}': {reason}")]
    InvalidMaterial { material: String, reason: String },
    #[error("module references unknown color gradient '{gradient}'")]
    UnknownColorGradient { gradient: String },
    #[error("module references unknown curve '{curve}'")]
    UnknownCurve { curve: String },
    #[error("RON parse error: {0}")]
    Ron(#[from] ron::error::SpannedError),
    #[error("RON serialization error: {0}")]
    RonSerialize(#[from] ron::Error),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

pub fn module_stage(module_id: &str) -> Option<ModuleStage> {
    match module_id {
        "spawn_rate" | "spawn_burst" | "emitter_state" => Some(ModuleStage::EmitterUpdate),
        "initialize_particle" | "line_spawn" => Some(ModuleStage::ParticleSpawn),
        "gravity" | "drag" | "turbulence" | "vortex" | "directional_force" | "chaos_force"
        | "magnetic_field" | "attractor" | "repulsor" | "vector_field" | "curve_guidance"
        | "curl_noise" | "velocity_field" | "color_over_life" | "size_over_life" | "collision" => {
            Some(ModuleStage::ParticleUpdate)
        }
        "sprite" | "mesh" | "ribbon" | "light" => Some(ModuleStage::Render),
        _ => None,
    }
}

pub fn has_force_region(module_id: &str) -> bool {
    matches!(
        module_id,
        "directional_force" | "chaos_force" | "vortex" | "magnetic_field" | "curl_noise"
    )
}

pub fn validate_force_parameters(module: &ModuleAsset, emitter: &str) -> Result<(), AssetError> {
    if module.id == "chaos_force" {
        return validate_chaos_force(module, emitter);
    }
    let keys: &[&str] = match module.id.as_str() {
        "vortex" => &["radial_strength", "axial_strength"],
        "magnetic_field" => &["direction_x", "direction_y", "direction_z", "strength"],
        "curl_noise" => &["scale", "strength", "time_scale", "speed_scale"],
        "velocity_field" => &[
            "resolution",
            "bounds_min_x",
            "bounds_min_y",
            "bounds_min_z",
            "bounds_max_x",
            "bounds_max_y",
            "bounds_max_z",
            "base_scale",
            "octaves",
            "speed_scale",
            "strength",
            "follow_strength",
            "time_scale",
            "seed",
        ],
        _ => return Ok(()),
    };
    if keys.iter().any(|key| {
        module
            .parameters
            .get(*key)
            .is_some_and(|value| !value.is_finite() || value.abs() > 100_000.0)
    }) {
        return Err(AssetError::InvalidForce {
            module: module.id.clone(),
            emitter: emitter.to_owned(),
            reason: "parameters must be finite and between -100000 and 100000".into(),
        });
    }
    Ok(())
}

pub fn validate_chaos_force(module: &ModuleAsset, emitter: &str) -> Result<(), AssetError> {
    let frequency = module.parameters.get("frequency").copied().unwrap_or(1.0);
    let speed = module.parameters.get("speed").copied().unwrap_or(3.0);
    if !frequency.is_finite() || !(0.0..=1000.0).contains(&frequency) {
        return Err(AssetError::InvalidChaosForce {
            emitter: emitter.to_owned(),
            reason: "frequency must be finite and between 0 and 1000 Hz".into(),
        });
    }
    if !speed.is_finite() || !(0.0..=100000.0).contains(&speed) {
        return Err(AssetError::InvalidChaosForce {
            emitter: emitter.to_owned(),
            reason: "speed must be finite and between 0 and 100000".into(),
        });
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub struct BurstSettings {
    pub count_min: u32,
    pub count_max: u32,
    pub delay: f32,
    pub interval: f32,
    pub repeat_count: u32,
    pub probability: f32,
}

impl BurstSettings {
    pub fn from_module(module: &ModuleAsset, emitter: &str) -> Result<Self, AssetError> {
        let invalid = |reason: &str| AssetError::InvalidBurst {
            emitter: emitter.to_owned(),
            reason: reason.to_owned(),
        };
        let get = |key, default| module.parameters.get(key).copied().unwrap_or(default);
        let count = get("count", 100.0);
        let min = get("count_min", count);
        let max = get("count_max", count);
        let repeat = get("repeat_count", 1.0);
        let delay = get("delay", 0.0);
        let interval = get("interval", 1.0);
        let probability = get("probability", 1.0);
        if [min, max, repeat].iter().any(|value| {
            !value.is_finite() || *value < 0.0 || *value > 1_000_000.0 || value.fract() != 0.0
        }) || min > max
        {
            return Err(invalid(
                "counts must be integers between 0 and 1000000, with min <= max",
            ));
        }
        if !delay.is_finite() || delay < 0.0 || delay > 3600.0 {
            return Err(invalid("delay must be between 0 and 3600 seconds"));
        }
        if !interval.is_finite()
            || interval > 3600.0
            || interval < 0.0
            || (repeat != 1.0 && interval < 0.001)
        {
            return Err(invalid(
                "repeating bursts need an interval of at least 0.001 seconds",
            ));
        }
        if !probability.is_finite() || !(0.0..=1.0).contains(&probability) {
            return Err(invalid("probability must be between 0 and 1"));
        }
        Ok(Self {
            count_min: min as u32,
            count_max: max as u32,
            delay,
            interval,
            repeat_count: repeat as u32,
            probability,
        })
    }

    pub fn is_extended(module: &ModuleAsset) -> bool {
        [
            "count_min",
            "count_max",
            "delay",
            "interval",
            "repeat_count",
            "probability",
            "layout_mode",
        ]
        .iter()
        .any(|key| module.parameters.contains_key(*key))
    }
}

pub fn validate_burst_config(emitter: &EmitterAsset) -> Result<(), AssetError> {
    for module in emitter.modules.iter().filter(|module| {
        module.enabled
            && module.id == "spawn_burst"
            && (BurstSettings::is_extended(module) || module.parameters.contains_key("layout_mode"))
    }) {
        if module.stage != ModuleStage::EmitterUpdate {
            return Err(AssetError::InvalidStage {
                module: module.id.clone(),
                stage: module.stage,
            });
        }
        BurstSettings::from_module(module, &emitter.name)?;
        if BurstLayout::from_module(module, &emitter.name)?.is_some() {
            if emitter.source.kind != EmitterSourceKind::Point || emitter.source.is_mesh() {
                return Err(AssetError::InvalidBurst {
                    emitter: emitter.name.clone(),
                    reason: "burst layouts require a point source".to_owned(),
                });
            }
            if emitter.beam_groups.iter().any(|group| group.enabled)
                || emitter
                    .modules
                    .iter()
                    .any(|other| other.enabled && other.id == "line_spawn")
            {
                return Err(AssetError::InvalidBurst {
                    emitter: emitter.name.clone(),
                    reason: "burst layouts cannot be combined with Beam or line_spawn".to_owned(),
                });
            }
        }
    }
    Ok(())
}

pub fn validate_line_spawn(emitter: &EmitterAsset) -> Result<(), AssetError> {
    let mut line_modules = emitter
        .modules
        .iter()
        .filter(|module| module.enabled && module.id == "line_spawn");
    let Some(line) = line_modules.next() else {
        return Ok(());
    };
    let invalid = |reason: &str| AssetError::InvalidLineSpawn {
        emitter: emitter.name.clone(),
        reason: reason.to_owned(),
    };
    if line_modules.next().is_some() {
        return Err(invalid("only one line_spawn module is supported"));
    }
    if line.stage != ModuleStage::ParticleSpawn {
        return Err(invalid("line_spawn must be in ParticleSpawn"));
    }
    if emitter.source.kind != EmitterSourceKind::Point || emitter.source.is_mesh() {
        return Err(invalid("line_spawn requires a point source"));
    }
    let mut bursts = emitter
        .modules
        .iter()
        .filter(|module| module.enabled && module.id == "spawn_burst");
    let Some(burst) = bursts.next() else {
        return Err(invalid("line_spawn requires one enabled spawn_burst"));
    };
    if burst.stage != ModuleStage::EmitterUpdate {
        return Err(invalid("spawn_burst must be in EmitterUpdate"));
    }
    let settings = BurstSettings::from_module(burst, &emitter.name)?;
    if bursts.next().is_some()
        || emitter
            .modules
            .iter()
            .any(|module| module.enabled && module.id == "spawn_rate")
    {
        return Err(invalid(
            "line_spawn supports only one burst and no spawn_rate",
        ));
    }
    if settings.count_min < 2 || settings.count_max > 5_000 {
        return Err(invalid("burst counts must be integers from 2 to 5000"));
    }
    for (name, default) in [
        ("start_x", -1.0),
        ("start_y", 0.0),
        ("start_z", 0.0),
        ("end_x", 1.0),
        ("end_y", 0.0),
        ("end_z", 0.0),
        ("jitter", 0.0),
    ] {
        let value = line.parameters.get(name).copied().unwrap_or(default);
        if !value.is_finite() || value.abs() > 1_000.0 || (name == "jitter" && value < 0.0) {
            return Err(invalid(
                "endpoints and nonnegative jitter must be finite and within 1000",
            ));
        }
    }
    let coordinate = |name, default| line.parameters.get(name).copied().unwrap_or(default);
    let start = Vec3::new(
        coordinate("start_x", -1.0),
        coordinate("start_y", 0.0),
        coordinate("start_z", 0.0),
    );
    let end = Vec3::new(
        coordinate("end_x", 1.0),
        coordinate("end_y", 0.0),
        coordinate("end_z", 0.0),
    );
    if start.distance_squared(end) <= 1.0e-8 {
        return Err(invalid("endpoints must not overlap"));
    }
    Ok(())
}

pub fn validate_material(id: &str, material: &MaterialAsset) -> Result<(), AssetError> {
    let invalid = |reason: &str| AssetError::InvalidMaterial {
        material: id.to_owned(),
        reason: reason.to_owned(),
    };
    if !matches!(
        material.blend_mode.to_ascii_lowercase().as_str(),
        "alpha"
            | "additive"
            | "premultiplied"
            | "premultiplied_alpha"
            | "multiply"
            | "screen"
            | "opaque"
            | "subtract"
            | "reverse_subtract"
            | "min"
            | "max"
    ) {
        return Err(invalid(
            "blend_mode must be a supported blend mode (alpha, additive, premultiplied_alpha, etc.)",
        ));
    }
    if material.tint.iter().any(|c| !c.is_finite() || *c < 0.0) {
        return Err(invalid("tint channels must be finite and non-negative"));
    }
    if !material.emissive_intensity.is_finite() || material.emissive_intensity < 0.0 {
        return Err(invalid("emissive_intensity must be finite and >= 0"));
    }
    if !material.soft_distance.is_finite() || material.soft_distance <= 0.0 {
        return Err(invalid("soft_distance must be finite and > 0"));
    }
    if material.fog_axis.iter().any(|value| !value.is_finite())
        || (material.fog_axis[0].abs() + material.fog_axis[1].abs()) < 1.0e-4
    {
        return Err(invalid("fog_axis must be finite and non-zero"));
    }
    if !material.fog_aspect.is_finite() || !(1.0..=10.0).contains(&material.fog_aspect) {
        return Err(invalid("fog_aspect must be finite and within 1..=10"));
    }
    if !material.fog_inner_radius.is_finite() || !(0.0..0.95).contains(&material.fog_inner_radius) {
        return Err(invalid(
            "fog_inner_radius must be finite and within 0..0.95",
        ));
    }
    if !material.fog_exponent.is_finite() || !(0.01..=16.0).contains(&material.fog_exponent) {
        return Err(invalid("fog_exponent must be finite and within 0.01..=16"));
    }
    if material.distance_fade.iter().any(|v| !v.is_finite()) || material.distance_fade[0] < 0.0 {
        return Err(invalid("distance_fade must be finite with near >= 0"));
    }
    let fade_off = material.distance_fade == [0.0, 0.0];
    let (fade_near, fade_far) = (material.distance_fade[0], material.distance_fade[1]);
    if !fade_off && !(fade_far > fade_near) {
        return Err(invalid("distance_fade far must be > near when enabled"));
    }
    if !material.fog_bottom.is_finite() || !material.fog_top.is_finite() {
        return Err(invalid("fog_bottom/fog_top must be finite"));
    }
    if material.fog_top <= material.fog_bottom {
        return Err(invalid("fog_top must be > fog_bottom"));
    }
    if !material.fog_feather.is_finite() || !(0.0..=10.0).contains(&material.fog_feather) {
        return Err(invalid("fog_feather must be finite and within 0..=10"));
    }
    if !material.fog_cone_angle.is_finite() || !(1.0..=89.0).contains(&material.fog_cone_angle) {
        return Err(invalid("fog_cone_angle must be finite and within 1..=89"));
    }
    if !material.fog_noise_scale.is_finite() || !(0.01..=64.0).contains(&material.fog_noise_scale) {
        return Err(invalid(
            "fog_noise_scale must be finite and within 0.01..=64",
        ));
    }
    if !material.fog_noise_strength.is_finite()
        || !(0.0..=1.0).contains(&material.fog_noise_strength)
    {
        return Err(invalid("fog_noise_strength must be within 0..=1"));
    }
    if !material.fog_pulse_amplitude.is_finite()
        || !(0.0..=1.0).contains(&material.fog_pulse_amplitude)
    {
        return Err(invalid("fog_pulse_amplitude must be within 0..=1"));
    }
    if !material.fog_pulse_frequency.is_finite()
        || !(0.0..=64.0).contains(&material.fog_pulse_frequency)
    {
        return Err(invalid("fog_pulse_frequency must be within 0..=64"));
    }
    if !material.fog_pulse_speed.is_finite() || !(-64.0..=64.0).contains(&material.fog_pulse_speed)
    {
        return Err(invalid("fog_pulse_speed must be within -64..=64"));
    }
    if material.fog_light_dir.iter().any(|v| !v.is_finite())
        || (material.fog_light_dir[0] == 0.0
            && material.fog_light_dir[1] == 0.0
            && material.fog_light_dir[2] == 0.0)
    {
        return Err(invalid("fog_light_dir must be finite and non-zero"));
    }
    if material.fog_light_color.iter().any(|v| !v.is_finite())
        || material.fog_light_color.iter().any(|v| *v < 0.0)
    {
        return Err(invalid("fog_light_color must be finite and >= 0"));
    }
    if !material.fog_light_strength.is_finite()
        || !(0.0..=4.0).contains(&material.fog_light_strength)
    {
        return Err(invalid("fog_light_strength must be within 0..=4"));
    }
    if !material.fog_light_ambient.is_finite() || !(0.0..=4.0).contains(&material.fog_light_ambient)
    {
        return Err(invalid("fog_light_ambient must be within 0..=4"));
    }
    if !material.fog_shadow_strength.is_finite()
        || !(0.0..=1.0).contains(&material.fog_shadow_strength)
    {
        return Err(invalid("fog_shadow_strength must be within 0..=1"));
    }
    if !material.fog_gobo_strength.is_finite() || !(0.0..=1.0).contains(&material.fog_gobo_strength)
    {
        return Err(invalid("fog_gobo_strength must be within 0..=1"));
    }
    if !material.fog_gobo_scale.is_finite() || !(0.5..=64.0).contains(&material.fog_gobo_scale) {
        return Err(invalid("fog_gobo_scale must be within 0.5..=64"));
    }
    if material.fog_gobo_scroll.iter().any(|v| !v.is_finite()) {
        return Err(invalid("fog_gobo_scroll must be finite"));
    }
    if !material.fog_density.is_finite() || !(0.0..=4.0).contains(&material.fog_density) {
        return Err(invalid("fog_density must be within 0..=4"));
    }
    if !material.fog_overlap_suppression.is_finite()
        || !(0.0..=1.0).contains(&material.fog_overlap_suppression)
    {
        return Err(invalid("fog_overlap_suppression must be within 0..=1"));
    }
    if material.sub_uv_tiles[0] == 0 || material.sub_uv_tiles[1] == 0 {
        return Err(invalid("sub_uv_tiles must be at least 1x1"));
    }
    if material.uv_scroll.iter().any(|v| !v.is_finite()) {
        return Err(invalid("uv_scroll must be finite"));
    }
    if !material.dissolve_amount.is_finite() || !(0.0..=1.0).contains(&material.dissolve_amount) {
        return Err(invalid("dissolve_amount must be between 0 and 1"));
    }
    if !material.dissolve_edge.is_finite() || material.dissolve_edge < 0.0 {
        return Err(invalid("dissolve_edge must be finite and >= 0"));
    }
    Ok(())
}

pub fn validate_effect(effect: &EffectAsset) -> Result<(), AssetError> {
    for (id, material) in &effect.materials {
        validate_material(id, material)?;
    }
    if let Some(trail) = &effect.weapon_trail {
        trail
            .validate()
            .map_err(|reason| AssetError::InvalidWeaponTrail {
                reason: reason.to_owned(),
            })?;
    }
    validate_distortion_layers(&effect.distortion_layers, &effect.emitters)?;
    let mut emitter_ids = std::collections::HashSet::new();
    let mut wormhole_ids = std::collections::HashSet::new();
    let mut obstacle_ids = std::collections::HashSet::new();
    for emitter in &effect.emitters {
        if let Some(spline) = &emitter.spline {
            spline
                .validate()
                .map_err(|reason| AssetError::InvalidSpline {
                    emitter: emitter.name.clone(),
                    reason: reason.to_owned(),
                })?;
        }
        if let Some(reconstruction) = &emitter.mesh_reconstruction {
            let combined = emitter.spline.as_ref().is_some_and(|spline| spline.enabled);
            (if combined {
                reconstruction.validate_target()
            } else {
                reconstruction.validate()
            })
            .map_err(|reason| AssetError::InvalidMeshReconstruction {
                emitter: emitter.name.clone(),
                reason: reason.to_owned(),
            })?;
            if reconstruction.enabled
                && !combined
                && reconstruction.particle_count > emitter.capacity
            {
                return Err(AssetError::InvalidMeshReconstruction {
                    emitter: emitter.name.clone(),
                    reason: "particle count exceeds emitter capacity".into(),
                });
            }
        }
        validate_burst_config(emitter)?;
        validate_line_spawn(emitter)?;
        validate_beam_groups(emitter)?;
        if !emitter_ids.insert(emitter.id.as_str()) {
            return Err(AssetError::DuplicateEmitterId {
                id: emitter.id.clone(),
            });
        }
        if emitter.max_frame_contacts > MAX_FRAME_CONTACTS {
            return Err(AssetError::InvalidFrameContactLimit {
                emitter: emitter.name.clone(),
            });
        }
        for obstacle in &emitter.obstacles {
            let invalid = |reason: &str| AssetError::InvalidObstacle {
                id: obstacle.id.clone(),
                reason: reason.to_owned(),
            };
            if obstacle.id.is_empty() || !obstacle_ids.insert(obstacle.id.as_str()) {
                return Err(invalid("empty or duplicate id"));
            }
            if let Err(reason) = validate_collision_response(
                obstacle.restitution,
                obstacle.decay_mode,
                obstacle.decay,
            ) {
                return Err(invalid(reason));
            }
            if let Some(reason) = invalid_surface(&obstacle.surface) {
                return Err(invalid(reason));
            }
        }
        for pair in &emitter.wormholes {
            let invalid = |reason: &str| AssetError::InvalidWormhole {
                id: pair.id.clone(),
                reason: reason.to_owned(),
            };
            if pair.id.is_empty() || !wormhole_ids.insert(pair.id.as_str()) {
                return Err(invalid("empty or duplicate id"));
            }
            if !pair.rate.is_finite() || pair.rate < 0.0 {
                return Err(invalid("rate must be finite and nonnegative"));
            }
            if let Err(reason) = pair.validate_response() {
                return Err(invalid(reason));
            }
            for endpoint in [&pair.a, &pair.b] {
                if let Some(reason) = invalid_surface(endpoint) {
                    return Err(invalid(reason));
                }
            }
        }

        fn invalid_surface(endpoint: &WormholeEndpoint) -> Option<&'static str> {
            if endpoint
                .position
                .iter()
                .chain(&endpoint.rotation_degrees)
                .any(|x| !x.is_finite())
                || endpoint
                    .scale
                    .iter()
                    .any(|x| !x.is_finite() || x.abs() < 0.00001)
                || !endpoint.radius.is_finite()
                || endpoint.radius <= 0.0
            {
                return Some("endpoint transform or radius is invalid");
            }
            if endpoint.shape == WormholeShape::Mesh
                && endpoint.mesh_path.as_deref().is_none_or(str::is_empty)
            {
                return Some("mesh endpoint requires an OBJ path");
            }
            None
        }
        for module in &emitter.modules {
            if let Some(region) = &module.force_region {
                if !has_force_region(&module.id) {
                    return Err(AssetError::InvalidForceRegion {
                        emitter: emitter.name.clone(),
                        reason: "force regions are only supported on directional_force, chaos_force, vortex and magnetic_field".to_owned(),
                    });
                }
                region
                    .validate()
                    .map_err(|reason| AssetError::InvalidForceRegion {
                        emitter: emitter.name.clone(),
                        reason: reason.to_owned(),
                    })?;
            }
            validate_force_parameters(module, &emitter.name)?;
            let expected = module_stage(&module.id).ok_or_else(|| AssetError::UnknownModule {
                module: module.id.clone(),
            })?;
            if module.stage != expected {
                return Err(AssetError::InvalidStage {
                    module: module.id.clone(),
                    stage: module.stage,
                });
            }
            if let Some(curve) = &module.curve {
                if !effect.curves.contains_key(curve) {
                    return Err(AssetError::UnknownCurve {
                        curve: curve.clone(),
                    });
                }
            }
            if let Some(gradient) = &module.color_gradient {
                if !effect.color_gradients.contains_key(gradient) {
                    return Err(AssetError::UnknownColorGradient {
                        gradient: gradient.clone(),
                    });
                }
            }
        }
        let mut renderer_ids = std::collections::HashSet::new();
        for renderer in &emitter.renderers {
            if !renderer_ids.insert(renderer.id.as_str()) {
                return Err(AssetError::DuplicateRendererId {
                    emitter: emitter.name.clone(),
                    id: renderer.id.clone(),
                });
            }
            if !matches!(
                renderer.kind.as_str(),
                "sprite" | "mesh" | "ribbon" | "light" | "trail"
            ) {
                return Err(AssetError::UnknownRenderer {
                    kind: renderer.kind.clone(),
                });
            }
            if renderer.kind == "mesh" && !effect.materials.contains_key(&renderer.material) {
                return Err(AssetError::UnknownMaterial {
                    material: renderer.material.clone(),
                });
            }
            if let Some(sprite_material) = &renderer.sprite_material {
                validate_material(&renderer.id, sprite_material)?;
            }
            // FX-22：trail renderer 字段组在保存/加载时即校验（预算、采样参数），
            // 不等引擎运行时才报错。
            if renderer.kind == "trail" {
                if let Some(trail) = renderer.trail_asset() {
                    trail
                        .validate()
                        .map_err(|reason| AssetError::InvalidTrail {
                            renderer: renderer.id.clone(),
                            reason: reason.to_owned(),
                        })?;
                }
            }
        }
    }

    // 方案 C：emit_from_trail 引用校验。放在 emitter 主循环之后——此时
    // 所有 id 已登记完毕，并复用 emitter id 到下标的一次性映射。
    let emitter_by_id: std::collections::HashMap<&str, usize> = effect
        .emitters
        .iter()
        .enumerate()
        .map(|(index, emitter)| (emitter.id.as_str(), index))
        .collect();
    for (emitter_index, emitter) in effect.emitters.iter().enumerate() {
        let EmitterSourceKind::Trail = emitter.source.kind else {
            continue;
        };
        let Some(settings) = &emitter.source.trail else {
            return Err(AssetError::InvalidTrailEmit {
                emitter: emitter.name.clone(),
                reason: "kind Trail requires a trail source configuration".to_owned(),
            });
        };
        let invalid = |reason: &str| AssetError::InvalidTrailEmit {
            emitter: emitter.name.clone(),
            reason: reason.to_owned(),
        };
        if emitter.track == EmitterTrack::Gpu {
            return Err(AssetError::TrailEmitGpuUnsupported {
                emitter: emitter.name.clone(),
            });
        }
        if settings.parent_emitter.is_empty() {
            return Err(invalid("parent_emitter must not be empty"));
        }
        let Some(&parent_index) = emitter_by_id.get(settings.parent_emitter.as_str()) else {
            return Err(invalid(&format!(
                "parent emitter '{}' does not exist",
                settings.parent_emitter
            )));
        };
        if parent_index == emitter_index {
            return Err(AssetError::TrailEmitCycle {
                emitter: emitter.name.clone(),
            });
        }
        let parent = &effect.emitters[parent_index];
        if !parent.renderers.iter().any(|renderer| {
            renderer.enabled && renderer.kind == "trail" && renderer.trail_asset().is_some()
        }) {
            return Err(invalid(&format!(
                "parent emitter '{}' has no enabled trail renderer",
                settings.parent_emitter
            )));
        }
        if !settings.arc_start.is_finite()
            || !settings.arc_end.is_finite()
            || !(0.0..=1.0).contains(&settings.arc_start)
            || !(0.0..=1.0).contains(&settings.arc_end)
            || settings.arc_start >= settings.arc_end
        {
            return Err(invalid(
                "arc window must satisfy 0 <= arc_start < arc_end <= 1",
            ));
        }
        if settings.mode == TrailEmitMode::ArcStride
            && (!settings.arc_stride.is_finite() || settings.arc_stride <= 0.0)
        {
            return Err(invalid("ArcStride mode requires a positive arc_stride"));
        }
        if settings.max_points_per_track == 0 {
            return Err(invalid("max_points_per_track must be positive"));
        }
        if !settings.jitter.is_finite() || settings.jitter < 0.0 {
            return Err(invalid("jitter must be finite and nonnegative"));
        }
        if !settings.inherit_speed.is_finite() {
            return Err(invalid("inherit_speed must be finite"));
        }
    }

    // 防环：逐个 emit_from_trail 沿 parent 链上行，遇到重复访问即报环。
    // 阶段 1 只支持一层，但这里做成通用链检测，避免将来二层配置静默成环。
    for emitter in effect.emitters.iter().filter(|emitter| {
        emitter.source.kind == EmitterSourceKind::Trail && emitter.source.trail.is_some()
    }) {
        let mut visited = std::collections::HashSet::new();
        let mut current = emitter.id.as_str();
        loop {
            if !visited.insert(current) {
                return Err(AssetError::TrailEmitCycle {
                    emitter: emitter.name.clone(),
                });
            }
            let settings = match emitter_by_id
                .get(current)
                .map(|&index| &effect.emitters[index].source)
            {
                Some(source) if source.kind == EmitterSourceKind::Trail => {
                    match source.trail.as_ref() {
                        Some(settings) => settings,
                        None => break,
                    }
                }
                _ => break,
            };
            current = settings.parent_emitter.as_str();
        }
    }

    Ok(())
}

impl EffectAsset {
    pub fn resolve_material(&self, renderer: &RendererAsset) -> MaterialAsset {
        if renderer.kind == "sprite" {
            if let Some(material) = &renderer.sprite_material {
                return material.clone();
            }
        }
        if let Some(material) = self.materials.get(&renderer.material) {
            return material.clone();
        }
        MaterialAsset {
            blend_mode: renderer.blend_mode.clone(),
            soft_particle: renderer.soft_particle,
            ..MaterialAsset::default()
        }
    }

    /// FX-21B runtime 通道：改写所有 sprite renderer 实际解析到的材质溶解参数。
    ///
    /// 只改内存里的 `EffectAsset`（`sprite_material` 优先，其次
    /// `materials[renderer.material]`；没有显式材质时按 `resolve_material`
    /// 同样的兜底规则补建），不写回资产文件。`edge=None` 表示保留原过渡带。
    /// 返回被改写的材质槽位数；没有任何 sprite renderer 时报错，避免
    /// 「脚本调了但什么都没发生」的静默失败。
    pub fn set_sprite_dissolve(&mut self, amount: f32, edge: Option<f32>) -> Result<usize, String> {
        if !amount.is_finite() || !(0.0..=1.0).contains(&amount) {
            return Err("dissolve_amount must be between 0 and 1".into());
        }
        if let Some(edge) = edge {
            if !edge.is_finite() || edge < 0.0 {
                return Err("dissolve_edge must be finite and >= 0".into());
            }
        }

        let mut referenced = BTreeMap::new();
        let mut inline = Vec::new();
        for (emitter_index, emitter) in self.emitters.iter().enumerate() {
            for (renderer_index, renderer) in emitter.renderers.iter().enumerate() {
                if renderer.kind != "sprite" {
                    continue;
                }
                if renderer.sprite_material.is_some() {
                    inline.push((emitter_index, renderer_index));
                } else {
                    referenced
                        .entry(renderer.material.clone())
                        .or_insert_with(|| (renderer.blend_mode.clone(), renderer.soft_particle));
                }
            }
        }

        let mut changed = 0;
        for (key, (blend_mode, soft_particle)) in referenced {
            let material = self.materials.entry(key).or_insert_with(|| MaterialAsset {
                blend_mode,
                soft_particle,
                ..MaterialAsset::default()
            });
            material.dissolve_amount = amount;
            if let Some(edge) = edge {
                material.dissolve_edge = edge;
            }
            changed += 1;
        }
        for (emitter_index, renderer_index) in inline {
            let material = self.emitters[emitter_index].renderers[renderer_index]
                .sprite_material
                .as_mut()
                .expect("inline sprite material was collected above");
            material.dissolve_amount = amount;
            if let Some(edge) = edge {
                material.dissolve_edge = edge;
            }
            changed += 1;
        }
        if changed == 0 {
            return Err("effect has no sprite renderer to dissolve".into());
        }
        Ok(changed)
    }

    /// 首个 sprite renderer 解析出的 `dissolve_amount`（只读观察口）。
    pub fn sprite_dissolve_amount(&self) -> Option<f32> {
        self.emitters
            .iter()
            .flat_map(|emitter| emitter.renderers.iter())
            .find(|renderer| renderer.kind == "sprite")
            .map(|renderer| self.resolve_material(renderer).dissolve_amount)
    }
}

pub fn load_effect(path: &std::path::Path) -> Result<EffectAsset, AssetError> {
    let text = std::fs::read_to_string(path)?;
    let mut effect: EffectAsset = ron::de::from_str(&text)?;
    effect.migrate_legacy_materials();
    validate_effect(&effect)?;
    Ok(effect)
}

pub fn save_effect(path: &std::path::Path, effect: &EffectAsset) -> Result<(), AssetError> {
    let mut effect = effect.clone();
    effect.migrate_legacy_materials();
    validate_effect(&effect)?;
    let text = ron::ser::to_string_pretty(&effect, ron::ser::PrettyConfig::default())?;
    std::fs::write(path, text)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Particle {
    pub position: Vec3,
    pub velocity: Vec3,
    pub color: Vec4,
    pub size: f32,
    pub age: f32,
    pub life: f32,
    pub alive: bool,
    #[serde(default)]
    pub emitter_index: usize,
    #[serde(default)]
    pub collision_count: u32,
    #[serde(default)]
    pub ribbon_group: u64,
    /// Persistent per-particle random seed; the low 24 bits are used by CPU and GPU.
    #[serde(default)]
    pub random_seed: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprite_material_does_not_shadow_mesh_material() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].renderers[0].sprite_material = Some(MaterialAsset {
            texture_path: Some("sprite_only.png".to_owned()),
            tint: [0.0, 0.0, 0.0, 1.0],
            ..MaterialAsset::default()
        });
        let mesh_material = MaterialAsset {
            texture_path: Some("mesh.png".to_owned()),
            blend_mode: "additive".to_owned(),
            ..MaterialAsset::default()
        };
        effect
            .materials
            .insert("mesh_mat".to_owned(), mesh_material.clone());

        // A sprite renderer still honours its own customized material.
        effect.emitters[0].renderers[0].kind = "sprite".to_owned();
        effect.emitters[0].renderers[0].material = "mesh_mat".to_owned();
        let renderer = &effect.emitters[0].renderers[0];
        assert_eq!(
            effect.resolve_material(renderer).texture_path.as_deref(),
            Some("sprite_only.png")
        );

        // A mesh renderer must read the effect material, not the stale sprite one.
        effect.emitters[0].renderers[0].kind = "mesh".to_owned();
        let renderer = &effect.emitters[0].renderers[0];
        assert_eq!(effect.resolve_material(renderer), mesh_material);
    }

    #[test]
    fn legacy_particle_defaults_collision_count_and_round_trips() {
        let legacy = "(position:(0.0,0.0,0.0),velocity:(0.0,0.0,0.0),color:(1.0,1.0,1.0,1.0),size:1.0,age:0.0,life:1.0,alive:true)";
        let mut particle: Particle = ron::from_str(legacy).unwrap();
        assert_eq!(particle.collision_count, 0);
        assert_eq!(particle.ribbon_group, 0);
        assert_eq!(particle.random_seed, 0);
        particle.collision_count = 17;
        particle.ribbon_group = 23;
        particle.random_seed = 31;
        let encoded = ron::ser::to_string(&particle).unwrap();
        let decoded: Particle = ron::from_str(&encoded).unwrap();
        assert_eq!(decoded.collision_count, 17);
        assert_eq!(decoded.ribbon_group, 23);
        assert_eq!(decoded.random_seed, 31);
    }

    #[test]
    fn ron_round_trip() {
        let effect = EffectAsset::default();
        let text = ron::ser::to_string(&effect).unwrap();
        let decoded: EffectAsset = ron::de::from_str(&text).unwrap();
        assert_eq!(effect, decoded);
    }

    #[test]
    fn directional_force_regions_round_trip_and_validate() {
        let mut effect = EffectAsset::default();
        let mut module = effect.emitters[0].modules[0].clone();
        module.id = "directional_force".into();
        module.stage = ModuleStage::ParticleUpdate;
        module.parameters = BTreeMap::from([("x".into(), 1.0)]);
        module.force_region = Some(ForceRegion {
            kind: ForceRegionKind::Mesh,
            mesh_path: Some("volume.obj".into()),
            position: [1.0, 2.0, 3.0],
            rotation_degrees: [0.0, 45.0, 0.0],
            scale: [1.0, 2.0, 3.0],
            ..Default::default()
        });
        effect.emitters[0].modules.push(module);
        validate_effect(&effect).unwrap();
        let text = ron::to_string(&effect).unwrap();
        assert_eq!(ron::from_str::<EffectAsset>(&text).unwrap(), effect);
        let region = effect.emitters[0]
            .modules
            .last_mut()
            .unwrap()
            .force_region
            .as_mut()
            .unwrap();
        region.mesh_path = None;
        assert!(validate_effect(&effect).is_err());
        let region = effect.emitters[0]
            .modules
            .last_mut()
            .unwrap()
            .force_region
            .as_mut()
            .unwrap();
        region.kind = ForceRegionKind::Sphere;
        region.radius = 0.0;
        assert!(validate_effect(&effect).is_err());
        let region = effect.emitters[0]
            .modules
            .last_mut()
            .unwrap()
            .force_region
            .as_mut()
            .unwrap();
        region.kind = ForceRegionKind::Box;
        region.half_extents[1] = -1.0;
        assert!(validate_effect(&effect).is_err());
    }

    #[test]
    fn chaos_force_validates_parameters_and_region() {
        let mut effect = EffectAsset::default();
        let mut module = effect.emitters[0].modules[0].clone();
        module.id = "chaos_force".into();
        module.stage = ModuleStage::ParticleUpdate;
        module.parameters = BTreeMap::from([("frequency".into(), 2.0), ("speed".into(), 4.0)]);
        module.force_region = Some(ForceRegion {
            kind: ForceRegionKind::Sphere,
            ..Default::default()
        });
        effect.emitters[0].modules.push(module);
        validate_effect(&effect).unwrap();
        assert_eq!(
            ron::from_str::<EffectAsset>(&ron::to_string(&effect).unwrap()).unwrap(),
            effect
        );
        let module = effect.emitters[0].modules.last_mut().unwrap();
        module.parameters.insert("frequency".into(), -1.0);
        assert!(validate_effect(&effect).is_err());
        let module = effect.emitters[0].modules.last_mut().unwrap();
        module.parameters.insert("frequency".into(), 1.0);
        module.parameters.insert("speed".into(), f32::NAN);
        assert!(validate_effect(&effect).is_err());
        effect.emitters[0].modules.last_mut().unwrap().force_region = None;
        assert!(validate_effect(&effect).is_err());
    }

    #[test]
    fn vortex_and_magnetic_regions_round_trip_and_validate() {
        let mut effect = EffectAsset::default();
        let mut module = effect.emitters[0].modules[0].clone();
        module.stage = ModuleStage::ParticleUpdate;
        for id in ["vortex", "magnetic_field"] {
            module.id = id.into();
            module.parameters = BTreeMap::new();
            module.force_region = Some(ForceRegion {
                kind: ForceRegionKind::Box,
                ..Default::default()
            });
            effect.emitters[0].modules.push(module.clone());
        }
        validate_effect(&effect).unwrap();
        assert_eq!(
            ron::from_str::<EffectAsset>(&ron::to_string(&effect).unwrap()).unwrap(),
            effect
        );
        effect.emitters[0]
            .modules
            .last_mut()
            .unwrap()
            .parameters
            .insert("strength".into(), f32::NAN);
        assert!(validate_effect(&effect).is_err());
        effect.emitters[0].modules.pop();
        effect.emitters[0]
            .modules
            .last_mut()
            .unwrap()
            .parameters
            .insert("radial_strength".into(), f32::INFINITY);
        assert!(validate_effect(&effect).is_err());
    }

    #[test]
    fn legacy_repulsors_migrate_to_signed_point_forces() {
        let mut legacy = EffectAsset::default();
        let module = |id: &str, strength: Option<f32>, enabled| {
            let mut parameters = BTreeMap::from([("radius".to_owned(), 4.0)]);
            if let Some(strength) = strength {
                parameters.insert("strength".to_owned(), strength);
            }
            ModuleAsset {
                id: id.to_owned(),
                enabled,
                stage: ModuleStage::ParticleUpdate,
                parameters,
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            }
        };
        legacy.emitters[0].modules = vec![
            module("repulsor", Some(3.0), true),
            module("repulsor", Some(-2.0), true),
            module("repulsor", None, false),
            module("attractor", Some(-4.0), true),
        ];
        let text = ron::to_string(&legacy).unwrap();
        let decoded: EffectAsset = ron::from_str(&text).unwrap();
        let modules = &decoded.emitters[0].modules;
        assert!(modules.iter().all(|module| module.id == "attractor"));
        assert_eq!(
            modules
                .iter()
                .map(|module| module.parameters["strength"])
                .collect::<Vec<_>>(),
            [-3.0, 2.0, -1.0, -4.0]
        );
        assert!(!modules[2].enabled);
        assert!(modules
            .iter()
            .all(|module| module.parameters["radius"] == 4.0));
        validate_effect(&decoded).unwrap();
        let saved = ron::to_string(&decoded).unwrap();
        assert!(!saved.contains("repulsor"));
        assert_eq!(ron::from_str::<EffectAsset>(&saved).unwrap(), decoded);
    }

    #[test]
    fn distortion_layers_are_optional_and_validated_as_part_of_effect() {
        let legacy = ron::to_string(&EffectAsset::default()).unwrap();
        let mut effect: EffectAsset = ron::from_str(&legacy).unwrap();
        assert!(effect.distortion_layers.is_empty());
        let layer = DistortionLayer {
            source: DistortionSource::Particles {
                emitter_id: effect.emitters[0].id.clone(),
            },
            ..DistortionLayer::default()
        };
        effect.distortion_layers.push(layer);
        validate_effect(&effect).unwrap();
        let encoded = ron::to_string(&effect).unwrap();
        assert_eq!(ron::from_str::<EffectAsset>(&encoded).unwrap(), effect);
        effect.emitters.clear();
        assert!(matches!(
            validate_effect(&effect),
            Err(AssetError::InvalidDistortion { .. })
        ));
    }

    #[test]
    fn spatial_distortion_example_loads() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("effects")
            .join("SpatialDistortion.ron");
        let effect = load_effect(&path).unwrap();
        assert_eq!(effect.distortion_layers.len(), 2);
        assert!(matches!(
            effect.distortion_layers[1].source,
            DistortionSource::Particles { .. }
        ));
    }

    #[test]
    fn configured_bursts_round_trip_and_reject_invalid_settings() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules.push(ModuleAsset {
            id: "spawn_burst".to_owned(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: BTreeMap::from([
                ("count".to_owned(), 10.0),
                ("count_min".to_owned(), 2.0),
                ("count_max".to_owned(), 8.0),
                ("repeat_count".to_owned(), 0.0),
                ("interval".to_owned(), 0.1),
                ("probability".to_owned(), 0.5),
            ]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        assert!(validate_effect(&effect).is_ok());
        let text = ron::ser::to_string(&effect).unwrap();
        assert_eq!(ron::from_str::<EffectAsset>(&text).unwrap(), effect);
        let burst = effect.emitters[0].modules.last_mut().unwrap();
        burst.parameters.insert("count_min".to_owned(), 9.0);
        assert!(validate_effect(&effect).is_err());
        let burst = effect.emitters[0].modules.last_mut().unwrap();
        burst.parameters.insert("count_min".to_owned(), 2.0);
        burst.parameters.insert("interval".to_owned(), 0.0);
        assert!(validate_effect(&effect).is_err());
        effect.emitters[0]
            .modules
            .last_mut()
            .unwrap()
            .parameters
            .insert("interval".to_owned(), 0.1);
        effect.emitters[0].renderers[0].kind = "ribbon".to_owned();
        assert!(validate_effect(&effect).is_ok());
    }

    #[test]
    fn beam_groups_round_trip_and_require_stable_ids() {
        let mut effect = EffectAsset::default();
        let emitter = &mut effect.emitters[0];
        emitter.modules.clear();
        emitter.renderers[0].kind = "ribbon".to_owned();
        emitter.beam_groups.push(BeamGroup::default());
        validate_effect(&effect).unwrap();
        let text = ron::ser::to_string(&effect).unwrap();
        assert_eq!(ron::from_str::<EffectAsset>(&text).unwrap(), effect);
        let group: BeamGroup = ron::from_str("()").unwrap();
        assert!(group.id.is_empty());
        effect.emitters[0].beam_groups[0] = group;
        assert!(validate_effect(&effect)
            .unwrap_err()
            .to_string()
            .contains("IDs"));
    }

    #[test]
    fn legacy_effect_defaults_new_mesh_fields() {
        let text = r#"
            (
                name: "Legacy",
                seed: 1,
                user_params: {},
                emitters: [
                    (
                        name: "Emitter",
                        track: Cpu,
                        capacity: 32,
                        modules: [],
                        renderer: (
                            kind: "sprite",
                            material: "default",
                            soft_particle: false,
                        ),
                    ),
                ],
            )
        "#;
        let effect: EffectAsset = ron::de::from_str(text).unwrap();
        assert_eq!(effect.emitters[0].source, EmitterSource::default());
        assert!(effect.emitters[0].obstacles.is_empty());
        assert_eq!(effect.emitters[0].max_collisions, 8);
        assert_eq!(effect.emitters[0].max_frame_contacts, 32);
        assert_eq!(effect.emitters[0].renderers.len(), 1);
        assert_eq!(effect.emitters[0].renderers[0].kind, "sprite");
        assert_eq!(effect.emitters[0].renderers[0].mesh_path, None);
        assert_eq!(effect.emitters[0].renderers[0].size_multiplier, 1.0);
        assert!(!effect.emitters[0].id.is_empty());
        assert!(!effect.emitters[0].renderers[0].id.is_empty());
    }

    #[test]
    fn removed_lightning_fields_are_rejected_without_silent_data_loss() {
        let text = ron::ser::to_string(&EffectAsset::default()).unwrap();
        assert!(!text.contains("lightning"));
        for value in ["None", "Some((enabled:true,playback:Pulse))"] {
            let legacy = text.replacen("(", &format!("(lightning:{value},"), 1);
            let error = ron::de::from_str::<EffectAsset>(&legacy).unwrap_err();
            assert!(error
                .to_string()
                .contains("Lightning prototype was removed"));
        }
    }

    #[test]
    fn validates_module_stage() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules[0].stage = ModuleStage::ParticleUpdate;
        assert!(matches!(
            validate_effect(&effect),
            Err(AssetError::InvalidStage { .. })
        ));
    }

    #[test]
    fn rejects_unknown_module() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules[0].id = "unknown_module".to_owned();
        assert!(matches!(
            validate_effect(&effect),
            Err(AssetError::UnknownModule { .. })
        ));
    }

    #[test]
    fn rejects_missing_curve_reference() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules.push(ModuleAsset {
            id: "size_over_life".to_owned(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: BTreeMap::new(),
            curve: Some("missing".to_owned()),
            color_gradient: None,
            curve_is_absolute: true,
            force_region: None,
        });
        assert!(matches!(
            validate_effect(&effect),
            Err(AssetError::UnknownCurve { curve }) if curve == "missing"
        ));
        effect.emitters[0].modules.last_mut().unwrap().curve = Some("life_fade".to_owned());
        assert!(validate_effect(&effect).is_ok());
    }

    #[test]
    fn recognizes_legacy_renderer_module_ids() {
        for kind in ["sprite", "mesh", "ribbon", "light"] {
            assert_eq!(module_stage(kind), Some(ModuleStage::Render));
        }
    }

    #[test]
    fn recognizes_analytic_force_modules_as_particle_update() {
        for id in [
            "directional_force",
            "attractor",
            "repulsor",
            "vortex",
            "vector_field",
            "curve_guidance",
        ] {
            assert_eq!(module_stage(id), Some(ModuleStage::ParticleUpdate));
        }
    }

    #[test]
    fn wormholes_round_trip_and_validate() {
        let mut effect = EffectAsset::default();
        let mut pair = WormholePair::default();
        pair.direction = WormholeDirection::AToB;
        pair.a.position = [1.0, 2.0, 3.0];
        pair.b.shape = WormholeShape::Mesh;
        pair.b.mesh_path = Some("portal.obj".to_owned());
        effect.emitters[0].wormholes.push(pair);
        assert!(validate_effect(&effect).is_ok());
        let text = ron::ser::to_string(&effect).unwrap();
        let decoded: EffectAsset = ron::de::from_str(&text).unwrap();
        assert_eq!(decoded.emitters[0].wormholes, effect.emitters[0].wormholes);
        effect.emitters[0].wormholes[0].b.mesh_path = None;
        assert!(matches!(
            validate_effect(&effect),
            Err(AssetError::InvalidWormhole { .. })
        ));
    }

    #[test]
    fn legacy_wormhole_defaults_decay_and_validates_response() {
        let pair: WormholePair = ron::from_str("(id:\"legacy\")").unwrap();
        assert_eq!(pair.decay_mode, WormholeDecay::Proportional);
        assert_eq!(pair.decay, WormholePair::default().decay);
        assert_eq!(pair.restitution, 1.0);
        let mut effect = EffectAsset::default();
        effect.emitters[0].wormholes.push(pair);
        effect.emitters[0].wormholes[0].decay = 1.01;
        assert!(matches!(
            validate_effect(&effect),
            Err(AssetError::InvalidWormhole { .. })
        ));
        effect.emitters[0].wormholes[0].decay_mode = WormholeDecay::Fixed;
        assert!(validate_effect(&effect).is_ok());
        effect.emitters[0].wormholes[0].restitution = -0.1;
        assert!(matches!(
            validate_effect(&effect),
            Err(AssetError::InvalidWormhole { .. })
        ));
    }

    #[test]
    fn obstacles_round_trip_and_validate() {
        let mut effect = EffectAsset::default();
        let obstacle = ObstacleAsset {
            restitution: 0.4,
            decay_mode: WormholeDecay::Fixed,
            decay: 2.0,
            surface: WormholeEndpoint {
                shape: WormholeShape::Mesh,
                mesh_path: Some("wall.obj".into()),
                ..WormholeEndpoint::default()
            },
            ..ObstacleAsset::default()
        };
        effect.emitters[0].obstacles.push(obstacle);
        effect.emitters[0].obstacles.push(ObstacleAsset {
            decay_mode: WormholeDecay::SpeedDependent,
            decay: 0.25,
            ..ObstacleAsset::default()
        });
        effect.emitters[0].max_collisions = 4;
        effect.emitters[0].max_frame_contacts = 12;
        let text = ron::ser::to_string(&effect).unwrap();
        let decoded: EffectAsset = ron::de::from_str(&text).unwrap();
        assert_eq!(decoded.emitters[0].obstacles, effect.emitters[0].obstacles);
        assert_eq!(decoded.emitters[0].max_collisions, 4);
        assert_eq!(decoded.emitters[0].max_frame_contacts, 12);
        assert!(validate_effect(&decoded).is_ok());
        let legacy: ObstacleAsset = ron::from_str("(id:\"legacy\")").unwrap();
        assert_eq!(legacy.decay_mode, WormholeDecay::Proportional);
        assert_eq!(legacy.decay, 0.1);
        effect.emitters[0].obstacles[1].decay = -0.5;
        assert!(matches!(
            validate_effect(&effect),
            Err(AssetError::InvalidObstacle { .. })
        ));
        effect.emitters[0].obstacles[1].decay = 0.25;
        effect.emitters[0].obstacles[0].restitution = 1.1;
        assert!(matches!(
            validate_effect(&effect),
            Err(AssetError::InvalidObstacle { .. })
        ));
        effect.emitters[0].obstacles[0].restitution = 1.0;
        effect.emitters[0].obstacles[0].surface.mesh_path = None;
        assert!(matches!(
            validate_effect(&effect),
            Err(AssetError::InvalidObstacle { .. })
        ));
        effect.emitters[0].obstacles.clear();
        effect.emitters[0].max_collisions = UNLIMITED_COLLISIONS;
        effect.emitters[0].max_frame_contacts = UNLIMITED_FRAME_CONTACTS;
        let text = ron::ser::to_string(&effect).unwrap();
        let decoded: EffectAsset = ron::from_str(&text).unwrap();
        assert_eq!(decoded.emitters[0].max_collisions, UNLIMITED_COLLISIONS);
        assert_eq!(
            decoded.emitters[0].max_frame_contacts,
            UNLIMITED_FRAME_CONTACTS
        );
        assert!(validate_effect(&decoded).is_ok());
        effect.emitters[0].max_frame_contacts = MAX_FRAME_CONTACTS + 1;
        assert!(matches!(
            validate_effect(&effect),
            Err(AssetError::InvalidFrameContactLimit { .. })
        ));
    }

    #[test]
    fn empty_renderer_list_is_valid_and_remains_empty() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].renderers.clear();
        let text = ron::ser::to_string(&effect).unwrap();
        let decoded: EffectAsset = ron::de::from_str(&text).unwrap();
        assert!(decoded.emitters[0].renderers.is_empty());
        assert!(validate_effect(&decoded).is_ok());
    }

    #[test]
    fn legacy_renderer_and_render_modules_migrate_to_one_renderer() {
        let text = r#"
            (
                name: "Legacy",
                seed: 1,
                user_params: {},
                emitters: [
                    (
                        name: "Emitter",
                        track: Cpu,
                        capacity: 32,
                        modules: [
                            (id: "mesh", enabled: true, stage: Render, parameters: {}),
                            (id: "gravity", enabled: true, stage: ParticleUpdate, parameters: {}),
                        ],
                        renderer: (
                            kind: "mesh",
                            material: "legacy_mesh",
                            soft_particle: false,
                            mesh_path: Some("particle.obj"),
                        ),
                    ),
                ],
            )
        "#;
        let effect: EffectAsset = ron::de::from_str(text).unwrap();
        let emitter = &effect.emitters[0];
        assert_eq!(emitter.renderers.len(), 1);
        assert_eq!(emitter.renderers[0].kind, "mesh");
        assert_eq!(emitter.renderers[0].material, "legacy_mesh");
        assert_eq!(
            emitter.renderers[0].mesh_path.as_deref(),
            Some("particle.obj")
        );
        assert!(emitter
            .modules
            .iter()
            .all(|module| module.stage != ModuleStage::Render));
        assert_eq!(emitter.modules.len(), 1);
    }

    #[test]
    fn rejects_duplicate_renderer_ids() {
        let mut effect = EffectAsset::default();
        let mut duplicate = RendererAsset::default();
        duplicate.id = effect.emitters[0].renderers[0].id.clone();
        effect.emitters[0].renderers.push(duplicate);
        assert!(matches!(
            validate_effect(&effect),
            Err(AssetError::DuplicateRendererId { .. })
        ));
    }

    #[test]
    fn evaluates_curve_between_keyframes() {
        let curve = CurveAsset {
            points: vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 10.0)],
        };
        assert_eq!(curve.evaluate(0.25), 2.5);
        assert_eq!(curve.evaluate(-1.0), 0.0);
        assert_eq!(curve.evaluate(2.0), 10.0);
    }

    #[test]
    fn evaluates_color_gradient_between_keyframes() {
        let gradient = ColorGradientAsset {
            points: vec![
                ColorGradientPoint::new(0.0, [0.0, 1.0, 0.0, 1.0]),
                ColorGradientPoint::new(1.0, [1.0, 0.0, 1.0, 0.0]),
            ],
            red: None,
            green: None,
            blue: None,
            alpha: None,
            absolute_channels: false,
        };
        assert_eq!(gradient.evaluate(0.5), [0.5, 0.5, 0.5, 0.5]);
    }

    #[test]
    fn evaluates_independent_color_channel_curves() {
        let gradient = ColorGradientAsset {
            points: Vec::new(),
            red: Some(CurveAsset {
                points: vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)],
            }),
            green: Some(CurveAsset {
                points: vec![CurvePoint::new(0.25, 1.0), CurvePoint::new(0.75, 0.0)],
            }),
            blue: Some(CurveAsset {
                points: vec![CurvePoint::new(0.0, 0.25)],
            }),
            alpha: Some(CurveAsset {
                points: vec![CurvePoint::new(0.0, 1.0), CurvePoint::new(1.0, 0.0)],
            }),
            absolute_channels: true,
        };
        assert_eq!(gradient.evaluate(0.5), [0.5, 0.5, 0.25, 0.5]);
    }

    #[test]
    fn migrates_legacy_color_keyframes_to_independent_curves() {
        let mut gradient = ColorGradientAsset {
            points: vec![
                ColorGradientPoint::new(0.0, [1.0, 0.8, 0.6, 1.0]),
                ColorGradientPoint::new(1.0, [0.0, 0.2, 0.4, 0.0]),
            ],
            red: None,
            green: None,
            blue: None,
            alpha: None,
            absolute_channels: false,
        };
        gradient.materialize_channel_curves();

        assert!(gradient.points.is_empty());
        assert_eq!(gradient.evaluate(0.5), [0.5, 0.5, 0.5, 0.5]);
    }

    #[test]
    fn deserializes_legacy_color_gradient_assets() {
        #[derive(serde::Serialize)]
        struct LegacyColorGradient {
            points: Vec<ColorGradientPoint>,
        }
        let legacy = LegacyColorGradient {
            points: vec![
                ColorGradientPoint::new(0.0, [1.0, 0.5, 0.25, 1.0]),
                ColorGradientPoint::new(1.0, [0.0, 0.25, 0.5, 0.0]),
            ],
        };
        let text = ron::ser::to_string(&legacy).unwrap();
        let gradient: ColorGradientAsset = ron::de::from_str(&text).unwrap();

        assert!(!gradient.absolute_channels);
        assert_eq!(gradient.evaluate(0.5), [0.5, 0.375, 0.375, 0.5]);
    }
    #[test]
    fn migrates_legacy_renderer_material_settings() {
        let text = r#"
            (
                name: "Legacy",
                seed: 1,
                user_params: {},
                emitters: [
                    (
                        name: "Emitter",
                        track: Cpu,
                        capacity: 32,
                        modules: [],
                        renderer: (
                            kind: "mesh",
                            material: "legacy_fire",
                            blend_mode: "additive",
                            soft_particle: true,
                        ),
                    ),
                ],
            )
        "#;
        let mut effect: EffectAsset = ron::de::from_str(text).unwrap();
        effect.migrate_legacy_materials();

        let renderer = &effect.emitters[0].renderers[0];
        assert_ne!(renderer.material, "legacy_fire");
        let material = &effect.materials[&renderer.material];
        assert_eq!(material.blend_mode, "additive");
        assert!(material.soft_particle);
        assert!(material.texture_path.is_none());
    }

    #[test]
    fn detaches_renderers_that_reference_a_shared_material() {
        let mut effect = EffectAsset::default();
        let first = &mut effect.emitters[0].renderers[0];
        first.kind = "mesh".to_owned();
        first.material = "shared".to_owned();
        let mut second_renderer = RendererAsset::default();
        second_renderer.kind = "mesh".to_owned();
        second_renderer.material = "shared".to_owned();
        effect.emitters[0].renderers.push(second_renderer);
        effect.materials.insert(
            "shared".to_owned(),
            MaterialAsset {
                texture_path: Some("particle.png".to_owned()),
                tint: [0.2, 0.4, 0.6, 0.8],
                blend_mode: "additive".to_owned(),
                soft_particle: true,
                ..MaterialAsset::default()
            },
        );

        effect.migrate_legacy_materials();

        let renderers = &effect.emitters[0].renderers;
        assert_ne!(renderers[0].material, renderers[1].material);
        let first = &effect.materials[&renderers[0].material];
        let second = &effect.materials[&renderers[1].material];
        assert_eq!(first, second);
        effect
            .materials
            .get_mut(&renderers[0].material)
            .unwrap()
            .tint[0] = 0.9;
        assert_eq!(effect.materials[&renderers[1].material].tint[0], 0.2);
    }

    #[test]
    fn migration_removes_materials_from_non_mesh_renderers() {
        let mut effect = EffectAsset::default();
        let renderer = &mut effect.emitters[0].renderers[0];
        renderer.kind = "sprite".to_owned();
        renderer.material = "legacy_material".to_owned();
        effect
            .materials
            .insert("legacy_material".to_owned(), MaterialAsset::default());

        effect.migrate_legacy_materials();

        assert!(effect.emitters[0].renderers[0].material.is_empty());
        assert!(effect.materials.is_empty());
        assert!(validate_effect(&effect).is_ok());
    }

    #[test]
    fn stage2_material_defaults_roundtrip_and_validation() {
        let mut effect = EffectAsset::default();
        let mat = MaterialAsset {
            texture_path: Some("textures/spark.png".to_owned()),
            tint: [1.0, 0.8, 0.4, 1.0],
            blend_mode: "additive".to_owned(),
            soft_particle: true,
            fog_mode: FogMode::Soft,
            fog_axis: [0.0, 1.0],
            fog_aspect: 2.5,
            fog_inner_radius: 0.4,
            fog_exponent: 3.0,
            distance_fade: [1.0, 6.0],
            fog_bottom: 0.5,
            fog_top: 4.0,
            fog_feather: 0.4,
            fog_cone_angle: 25.0,
            fog_noise_scale: 5.0,
            fog_noise_strength: 0.7,
            fog_pulse_amplitude: 0.2,
            fog_pulse_frequency: 1.5,
            fog_pulse_speed: 0.8,
            fog_light_dir: [0.4, 0.0, 0.9],
            fog_light_color: [1.0, 0.9, 0.7],
            fog_light_strength: 0.8,
            fog_light_ambient: 0.35,
            fog_shadow_strength: 0.65,
            fog_gobo_strength: 0.7,
            fog_gobo_scale: 4.5,
            fog_gobo_scroll: [0.15, -0.25],
            fog_density: 2.0,
            fog_overlap_suppression: 0.5,
            emissive_intensity: 4.5,
            soft_distance: 0.75,
            sub_uv_tiles: [4, 2],
            uv_scroll: [0.2, -0.1],
            dissolve_amount: 0.35,
            dissolve_edge: 0.1,
        };
        effect.materials.insert("energy".to_owned(), mat.clone());
        assert!(validate_effect(&effect).is_ok());
        let ron_text = ron::ser::to_string(&effect).unwrap();
        let decoded: EffectAsset = ron::de::from_str(&ron_text).unwrap();
        assert_eq!(decoded.materials["energy"], mat);

        let mut bad = effect.clone();
        bad.materials.get_mut("energy").unwrap().blend_mode = "invalid_mode".to_owned();
        assert!(matches!(
            validate_effect(&bad),
            Err(AssetError::InvalidMaterial { .. })
        ));

        let mut bad_soft = effect.clone();
        bad_soft.materials.get_mut("energy").unwrap().soft_distance = 0.0;
        assert!(matches!(
            validate_effect(&bad_soft),
            Err(AssetError::InvalidMaterial { .. })
        ));

        let mut bad_sub = effect;
        bad_sub.materials.get_mut("energy").unwrap().sub_uv_tiles = [0, 2];
        assert!(matches!(
            validate_effect(&bad_sub),
            Err(AssetError::InvalidMaterial { .. })
        ));
    }

    #[test]
    fn runtime_dissolve_rewrites_only_sprite_material_slots() {
        let mut effect = EffectAsset::default();
        // 默认 renderer 的 material 名与 BTreeMap 里已有材质名相同，先确认
        // inline 材质优先：inline 改写不能顺带改掉共享的 materials 条目。
        effect.emitters[0].renderers[0].kind = "sprite".to_owned();
        effect.emitters[0].renderers[0].sprite_material = Some(MaterialAsset {
            dissolve_amount: 0.1,
            dissolve_edge: 0.25,
            ..MaterialAsset::default()
        });
        effect.materials.insert(
            "shared".to_owned(),
            MaterialAsset {
                dissolve_amount: 0.9,
                ..MaterialAsset::default()
            },
        );
        let mut second = EmitterAsset::default();
        second.renderers[0].kind = "sprite".to_owned();
        second.renderers[0].material = "shared".to_owned();
        second.renderers[0].blend_mode = "additive".to_owned();
        effect.emitters.push(second);

        assert_eq!(effect.set_sprite_dissolve(0.45, Some(0.3)).unwrap(), 2);
        assert_eq!(effect.sprite_dissolve_amount(), Some(0.45));
        assert_eq!(effect.materials["shared"].dissolve_amount, 0.45);
        assert_eq!(effect.materials["shared"].dissolve_edge, 0.3);
        let inline = effect.emitters[0].renderers[0]
            .sprite_material
            .as_ref()
            .unwrap();
        assert_eq!(inline.dissolve_amount, 0.45);
        assert_eq!(inline.dissolve_edge, 0.3);
        // edge=None 只改阈值，不动过渡带。
        assert_eq!(effect.set_sprite_dissolve(0.2, None).unwrap(), 2);
        assert_eq!(effect.materials["shared"].dissolve_edge, 0.3);

        for (amount, edge) in [
            (f32::NAN, None),
            (-0.1, None),
            (1.1, None),
            (0.5, Some(-1.0)),
        ] {
            assert!(effect.set_sprite_dissolve(amount, edge).is_err());
        }
        assert_eq!(effect.sprite_dissolve_amount(), Some(0.2));

        // 没有 sprite renderer 的效果必须报错，不静默成功。
        let mut no_sprite = EffectAsset::default();
        no_sprite.emitters[0].renderers[0].kind = "trail".to_owned();
        assert!(no_sprite
            .set_sprite_dissolve(0.5, None)
            .unwrap_err()
            .contains("no sprite renderer"));
    }

    #[test]
    fn b3_material_noise_and_pulse_fields_default_and_validate() {
        // 旧 RON 缺字段 → 默认值，旧资产零迁移。
        let legacy: MaterialAsset = ron::from_str(
            "(texture_path: None, tint: (1.0, 1.0, 1.0, 1.0), blend_mode: \"alpha\", soft_particle: true, emissive_intensity: 1.0, soft_distance: 0.5, sub_uv_tiles: (1, 1), uv_scroll: (0.0, 0.0), dissolve_amount: 0.0, dissolve_edge: 0.08)",
        )
        .unwrap();
        assert_eq!(legacy.fog_noise_scale, default_fog_noise_scale());
        assert_eq!(legacy.fog_noise_strength, default_fog_noise_strength());
        assert_eq!(legacy.fog_pulse_amplitude, 0.0);
        assert_eq!(legacy.fog_pulse_frequency, 1.0);
        assert_eq!(legacy.fog_pulse_speed, 1.0);
        // B4 旧资产零迁移：光照字段取中性默认。
        assert_eq!(legacy.fog_light_strength, 0.0);
        assert_eq!(legacy.fog_light_ambient, 1.0);
        assert_eq!(legacy.fog_light_dir, [0.0, 0.0, 1.0]);
        assert_eq!(legacy.fog_light_color, [1.0, 1.0, 1.0]);
        // B6 旧资产零迁移：阴影强度默认 0（不采样阴影）。
        assert_eq!(legacy.fog_shadow_strength, 0.0);
        // B7b 旧资产零迁移：gobo 默认关闭，scale/scroll 为默认。
        assert_eq!(legacy.fog_gobo_strength, 0.0);
        assert_eq!(legacy.fog_gobo_scale, default_fog_gobo_scale());
        assert_eq!(legacy.fog_gobo_scroll, [0.0, 0.0]);

        // 显式 NoiseCarved + pulse 往返一致。
        let mut effect = EffectAsset::default();
        let mat = MaterialAsset {
            fog_mode: FogMode::NoiseCarved,
            fog_noise_scale: 6.0,
            fog_noise_strength: 0.85,
            fog_pulse_amplitude: 0.3,
            fog_pulse_frequency: 2.0,
            fog_pulse_speed: 1.5,
            uv_scroll: [0.4, 0.2],
            ..MaterialAsset::default()
        };
        effect.materials.insert("noise".to_owned(), mat.clone());
        assert!(validate_effect(&effect).is_ok());
        let text = ron::to_string(&effect).unwrap();
        let decoded: EffectAsset = ron::from_str(&text).unwrap();
        assert_eq!(decoded.materials["noise"], mat);
        assert_eq!(
            decoded.materials["noise"].effective_fog_mode(),
            FogMode::NoiseCarved
        );

        // 越界校验。
        for (field, value) in [
            ("scale", 100.0),
            ("strength", 2.0),
            ("amp", -1.0),
            ("freq", -1.0),
            ("speed", 100.0),
        ] {
            let mut bad = effect.clone();
            let m = bad.materials.get_mut("noise").unwrap();
            match field {
                "scale" => m.fog_noise_scale = value,
                "strength" => m.fog_noise_strength = value,
                "amp" => m.fog_pulse_amplitude = value,
                "freq" => m.fog_pulse_frequency = value,
                _ => m.fog_pulse_speed = value,
            }
            assert!(
                matches!(
                    validate_effect(&bad),
                    Err(AssetError::InvalidMaterial { .. })
                ),
                "{field} 越界应报错"
            );
        }
    }

    #[test]
    fn b4_material_lighting_fields_default_roundtrip_and_validate() {
        let mut effect = EffectAsset::default();
        let mat = MaterialAsset {
            fog_light_dir: [0.6, 0.2, 0.8],
            fog_light_color: [1.0, 0.85, 0.6],
            fog_light_strength: 1.2,
            fog_light_ambient: 0.4,
            ..MaterialAsset::default()
        };
        effect.materials.insert("lit".to_owned(), mat.clone());
        assert!(validate_effect(&effect).is_ok());
        let text = ron::to_string(&effect).unwrap();
        let decoded: EffectAsset = ron::from_str(&text).unwrap();
        assert_eq!(decoded.materials["lit"], mat);

        // 越界：零向量方向 / NaN 颜色 / 超范围强度与环境光。
        for field in ["dir_zero", "dir_nan", "color_neg", "strength", "ambient"] {
            let mut bad = effect.clone();
            let m = bad.materials.get_mut("lit").unwrap();
            match field {
                "dir_zero" => m.fog_light_dir = [0.0, 0.0, 0.0],
                "dir_nan" => m.fog_light_dir = [f32::NAN, 0.0, 1.0],
                "color_neg" => m.fog_light_color = [-1.0, 1.0, 1.0],
                "strength" => m.fog_light_strength = 5.0,
                _ => m.fog_light_ambient = 9.0,
            }
            assert!(
                matches!(
                    validate_effect(&bad),
                    Err(AssetError::InvalidMaterial { .. })
                ),
                "{field} 越界应报错"
            );
        }
    }

    #[test]
    fn fog_mode_legacy_soft_particle_and_explicit_modes() {
        // 旧资产：只有 soft_particle，等价 Soft。
        let legacy: MaterialAsset = ron::from_str(
            "(texture_path: None, tint: (1.0, 1.0, 1.0, 1.0), blend_mode: \"alpha\", soft_particle: true, emissive_intensity: 1.0, soft_distance: 0.5, sub_uv_tiles: (1, 1), uv_scroll: (0.0, 0.0), dissolve_amount: 0.0, dissolve_edge: 0.08)",
        )
        .unwrap();
        assert_eq!(legacy.fog_mode, FogMode::None);
        assert_eq!(legacy.effective_fog_mode(), FogMode::Soft);

        // 新资产：显式模式优先于旧标记。
        let mut explicit = MaterialAsset::default();
        explicit.fog_mode = FogMode::Directional;
        explicit.fog_axis = [1.0, 0.0];
        explicit.soft_particle = false;
        let text = ron::to_string(&explicit).unwrap();
        let back: MaterialAsset = ron::from_str(&text).unwrap();
        assert_eq!(back.effective_fog_mode(), FogMode::Directional);
        assert_eq!(back.fog_axis, [1.0, 0.0]);
        assert!(text.contains("directional"));

        let mut effect = EffectAsset::default();
        let mut bad_axis = explicit.clone();
        bad_axis.fog_axis = [0.0, 0.0];
        effect.materials.insert("fog".to_owned(), bad_axis);
        assert!(matches!(
            validate_effect(&effect),
            Err(AssetError::InvalidMaterial { .. })
        ));
    }
}

#[cfg(test)]
mod sample_filament_verification {
    use super::FogMode;

    /// 样例库 filament.ron 必须可加载（FX-21A 成果收录版的回归保护）。
    #[test]
    fn filament_sample_loads_with_three_filament_layers() {
        let path = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/effects/filament.ron"
        ));
        let effect = super::load_effect(path).expect("filament.ron should load");
        assert_eq!(effect.name, "FX21A Energy Filaments");
        for id in ["filaments_outer", "filaments_mid", "filaments_inner"] {
            assert!(
                effect.emitters.iter().any(|e| e.id == id),
                "missing emitter {id}"
            );
        }
    }

    /// B3 样例库 fog_noise.ron 必须可加载且保留噪声/脉动参数。
    #[test]
    fn fog_noise_sample_loads_with_noise_and_pulse_params() {
        let path = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/effects/fog_noise.ron"
        ));
        let effect = super::load_effect(path).expect("fog_noise.ron should load");
        let fog = effect
            .emitters
            .iter()
            .find(|e| e.id == "fog_gpu_core")
            .expect("fog emitter")
            .renderers
            .iter()
            .find_map(|r| r.sprite_material.as_ref())
            .expect("sprite material");
        assert_eq!(fog.effective_fog_mode(), FogMode::NoiseCarved);
        assert!(fog.fog_noise_scale > 0.0);
        assert!(fog.fog_noise_strength > 0.0);
        assert!(fog.fog_pulse_amplitude > 0.0);
        assert!(fog.uv_scroll[0] != 0.0 || fog.uv_scroll[1] != 0.0);
    }

    /// B4 样例库 fog_lit.ron 必须可加载且保留受光参数。
    #[test]
    fn fog_lit_sample_loads_with_lighting_params() {
        let path = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/effects/fog_lit.ron"
        ));
        let effect = super::load_effect(path).expect("fog_lit.ron should load");
        let fog = effect
            .emitters
            .iter()
            .find(|e| e.id == "fog_gpu_core")
            .expect("fog emitter")
            .renderers
            .iter()
            .find_map(|r| r.sprite_material.as_ref())
            .expect("sprite material");
        assert_eq!(fog.effective_fog_mode(), FogMode::Soft);
        assert!(fog.fog_light_strength > 0.0, "受光强度应启用");
        assert!(fog.fog_light_ambient < 1.0, "环境光应低于中性以突显方向性");
        assert!(fog.fog_light_dir[0] > 0.0, "光方向应偏右");
    }

    #[test]
    fn b12_density_budget_material_zero_migration_and_validation() {
        // 缺字段的旧材质反序列化后逐位回到默认，不改变 additive 行为。
        let legacy: super::MaterialAsset =
            ron::de::from_str(r#"(blend_mode:"additive", fog_mode:soft)"#).unwrap();
        assert_eq!(legacy.fog_density, super::default_fog_density());
        assert_eq!(
            legacy.fog_overlap_suppression,
            super::default_fog_overlap_suppression()
        );

        let mut bad = super::MaterialAsset::default();
        bad.fog_density = f32::NAN;
        assert!(super::validate_material("b12", &bad).is_err());
        bad.fog_density = 9.0;
        assert!(super::validate_material("b12", &bad).is_err());
        bad.fog_density = 2.5;
        bad.fog_overlap_suppression = 0.8;
        assert!(super::validate_material("b12", &bad).is_ok());

        // 非零迁移时 serde 不写出默认字段。
        let text = ron::ser::to_string(&bad).unwrap();
        assert!(text.contains("fog_density"));
        assert!(text.contains("fog_overlap_suppression"));
        let plain = ron::ser::to_string(&super::MaterialAsset::default()).unwrap();
        assert!(!plain.contains("fog_density"));
        assert!(!plain.contains("fog_overlap_suppression"));
    }

    #[test]
    fn trail_only_samples_load_and_validate() {
        for name in ["filament_trail_only.ron", "filament_trail_with_body.ron"] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/effects")
                .join(name);
            let effect = super::load_effect(&path)
                .unwrap_or_else(|error| panic!("{name} should load: {error}"));
            super::validate_effect(&effect)
                .unwrap_or_else(|error| panic!("{name} should validate: {error}"));
            let emitter = &effect.emitters[0];
            assert!(emitter
                .modules
                .iter()
                .any(|module| module.id == "velocity_field"));
            let trail = emitter
                .renderers
                .iter()
                .find(|renderer| renderer.kind == "trail")
                .expect("trail renderer");
            assert_eq!(trail.trail_only, name == "filament_trail_only.ron");
        }
    }

    #[test]
    fn trail_only_field_zero_migration_and_round_trip() {
        // 旧资产缺字段 → false，本体光点行为完全不变。
        let legacy: super::RendererAsset = ron::from_str("(kind:\"trail\", enabled:true)").unwrap();
        assert!(!legacy.trail_only);

        let mut trail = super::RendererAsset::default();
        trail.kind = "trail".to_owned();
        trail.trail_only = true;
        let text = ron::ser::to_string(&trail).unwrap();
        assert!(text.contains("trail_only"));
        let back: super::RendererAsset = ron::from_str(&text).unwrap();
        assert!(back.trail_only);

        let plain = ron::ser::to_string(&super::RendererAsset::default()).unwrap();
        assert!(!plain.contains("trail_only"), "默认不写出新字段");
    }

    #[test]
    fn emitter_hides_body_for_trail_only_and_body_less_emitters() {
        let mut emitter = super::EmitterAsset::default();
        assert!(!emitter.hides_particle_body(), "默认 sprite 本体应可见");

        let mut trail = super::RendererAsset::default();
        trail.kind = "trail".to_owned();
        emitter.renderers.push(trail.clone());
        assert!(
            !emitter.hides_particle_body(),
            "sprite + trail 默认仍是本体 + 拖尾"
        );

        emitter.renderers[1].trail_only = true;
        assert!(emitter.hides_particle_body(), "纯拖尾开关应压制本体");
        emitter.renderers[1].enabled = false;
        assert!(!emitter.hides_particle_body(), "开关随 renderer 禁用而失效");

        // 另一种自然口径：禁用 sprite，只剩 trail renderer。
        emitter.renderers[0].enabled = false;
        emitter.renderers[1].enabled = true;
        emitter.renderers[1].trail_only = false;
        assert!(
            emitter.hides_particle_body(),
            "只有 trail 时不应凭空补画本体"
        );
    }
}
