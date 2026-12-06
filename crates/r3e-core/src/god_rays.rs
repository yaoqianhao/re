//! 屏幕空间 God Rays（B8）的 CPU 侧契约：数据模型 + 径向采样同源公式。
//!
//! 算法是经典「radial blur light shafts」两步法：
//!
//! ```text
//! ① 遮挡图：程序化太阳盘（屏幕空间方向光投影点）× 深度可见性（被几何挡住 → 0）
//! ② 径向累积：沿「当前像素 → 光源屏幕点」方向采样 N 步，
//!    decay^i 递减权重累加，最后乘 exposure × intensity
//! ③ 加法混进 HDR（tonemap 之前），与 bloom 同一线性空间
//! ```
//!
//! 数值权威实现在本模块；`god_rays.wgsl` 逐字搬运，`tests/god_rays_shader.rs`
//! 用常量比对 + CPU 锚点锁住两边不漂移。缺省强度为 0 = 整段跳过，旧场景零迁移。

use serde::{Deserialize, Serialize};

/// 径向采样步数下限。少于 8 步光束会出现明显断层。
pub const MIN_GODRAYS_SAMPLES: u32 = 8;
/// 径向采样步数上限。64 步在半分辨率下已接近 1080p 的性能红线。
pub const MAX_GODRAYS_SAMPLES: u32 = 64;
/// 缺省采样步数：32 是「连续条纹 vs 成本」的平衡点。
pub const DEFAULT_GODRAYS_SAMPLES: u32 = 32;

/// 遮挡图 / 径向图相对 HDR 的尺寸除数（半分辨率）。
pub const GODRAYS_DIVISOR: u32 = 2;

/// 缺省太阳盘半径（屏幕高度的比例）。0.06 ≈ 1080p 下 65px 的源盘。
pub const DEFAULT_GODRAYS_SUN_RADIUS: f32 = 0.06;
/// 缺省密度：沿视线方向每步的 uv 步长系数。
pub const DEFAULT_GODRAYS_DENSITY: f32 = 0.85;
/// 缺省衰减：每步乘 0.96，32 步后剩约 0.27。
pub const DEFAULT_GODRAYS_DECAY: f32 = 0.96;
/// 缺省权重：每步贡献系数。
pub const DEFAULT_GODRAYS_WEIGHT: f32 = 0.42;
/// 缺省曝光：归一化后的整体增益。
pub const DEFAULT_GODRAYS_EXPOSURE: f32 = 0.55;
/// 缺省亮度阈值：HDR 线性空间里低于它的高光不参与遮挡图。
pub const DEFAULT_GODRAYS_THRESHOLD: f32 = 0.6;

/// 场景 `god_rays` 段，全部带缺省值。缺省强度为 0，渲染层整段跳过。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GodRaysSettings {
    /// 整体强度，0 = 关闭。上限 8 允许风格化强光束。
    #[serde(default)]
    pub intensity: f32,
    /// 径向步长系数。0.3–2.0 决定光束长度。
    #[serde(default = "default_density")]
    pub density: f32,
    /// 每步衰减（0..1）。越接近 1，远处的光束越明显。
    #[serde(default = "default_decay")]
    pub decay: f32,
    /// 每步权重。
    #[serde(default = "default_weight")]
    pub weight: f32,
    /// 归一化后的整体曝光增益。
    #[serde(default = "default_exposure")]
    pub exposure: f32,
    /// 径向采样步数，收敛到 `[8, 64]`。
    #[serde(default = "default_samples")]
    pub samples: u32,
    /// 高光阈值：HDR 亮度低于它的像素不发光。
    #[serde(default = "default_threshold")]
    pub threshold: f32,
    /// 太阳盘半径（屏幕高度比例）。
    #[serde(default = "default_sun_radius")]
    pub sun_radius: f32,
    /// 光束颜色（RGB 线性空间）。
    #[serde(default = "default_tint")]
    pub tint: [f32; 3],
    /// 方向光屏幕位置覆盖值（uv，左上原点）。`None` = 由方向光方向自动投影；
    /// `Some` 用于「光源不在视锥内、但要强行打一束斜光」的演出场景。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light_uv: Option<[f32; 2]>,
    /// 太阳盘程序化形状强度 0..1。0 = 只采真实 HDR 高光；1 = 程序盘全强度。
    #[serde(default = "default_disk_strength")]
    pub disk_strength: f32,
}

fn default_density() -> f32 {
    DEFAULT_GODRAYS_DENSITY
}
fn default_decay() -> f32 {
    DEFAULT_GODRAYS_DECAY
}
fn default_weight() -> f32 {
    DEFAULT_GODRAYS_WEIGHT
}
fn default_exposure() -> f32 {
    DEFAULT_GODRAYS_EXPOSURE
}
fn default_samples() -> u32 {
    DEFAULT_GODRAYS_SAMPLES
}
fn default_threshold() -> f32 {
    DEFAULT_GODRAYS_THRESHOLD
}
fn default_sun_radius() -> f32 {
    DEFAULT_GODRAYS_SUN_RADIUS
}
fn default_tint() -> [f32; 3] {
    [1.0, 0.86, 0.66]
}
fn default_disk_strength() -> f32 {
    1.0
}

impl Default for GodRaysSettings {
    fn default() -> Self {
        Self {
            intensity: 0.0,
            density: default_density(),
            decay: default_decay(),
            weight: default_weight(),
            exposure: default_exposure(),
            samples: default_samples(),
            threshold: default_threshold(),
            sun_radius: default_sun_radius(),
            tint: default_tint(),
            light_uv: None,
            disk_strength: default_disk_strength(),
        }
    }
}

impl GodRaysSettings {
    /// 写入 GPU 前统一收敛：非有限值回缺省，区间夹取。
    pub fn sanitized(&self) -> Self {
        let finite = |v: f32, fallback: f32| {
            if v.is_finite() {
                v
            } else {
                fallback
            }
        };
        let light_uv = self.light_uv.map(|uv| {
            let x = finite(uv[0], 0.5).clamp(-2.0, 3.0);
            let y = finite(uv[1], 0.0).clamp(-2.0, 3.0);
            [x, y]
        });
        Self {
            intensity: finite(self.intensity, 0.0).clamp(0.0, 8.0),
            density: finite(self.density, DEFAULT_GODRAYS_DENSITY).clamp(0.05, 2.0),
            decay: finite(self.decay, DEFAULT_GODRAYS_DECAY).clamp(0.5, 0.999),
            weight: finite(self.weight, DEFAULT_GODRAYS_WEIGHT).clamp(0.0, 2.0),
            exposure: finite(self.exposure, DEFAULT_GODRAYS_EXPOSURE).clamp(0.0, 4.0),
            samples: if self.samples >= MIN_GODRAYS_SAMPLES {
                self.samples.min(MAX_GODRAYS_SAMPLES)
            } else {
                default_samples()
            },
            threshold: finite(self.threshold, DEFAULT_GODRAYS_THRESHOLD).clamp(0.0, 32.0),
            sun_radius: finite(self.sun_radius, DEFAULT_GODRAYS_SUN_RADIUS).clamp(0.005, 0.5),
            tint: [
                finite(self.tint[0], 1.0).clamp(0.0, 8.0),
                finite(self.tint[1], 1.0).clamp(0.0, 8.0),
                finite(self.tint[2], 1.0).clamp(0.0, 8.0),
            ],
            light_uv,
            disk_strength: finite(self.disk_strength, 1.0).clamp(0.0, 1.0),
        }
    }

    /// 关闭态：强度为 0 时渲染层一个 pass 都不提交。
    pub fn is_neutral(&self) -> bool {
        !self.intensity.is_finite() || self.intensity <= 0.0
    }
}

/// 程序化太阳盘遮挡值：屏幕距离归一化到「屏幕高度」，`light_uv` 也按高度比例算横向，
/// 因此 16:9 下盘是正圆而非椭圆。落在盘内为 1，盘外平滑衰减到 0。
///
/// 与 WGSL `sun_disk` 逐字对应。
pub fn sun_disk(uv: [f32; 2], light_uv: [f32; 2], aspect: f32, radius: f32) -> f32 {
    let dx = (uv[0] - light_uv[0]) * aspect.max(1e-4);
    let dy = uv[1] - light_uv[1];
    let d = (dx * dx + dy * dy).sqrt() / radius.max(1e-4);
    (1.0 - d).clamp(0.0, 1.0)
}

/// 遮挡图单像素值：程序化盘（可关）× 深度可见性 + 真实 HDR 高光超出阈值的部分。
/// `depth` 为 1.0 表示该像素是背景（没有几何遮挡），< 1 表示被不透明几何挡住。
///
/// 与 WGSL `occlusion_value` 逐字对应。
pub fn occlusion_value(
    disk: f32,
    disk_strength: f32,
    hdr_luma: f32,
    threshold: f32,
    depth: f32,
) -> f32 {
    let visible = if depth >= 0.9999 { 1.0 } else { 0.0 };
    let procedural = disk * disk_strength * visible;
    let bright = (hdr_luma - threshold).max(0.0) * visible;
    (procedural + bright).min(8.0)
}

/// 径向累积的权重序列：第 i 步（0-based）= `decay^i`。
/// 与 WGSL `pow(params.decay, f32(i))` 同源，但 CPU 侧用迭代递推避免精度漂移。
pub fn radial_decay(decay: f32, step: u32) -> f32 {
    decay.clamp(0.0, 1.0).powi(step as i32)
}

/// 一束光在单个像素上的 CPU 参考累积。`occlusion` 是采样闭包（输入 uv，输出遮挡标量），
/// 本函数供单测验证「光源近处亮、远处暗、强度线性、样本数影响连续性」。
///
/// 与 WGSL `fs_radial` 的循环逐字对应：`delta = (uv - light_uv) * density / samples`，
/// 每步向光源靠近一个 delta，权重 `decay^i * weight`，末乘 `exposure * intensity`。
pub fn radial_accumulate<F>(uv: [f32; 2], settings: &GodRaysSettings, mut occlusion: F) -> f32
where
    F: FnMut([f32; 2]) -> f32,
{
    let s = settings.sanitized();
    if s.is_neutral() {
        return 0.0;
    }
    let n = s.samples as f32;
    let delta_x = (uv[0] - s.light_uv.unwrap_or([0.5, 0.0])[0]) * s.density / n;
    let delta_y = (uv[1] - s.light_uv.unwrap_or([0.5, 0.0])[1]) * s.density / n;
    let mut coord = [uv[0], uv[1]];
    let mut decay = 1.0f32;
    let mut sum = 0.0f32;
    for _ in 0..s.samples {
        coord[0] -= delta_x;
        coord[1] -= delta_y;
        sum += occlusion(coord) * decay * s.weight;
        decay *= s.decay;
    }
    sum * s.exposure * s.intensity
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_default_is_neutral() {
        let g: GodRaysSettings = serde_json::from_str("{}").unwrap();
        assert!(g.is_neutral());
        assert_eq!(g, GodRaysSettings::default());
        assert_eq!(g.samples, DEFAULT_GODRAYS_SAMPLES);
    }

    #[test]
    fn sanitize_clamps_all_fields() {
        let g = GodRaysSettings {
            intensity: f32::NAN,
            density: -5.0,
            decay: 2.0,
            weight: -1.0,
            exposure: 99.0,
            samples: 999,
            threshold: f32::INFINITY,
            sun_radius: 99.0,
            tint: [-1.0, f32::NAN, 4.0],
            light_uv: Some([f32::NAN, 9.0]),
            disk_strength: -1.0,
        }
        .sanitized();
        assert_eq!(g.intensity, 0.0);
        assert_eq!(g.density, 0.05);
        assert_eq!(g.decay, 0.999);
        assert_eq!(g.weight, 0.0);
        assert_eq!(g.exposure, 4.0);
        assert_eq!(g.samples, MAX_GODRAYS_SAMPLES);
        // 非有限值回缺省（0.6）而不是夹到上限，与其余字段的 finite 回退口径一致
        assert_eq!(g.threshold, DEFAULT_GODRAYS_THRESHOLD);
        assert_eq!(g.sun_radius, 0.5);
        assert_eq!(g.tint, [0.0, 1.0, 4.0]);
        assert_eq!(g.light_uv, Some([0.5, 3.0]));
        assert_eq!(g.disk_strength, 0.0);
    }

    #[test]
    fn sun_disk_is_round_in_screen_height_units() {
        let c = sun_disk([0.5, 0.3], [0.5, 0.3], 16.0 / 9.0, 0.1);
        assert!((c - 1.0).abs() < 1e-6);
        let edge = sun_disk([0.5 + 0.1 / (16.0 / 9.0), 0.3], [0.5, 0.3], 16.0 / 9.0, 0.1);
        assert!(edge.abs() < 1e-5, "盘边缘应为 0: {edge}");
        // 同样 uv 偏移用宽度单位会落在盘外（16:9 横向被乘 aspect 放大）
        assert_eq!(sun_disk([0.6, 0.3], [0.5, 0.3], 16.0 / 9.0, 0.1), 0.0);
    }

    #[test]
    fn occlusion_requires_depth_visibility() {
        let disk = 1.0f32;
        assert_eq!(occlusion_value(disk, 1.0, 0.0, 0.6, 1.0), 1.0);
        // 被几何挡住：程序盘和高光都被归零
        assert_eq!(occlusion_value(disk, 1.0, 5.0, 0.6, 0.5), 0.0);
        // 关掉程序盘后只剩真实高光超出阈值的部分
        assert_eq!(occlusion_value(disk, 0.0, 2.0, 0.6, 1.0), 1.4);
    }

    #[test]
    fn radial_decay_matches_iteration() {
        let mut d = 1.0f32;
        for i in 0..16 {
            assert!((radial_decay(0.96, i) - d).abs() < 1e-6);
            d *= 0.96;
        }
    }

    #[test]
    fn radial_accumulate_brighter_near_light() {
        let s = GodRaysSettings {
            intensity: 1.0,
            disk_strength: 1.0,
            samples: 16,
            ..Default::default()
        };
        let occ = |uv: [f32; 2]| sun_disk(uv, [0.5, 0.2], 16.0 / 9.0, 0.08);
        let near = radial_accumulate([0.5, 0.3], &s, occ);
        let far = radial_accumulate([0.5, 0.85], &s, occ);
        assert!(near > far, "靠近光源的像素应更亮: near={near} far={far}");
        assert!(near > 0.0 && far >= 0.0);
    }

    #[test]
    fn radial_accumulate_scales_linearly_with_intensity() {
        let a = GodRaysSettings {
            intensity: 1.0,
            samples: 8,
            ..Default::default()
        };
        let b = GodRaysSettings {
            intensity: 2.5,
            ..a
        };
        let occ = |_uv: [f32; 2]| 1.0f32;
        let x = radial_accumulate([0.7, 0.5], &a, occ);
        let y = radial_accumulate([0.7, 0.5], &b, occ);
        assert!((y / x - 2.5).abs() < 1e-4, "强度应为线性乘子: {x} -> {y}");
    }

    #[test]
    fn neutral_settings_produce_zero() {
        let s = GodRaysSettings::default();
        let occ = |_uv: [f32; 2]| 1.0f32;
        assert_eq!(radial_accumulate([0.5, 0.5], &s, occ), 0.0);
    }
}
