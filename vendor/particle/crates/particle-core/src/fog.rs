//! 雾类型定义：编辑器预览与引擎渲染共用同一套语义。
//!
//! `FogMode` 是材质级的渲染模式，描述纹理 sprite 的 alpha 如何随形状衰减。
//! 旧资产只有 `soft_particle: bool`，加载时等价映射为 [`FogMode::Soft`]，
//! 因此新字段不改变已有资产的行为。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FogMode {
    /// 不启用雾形状衰减（普通 sprite）。
    #[default]
    None,
    /// 软粒子雾：中心到边缘平滑淡出，配合深度软相交（引擎侧）。
    Soft,
    /// 线性雾：alpha 随半径线性降到 0，边界清晰但过渡均匀。
    Linear,
    /// 定向雾幕：alpha 沿 `fog_axis` 方向线性变化，形成雾墙/雾带。
    Directional,
    /// 各向异性雾：椭圆衰减，长轴沿 `fog_axis`，宽高比 `fog_aspect`（>=1）。
    Anisotropic,
    /// 环形雾：`fog_inner_radius` 内透明，向边缘线性升满再随外缘衰减。
    Ring,
    /// 高度带雾：粒子世界 Y 在 [fog_bottom, fog_top] 内可见，带外羽化。
    /// 引擎用真实世界 Y；编辑器无世界概念，用 quad 局部 y 映射虚拟带近似。
    Height,
    /// 聚光锥雾：从 quad 中心沿 `fog_axis` 张开的楔形，半角 `fog_cone_angle`。
    Conical,
    /// 噪声侵蚀雾：径向软边 × 确定性 2D 值噪声，噪声阈值随 `uv_scroll` 与时间滚动，
    /// 产生云雾"翻涌"质感；`fog_noise_scale` 控频率、`fog_noise_strength` 控侵蚀强度。
    NoiseCarved,
}

impl FogMode {
    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    /// 传给引擎 shader 的模式编号（0 = 关闭）。
    pub fn as_index(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Soft => 1,
            Self::Linear => 2,
            Self::Directional => 3,
            Self::Anisotropic => 4,
            Self::Ring => 5,
            Self::Height => 6,
            Self::Conical => 7,
            Self::NoiseCarved => 8,
        }
    }

    pub fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Soft,
            2 => Self::Linear,
            3 => Self::Directional,
            4 => Self::Anisotropic,
            5 => Self::Ring,
            6 => Self::Height,
            7 => Self::Conical,
            8 => Self::NoiseCarved,
            _ => Self::None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Soft => "Soft particle",
            Self::Linear => "Linear radial",
            Self::Directional => "Directional sheet",
            Self::Anisotropic => "Anisotropic oval",
            Self::Ring => "Ring band",
            Self::Height => "Height band",
            Self::Conical => "Spot cone",
            Self::NoiseCarved => "Noise carved",
        }
    }

    pub const ALL: [Self; 9] = [
        Self::None,
        Self::Soft,
        Self::Linear,
        Self::Directional,
        Self::Anisotropic,
        Self::Ring,
        Self::Height,
        Self::Conical,
        Self::NoiseCarved,
    ];

    /// 是否使用 `fog_exponent` 幂参数（新模式；Soft 继续走 soft_distance）。
    pub fn uses_exponent(self) -> bool {
        matches!(self, Self::Anisotropic | Self::Ring)
    }

    /// 是否使用 `fog_axis` 方向轴。
    pub fn uses_axis(self) -> bool {
        matches!(self, Self::Directional | Self::Anisotropic | Self::Conical)
    }

    /// 是否需要粒子世界 Y（引擎从顶点阶段传入；编辑器用局部 y 近似）。
    pub fn uses_world_y(self) -> bool {
        matches!(self, Self::Height)
    }

    /// UI 分组：径向 / 带状 / 锥面 / 侵蚀，便于模式数量膨胀时定位。
    pub fn group(self) -> &'static str {
        match self {
            Self::None => "off",
            Self::Soft | Self::Linear | Self::Anisotropic | Self::Ring => "radial",
            Self::Directional | Self::Height => "band",
            Self::Conical => "cone",
            Self::NoiseCarved => "noise",
        }
    }
}

pub fn default_fog_axis() -> [f32; 2] {
    [0.0, 1.0]
}

pub fn is_default_fog_axis(axis: &[f32; 2]) -> bool {
    *axis == default_fog_axis()
}

pub fn default_fog_aspect() -> f32 {
    1.0
}

pub fn is_default_fog_aspect(aspect: &f32) -> bool {
    *aspect == default_fog_aspect()
}

pub fn default_fog_inner_radius() -> f32 {
    0.5
}

pub fn is_default_fog_inner_radius(radius: &f32) -> bool {
    *radius == default_fog_inner_radius()
}

pub fn default_fog_exponent() -> f32 {
    2.0
}

pub fn is_default_fog_exponent(exponent: &f32) -> bool {
    *exponent == default_fog_exponent()
}

pub fn default_distance_fade() -> [f32; 2] {
    [0.0, 0.0]
}

pub fn is_default_distance_fade(fade: &[f32; 2]) -> bool {
    *fade == default_distance_fade()
}

/// 高度带下界（默认 0）。
pub fn default_fog_bottom() -> f32 {
    0.0
}

pub fn is_default_fog_bottom(v: &f32) -> bool {
    *v == default_fog_bottom()
}

/// 高度带上界（默认 3）。
pub fn default_fog_top() -> f32 {
    3.0
}

pub fn is_default_fog_top(v: &f32) -> bool {
    *v == default_fog_top()
}

/// 聚光锥半角（度，默认 30）。
pub fn default_fog_cone_angle() -> f32 {
    30.0
}

pub fn is_default_fog_cone_angle(v: &f32) -> bool {
    *v == default_fog_cone_angle()
}

/// 高度带羽化宽度（世界单位，默认 0.35）。
pub fn default_fog_feather() -> f32 {
    0.35
}

pub fn is_default_fog_feather(v: &f32) -> bool {
    *v == default_fog_feather()
}

/// NoiseCarved 噪声频率（默认 4，相对 quad 局部坐标 [-1,1]）。
pub fn default_fog_noise_scale() -> f32 {
    4.0
}

pub fn is_default_fog_noise_scale(v: &f32) -> bool {
    *v == default_fog_noise_scale()
}

/// NoiseCarved 侵蚀强度（默认 0.6，0=关闭，1=强侵蚀）。
pub fn default_fog_noise_strength() -> f32 {
    0.6
}

pub fn is_default_fog_noise_strength(v: &f32) -> bool {
    *v == default_fog_noise_strength()
}

/// 呼吸脉动幅度（默认 0 = 关闭）。
pub fn default_fog_pulse_amplitude() -> f32 {
    0.0
}

pub fn is_default_fog_pulse_amplitude(v: &f32) -> bool {
    *v == default_fog_pulse_amplitude()
}

/// 呼吸脉动频率（周期/秒·粒子年龄，默认 1）。
pub fn default_fog_pulse_frequency() -> f32 {
    1.0
}

pub fn is_default_fog_pulse_frequency(v: &f32) -> bool {
    *v == default_fog_pulse_frequency()
}

/// 呼吸脉动时间速度（周期/秒·世界时间，默认 1）。
pub fn default_fog_pulse_speed() -> f32 {
    1.0
}

pub fn is_default_fog_pulse_speed(v: &f32) -> bool {
    *v == default_fog_pulse_speed()
}

/// B4 受光方向：billboard 局部空间，z 轴指向观察者，默认正对光源 (0,0,1)。
pub fn default_fog_light_dir() -> [f32; 3] {
    [0.0, 0.0, 1.0]
}

pub fn is_default_fog_light_dir(v: &[f32; 3]) -> bool {
    *v == default_fog_light_dir()
}

/// B4 受光颜色：默认白，乘到受光亮度上。
pub fn default_fog_light_color() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

pub fn is_default_fog_light_color(v: &[f32; 3]) -> bool {
    *v == default_fog_light_color()
}

/// B4 受光强度（默认 0 = 关闭，旧资产零迁移）。
pub fn default_fog_light_strength() -> f32 {
    0.0
}

pub fn is_default_fog_light_strength(v: &f32) -> bool {
    *v == default_fog_light_strength()
}

/// B4 环境光基底（默认 1，与无受光时一致）。
pub fn default_fog_light_ambient() -> f32 {
    1.0
}

pub fn is_default_fog_light_ambient(v: &f32) -> bool {
    *v == default_fog_light_ambient()
}

/// B12 emitter 级密度预算：alpha 的线性乘子（默认 1 = 旧行为）。
pub fn default_fog_density() -> f32 {
    1.0
}

pub fn is_default_fog_density(v: &f32) -> bool {
    *v == default_fog_density()
}

/// B12 超叠抑制：0 = 关闭（旧行为），1 = 满额软上限。
pub fn default_fog_overlap_suppression() -> f32 {
    0.0
}

pub fn is_default_fog_overlap_suppression(v: &f32) -> bool {
    *v == default_fog_overlap_suppression()
}

/// B1 雾形状参数：编辑器预览与引擎 shader 共用的连续参数集。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FogShapeParams {
    /// Soft 模式的软度（旧参数，仅 Soft 使用）。
    pub soft_distance: f32,
    /// Anisotropic / Ring 的衰减幂：1 近似线性，越大越聚焦。
    pub fog_exponent: f32,
    /// Anisotropic 椭圆宽高比（长轴/短轴，>= 1，长轴沿 fog_axis）。
    pub fog_aspect: f32,
    /// Ring 内透明半径比（0..0.95）。
    pub fog_inner_radius: f32,
    /// Height 高度带下界（世界 Y）。
    pub fog_bottom: f32,
    /// Height 高度带上界（世界 Y）。
    pub fog_top: f32,
    /// Height 带边缘羽化宽度（世界单位）。
    pub fog_feather: f32,
    /// Conical 聚光锥半角（度）。
    pub fog_cone_angle: f32,
    /// NoiseCarved 噪声频率（quad 局部坐标内的格子数）。
    pub fog_noise_scale: f32,
    /// NoiseCarved 侵蚀强度（0=不侵蚀，1=强侵蚀）。
    pub fog_noise_strength: f32,
    /// 呼吸脉动幅度（0=关闭）。
    pub fog_pulse_amplitude: f32,
    /// 呼吸脉动频率（每粒子年龄秒的周期数）。
    pub fog_pulse_frequency: f32,
    /// 呼吸脉动时间项速度（每世界时间秒的周期数）。
    pub fog_pulse_speed: f32,
    /// 噪声/纹理滚动速度（uv 每秒偏移，同时驱动 NoiseCarved 噪声相位）。
    pub uv_scroll: [f32; 2],
    /// B4 点光方向（billboard 局部空间，归一化后使用，z 朝观察者）。
    pub fog_light_dir: [f32; 3],
    /// B4 点光颜色（线性乘到受光分量）。
    pub fog_light_color: [f32; 3],
    /// B4 点光强度（0=关闭受光）。
    pub fog_light_strength: f32,
    /// B4 环境光基底（无受光方向时的最低亮度，默认 1）。
    pub fog_light_ambient: f32,
    /// B6 引擎级联阴影图对雾 alpha 的削弱强度（默认 0 = 关闭）。
    /// 编辑器无阴影图，用 `FogAnim.shadow_visibility` 模拟可见度。
    pub fog_shadow_strength: f32,
    /// B7b Gobo 投影强度（默认 0 = 关闭）。
    /// 引擎用方向光光空间 uv 采样棋盘图案；编辑器用 quad 局部 uv 近似。
    pub fog_gobo_strength: f32,
    /// B7b Gobo 棋盘平铺频率（默认 3）。
    pub fog_gobo_scale: f32,
    /// B7b Gobo 滚动速度（默认 [0,0]）。
    pub fog_gobo_scroll: [f32; 2],
    /// B12 emitter 级密度预算（alpha 乘子，默认 1 = 旧行为）。
    pub fog_density: f32,
    /// B12 超叠抑制（0 = 关闭，>0 对每片 alpha 做有理软上限）。
    pub fog_overlap_suppression: f32,
}

impl Default for FogShapeParams {
    fn default() -> Self {
        Self {
            soft_distance: 0.5,
            fog_exponent: default_fog_exponent(),
            fog_aspect: default_fog_aspect(),
            fog_inner_radius: default_fog_inner_radius(),
            fog_bottom: default_fog_bottom(),
            fog_top: default_fog_top(),
            fog_feather: default_fog_feather(),
            fog_cone_angle: default_fog_cone_angle(),
            fog_noise_scale: default_fog_noise_scale(),
            fog_noise_strength: default_fog_noise_strength(),
            fog_pulse_amplitude: default_fog_pulse_amplitude(),
            fog_pulse_frequency: default_fog_pulse_frequency(),
            fog_pulse_speed: default_fog_pulse_speed(),
            uv_scroll: [0.0, 0.0],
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
        }
    }
}

/// 统一雾形状衰减公式：编辑器预览与引擎 WGSL 使用同一语义。
///
/// `x, y` 是 quad 局部坐标（[-1, 1]，中心为原点）。返回 [0, 1] 的 alpha 乘子。
/// 各模式公式（与 `gpu_particle.wgsl` 的 fog_shape 分支一一对应）：
/// - None: 1.0
/// - Soft: `(1 - r^2) ^ (1.15 - 0.2·soft_distance)`，径向平滑淡出
/// - Linear: `clamp(1 - r)`
/// - Directional: `clamp(0.5 - dot(uv, axis)·0.5)`
/// - Anisotropic: 椭圆 `r2 = along^2 + (side·aspect)^2`（长轴沿 axis，长半轴=1），
///   衰减 `(1 - r2)^fog_exponent`
/// - Ring: `t = clamp((r - inner)/(1 - inner))`，带状 `(|1 - 2t|)^fog_exponent`
/// - Height: 高度带 × quad 径向软边（高度坐标由调用方给出，见 `fog_shape_alpha_world`）
/// - Conical: 从中心沿 axis 张开的楔形，半角 `fog_cone_angle` × 径向软边
pub fn fog_shape_alpha(
    x: f32,
    y: f32,
    mode: FogMode,
    axis: [f32; 2],
    params: &FogShapeParams,
) -> f32 {
    fog_shape_alpha_impl(x, y, y, 0.0, mode, axis, params)
}

/// 带时间的雾形状：NoiseCarved 的噪声相位随 `time × uv_scroll` 滚动；
/// 其余模式与 [`fog_shape_alpha`] 完全一致。编辑器动画预览用此函数。
pub fn fog_shape_alpha_animated(
    x: f32,
    y: f32,
    time: f32,
    mode: FogMode,
    axis: [f32; 2],
    params: &FogShapeParams,
) -> f32 {
    fog_shape_alpha_impl(x, y, y, time, mode, axis, params)
}

/// 带世界 Y 的雾形状：引擎用粒子真实世界高度计算 Height 带；其余模式忽略 world_y。
/// 编辑器无世界坐标，`fog_shape_alpha` 用局部 y 作虚拟高度，语义与端上一致。
pub fn fog_shape_alpha_world(
    x: f32,
    y: f32,
    world_y: f32,
    mode: FogMode,
    axis: [f32; 2],
    params: &FogShapeParams,
) -> f32 {
    fog_shape_alpha_impl(x, y, world_y, 0.0, mode, axis, params)
}

fn fog_shape_alpha_impl(
    x: f32,
    y: f32,
    height_coord: f32,
    time: f32,
    mode: FogMode,
    axis: [f32; 2],
    params: &FogShapeParams,
) -> f32 {
    match mode {
        FogMode::None => 1.0,
        FogMode::Soft => soft_falloff_at(x.hypot(y), params.soft_distance),
        FogMode::Linear => (1.0 - x.hypot(y)).clamp(0.0, 1.0),
        FogMode::Directional => {
            let length = axis[0].hypot(axis[1]);
            if length <= 1.0e-4 {
                return 1.0;
            }
            let projected = (x * axis[0] + y * axis[1]) / length;
            (0.5 - projected * 0.5).clamp(0.0, 1.0)
        }
        FogMode::Anisotropic => {
            let length = axis[0].hypot(axis[1]);
            if length <= 1.0e-4 {
                return 1.0;
            }
            let ax = axis[0] / length;
            let ay = axis[1] / length;
            // 长轴方向投影与垂直方向投影。
            let along = x * ax + y * ay;
            let side = -x * ay + y * ax;
            let aspect = params.fog_aspect.max(1.0);
            let r2 = along * along + side * side * aspect * aspect;
            (1.0 - r2)
                .clamp(0.0, 1.0)
                .powf(params.fog_exponent.max(1.0e-2))
        }
        FogMode::Ring => {
            let r = x.hypot(y);
            let inner = params.fog_inner_radius.clamp(0.0, 0.95);
            let t = ((r - inner) / (1.0 - inner).max(1.0e-4)).clamp(0.0, 1.0);
            (1.0 - (2.0 * t - 1.0).abs()).powf(params.fog_exponent.max(1.0e-2))
        }
        FogMode::Height => {
            // 高度带：带内 1，带外按 feather 平滑羽化。乘径向软边避免 quad 硬边。
            let band = height_band_at(height_coord, params);
            let radial = soft_falloff_at(x.hypot(y), params.soft_distance);
            band * radial
        }
        FogMode::Conical => {
            // 聚光锥：从中心沿 axis 方向的楔形。along>0 半平面内按半角张开。
            let length = axis[0].hypot(axis[1]);
            if length <= 1.0e-4 {
                return soft_falloff_at(x.hypot(y), params.soft_distance);
            }
            let ax = axis[0] / length;
            let ay = axis[1] / length;
            let along = x * ax + y * ay;
            let side = (-x * ay + y * ax).abs();
            let half_angle = params.fog_cone_angle.clamp(1.0, 89.0).to_radians();
            let slope = half_angle.tan();
            let cone = if along <= 0.0 {
                0.0
            } else {
                // 锥内 1，锥外线性羽化到 0；沿轴向远端自然收窄。
                let edge = along * slope;
                1.0 - (side / edge.max(1.0e-4)).clamp(0.0, 1.0)
            };
            cone * soft_falloff_at(x.hypot(y), params.soft_distance)
        }
        FogMode::NoiseCarved => {
            // 径向软边 × 侵蚀遮罩：噪声值落在阈值之下时按平滑阶跃挖空。
            // 噪声采样坐标 = 局部 uv × scale + uv_scroll × time（翻涌）。
            let radial = soft_falloff_at(x.hypot(y), params.soft_distance);
            radial * fog_noise_alpha(x, y, time, params)
        }
    }
}

/// 确定性 2D 值噪声侵蚀遮罩，返回 [0,1]：1=完整保留，0=被侵蚀挖空。
///
/// 使用整数格点 hash + 双线性平滑插值（无纹理依赖、无随机数状态），
/// 与 `gpu_particle.wgsl::fog_noise_alpha` 逐字对应。噪声采样点随
/// `uv_scroll × time` 平移，得到翻涌/流动感；`fog_noise_strength=0` 时恒为 1。
pub fn fog_noise_alpha(x: f32, y: f32, time: f32, params: &FogShapeParams) -> f32 {
    let strength = params.fog_noise_strength.clamp(0.0, 1.0);
    if strength <= 0.0 {
        return 1.0;
    }
    let scale = params.fog_noise_scale.max(0.01);
    let sx = x * scale + params.uv_scroll[0] * time * scale;
    let sy = y * scale + params.uv_scroll[1] * time * scale;
    let n = value_noise(sx, sy);
    // 值噪声双线性插值把极值收敛到中位附近，先做对比度拉伸还原 0..1 全幅。
    let n = (n - 0.5) * 2.2 + 0.5;
    // 阈值随 strength 上升：低 strength 几乎全保留，高 strength 大部分挖空。
    // strength=0 时阈值 -0.5 → 遮罩恒 1（与早退一致）。
    let threshold = strength - 0.5;
    let feather = 0.3_f32;
    smoothstep(threshold - feather, threshold + feather, n)
}

/// 呼吸脉动亮度乘子，返回约 [1-amp, 1+amp]。
///
/// `brightness = 1 + amp·cos(TAU·(age·freq − speed·t))`，与 trail pulse
/// 同一公式（trail 用弧长，这里用粒子年龄）。amp=0 时恒为 1。
pub fn fog_pulse_brightness(age: f32, time: f32, params: &FogShapeParams) -> f32 {
    let amp = params.fog_pulse_amplitude;
    if amp <= 0.0 {
        return 1.0;
    }
    let phase =
        std::f32::consts::TAU * (age * params.fog_pulse_frequency - params.fog_pulse_speed * time);
    1.0 + amp * phase.cos()
}

/// B4 受光 RGB 乘子，返回 3 通道乘子（直接乘到 RGB 上）。
///
/// billboard 球面假法线：`n = normalize(x, y, sqrt(1 - clamp(x²+y²,0,1)))`，
/// 与点光方向 `L` 做 `N·L`，亮度 `ambient + strength·max(N·L,0)`，再乘光色。
/// 这是材质级的 RGB 调制，可叠加在任意雾模式上（不新增 FogMode）。
/// 默认 strength=0、ambient=1、光色白 → 乘子恒 (1,1,1)，旧资产零迁移。
/// 与 `gpu_particle.wgsl::fog_lighting_rgb` 逐字对应。
pub fn fog_lighting_rgb(x: f32, y: f32, params: &FogShapeParams) -> [f32; 3] {
    let r2 = (x * x + y * y).clamp(0.0, 1.0);
    let nz = (1.0 - r2).sqrt();
    // 假法线已近似单位长度；显式归一化保证 x²+y²>1 的四角也落在半球边缘。
    let len = (x * x + y * y + nz * nz).sqrt().max(1.0e-4);
    let nx = x / len;
    let ny = y / len;
    let nz = nz / len;
    let d = params.fog_light_dir;
    let dl = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let ndl = if dl > 1.0e-4 {
        ((nx * d[0] + ny * d[1] + nz * d[2]) / dl).max(0.0)
    } else {
        0.0
    };
    let bright = params.fog_light_ambient + params.fog_light_strength * ndl;
    [
        params.fog_light_color[0] * bright,
        params.fog_light_color[1] * bright,
        params.fog_light_color[2] * bright,
    ]
}

/// B6 L2 雾受阴影强度（默认 0 = 关闭，旧资产零迁移）。
pub fn default_fog_shadow_strength() -> f32 {
    0.0
}

pub fn is_default_fog_shadow_strength(v: &f32) -> bool {
    *v == default_fog_shadow_strength()
}

/// B6 L2 阴影：把引擎采到的阴影可见度 `visibility`∈[0,1] 混进雾 alpha 乘子。
///
/// `visibility=1`（受光）→ 乘子恒 1；`visibility=0`（全影）→ 乘子 `1-strength`。
/// `strength=0`（默认）→ 乘子恒 1，旧资产零迁移；强度只削弱雾、不抬亮，故限 0..=1。
/// 与 `gpu_particle.wgsl::fog_shadow_alpha` 逐字对应。
pub fn fog_shadow_alpha(visibility: f32, strength: f32) -> f32 {
    let s = strength.clamp(0.0, 1.0);
    let v = visibility.clamp(0.0, 1.0);
    1.0 + s * (v - 1.0)
}

/// B12 emitter 级密度预算 + 超叠抑制。与引擎 `gpu_particle.wgsl::fog_density_alpha` 逐字对应。
///
/// `density` 是材质级 alpha 乘子；`suppression` 对预算后的每片光学厚度 `raw` 做
/// 有理软上限 `raw / (1 + s·raw)`。对 N 片重叠的 additive 合成，期望累积约
/// `N·density·a / (1 + suppression·density·a)`——`density` 调「多少片糊成一片」，
/// `suppression` 在高重叠区压缩增量，低重叠（raw→0）时近似不变。
///
/// 默认 `density=1`、`suppression=0` 时逐位返回输入 alpha，旧资产零迁移。
pub fn fog_density_alpha(alpha: f32, density: f32, suppression: f32) -> f32 {
    let raw = alpha.clamp(0.0, 1.0) * density.max(0.0);
    let s = suppression.clamp(0.0, 1.0);
    if s <= 0.0 {
        raw.clamp(0.0, 1.0)
    } else {
        (raw / (1.0 + s * raw)).clamp(0.0, 1.0)
    }
}

/// B7b Gobo 投影强度（默认 0 = 关闭，旧资产零迁移）。
pub fn default_fog_gobo_strength() -> f32 {
    0.0
}

pub fn is_default_fog_gobo_strength(v: &f32) -> bool {
    *v == default_fog_gobo_strength()
}

/// B7b Gobo 棋盘平铺频率（光空间 uv 的格子数，默认 3）。
pub fn default_fog_gobo_scale() -> f32 {
    3.0
}

pub fn is_default_fog_gobo_scale(v: &f32) -> bool {
    *v == default_fog_gobo_scale()
}

/// B7b Gobo 滚动速度（每秒光空间 uv 偏移，默认 [0,0] 静止）。
pub fn default_fog_gobo_scroll() -> [f32; 2] {
    [0.0, 0.0]
}

pub fn is_default_fog_gobo_scroll(v: &[f32; 2]) -> bool {
    *v == default_fog_gobo_scroll()
}

/// B7b Gobo 程序化棋盘图案：把光空间 uv 映射成 [0,1] 的遮罩。
///
/// `light_uv` 是方向光正交投影后的 uv（约 [0,1]），`scale` 是平铺频率，
/// `scroll` 是 uv 偏移（可驱动图案滚动）。相邻格黑白交替，返回 0 或 1。
/// 与 `gpu_particle.wgsl::fog_gobo_pattern` 逐字对应；编辑器无光空间，
/// 用 quad 局部 uv 作为 `light_uv` 近似预览。
pub fn fog_gobo_pattern(light_uv: [f32; 2], scale: f32, scroll: [f32; 2]) -> f32 {
    let s = scale.max(0.5);
    let u = light_uv[0] * s + scroll[0];
    let v = light_uv[1] * s + scroll[1];
    let fu = u.floor();
    let fv = v.floor();
    ((fu as i64 + fv as i64) & 1) as f32
}

/// B7b Gobo 亮度乘子：把图案遮罩混进雾 RGB。
///
/// `pattern=1`（亮格）→ 乘子 1；`pattern=0`（暗格）→ 乘子 `1-strength`。
/// `strength=0`（默认）→ 恒 1，旧资产零迁移。只调亮度不改 alpha。
/// 与 `gpu_particle.wgsl::fog_gobo_rgb` 逐字对应。
pub fn fog_gobo_rgb(pattern: f32, strength: f32) -> f32 {
    let s = strength.clamp(0.0, 1.0);
    1.0 - s * (1.0 - pattern.clamp(0.0, 1.0))
}

/// B6 L3 雾体积形状。与引擎 `FogVolumeShape` / RON 小写名对应。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FogVolumeShape {
    /// 不生效（默认，旧资产零迁移）。
    #[default]
    None,
    /// 轴对齐盒体：`extents` 为半尺寸。
    Box,
    /// 球体：`extents.x` 为半径。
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

/// B6 L3 雾体积参数：编辑器预览与引擎 shader 共用的连续参数。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FogVolumeParams {
    pub shape: FogVolumeShape,
    /// 世界空间中心。
    pub center: [f32; 3],
    /// Box = 三轴半尺寸；Sphere = x 分量半径。
    pub extents: [f32; 3],
    /// 边缘羽化比例（相对半尺寸，0..=1）。
    pub feather: f32,
    /// 体积内最大雾权重（0..=1，0=关闭）。
    pub density: f32,
}

impl Default for FogVolumeParams {
    fn default() -> Self {
        Self {
            shape: FogVolumeShape::None,
            center: [0.0; 3],
            extents: [1.0; 3],
            feather: 0.25,
            density: 0.0,
        }
    }
}

/// B6 L3 雾体积权重纯函数，返回 [0,1]：体积外 0，体积内平滑升到 `density`。
///
/// Box：`edge = max(|p-c|/extent)`，`factor = 1-smoothstep(1-feather, 1, edge)`；
/// Sphere：`r = |p-c|/radius`，同式。羽化宽度按 `feather` 相对半尺寸缩放。
/// `density=0` 或 `shape=None` 恒 0（旧资产零迁移）。与 WGSL `fog_volume_factor` 同源。
pub fn fog_volume_factor(volume: &FogVolumeParams, world_position: [f32; 3]) -> f32 {
    if volume.shape == FogVolumeShape::None || volume.density <= 0.0 {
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

/// 整数格点 hash → [0,1)。用 u32 环绕乘法，与 WGSL `fog_hash` 逐位一致
/// （WGSL 用 `bitcast<u32>` 取负数格点的位模式）。
fn fog_hash(ix: i32, iy: i32) -> f32 {
    let mut n = (ix as u32).wrapping_mul(374761393) ^ (iy as u32).wrapping_mul(668265263);
    n = (n ^ (n >> 13)).wrapping_mul(1274126177);
    n ^= n >> 16;
    n as f32 / 4294967296.0
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1.0e-5)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 双线性平滑值噪声，返回 [0,1]。
fn value_noise(x: f32, y: f32) -> f32 {
    let ix = x.floor();
    let iy = y.floor();
    let fx = x - ix;
    let fy = y - iy;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = fog_hash(ix as i32, iy as i32);
    let b = fog_hash(ix as i32 + 1, iy as i32);
    let c = fog_hash(ix as i32, iy as i32 + 1);
    let d = fog_hash(ix as i32 + 1, iy as i32 + 1);
    let top = a + (b - a) * ux;
    let bottom = c + (d - c) * ux;
    top + (bottom - top) * uy
}

/// 高度带权重：coord ∈ [bottom, top] 为 1，带外 feather 宽度内平滑降到 0。
pub fn height_band_at(coord: f32, params: &FogShapeParams) -> f32 {
    let bottom = params.fog_bottom;
    let top = params.fog_top.max(bottom + 1.0e-3);
    let feather = params.fog_feather.max(0.0);
    let lower = (coord - bottom + feather) / feather.max(1.0e-4);
    let upper = (top - coord + feather) / feather.max(1.0e-4);
    lower.clamp(0.0, 1.0) * upper.clamp(0.0, 1.0)
}

/// Soft 模式的径向衰减：中心为 1，边缘为 0。`soft_distance` 越大越缓。
fn soft_falloff_at(radius_ratio: f32, soft_distance: f32) -> f32 {
    if !radius_ratio.is_finite() || radius_ratio <= 0.0 {
        return 1.0;
    }
    if radius_ratio >= 1.0 {
        return 0.0;
    }
    // 指数越小边缘越"虚"；soft_distance 越大指数越小。
    let exponent = (1.15 - 0.2 * soft_distance.clamp(0.01, 5.0)).clamp(0.25, 1.15);
    (1.0 - radius_ratio * radius_ratio).powf(exponent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fog_mode_indices_round_trip() {
        for mode in FogMode::ALL {
            assert_eq!(FogMode::from_index(mode.as_index()), mode);
        }
    }
    #[test]
    fn fog_mode_serde_uses_lowercase_names() {
        assert_eq!(ron::to_string(&FogMode::Linear).unwrap(), "linear");
        assert_eq!(
            ron::from_str::<FogMode>("directional").unwrap(),
            FogMode::Directional
        );
        assert_eq!(
            ron::from_str::<FogMode>("anisotropic").unwrap(),
            FogMode::Anisotropic
        );
        assert_eq!(ron::from_str::<FogMode>("ring").unwrap(), FogMode::Ring);
    }

    fn shape_params() -> FogShapeParams {
        FogShapeParams::default()
    }

    #[test]
    fn anisotropic_stretches_along_axis() {
        let params = shape_params();
        // aspect=1 时退化为圆形。
        assert!(
            (fog_shape_alpha(0.7, 0.0, FogMode::Anisotropic, [1.0, 0.0], &params)
                - fog_shape_alpha(0.0, 0.7, FogMode::Anisotropic, [1.0, 0.0], &params))
            .abs()
                < 1e-6
        );
        // aspect=2：沿轴 0.7 处仍有雾，垂直 0.7 处已衰减（短半轴 0.5）。
        let stretched = FogShapeParams {
            fog_aspect: 2.0,
            ..params
        };
        let along = fog_shape_alpha(0.7, 0.0, FogMode::Anisotropic, [1.0, 0.0], &stretched);
        let side = fog_shape_alpha(0.0, 0.7, FogMode::Anisotropic, [1.0, 0.0], &stretched);
        assert!(along > 0.05, "长轴 0.7 应保留雾: {along}");
        assert!(side < 1e-6, "短轴 0.7（超出短半轴 0.5）应为 0: {side}");
        // 中心始终为 1。
        assert_eq!(
            fog_shape_alpha(0.0, 0.0, FogMode::Anisotropic, [0.0, 1.0], &stretched),
            1.0
        );
    }

    #[test]
    fn ring_band_peaks_between_inner_and_outer() {
        let params = FogShapeParams {
            fog_inner_radius: 0.5,
            ..shape_params()
        };
        // 中心透明。
        assert_eq!(
            fog_shape_alpha(0.0, 0.0, FogMode::Ring, [0.0, 1.0], &params),
            0.0
        );
        // 带峰在内/外缘中点（t=0.5 → r=0.75）。
        let peak = fog_shape_alpha(0.75, 0.0, FogMode::Ring, [0.0, 1.0], &params);
        assert!((peak - 1.0).abs() < 1e-5, "带峰应为 1: {peak}");
        // 内缘与外缘为 0。
        assert!(fog_shape_alpha(0.5, 0.0, FogMode::Ring, [0.0, 1.0], &params) < 1e-5);
        assert!(fog_shape_alpha(1.0, 0.0, FogMode::Ring, [0.0, 1.0], &params) < 1e-5);
    }

    #[test]
    fn height_band_is_inside_only_with_feathered_edges() {
        let p = FogShapeParams {
            fog_bottom: 1.0,
            fog_top: 3.0,
            fog_feather: 0.5,
            ..shape_params()
        };
        // 带内满值，带外 feather 之外为 0。
        assert_eq!(height_band_at(2.0, &p), 1.0);
        assert_eq!(height_band_at(0.0, &p), 0.0);
        assert_eq!(height_band_at(4.0, &p), 0.0);
        // 边缘羽化：bottom-0.5..bottom+0.5 之间从 0 升到 1。
        let edge = height_band_at(0.75, &p);
        assert!(edge > 0.0 && edge < 1.0, "羽化区应介于 0 和 1: {edge}");
        // world_y 参数真正影响 Height（其余模式忽略）。
        let low = fog_shape_alpha_world(0.0, 0.0, 0.0, FogMode::Height, [0.0, 1.0], &p);
        let mid = fog_shape_alpha_world(0.0, 0.0, 2.0, FogMode::Height, [0.0, 1.0], &p);
        assert_eq!(low, 0.0);
        assert_eq!(mid, 1.0);
        // Soft 忽略 world_y。
        assert_eq!(
            fog_shape_alpha_world(0.3, 0.0, 0.0, FogMode::Soft, [0.0, 1.0], &p),
            fog_shape_alpha_world(0.3, 0.0, 9.0, FogMode::Soft, [0.0, 1.0], &p)
        );
    }

    #[test]
    fn conical_opens_along_axis_within_half_angle() {
        let p = FogShapeParams {
            fog_cone_angle: 20.0,
            ..shape_params()
        };
        let axis = [1.0, 0.0];
        // 锥外（along<=0）为 0。
        assert_eq!(fog_shape_alpha(-0.5, 0.0, FogMode::Conical, axis, &p), 0.0);
        // 轴线上沿方向有雾，且偏离轴越远衰减。
        let on_axis = fog_shape_alpha(0.6, 0.0, FogMode::Conical, axis, &p);
        let off_axis = fog_shape_alpha(0.6, 0.3, FogMode::Conical, axis, &p);
        assert!(on_axis > 0.0, "轴线上应有雾: {on_axis}");
        assert!(off_axis < on_axis, "偏离轴应衰减: {off_axis} vs {on_axis}");
        // 半角越大，同一点雾越浓。
        let wide = FogShapeParams {
            fog_cone_angle: 45.0,
            ..p
        };
        assert!(
            fog_shape_alpha(0.6, 0.3, FogMode::Conical, axis, &wide)
                > fog_shape_alpha(0.6, 0.3, FogMode::Conical, axis, &p)
        );
    }

    #[test]
    fn b2_modes_serde_and_indices() {
        assert_eq!(ron::to_string(&FogMode::Height).unwrap(), "height");
        assert_eq!(ron::to_string(&FogMode::Conical).unwrap(), "conical");
        assert_eq!(
            FogMode::from_index(FogMode::Height.as_index()),
            FogMode::Height
        );
        assert_eq!(
            FogMode::from_index(FogMode::Conical.as_index()),
            FogMode::Conical
        );
        assert!(FogMode::Height.uses_world_y());
        assert!(!FogMode::Conical.uses_world_y());
        assert_eq!(FogMode::Height.group(), "band");
        assert_eq!(FogMode::Conical.group(), "cone");
    }

    #[test]
    fn exponent_focuses_new_modes() {
        let base = shape_params();
        let focused = FogShapeParams {
            fog_exponent: 4.0,
            ..base
        };
        // 幂越大，中途衰减值越小（更聚焦）。
        let mid_ring = fog_shape_alpha(0.625, 0.0, FogMode::Ring, [0.0, 1.0], &base);
        let mid_ring_focused = fog_shape_alpha(0.625, 0.0, FogMode::Ring, [0.0, 1.0], &focused);
        assert!(mid_ring > mid_ring_focused);
        let mid_ani = fog_shape_alpha(0.5, 0.0, FogMode::Anisotropic, [1.0, 0.0], &base);
        let mid_ani_focused = fog_shape_alpha(0.5, 0.0, FogMode::Anisotropic, [1.0, 0.0], &focused);
        assert!(mid_ani > mid_ani_focused);
    }

    #[test]
    fn b3_noise_carved_erodes_and_scrolls() {
        assert_eq!(
            ron::to_string(&FogMode::NoiseCarved).unwrap(),
            "noisecarved"
        );
        assert_eq!(FogMode::from_index(8), FogMode::NoiseCarved);
        assert_eq!(FogMode::NoiseCarved.group(), "noise");
        assert!(!FogMode::NoiseCarved.uses_world_y());

        // strength=0 → 遮罩恒为 1（不侵蚀）。
        let off = FogShapeParams {
            fog_noise_strength: 0.0,
            ..shape_params()
        };
        assert_eq!(fog_noise_alpha(0.3, 0.4, 0.0, &off), 1.0);
        assert_eq!(fog_noise_alpha(-0.7, 0.9, 5.0, &off), 1.0);

        // strength>0 → 场内出现 0..1 的遮罩变化，中心软边仍限制整体。
        let on = FogShapeParams {
            fog_noise_strength: 0.9,
            fog_noise_scale: 4.0,
            ..shape_params()
        };
        let mut min = 1.0_f32;
        let mut max = 0.0_f32;
        for i in 0..24 {
            for j in 0..24 {
                let x = i as f32 / 23.0 * 2.0 - 1.0;
                let y = j as f32 / 23.0 * 2.0 - 1.0;
                let v = fog_noise_alpha(x, y, 0.0, &on);
                min = min.min(v);
                max = max.max(v);
            }
        }
        assert!(min < 0.3, "应有被挖空处: {min}");
        assert!(max > 0.6, "应有保留处: {max}");
        assert!(max - min > 0.4, "应有足够侵蚀对比: {min}..{max}");

        // uv_scroll × time 真正改变采样相位（同一局部坐标不同时刻值不同）。
        let scrolled = FogShapeParams {
            uv_scroll: [0.5, 0.25],
            ..on
        };
        let field_sum = |t: f32| -> f32 {
            let mut sum = 0.0;
            for i in 0..16 {
                for j in 0..16 {
                    let x = i as f32 / 15.0 * 1.6 - 0.8;
                    let y = j as f32 / 15.0 * 1.6 - 0.8;
                    sum += fog_noise_alpha(x, y, t, &scrolled);
                }
            }
            sum
        };
        let s0 = field_sum(0.0);
        let s1 = field_sum(3.0);
        assert!((s0 - s1).abs() > 0.5, "滚动应改变噪声场: {s0} vs {s1}");

        // 确定性：同参同点恒等。
        assert_eq!(
            fog_noise_alpha(0.3, -0.4, 1.25, &on),
            fog_noise_alpha(0.3, -0.4, 1.25, &on)
        );
    }

    #[test]
    fn b3_breathing_pulse_matches_formula_and_off_by_default() {
        let off = shape_params();
        assert_eq!(fog_pulse_brightness(1.0, 1.0, &off), 1.0);

        let p = FogShapeParams {
            fog_pulse_amplitude: 0.25,
            fog_pulse_frequency: 2.0,
            fog_pulse_speed: 0.5,
            ..shape_params()
        };
        // age=0, t=0 → cos(0)=1 → 1+amp。
        assert!((fog_pulse_brightness(0.0, 0.0, &p) - 1.25).abs() < 1e-6);
        // 相位推进：age 与 time 以相反符号进入 cos。
        let a = fog_pulse_brightness(0.25, 0.0, &p); // age*freq=0.5 周期 → cos(π)=-1
        assert!((a - 0.75).abs() < 1e-5, "半周期应为 1-amp: {a}");
        let b = fog_pulse_brightness(0.0, 1.0, &p); // speed*t=0.5 周期 → cos(-π)=-1
        assert!((b - 0.75).abs() < 1e-5, "时间半周期应为 1-amp: {b}");
        // 幅度界限。
        for k in 0..40 {
            let v = fog_pulse_brightness(k as f32 * 0.07, k as f32 * 0.11, &p);
            assert!((0.75..=1.25).contains(&v), "亮度越界: {v}");
        }
    }

    #[test]
    fn b4_lighting_is_neutral_by_default_and_n_l_directional() {
        // 默认零迁移：任何点乘子恒 (1,1,1)。
        let off = shape_params();
        for (x, y) in [(0.0, 0.0), (0.5, 0.5), (-0.9, 0.2), (1.0, 1.0)] {
            assert_eq!(fog_lighting_rgb(x, y, &off), [1.0, 1.0, 1.0]);
        }

        // 光从正前方 (0,0,1)：中心假法线 (0,0,1) → N·L=1 最亮，边缘变暗。
        let front = FogShapeParams {
            fog_light_strength: 1.0,
            fog_light_ambient: 0.2,
            fog_light_dir: [0.0, 0.0, 1.0],
            ..shape_params()
        };
        let center = fog_lighting_rgb(0.0, 0.0, &front)[0];
        let edge = fog_lighting_rgb(0.95, 0.0, &front)[0];
        assert!(
            (center - 1.2).abs() < 1e-4,
            "中心应 ambient+strength: {center}"
        );
        assert!(edge < center, "边缘应更暗: {edge} vs {center}");
        assert!(edge >= 0.2, "边缘不应低于 ambient: {edge}");

        // 光从右侧 (1,0,0)：右侧亮、左侧暗（N·L 方向性）。
        let side = FogShapeParams {
            fog_light_dir: [1.0, 0.0, 0.0],
            ..front
        };
        let right = fog_lighting_rgb(0.9, 0.0, &side)[0];
        let left = fog_lighting_rgb(-0.9, 0.0, &side)[0];
        assert!(right > left, "右侧应更亮: {right} vs {left}");
        assert!(
            (right - left).abs() > 0.5,
            "方向性应显著: {right} vs {left}"
        );

        // 光色乘到受光分量：红光照亮时 R 通道 > B 通道。
        let red = FogShapeParams {
            fog_light_color: [1.0, 0.2, 0.2],
            ..front
        };
        let rgb = fog_lighting_rgb(0.0, 0.0, &red);
        assert!(rgb[0] > rgb[1] && rgb[0] > rgb[2], "红光照亮偏移: {rgb:?}");

        // ambient 单独可控（strength=0 时决定基底）。
        let dark = FogShapeParams {
            fog_light_ambient: 0.5,
            ..shape_params()
        };
        assert_eq!(fog_lighting_rgb(0.7, -0.3, &dark), [0.5, 0.5, 0.5]);
    }

    #[test]
    fn b6_shadow_alpha_is_neutral_off_and_darkens_with_strength() {
        // 默认 strength=0 → 乘子恒 1（旧资产零迁移）。
        for vis in [0.0, 0.3, 1.0] {
            assert_eq!(fog_shadow_alpha(vis, 0.0), 1.0);
        }
        // 受光 visibility=1 → 无论强度乘子恒 1。
        for s in [0.0, 0.5, 1.0] {
            assert_eq!(fog_shadow_alpha(1.0, s), 1.0);
        }
        // 全影 visibility=0 → 1-strength。
        assert!((fog_shadow_alpha(0.0, 0.7) - 0.3).abs() < 1e-6);
        assert_eq!(fog_shadow_alpha(0.0, 1.0), 0.0);
        // 单调：同一强度下 visibility 越大乘子越大；范围 [0,1]。
        let mut prev = 0.0;
        for i in 0..=10 {
            let v = fog_shadow_alpha(i as f32 / 10.0, 1.0);
            assert!(v >= prev);
            assert!((0.0..=1.0).contains(&v));
            prev = v;
        }
    }

    #[test]
    fn b6_volume_factor_box_sphere_and_zero_migration() {
        // None / density=0 恒 0。
        assert_eq!(
            fog_volume_factor(&FogVolumeParams::default(), [0.0, 0.0, 0.0]),
            0.0
        );
        let off = FogVolumeParams {
            shape: FogVolumeShape::Box,
            density: 0.0,
            ..FogVolumeParams::default()
        };
        assert_eq!(fog_volume_factor(&off, [0.0, 0.0, 0.0]), 0.0);

        let box_vol = FogVolumeParams {
            shape: FogVolumeShape::Box,
            center: [0.0, 0.0, 0.0],
            extents: [2.0, 1.0, 1.0],
            feather: 0.25,
            density: 0.8,
        };
        // 中心满权重；盒内靠边随 feather 羽化；盒外 0。
        assert!((fog_volume_factor(&box_vol, [0.0, 0.0, 0.0]) - 0.8).abs() < 1e-5);
        assert_eq!(fog_volume_factor(&box_vol, [3.0, 0.0, 0.0]), 0.0);
        let edge = fog_volume_factor(&box_vol, [1.9, 0.0, 0.0]);
        assert!(
            edge > 0.0 && edge < 0.8,
            "羽化区应介于 0 和 density: {edge}"
        );
        // 轴不等长：y=1.5 已出界（半尺寸 1），x=1.5 仍在界内。
        assert_eq!(fog_volume_factor(&box_vol, [0.0, 1.5, 0.0]), 0.0);
        assert!(fog_volume_factor(&box_vol, [1.5, 0.0, 0.0]) > 0.0);

        let sphere = FogVolumeParams {
            shape: FogVolumeShape::Sphere,
            center: [1.0, 2.0, 3.0],
            extents: [2.0, 0.0, 0.0],
            feather: 0.2,
            density: 1.0,
        };
        assert_eq!(fog_volume_factor(&sphere, [1.0, 2.0, 3.0]), 1.0);
        assert_eq!(fog_volume_factor(&sphere, [5.0, 2.0, 3.0]), 0.0);
        assert!(fog_volume_factor(&sphere, [2.9, 2.0, 3.0]) > 0.0);

        // 索引往返。
        for shape in [
            FogVolumeShape::None,
            FogVolumeShape::Box,
            FogVolumeShape::Sphere,
        ] {
            assert_eq!(FogVolumeShape::from_index(shape.as_index()), shape);
        }
        assert_eq!(ron::to_string(&FogVolumeShape::Box).unwrap(), "box");
        assert_eq!(
            ron::from_str::<FogVolumeShape>("sphere").unwrap(),
            FogVolumeShape::Sphere
        );
    }

    #[test]
    fn b7b_gobo_pattern_checker_rgb_and_zero_migration() {
        // 棋盘：相邻格交替，同一格恒定；scale 下限 0.5。
        assert_eq!(fog_gobo_pattern([0.1, 0.1], 3.0, [0.0, 0.0]), 0.0);
        assert_eq!(fog_gobo_pattern([0.4, 0.1], 3.0, [0.0, 0.0]), 1.0);
        assert_eq!(fog_gobo_pattern([0.1, 0.4], 3.0, [0.0, 0.0]), 1.0);
        let base = fog_gobo_pattern([0.1, 0.1], 3.0, [0.0, 0.0]);
        let scrolled = fog_gobo_pattern([0.1, 0.1], 3.0, [1.0, 0.0]);
        assert_ne!(base, scrolled, "棋盘滚动一格应翻到相邻格（颜色翻转）");
        assert_eq!(
            base,
            fog_gobo_pattern([0.1, 0.1], 3.0, [2.0, 0.0]),
            "滚动两格回到同色"
        );
        assert_eq!(fog_gobo_pattern([0.5, 0.5], 0.0, [0.0, 0.0]), 0.0);

        // strength=0 → 恒 1（旧资产零迁移）；pattern=1 恒 1；pattern=0 → 1-strength。
        for p in [0.0, 0.5, 1.0] {
            assert_eq!(fog_gobo_rgb(p, 0.0), 1.0);
        }
        for s in [0.0, 0.5, 1.0] {
            assert_eq!(fog_gobo_rgb(1.0, s), 1.0);
        }
        assert!((fog_gobo_rgb(0.0, 0.75) - 0.25).abs() < 1e-6);
        assert_eq!(fog_gobo_rgb(0.0, 1.0), 0.0);

        // 默认常量。
        assert_eq!(default_fog_gobo_strength(), 0.0);
        assert_eq!(default_fog_gobo_scale(), 3.0);
        assert_eq!(default_fog_gobo_scroll(), [0.0, 0.0]);
        // ShapeParams 默认零迁移。
        let p = FogShapeParams::default();
        assert_eq!(p.fog_gobo_strength, 0.0);
        assert_eq!(p.fog_gobo_scale, 3.0);
        assert_eq!(p.fog_gobo_scroll, [0.0, 0.0]);
    }

    #[test]
    fn density_budget_is_identity_by_default_and_suppresses_overlap() {
        // 默认逐位恒等：旧资产零迁移。
        for a in [0.0, 0.1, 0.4, 0.7, 1.0] {
            assert_eq!(fog_density_alpha(a, 1.0, 0.0), a);
        }
        // 密度预算线性放大低 alpha，超过 1 仍夹到 1（旧 additive 上限）。
        assert!((fog_density_alpha(0.2, 2.5, 0.0) - 0.5).abs() < 1e-6);
        assert_eq!(fog_density_alpha(0.8, 2.5, 0.0), 1.0);
        // 超叠抑制是有理软上限：raw/(1+s·raw)，低重叠近似不变，高重叠明显压缩。
        let raw = 0.4 * 2.5;
        let sup = fog_density_alpha(0.4, 2.5, 0.8);
        assert!((sup - raw / (1.0 + 0.8 * raw)).abs() < 1e-6);
        assert!(sup < fog_density_alpha(0.4, 2.5, 0.0));
        assert!(fog_density_alpha(0.05, 2.5, 0.8) > 0.05);
        // clamp 边界。
        assert_eq!(fog_density_alpha(-1.0, 1.0, 0.0), 0.0);
        assert_eq!(fog_density_alpha(2.0, 1.0, 1.0), 0.5);
        assert_eq!(default_fog_density(), 1.0);
        assert_eq!(default_fog_overlap_suppression(), 0.0);
        assert_eq!(FogShapeParams::default().fog_density, 1.0);
        assert_eq!(FogShapeParams::default().fog_overlap_suppression, 0.0);
    }
}
