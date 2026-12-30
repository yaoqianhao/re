//! 单粒子拖尾（FX-22 / RND-V5）的资产定义与 CPU 侧轨迹采样器。
//!
//! 行为契约见引擎 `docs/FX22_TRAIL_DECISIONS.md`（阶段 3 T5 实施前决策）：
//! - 世界空间采样，轨迹留在世界不随 emitter 变换飘移；
//! - 时间间隔 + 距离双条件采样，静止不记；
//! - 每粒子环形缓冲（`max_samples` 上限，覆盖最老样本）；
//! - 粒子死亡 → 停止采样，样本按独立寿命继续淡出（决策 B）；
//! - 多粒子轨迹互不连接（按粒子身份隔离）。
//!
//! 与 [`crate::WeaponTrail`] 的区别：那是**双端点条带的编辑器预览**（运行时不
//! 模拟武器拖尾）；本结构是**逐粒子历史位置**的运行时真源。

use crate::{ColorGradientAsset, ColorGradientPoint, CurveAsset, CurvePoint};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Emitter 级拖尾配置（`RendererAsset.particle_trail`）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ParticleTrailAsset {
    pub enabled: bool,
    /// 样本寿命（秒）：采样后经过这么久才被回收；粒子死亡后样本继续淡出至此。
    pub lifetime: f32,
    /// 最小采样间隔（秒）：距离未达标时兜底记点，保证慢速运动也有轨迹。
    pub sample_interval: f32,
    /// 最小采样位移（世界单位）：快速运动时按距离加密采样。
    pub min_distance: f32,
    /// 每粒子环形缓冲上限；超出覆盖最老样本（硬预算）。
    pub max_samples: usize,
    /// age_norm（0=新样本，1=到期）→ size 倍率（头宽尾细）。
    pub width_curve: CurveAsset,
    /// age_norm → RGBA 渐变（尾端 alpha→0 形成尾巴渐隐）。
    pub color_gradient: ColorGradientAsset,
    /// 沿丝相位亮度调制深度（0 = 关闭）。亮度乘子在 `[1-amp, 1+amp]`
    /// 间波动——参考帧（FX-21A）"沿丝亮暗流动"观感的实现：亮度波沿
    /// 轨迹传播，丝上出现游走亮节。
    pub pulse_amplitude: f32,
    /// 沿丝的波长（以"样本弧长 / lifetime×平均步长"的归一化口径计；
    /// 等效于"全程波峰数 = 1/wavelength"。0.25 = 全程约 4 个波峰）。
    pub pulse_wavelength: f32,
    /// 相位传播速度（相位/秒）：>0 波向丝尾传播（能量流），<0 反向。
    pub pulse_speed: f32,
    /// 每粒子相位偏移种子（0..1）：避免同 emitter 全部丝同步闪烁。
    pub pulse_seed: f32,
    /// 世界 Y 高度白热增益（0 = 关闭，缺省）。乘子
    /// `1 + gain × exp(-((y - center) / half)^2)`，用于 FX-21A 参考帧的
    /// 「底部一条白热弧」空间锚定亮度；只调制 RGB，不改 alpha/尺寸。
    /// 与 `pulse_amplitude` 相乘叠加：游走亮节 + 固定空间锚点。
    pub height_glow_gain: f32,
    /// 白热弧中心的世界 Y（gain=0 时忽略）。
    pub height_glow_center: f32,
    /// 白热弧半高（世界单位，gain=0 时忽略）：高斯权重的 1/e 半径。
    pub height_glow_half: f32,
    /// 丝段方向低通系数 `[0, 0.95)`（0 = 关闭，缺省）。
    /// `dir_new = normalize(lerp(dir_prev, dir_raw, 1 - smoothing))`——
    /// 抑制 curl 噪声造成的切向抖动，让折线变柔顺曲线。
    pub direction_smoothing: f32,
    /// 方案 C ribbon 半宽的空间起伏幅度 `[0, 0.8]`（0 = 关闭，缺省）。
    /// 半宽乘子 = `(1 + variance × noise(arc)) × (1 - focus × glow(weight))`；
    /// noise 是双频非谐波正弦（低频 0.62 + 高频 0.38），形成确定性的
    /// 「宽窄起伏飘带」观感，波沿累计弧长分布——采样密度变化不改波形。
    /// 只作用于 `collect_ribbons`，胶囊 sprite 路径逐像素不变。
    pub ribbon_width_variance: f32,
    /// 起伏主波长（世界单位弧长，缺省 1.0）；高频分量波长 = 该值 × 0.37。
    pub ribbon_width_wavelength: f32,
    /// 起伏相位传播速度（相位/秒，缺省 0）：>0 波沿丝向尾部流动。
    pub ribbon_width_speed: f32,
    /// 每粒子/每层的额外相位偏移（0..1，缺省 0），避免所有丝同步起伏。
    pub ribbon_width_seed: f32,
    /// 白热带半宽收窄系数 `[0, 0.8]`（0 = 关闭，缺省）：利用已有的
    /// height_glow_center/half 高斯权重，在白热弧处收窄 ribbon，把能量
    /// 集中成细亮弧（缓解连续带摊薄），远离白热带保持原宽度。
    pub ribbon_width_height_focus: f32,
}

impl Default for ParticleTrailAsset {
    fn default() -> Self {
        Self {
            enabled: true,
            lifetime: 1.2,
            sample_interval: 0.03,
            min_distance: 0.05,
            max_samples: 64,
            width_curve: CurveAsset {
                points: vec![
                    CurvePoint {
                        time: 0.0,
                        value: 1.0,
                    },
                    CurvePoint {
                        time: 1.0,
                        value: 0.15,
                    },
                ],
            },
            color_gradient: ColorGradientAsset {
                points: vec![
                    ColorGradientPoint::new(0.0, [1.0, 1.0, 1.0, 1.0]),
                    ColorGradientPoint::new(1.0, [1.0, 1.0, 1.0, 0.0]),
                ],
                red: None,
                green: None,
                blue: None,
                alpha: None,
                absolute_channels: false,
            },
            pulse_amplitude: 0.0,
            pulse_wavelength: 0.25,
            pulse_speed: 1.0,
            pulse_seed: 0.0,
            height_glow_gain: 0.0,
            height_glow_center: 0.0,
            height_glow_half: 0.5,
            direction_smoothing: 0.0,
            ribbon_width_variance: 0.0,
            ribbon_width_wavelength: 1.0,
            ribbon_width_speed: 0.0,
            ribbon_width_seed: 0.0,
            ribbon_width_height_focus: 0.0,
        }
    }
}

/// 世界 Y 高度白热乘子（纯函数，供采样收集与契约测试共用）。
///
/// `gain <= 0` 或非有限输入时恒返回 1.0（零迁移：旧资产逐像素不变）。
/// 权重为高斯钟形 `exp(-d²)`，`d = (y - center)/half`；`half <= 0` 同样关闭。
pub fn height_glow_multiplier(y: f32, center: f32, half: f32, gain: f32) -> f32 {
    if gain <= 0.0 || half <= 0.0 {
        return 1.0;
    }
    if !y.is_finite() || !center.is_finite() || !half.is_finite() || !gain.is_finite() {
        return 1.0;
    }
    let d = (y - center) / half;
    1.0 + gain * (-d * d).exp()
}

/// 方向低通（纯函数）：把新采样的原始切向与上一方向做指数平滑。
///
/// `smoothing <= 0` 时原样返回（零迁移）；上一方向为 ZERO（首样本）时也
/// 原样返回。结果归一化后为单位向量；退化（两向量相消）时退回原始方向。
pub fn smooth_direction(prev: Vec3, raw: Vec3, smoothing: f32) -> Vec3 {
    if smoothing <= 0.0 || prev.length_squared() <= 1.0e-10 || raw.length_squared() <= 1.0e-10 {
        return raw;
    }
    let a = smoothing.clamp(0.0, 0.95);
    let blended = prev * a + raw * (1.0 - a);
    if blended.length_squared() <= 1.0e-10 {
        raw
    } else {
        blended.normalize()
    }
}

/// 方案 C ribbon 半宽乘子（纯函数，供采样收集与契约测试共用）。
///
/// - `variance <= 0` 且 `focus <= 0` 时恒为 1.0（零迁移：旧资产的 ribbon
///   半宽与方案 C 原版逐像素一致）；任一输入非有限也安全返回 1.0。
/// - 起伏：`1 + variance × (0.62·sin(2π·(arc/λ + φ)) + 0.38·sin(2π·(arc/(0.37λ) + 1.7φ + 0.31)))`，
///   `φ = phase_seed + speed × time`。两个非谐波频率叠加避免单频弹簧感，
///   相位按累计弧长而非样本序号，采样密度变化不改波形。
/// - 白热聚焦：`1 - focus × exp(-((y - height_center) / height_half)²)`，
///   与 `height_glow_multiplier` 用同一高斯权重，白热处收窄、别处不动。
/// - 最终乘子 clamp 到 `[0.12, 4.0]`，避免极端参数把带拉成针或爆宽。
pub fn ribbon_width_multiplier(
    arc: f32,
    y: f32,
    time: f32,
    phase_seed: f32,
    variance: f32,
    wavelength: f32,
    speed: f32,
    height_center: f32,
    height_half: f32,
    focus: f32,
) -> f32 {
    let arc_active = variance > 0.0 && wavelength > 0.0;
    let focus_active = focus > 0.0 && height_half > 0.0;
    if !arc_active && !focus_active {
        return 1.0;
    }
    let inputs = [
        arc,
        y,
        time,
        phase_seed,
        variance,
        wavelength,
        speed,
        height_center,
        height_half,
        focus,
    ];
    if !inputs.iter().all(|value| value.is_finite()) {
        return 1.0;
    }
    let wave = if arc_active {
        let phase = phase_seed + speed * time;
        let low = std::f32::consts::TAU * (arc / wavelength + phase);
        let high = std::f32::consts::TAU * (arc / (wavelength * 0.37) + phase * 1.7 + 0.31);
        variance * (0.62 * low.sin() + 0.38 * high.sin())
    } else {
        0.0
    };
    let focus_scale = if focus_active {
        let d = (y - height_center) / height_half;
        1.0 - focus * (-d * d).exp()
    } else {
        1.0
    };
    ((1.0 + wave) * focus_scale).clamp(0.12, 4.0)
}

impl ParticleTrailAsset {
    /// 引擎侧装载校验：预算与采样参数必须是可执行的合法值。
    pub fn validate(&self) -> Result<(), String> {
        if !self.lifetime.is_finite() || self.lifetime <= 0.0 {
            return Err("trail lifetime must be positive and finite".into());
        }
        if !self.sample_interval.is_finite() || self.sample_interval <= 0.0 {
            return Err("trail sample_interval must be positive and finite".into());
        }
        if !self.min_distance.is_finite() || self.min_distance < 0.0 {
            return Err("trail min_distance must be non-negative and finite".into());
        }
        if self.max_samples == 0 || self.max_samples > 4096 {
            return Err("trail max_samples must be in 1..=4096".into());
        }
        if !self.pulse_amplitude.is_finite() || !(0.0..=1.0).contains(&self.pulse_amplitude) {
            return Err("trail pulse_amplitude must be in 0.0..=1.0".into());
        }
        if !self.pulse_wavelength.is_finite() || self.pulse_wavelength <= 0.0 {
            return Err("trail pulse_wavelength must be positive and finite".into());
        }
        if !self.pulse_speed.is_finite() {
            return Err("trail pulse_speed must be finite".into());
        }
        if !self.pulse_seed.is_finite() {
            return Err("trail pulse_seed must be finite".into());
        }
        if !self.height_glow_gain.is_finite() || !(0.0..=8.0).contains(&self.height_glow_gain) {
            return Err("trail height_glow_gain must be in 0.0..=8.0".into());
        }
        if !self.height_glow_center.is_finite() || !self.height_glow_half.is_finite() {
            return Err("trail height_glow center/half must be finite".into());
        }
        if self.height_glow_half < 0.0 {
            return Err("trail height_glow_half must be non-negative".into());
        }
        if !self.direction_smoothing.is_finite() || !(0.0..0.95).contains(&self.direction_smoothing)
        {
            return Err("trail direction_smoothing must be in 0.0..0.95".into());
        }
        if !self.ribbon_width_variance.is_finite()
            || !(0.0..=0.8).contains(&self.ribbon_width_variance)
        {
            return Err("trail ribbon_width_variance must be in 0.0..=0.8".into());
        }
        if !self.ribbon_width_wavelength.is_finite() || self.ribbon_width_wavelength <= 0.0 {
            return Err("trail ribbon_width_wavelength must be positive and finite".into());
        }
        if !self.ribbon_width_speed.is_finite() || self.ribbon_width_speed.abs() > 8.0 {
            return Err("trail ribbon_width_speed must be finite and within +-8".into());
        }
        if !self.ribbon_width_seed.is_finite() || !(0.0..=1.0).contains(&self.ribbon_width_seed) {
            return Err("trail ribbon_width_seed must be in 0.0..=1.0".into());
        }
        if !self.ribbon_width_height_focus.is_finite()
            || !(0.0..=0.8).contains(&self.ribbon_width_height_focus)
        {
            return Err("trail ribbon_width_height_focus must be in 0.0..=0.8".into());
        }
        Ok(())
    }
}

/// 单个轨迹样本：世界空间位置 + 采样时刻的粒子外观快照。
#[derive(Debug, Clone, Copy)]
pub struct TrailSample {
    pub position: Vec3,
    /// 采样时的粒子半径（size × width_curve 会再做 age 调制）。
    pub size: f32,
    /// 采样时的粒子颜色（乘 color_gradient 的 age 调制）。
    pub color: [f32; 4],
    /// 样本年龄（秒）；≥ lifetime 即回收。
    pub age: f32,
    /// 采样时的运动方向（单位向量）；用于把圆片 sprite 沿轨迹拉伸成
    /// 胶囊段——相邻样本的光晕沿运动方向互相补空，丝体呈连续带状
    /// 而非串珠。静止首样本为 ZERO（不拉伸）。
    pub direction: Vec3,
    /// 沿丝的累计弧长（世界单位，从轨迹出生点计）：相位亮度调制的
    /// 空间坐标——波沿弧长分布而非样本序号，采样密度变化不改波形。
    pub arc: f32,
}

/// 连续 ribbon 的一个采样点（方案 C）：世界位置 + 半宽 + RGBA。
///
/// 与 [`TrailSample`]→sprite 的调制完全同源（age 曲线 + pulse + height_glow），
/// 区别只在消费端把相邻点连成三角带而非各自画成拉伸胶囊。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RibbonPoint {
    pub position: Vec3,
    /// 该点的半宽（世界单位）= `sample.size × width_curve(age_norm) × 0.5`。
    pub half_width: f32,
    pub color: [f32; 4],
}

/// 方案 C `emit_from_trail` 的父丝采样点。
///
/// 与 [`RibbonPoint`] 同源（同一 `TrailSample`），但额外携带切向、累计弧长与
/// 样本年龄——它们是「按弧长取点」与「继承丝运动方向」所必需的。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrailEmitPoint {
    pub position: Vec3,
    /// 样本运动切向（单位向量）。
    pub direction: Vec3,
    /// 沿父丝累计弧长（世界单位）。
    pub arc: f32,
    /// 样本年龄（秒）：越小越新。
    pub age: f32,
    pub color: [f32; 4],
}

/// 单条轨迹：一个粒子的环形历史缓冲。
#[derive(Debug, Default)]
pub struct TrailTrack {
    samples: Vec<TrailSample>,
    /// 逻辑起点（环形覆盖后不再是 0）；`samples` 槽位始终满员复用。
    head: usize,
    filled: usize,
    last_sample_position: Option<Vec3>,
    since_last_sample: f32,
    /// 沿丝累计弧长（世界单位）：新样本的 arc = 本值 + 本次位移，
    /// 记录后推进。环形覆盖不改此累计值——波形空间坐标单调递增。
    total_arc: f32,
    /// 上一采样方向（世界空间单位向量）：方向低通的递推状态。
    /// 新轨迹为 ZERO——首样本不平滑，避免继承无关方向。
    last_direction: Vec3,
    /// 粒子是否仍活着（死亡后停止采样，样本继续老化）。
    alive: bool,
}

impl TrailTrack {
    fn new(capacity: usize) -> Self {
        Self {
            samples: Vec::with_capacity(capacity),
            head: 0,
            filled: 0,
            last_sample_position: None,
            since_last_sample: 0.0,
            total_arc: 0.0,
            last_direction: Vec3::ZERO,
            alive: true,
        }
    }

    /// 推进样本年龄并回收到期样本（返回回收数量）。
    fn age(&mut self, dt: f32, lifetime: f32) -> usize {
        let mut expired = 0;
        for sample in self.samples.iter_mut() {
            sample.age += dt;
        }
        // 从最老端回收。
        while self.filled > 0 {
            let oldest = (self.head + self.samples.len() - self.filled) % self.samples.len();
            if self.samples[oldest].age >= lifetime {
                self.filled -= 1;
                expired += 1;
            } else {
                break;
            }
        }
        expired
    }

    /// 尝试按双条件（时间/距离）采样。
    fn sample(
        &mut self,
        position: Vec3,
        size: f32,
        color: [f32; 4],
        dt: f32,
        asset: &ParticleTrailAsset,
    ) -> bool {
        if !self.alive {
            return false;
        }
        self.since_last_sample += dt;
        let moved = self
            .last_sample_position
            .is_none_or(|last| (position - last).length() >= asset.min_distance);
        let due = self.since_last_sample >= asset.sample_interval;
        if !moved && !due {
            return false;
        }
        // 运动方向：优先用上次样本位置差分（真实轨迹切向）；无上次位置
        // （首样本）或位移过小时退化为 ZERO（渲染侧不拉伸）。
        let (raw_direction, step) = self
            .last_sample_position
            .map(|last| {
                let delta = position - last;
                let length = delta.length();
                if length > 1.0e-5 {
                    (delta / length, length)
                } else {
                    (Vec3::ZERO, 0.0)
                }
            })
            .unwrap_or((Vec3::ZERO, 0.0));
        let direction = smooth_direction(
            self.last_direction,
            raw_direction,
            asset.direction_smoothing,
        );
        self.last_direction = direction;
        let arc = self.total_arc + step;
        // 首样本无条件记（last 为 None 时 moved 已为 true）。
        if self.samples.len() < asset.max_samples {
            // 成长阶段：push 到尾部，filled 同步增长（此时 ring 尚未回绕）。
            self.samples.push(TrailSample {
                position,
                size,
                color,
                age: 0.0,
                direction,
                arc,
            });
            self.filled = self.samples.len();
        } else {
            // 满员阶段：覆盖 head 槽位并前移；filled 保持 = len。
            let slot = self.head;
            self.samples[slot] = TrailSample {
                position,
                size,
                color,
                age: 0.0,
                direction,
                arc,
            };
            self.head = (self.head + 1) % self.samples.len();
            self.filled = self.samples.len();
        }
        self.last_sample_position = Some(position);
        self.since_last_sample = 0.0;
        self.total_arc = arc;
        true
    }

    fn mark_dead(&mut self) {
        self.alive = false;
    }

    fn is_empty(&self) -> bool {
        self.filled == 0
    }
}

/// 单实例的拖尾世界：粒子身份 → 轨迹。
///
/// 粒子身份用 `(emitter_index, random_seed)`——random_seed 是粒子的持久随机
/// 种子（出生即定），死亡后重生的新粒子拿到新种子，天然不继承旧轨迹。
#[derive(Debug, Default)]
pub struct TrailWorld {
    tracks: HashMap<(usize, u32), TrailTrack>,
    /// 超预算告警只发一次。
    budget_warned: bool,
    /// 世界累计时间（秒）：update 内按 dt 自累计——相位亮度波的传播
    /// 时间轴。暂停（调用方不调 update）时波自动冻结。
    time: f32,
}

impl TrailWorld {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.tracks.clear();
        self.budget_warned = false;
        self.time = 0.0;
    }

    /// 当前世界时间（秒）——调试与测试用。
    pub fn time(&self) -> f32 {
        self.time
    }

    /// 每帧推进：老化所有样本 → 对活粒子按双条件采样。
    ///
    /// `alive_particles` 是调用方筛出的 `(身份, 位置, size, color)` 列表；
    /// 拖尾 sprite 由调用方从 [`Self::collect_sprites`] 读取。
    pub fn update(
        &mut self,
        dt: f32,
        asset: &ParticleTrailAsset,
        alive_particles: &[(usize, u32, Vec3, f32, [f32; 4])],
    ) -> Vec<String> {
        let mut warnings = Vec::new();
        if !asset.enabled {
            return warnings;
        }
        self.time += dt;
        // 1) 全部轨迹老化（含死亡粒子的余迹）。
        for track in self.tracks.values_mut() {
            track.age(dt, asset.lifetime);
        }
        // 2) 对活粒子采样。
        for &(emitter_index, seed, position, size, color) in alive_particles {
            let capacity = asset.max_samples;
            let track = self
                .tracks
                .entry((emitter_index, seed))
                .or_insert_with(|| TrailTrack::new(capacity));
            if track.samples.len() < asset.max_samples
                && track.samples.capacity() < asset.max_samples
            {
                track
                    .samples
                    .reserve(asset.max_samples - track.samples.len());
            }
            track.sample(position, size, color, dt, asset);
        }
        // 3) 标记死亡：本帧不在 alive 列表里的既有轨迹（保守做法——粒子在
        //    CPU world 里死后不再出现在 alive 列表）。
        let alive_ids: std::collections::HashSet<_> = alive_particles
            .iter()
            .map(|&(emitter_index, seed, ..)| (emitter_index, seed))
            .collect();
        for (id, track) in self.tracks.iter_mut() {
            if !alive_ids.contains(id) {
                track.mark_dead();
            }
        }
        // 4) 回收空轨迹。
        self.tracks.retain(|_, track| !track.is_empty());
        // 5) 预算告警（一次性）。
        if !self.budget_warned && self.tracks.len() > 1024 {
            self.budget_warned = true;
            warnings
                .push("trail: over 1024 concurrent tracks - consider a lower spawn rate".into());
        }
        warnings
    }

    /// 收集本帧要渲染的拖尾 sprite（位置/尺寸/颜色/运动方向已按 age 曲线调制）。
    ///
    /// 返回 `(position, size, color, direction)`；调用方转成引擎的
    /// `ParticleSprite`——direction 是样本的运动切向（单位向量），渲染侧
    /// 沿它把圆片拉伸成胶囊段（丝体连续带状），ZERO 表示不拉伸。
    ///
    /// 沿丝相位亮度调制（`pulse_amplitude > 0` 时启用）：亮度乘子按
    /// `1 + amp × cos(2π × (arc/λ − speed×t + seed))` 波动——arc 是样本
    /// 沿丝累计弧长（空间坐标），speed×t 是传播相位（时间坐标），seed
    /// 是每粒子固定偏移（`random_seed` 归一化，防全丝同步闪烁）。
    /// 波形随采样密度变化保持稳定（按弧长而非样本序号）。
    /// 单个样本的 age/pulse/height_glow 调制（collect_sprites 与 collect_ribbons 共用）。
    /// 返回 `(size × width_curve, 调制后的 RGBA)`。
    fn modulate(
        &self,
        sample: &TrailSample,
        asset: &ParticleTrailAsset,
        pulse_enabled: bool,
        phase_offset: f32,
    ) -> (f32, [f32; 4]) {
        let age_norm = (sample.age / asset.lifetime).clamp(0.0, 1.0);
        let width = asset.width_curve.evaluate(age_norm);
        let tint = asset.color_gradient.evaluate(age_norm);
        // 相位亮度波：空间频率 = 1/λ（λ 以弧长计），时间项 = speed×t。
        // 乘子范围 [1-amp, 1+amp]；只调制 RGB（alpha 由渐变负责）。
        let pulse = if pulse_enabled {
            let phase = std::f32::consts::TAU
                * (sample.arc / asset.pulse_wavelength - asset.pulse_speed * self.time
                    + phase_offset);
            1.0 + asset.pulse_amplitude * phase.cos()
        } else {
            1.0
        };
        let height = height_glow_multiplier(
            sample.position.y,
            asset.height_glow_center,
            asset.height_glow_half,
            asset.height_glow_gain,
        );
        let brightness = pulse * height;
        let color = [
            sample.color[0] * tint[0] * brightness,
            sample.color[1] * tint[1] * brightness,
            sample.color[2] * tint[2] * brightness,
            sample.color[3] * tint[3],
        ];
        (sample.size * width, color)
    }

    pub fn collect_sprites(
        &self,
        asset: &ParticleTrailAsset,
        per_track_seed: impl Fn((usize, u32)) -> f32,
    ) -> Vec<(Vec3, f32, [f32; 4], Vec3)> {
        let mut out = Vec::new();
        let pulse_enabled = asset.pulse_amplitude > 0.0;
        for (&track_id, track) in self.tracks.iter() {
            let phase_offset = if pulse_enabled {
                per_track_seed(track_id)
            } else {
                0.0
            };
            for sample in track.samples.iter() {
                let (size, color) = self.modulate(sample, asset, pulse_enabled, phase_offset);
                out.push((sample.position, size, color, sample.direction));
            }
        }
        out
    }

    /// 方案 C：按轨迹输出连续 ribbon 采样点，供渲染侧连成三角带。
    ///
    /// 每条轨迹一个 `Vec<RibbonPoint>`，点按**弧时间顺序**（最老→最新）排列——
    /// 环形缓冲的 `head` 指向最老槽，故起点为 `(head + len - filled) % len`。
    /// 调制与 [`Self::collect_sprites`] 共用 `modulate`，逐点颜色完全一致；
    /// 半宽 = `size`（与 sprite 着色器的 `uv.y × size` 同口径，保证等宽）。
    pub fn collect_ribbons(
        &self,
        asset: &ParticleTrailAsset,
        per_track_seed: impl Fn((usize, u32)) -> f32,
    ) -> Vec<Vec<RibbonPoint>> {
        let mut out = Vec::new();
        let pulse_enabled = asset.pulse_amplitude > 0.0;
        let width_enabled =
            asset.ribbon_width_variance > 0.0 || asset.ribbon_width_height_focus > 0.0;
        for (&track_id, track) in self.tracks.iter() {
            if track.filled < 2 || track.samples.is_empty() {
                continue; // 单点无法连成带
            }
            // 宽度起伏与亮度波共用每粒子相位种子，再加资产层偏移；
            // 两者都关闭时 phase_offset 仍为 0——旧路径逐像素不变。
            let phase_offset = if pulse_enabled || width_enabled {
                per_track_seed(track_id)
            } else {
                0.0
            };
            let len = track.samples.len();
            let start = (track.head + len - track.filled) % len;
            let mut ribbon = Vec::with_capacity(track.filled);
            for k in 0..track.filled {
                let sample = &track.samples[(start + k) % len];
                let (size, color) = self.modulate(sample, asset, pulse_enabled, phase_offset);
                let width_multiplier = ribbon_width_multiplier(
                    sample.arc,
                    sample.position.y,
                    self.time,
                    phase_offset + asset.ribbon_width_seed,
                    asset.ribbon_width_variance,
                    asset.ribbon_width_wavelength,
                    asset.ribbon_width_speed,
                    asset.height_glow_center,
                    asset.height_glow_half,
                    asset.ribbon_width_height_focus,
                );
                ribbon.push(RibbonPoint {
                    position: sample.position,
                    half_width: size * width_multiplier,
                    color,
                });
            }
            out.push(ribbon);
        }
        out
    }

    /// 方案 C：按轨迹输出父丝采样点，供子 emitter 逐点出生。
    ///
    /// 每条轨迹一个 `Vec<TrailEmitPoint>`，弧时间顺序（最老→最新），与
    /// [`Self::collect_ribbons`] 同一环形缓冲遍历口径。不读取任何 ribbon
    /// 宽度/相位参数——这些是渲染调制，与「丝在哪里」无关。
    /// 本方法只读，不改变任何现有路径。
    pub fn collect_emit_points(&self, _asset: &ParticleTrailAsset) -> Vec<Vec<TrailEmitPoint>> {
        let mut out = Vec::new();
        for track in self.tracks.values() {
            if track.filled == 0 || track.samples.is_empty() {
                continue;
            }
            let len = track.samples.len();
            let start = (track.head + len - track.filled) % len;
            let mut points = Vec::with_capacity(track.filled);
            for k in 0..track.filled {
                let sample = &track.samples[(start + k) % len];
                points.push(TrailEmitPoint {
                    position: sample.position,
                    direction: sample.direction,
                    arc: sample.arc,
                    age: sample.age,
                    color: sample.color,
                });
            }
            out.push(points);
        }
        out
    }

    /// 方案 C：只采集指定 emitter 的父丝采样点，扁平拼接所有轨迹。
    ///
    /// 引擎侧多个 emitter 共用一个 `TrailWorld`（按 `(emitter_index, seed)`
    /// 分轨迹），桥接时必须按父 emitter 过滤，避免把别的丝的点也当作出生源。
    /// 每条轨迹内部 arc 单调递增，跨轨迹时 arc 回退——runtime 的
    /// `pick_trail_point` 据此切分轨迹边界。
    pub fn collect_emit_points_for(
        &self,
        asset: &ParticleTrailAsset,
        emitter_index: usize,
    ) -> Vec<TrailEmitPoint> {
        let mut out = Vec::new();
        for (&(owner, _seed), track) in self.tracks.iter() {
            if owner != emitter_index || track.filled == 0 || track.samples.is_empty() {
                continue;
            }
            let len = track.samples.len();
            let start = (track.head + len - track.filled) % len;
            for k in 0..track.filled {
                let sample = &track.samples[(start + k) % len];
                out.push(TrailEmitPoint {
                    position: sample.position,
                    direction: sample.direction,
                    arc: sample.arc,
                    age: sample.age,
                    color: sample.color,
                });
            }
        }
        // 与 collect_emit_points 共用 asset 口径（当前只读字段，未来若加
        // 调制过滤可在此统一处理）。
        let _ = asset;
        out
    }

    /// 当前轨迹条数（测试与预算观察用）。
    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }

    /// 指定身份的样本数（测试隔离性用）。
    pub fn sample_count(&self, emitter_index: usize, seed: u32) -> usize {
        self.tracks
            .get(&(emitter_index, seed))
            .map(|track| track.samples.len())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset() -> ParticleTrailAsset {
        ParticleTrailAsset {
            sample_interval: 0.0,
            min_distance: 0.0,
            ..ParticleTrailAsset::default()
        }
    }

    #[test]
    fn samples_age_and_expire_independently() {
        let mut world = TrailWorld::new();
        let a = asset();
        let p = (0usize, 1u32, Vec3::ONE, 0.5, [1.0, 1.0, 1.0, 1.0]);
        world.update(0.1, &a, &[p]);
        assert_eq!(world.sample_count(0, 1), 1);
        // 0.5s 后样本仍活着（lifetime 1.2）。
        world.update(0.5, &a, &[]);
        assert_eq!(world.sample_count(0, 1), 1, "寿命内样本应保留");
        // 粒子死了（不在 alive 列表），样本继续老化；1.2s 后回收。
        world.update(0.7, &a, &[]);
        assert_eq!(
            world.sample_count(0, 1),
            0,
            "死亡后样本按独立寿命淡出至消失（决策 B）"
        );
    }

    /// 相位亮度调制：脉冲开启时颜色随弧长波动且随时间传播；关闭时恒等。
    #[test]
    fn pulse_modulates_brightness_along_arc_and_over_time() {
        let mut world = TrailWorld::new();
        // 直线匀速采样：样本 arc 均匀递增。
        let a = ParticleTrailAsset {
            lifetime: 10.0,
            sample_interval: 0.001,
            min_distance: 0.0,
            pulse_amplitude: 0.5,
            pulse_wavelength: 2.0,
            pulse_speed: 0.0,
            pulse_seed: 0.0,
            ..asset()
        };
        for i in 0..21u32 {
            let pos = Vec3::new(i as f32 * 0.2, 0.0, 0.0); // 步长 0.2，总弧长 4.0 = 2 波长
            world.update(0.01, &a, &[(0, 1, pos, 0.5, [1.0, 1.0, 1.0, 1.0])]);
        }
        let sprites = world.collect_sprites(&a, |_| 0.0);
        assert!(sprites.len() >= 20, "应有完整轨迹样本");
        // 波长 2.0、步长 0.2 → 每 10 个样本一个周期；弧长 0（cos=1 峰）与
        // 弧长 1.0（半周期，cos=-1 谷）的亮度应显著不同。
        let brightness = |index: usize| sprites[index].1; // 占位，真正用色值
        let _ = brightness;
        let peak = sprites[0].2; // arc=0 处
        let trough = sprites[5].2; // arc=1.0 处（cos(π)=-1）
        assert!(
            peak[0] > trough[0] * 1.5,
            "波峰亮度应显著高于波谷：peak {} trough {}",
            peak[0],
            trough[0]
        );
        assert!((trough[0] - 0.5).abs() < 0.05, "谷底应为 1-amp=0.5");
        // 时间传播：speed=2 → 推进 0.21s 后原谷底位置亮度回升。
        let a2 = ParticleTrailAsset {
            pulse_speed: 2.0,
            ..a.clone()
        };
        let mut world2 = TrailWorld::new();
        for i in 0..21u32 {
            let pos = Vec3::new(i as f32 * 0.2, 0.0, 0.0);
            world2.update(0.01, &a2, &[(0, 1, pos, 0.5, [1.0, 1.0, 1.0, 1.0])]);
        }
        // 此时 time=0.21，弧长 1.0 处相位 = 2π×(1.0/2.0 − 2.0×0.21) = π×(1−0.84)>0 → 变亮
        let shifted = world2.collect_sprites(&a2, |_| 0.0);
        let shifted_trough = shifted[5].2;
        assert!(
            shifted_trough[0] > trough[0],
            "波随时间传播后原谷底应变亮：{} → {}",
            trough[0],
            shifted_trough[0]
        );
        // 关闭调制：亮度恒等（amp=0 时波谷也是原色）。
        let a3 = ParticleTrailAsset {
            pulse_amplitude: 0.0,
            ..a.clone()
        };
        let off = TrailWorld::default();
        let _ = off;
        let mut world3 = TrailWorld::new();
        for i in 0..21u32 {
            let pos = Vec3::new(i as f32 * 0.2, 0.0, 0.0);
            world3.update(0.01, &a3, &[(0, 1, pos, 0.5, [1.0, 1.0, 1.0, 1.0])]);
        }
        let flat = world3.collect_sprites(&a3, |_| 0.0);
        assert!(
            (flat[0].2[0] - flat[5].2[0]).abs() < 1.0e-5,
            "amp=0 时亮度不应波动"
        );
    }

    #[test]
    fn ring_buffer_overwrites_oldest_sample() {
        let mut world = TrailWorld::new();
        let a = ParticleTrailAsset {
            max_samples: 4,
            ..asset()
        };
        // 8 次采样（每次都因距离达标而记录）。
        for i in 0..8u32 {
            let pos = Vec3::new(i as f32, 0.0, 0.0);
            world.update(0.1, &a, &[(0, 7, pos, 0.5, [1.0; 4])]);
        }
        assert_eq!(
            world.sample_count(0, 7),
            4,
            "环形缓冲应覆盖最老样本，不超过 max_samples"
        );
    }

    #[test]
    fn particles_do_not_share_tracks() {
        let mut world = TrailWorld::new();
        let a = asset();
        world.update(
            0.1,
            &a,
            &[
                (0, 11, Vec3::X, 0.5, [1.0; 4]),
                (0, 22, Vec3::Y, 0.5, [1.0; 4]),
            ],
        );
        assert_eq!(world.track_count(), 2, "两个粒子两条独立轨迹");
        assert_eq!(world.sample_count(0, 11), 1);
        assert_eq!(world.sample_count(0, 22), 1);
    }

    #[test]
    fn respawned_particle_gets_a_fresh_track() {
        let mut world = TrailWorld::new();
        let a = asset();
        // 第一世：seed 5。
        world.update(0.1, &a, &[(0, 5, Vec3::ZERO, 0.5, [1.0; 4])]);
        world.update(0.1, &a, &[]); // 死亡，样本老化中
        world.update(a.lifetime, &a, &[]); // 等到全部回收
                                           // 第二世：同 emitter 新 seed（重生）。
        world.update(0.1, &a, &[(0, 6, Vec3::ZERO, 0.5, [1.0; 4])]);
        assert_eq!(world.track_count(), 1, "新粒子新轨迹，无历史继承");
    }

    #[test]
    fn validate_rejects_bad_budgets() {
        let mut a = asset();
        a.max_samples = 0;
        assert!(a.validate().is_err());
        a.max_samples = 8192;
        assert!(a.validate().is_err());
        a.max_samples = 64;
        a.lifetime = 0.0;
        assert!(a.validate().is_err());
        a.lifetime = 1.0;
        // asset() 把 sample_interval 压到 0（采样测试需要），validate 要求 >0——
        // 这里用 default 的合法值验证通过路径。
        let ok = ParticleTrailAsset::default();
        assert!(ok.validate().is_ok());
        assert!(a.validate().is_err(), "sample_interval=0 应不合法");
    }

    // ---- FX-21A 改进 B：高度白热 + 方向低通 ----

    #[test]
    fn height_glow_multiplier_is_zero_migration_and_peaks_at_center() {
        // 关闭（gain=0）恒为 1：旧资产逐像素不变。
        assert_eq!(height_glow_multiplier(1.0, 1.0, 0.5, 0.0), 1.0);
        // 中心处 1 + gain。
        let peak = height_glow_multiplier(1.0, 1.0, 0.5, 2.0);
        assert!((peak - 3.0).abs() < 1.0e-6, "center 应为 1+gain: {peak}");
        // 一个半高外 exp(-1) 衰减。
        let edge = height_glow_multiplier(1.5, 1.0, 0.5, 2.0);
        assert!(
            (edge - (1.0 + 2.0 * (-1.0f32).exp())).abs() < 1.0e-5,
            "half-height 处应衰减到 exp(-1)"
        );
        // 远处几乎无增益，且非有限输入安全关闭。
        assert!(height_glow_multiplier(5.0, 1.0, 0.5, 2.0) < 1.001);
        assert_eq!(height_glow_multiplier(f32::NAN, 1.0, 0.5, 2.0), 1.0);
        assert_eq!(height_glow_multiplier(1.0, 1.0, 0.0, 2.0), 1.0);
    }

    #[test]
    fn smooth_direction_is_zero_migration_and_normalizes() {
        let raw = Vec3::Y;
        // 关闭 / 首样本（prev=ZERO）时原样返回。
        assert_eq!(smooth_direction(Vec3::X, raw, 0.0), raw);
        assert_eq!(smooth_direction(Vec3::ZERO, raw, 0.6), raw);
        // 0.5 混合后归一化。
        let mixed = smooth_direction(Vec3::X, raw, 0.5);
        assert!((mixed - Vec3::new(0.5, 0.5, 0.0).normalize()).length() < 1.0e-6);
        assert!((mixed.length() - 1.0).abs() < 1.0e-6, "结果必须单位化");
        // 相消退化时退回原始方向，不产生 NaN。
        assert_eq!(smooth_direction(Vec3::X, -Vec3::X, 0.5), -Vec3::X);
    }

    #[test]
    fn collect_sprites_applies_height_glow_only_to_rgb() {
        let mut world = TrailWorld::new();
        let a = ParticleTrailAsset {
            height_glow_gain: 3.0,
            height_glow_center: 1.0,
            height_glow_half: 0.5,
            ..asset()
        };
        // 同一轨迹两个样本：y=1.0 在白热中心，y=3.0 在远处。
        world.update(0.1, &a, &[(0, 1, Vec3::new(0.0, 1.0, 0.0), 0.5, [1.0; 4])]);
        world.update(0.1, &a, &[(0, 1, Vec3::new(0.0, 3.0, 0.0), 0.5, [1.0; 4])]);
        let sprites = world.collect_sprites(&a, |_| 0.0);
        assert_eq!(sprites.len(), 2);
        let peak = sprites[0].2;
        let far = sprites[1].2;
        assert!(
            peak[0] > far[0] * 2.0,
            "白热中心应显著更亮: {peak:?} vs {far:?}"
        );

        // 开关对比：同批样本只改 gain，RGB 变化而 alpha 逐项不变。
        let off = ParticleTrailAsset {
            height_glow_gain: 0.0,
            ..a.clone()
        };
        let flat = world.collect_sprites(&off, |_| 0.0);
        for (on, unchanged) in sprites.iter().zip(flat.iter()) {
            assert!(
                (on.2[3] - unchanged.2[3]).abs() < 1.0e-6,
                "alpha 不受高度加权影响"
            );
            assert!(on.2[0] >= unchanged.2[0] - 1.0e-6, "开启白热只会增亮 RGB");
        }
        assert!(
            (flat[0].2[0] - flat[1].2[0]).abs() < 1.0e-6,
            "gain=0 时不同高度的亮度应一致"
        );
    }

    #[test]
    fn sampled_directions_are_low_passed() {
        let mut world = TrailWorld::new();
        let a = ParticleTrailAsset {
            direction_smoothing: 0.6,
            sample_interval: 0.001,
            min_distance: 0.0,
            ..asset()
        };
        // 直角折线：X → X+Y；低通后方向应落在两者之间而非突跳到 Y。
        world.update(0.01, &a, &[(0, 1, Vec3::ZERO, 0.5, [1.0; 4])]);
        world.update(0.01, &a, &[(0, 1, Vec3::X, 0.5, [1.0; 4])]);
        world.update(0.01, &a, &[(0, 1, Vec3::new(1.0, 1.0, 0.0), 0.5, [1.0; 4])]);
        let sprites = world.collect_sprites(&a, |_| 0.0);
        let last_dir = sprites[2].3;
        assert!(
            last_dir.x > 0.3 && last_dir.y > 0.3,
            "折线方向应被平滑到两切向之间: {last_dir:?}"
        );
        assert!((last_dir.length() - 1.0).abs() < 1.0e-5, "方向保持单位长度");
    }

    #[test]
    fn validate_rejects_bad_height_glow_and_smoothing() {
        let ok = ParticleTrailAsset::default();
        assert!(ok.validate().is_ok());
        let bad = ParticleTrailAsset {
            height_glow_gain: -1.0,
            ..ok.clone()
        };
        assert!(bad.validate().is_err(), "负增益非法");
        let bad = ParticleTrailAsset {
            height_glow_gain: f32::NAN,
            ..ok.clone()
        };
        assert!(bad.validate().is_err(), "NaN 增益非法");
        let bad = ParticleTrailAsset {
            height_glow_half: -0.5,
            ..ok.clone()
        };
        assert!(bad.validate().is_err(), "负半高非法");
        let bad = ParticleTrailAsset {
            direction_smoothing: 0.95,
            ..ok.clone()
        };
        assert!(bad.validate().is_err(), "0.95 上界非法");
        let good = ParticleTrailAsset {
            direction_smoothing: 0.8,
            ..ok
        };
        assert!(good.validate().is_ok(), "0.8 合法");
    }

    // ---- 方案 C：连续 ribbon 采样 ----

    #[test]
    fn collect_ribbons_matches_sprites_color_and_orders_old_to_new() {
        let mut world = TrailWorld::new();
        let a = ParticleTrailAsset {
            width_curve: CurveAsset {
                points: vec![
                    CurvePoint {
                        time: 0.0,
                        value: 1.0,
                    },
                    CurvePoint {
                        time: 1.0,
                        value: 0.2,
                    },
                ],
            },
            ..asset()
        };
        // 沿 X 匀速采样 5 点，arc 单调；pulse/height 关闭 → 调制只来自 age。
        for i in 0..5u32 {
            world.update(
                0.01,
                &a,
                &[(0, 9, Vec3::new(i as f32, 0.0, 0.0), 0.5, [1.0; 4])],
            );
        }
        let ribbons = world.collect_ribbons(&a, |_| 0.0);
        assert_eq!(ribbons.len(), 1, "一条轨迹一条 ribbon");
        let points = &ribbons[0];
        assert_eq!(points.len(), 5, "5 个采样点全进 ribbon");
        // 时间顺序：X 单调递增（0,1,2,3,4）。
        for (i, p) in points.iter().enumerate() {
            assert!(
                (p.position.x - i as f32).abs() < 1.0e-6,
                "ribbon 点应按最老→最新排列: #{} x={}",
                i,
                p.position.x
            );
        }
        // 半宽 = sprite size × 0.5；age_norm=0（新样本）宽、=1（到期）细。
        // points[0] 是最老（age 最大）→ 更细；points[4] 最新 → 更宽。
        assert!(
            points[0].half_width < points[4].half_width,
            "最老样本应更细"
        );
        // 与 collect_sprites 逐点颜色一致（同源 modulate）。
        let sprites = world.collect_sprites(&a, |_| 0.0);
        // sprite 迭代顺序与 ribbon 的 ring 顺序在成长阶段一致（head=0）。
        for (sp, rp) in sprites.iter().zip(points.iter()) {
            assert!(
                (sp.2[0] - rp.color[0]).abs() < 1.0e-6,
                "RGB 应与 sprite 同口径"
            );
            assert!(
                (sp.1 - rp.half_width).abs() < 1.0e-6,
                "半宽应与 sprite size 等宽"
            );
        }
    }

    #[test]
    fn collect_ribbons_walks_ring_buffer_in_time_order() {
        let mut world = TrailWorld::new();
        let a = ParticleTrailAsset {
            max_samples: 4,
            sample_interval: 0.001,
            min_distance: 0.0,
            ..asset()
        };
        // 8 次采样，ring 覆盖两次；每次 X 递增，最老是 X=4，最新是 X=7。
        for i in 0..8u32 {
            world.update(
                0.01,
                &a,
                &[(0, 3, Vec3::new(i as f32, 0.0, 0.0), 0.5, [1.0; 4])],
            );
        }
        let ribbons = world.collect_ribbons(&a, |_| 0.0);
        let xs: Vec<f32> = ribbons[0].iter().map(|p| p.position.x).collect();
        assert_eq!(
            xs,
            vec![4.0, 5.0, 6.0, 7.0],
            "环形覆盖后仍应按时间顺序输出最老→最新，不得按槽位序错连"
        );
    }

    #[test]
    fn collect_ribbons_skips_single_point_tracks() {
        let mut world = TrailWorld::new();
        let a = asset();
        world.update(0.1, &a, &[(0, 1, Vec3::ZERO, 0.5, [1.0; 4])]);
        assert!(
            world.collect_ribbons(&a, |_| 0.0).is_empty(),
            "单点轨迹无法连成带，应跳过"
        );
    }

    // ---- 方案 C 续：按弧长/噪声调制的宽度起伏 ----

    #[test]
    fn ribbon_width_multiplier_is_zero_migration_and_bounded() {
        // 全部关闭：任意弧长/高度恒为 1（旧资产逐像素不变）。
        assert_eq!(
            ribbon_width_multiplier(1.5, 0.2, 3.0, 0.3, 0.0, 1.0, 0.0, 0.2, 0.2, 0.0),
            1.0
        );
        // 非有限输入安全关闭。
        assert_eq!(
            ribbon_width_multiplier(f32::NAN, 0.2, 3.0, 0.3, 0.4, 1.0, 0.0, 0.2, 0.2, 0.0),
            1.0
        );
        // 开启起伏：乘子始终落在 clamp 范围内，且不会恒等于 1。
        let values: Vec<f32> = (0..200)
            .map(|i| {
                ribbon_width_multiplier(
                    i as f32 * 0.137,
                    2.0,
                    0.0,
                    0.0,
                    0.45,
                    0.9,
                    0.0,
                    0.2,
                    0.2,
                    0.0,
                )
            })
            .collect();
        assert!(values.iter().all(|v| (0.12..=4.0).contains(v)));
        let min = values.iter().cloned().fold(f32::INFINITY, f32::min);
        let max = values.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        assert!(max - min > 0.4, "应出现明显宽窄起伏: {min}..{max}");
    }

    #[test]
    fn ribbon_width_multiplier_travels_and_focuses_bottom_glow() {
        let at =
            |time: f32| ribbon_width_multiplier(1.3, 2.0, time, 0.2, 0.4, 1.0, 1.0, 0.2, 0.2, 0.0);
        assert!(
            (at(0.0) - at(0.25)).abs() > 0.05,
            "speed>0 时同一弧长位置的宽度应随时间流动"
        );
        // 白热聚焦：中心处收窄 1-focus，远处几乎不变。
        let center = ribbon_width_multiplier(0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.5, 0.5);
        let far = ribbon_width_multiplier(0.0, 5.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.5, 0.5);
        assert!((center - 0.5).abs() < 1.0e-6, "白热中心应收窄到 1-focus");
        assert!((far - 1.0).abs() < 1.0e-6, "远离白热带不应收窄");
    }

    #[test]
    fn collect_ribbons_modulates_width_without_touching_sprite_size() {
        let mut world = TrailWorld::new();
        let a = ParticleTrailAsset {
            lifetime: 10.0,
            sample_interval: 0.001,
            min_distance: 0.0,
            ribbon_width_variance: 0.5,
            ribbon_width_wavelength: 0.5,
            ..asset()
        };
        for i in 0..24u32 {
            let y = 2.0 + (i as f32 * 0.7).sin() * 0.2; // 远离白热带
            world.update(
                0.01,
                &a,
                &[(0, 1, Vec3::new(i as f32 * 0.11, y, 0.0), 0.5, [1.0; 4])],
            );
        }
        let ribbons = world.collect_ribbons(&a, |_| 0.0);
        let widths: Vec<f32> = ribbons[0].iter().map(|p| p.half_width).collect();
        let min = widths.iter().cloned().fold(f32::INFINITY, f32::min);
        let max = widths.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        assert!(max - min > 0.02, "ribbon 半宽应随弧长起伏: {min}..{max}");
        // sprite 路径不读新字段：尺寸仍只由 size × width_curve 决定。
        let sprites = world.collect_sprites(&a, |_| 0.0);
        let off = ParticleTrailAsset {
            ribbon_width_variance: 0.0,
            ..a.clone()
        };
        let plain = world.collect_sprites(&off, |_| 0.0);
        for (with, without) in sprites.iter().zip(plain.iter()) {
            assert!(
                (with.1 - without.1).abs() < 1.0e-6,
                "sprite 尺寸不受 ribbon 起伏影响"
            );
        }
    }

    #[test]
    fn validate_rejects_bad_ribbon_width_params() {
        let ok = ParticleTrailAsset::default();
        assert!(ok.validate().is_ok());
        let bad = ParticleTrailAsset {
            ribbon_width_variance: 1.2,
            ..ok.clone()
        };
        assert!(bad.validate().is_err(), "variance 上界非法");
        let bad = ParticleTrailAsset {
            ribbon_width_wavelength: 0.0,
            ..ok.clone()
        };
        assert!(bad.validate().is_err(), "波长必须为正");
        let bad = ParticleTrailAsset {
            ribbon_width_height_focus: f32::NAN,
            ..ok.clone()
        };
        assert!(bad.validate().is_err(), "NaN 聚焦非法");
        let good = ParticleTrailAsset {
            ribbon_width_variance: 0.45,
            ribbon_width_height_focus: 0.5,
            ..ok
        };
        assert!(good.validate().is_ok());
    }
}
