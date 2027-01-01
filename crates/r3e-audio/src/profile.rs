//! 音效模式（DSP 预设）：标准 / 双声道 / 环绕声 / 高保真 / 重低音。
//!
//! 设计要点：
//! * [`ProfileSource`] 是包在解码源外的一层 `Source`，逐帧做轻量 DSP；
//! * 模式通过 `Arc<AtomicU8>` 共享：`set_profile` 只改一个原子值，**在播的声音立即生效**；
//! * 参数表（[`PresetParams`]）集中管理各模式系数，切换时按控制块平滑过渡（不重置滤波 /
//!   延迟线状态，避免切换爆音）；输出经 lookahead 限幅 + 安全夹取；
//! * 单声道源在音效处理层展开成双声道（标准模式为双单声道，逐样本复制；双声道 / 环绕声
//!   用短延迟做去相关展宽）；>2 声道原样放行；标准模式立体声逐位透传。

use std::num::NonZero;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rodio::source::Source;
use rodio::{ChannelCount, SampleRate};

use crate::spatial_fx::{OutputLayout, SpatialControl, SpatialProcessor};

/// 音效模式。判别值即共享原子里的存储值，顺序不可随意调整。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum SoundProfile {
    /// 标准：原声直通，不做任何处理。
    #[default]
    Standard = 0,
    /// 双声道：中侧（Mid/Side）展宽，左右分离度更高。
    Stereo = 1,
    /// 环绕声：左右交叉延迟（Haas），营造包围感。
    Surround = 2,
    /// 高保真：高频搁架提亮 + 整体留余量。
    HiFi = 3,
    /// 重低音：低频搁架增益。
    Bass = 4,
}

impl SoundProfile {
    /// 全部模式（按菜单展示顺序）。
    pub const ALL: [SoundProfile; 5] = [
        SoundProfile::Standard,
        SoundProfile::Stereo,
        SoundProfile::Surround,
        SoundProfile::HiFi,
        SoundProfile::Bass,
    ];

    /// 原子值 → 枚举；未知值退回标准。
    pub fn from_u8(value: u8) -> Self {
        match value {
            1 => SoundProfile::Stereo,
            2 => SoundProfile::Surround,
            3 => SoundProfile::HiFi,
            4 => SoundProfile::Bass,
            _ => SoundProfile::Standard,
        }
    }

    /// 枚举 → 原子值。
    pub fn as_u8(self) -> u8 {
        self as u8
    }

    /// 名字 → 模式（大小写不敏感，带常见别名）；认不出返回 `None`。
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "standard" | "flat" | "default" | "normal" => Some(SoundProfile::Standard),
            "stereo" | "dual" | "wide" | "stereo_wide" => Some(SoundProfile::Stereo),
            "surround" | "3d" | "haas" => Some(SoundProfile::Surround),
            "hifi" | "hi_fi" | "high_fidelity" => Some(SoundProfile::HiFi),
            "bass" | "bass_boost" | "bassboost" | "subwoofer" => Some(SoundProfile::Bass),
            _ => None,
        }
    }

    /// 规范名（脚本 API / 日志 / 设置值）。
    pub fn name(self) -> &'static str {
        match self {
            SoundProfile::Standard => "standard",
            SoundProfile::Stereo => "stereo",
            SoundProfile::Surround => "surround",
            SoundProfile::HiFi => "hifi",
            SoundProfile::Bass => "bass",
        }
    }

    /// 中文标签（状态行 / 设置页用）。
    pub fn label(self) -> &'static str {
        match self {
            SoundProfile::Standard => "标准",
            SoundProfile::Stereo => "双声道",
            SoundProfile::Surround => "环绕声",
            SoundProfile::HiFi => "高保真",
            SoundProfile::Bass => "重低音",
        }
    }

    /// 预设参数表：所有 DSP 系数都从这里取，便于后续扩展自定义预设。
    pub fn params(self) -> PresetParams {
        match self {
            SoundProfile::Standard => PresetParams::neutral(),
            SoundProfile::Stereo => PresetParams {
                width: 2.2,
                headroom: 0.9,
                mono_delay_ms: 0.6,
                ..PresetParams::neutral()
            },
            SoundProfile::Surround => PresetParams {
                width: 1.3,
                cross_delay_ms: 1.5,
                cross_gain: 0.55,
                headroom: 0.85,
                mono_delay_ms: 1.5,
                ..PresetParams::neutral()
            },
            SoundProfile::HiFi => PresetParams {
                width: 1.05,
                high_shelf_db: 9.0,
                high_fc: 3500.0,
                headroom: 0.78,
                ..PresetParams::neutral()
            },
            SoundProfile::Bass => PresetParams {
                low_shelf_db: 10.0,
                low_fc: 140.0,
                headroom: 0.8,
                ..PresetParams::neutral()
            },
        }
    }
}

/// 音效预设参数表（线性域；增益为 dB）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PresetParams {
    /// 中侧展宽倍数（1.0 = 不展宽）。
    pub width: f32,
    /// 交叉 / 去相关延迟（毫秒）。
    pub cross_delay_ms: f32,
    /// 环绕声左右交叉馈送增益。
    pub cross_gain: f32,
    /// 低架增益（dB）与转折频率（Hz）。
    pub low_shelf_db: f32,
    pub low_fc: f32,
    /// 高架增益（dB）与转折频率（Hz）。
    pub high_shelf_db: f32,
    pub high_fc: f32,
    /// 单声道源去相关延迟（毫秒）。
    pub mono_delay_ms: f32,
    /// 输出余量（<1 留出限幅空间）。
    pub headroom: f32,
    /// 限幅器门限。
    pub ceiling: f32,
}

impl PresetParams {
    /// 完全中性（标准模式）。
    pub const fn neutral() -> Self {
        Self {
            width: 1.0,
            cross_delay_ms: 0.0,
            cross_gain: 0.0,
            low_shelf_db: 0.0,
            low_fc: 120.0,
            high_shelf_db: 0.0,
            high_fc: 4500.0,
            mono_delay_ms: 0.0,
            headroom: 1.0,
            ceiling: 0.98,
        }
    }

    fn is_neutral(&self) -> bool {
        self.width == 1.0
            && self.cross_gain == 0.0
            && self.low_shelf_db == 0.0
            && self.high_shelf_db == 0.0
            && self.headroom == 1.0
    }

    fn blend(&mut self, target: &PresetParams, alpha: f32) {
        let a = alpha.clamp(0.0, 1.0);
        let mix = |cur: f32, tgt: f32| cur + (tgt - cur) * a;
        self.width = mix(self.width, target.width);
        self.cross_delay_ms = mix(self.cross_delay_ms, target.cross_delay_ms);
        self.cross_gain = mix(self.cross_gain, target.cross_gain);
        self.low_shelf_db = mix(self.low_shelf_db, target.low_shelf_db);
        self.low_fc = mix(self.low_fc, target.low_fc);
        self.high_shelf_db = mix(self.high_shelf_db, target.high_shelf_db);
        self.high_fc = mix(self.high_fc, target.high_fc);
        self.mono_delay_ms = mix(self.mono_delay_ms, target.mono_delay_ms);
        self.headroom = mix(self.headroom, target.headroom);
        self.ceiling = mix(self.ceiling, target.ceiling);
    }
}

/// RBJ 二阶搁架滤波器（转置直接 II 型）。
#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn identity() -> Self {
        Self {
            b0: 1.0,
            ..Self::default()
        }
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    fn set_low_shelf(&mut self, fc: f32, gain_db: f32, rate: f32) {
        if gain_db.abs() < 1e-4 {
            *self = Self::identity();
            return;
        }
        let (b0, b1, b2, a0, a1, a2) = shelf_coeffs(fc, gain_db, rate, true);
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    fn set_high_shelf(&mut self, fc: f32, gain_db: f32, rate: f32) {
        if gain_db.abs() < 1e-4 {
            *self = Self::identity();
            return;
        }
        let (b0, b1, b2, a0, a1, a2) = shelf_coeffs(fc, gain_db, rate, false);
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    fn process(&mut self, x: f32) -> f32 {
        if !x.is_finite() {
            return 0.0;
        }
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        if !y.is_finite() {
            self.reset();
            return 0.0;
        }
        y
    }
}

/// 返回 (b0, b1, b2, a0, a1, a2)；`low = true` 为低架，否则高架。
fn shelf_coeffs(fc: f32, gain_db: f32, rate: f32, low: bool) -> (f32, f32, f32, f32, f32, f32) {
    let fc = fc.clamp(20.0, (rate * 0.45).max(40.0));
    let a = 10f32.powf(gain_db.clamp(-24.0, 24.0) / 40.0);
    let w0 = std::f32::consts::TAU * fc / rate.max(1.0);
    let cos_w = w0.cos();
    let alpha = w0.sin() * 0.5 * std::f32::consts::SQRT_2;
    let sqrt_a_2a = 2.0 * a.sqrt() * alpha;
    let ap1 = a + 1.0;
    let am1 = a - 1.0;
    if low {
        (
            a * (ap1 - am1 * cos_w + sqrt_a_2a),
            2.0 * a * (am1 - ap1 * cos_w),
            a * (ap1 - am1 * cos_w - sqrt_a_2a),
            ap1 + am1 * cos_w + sqrt_a_2a,
            -2.0 * (am1 + ap1 * cos_w),
            ap1 + am1 * cos_w - sqrt_a_2a,
        )
    } else {
        (
            a * (ap1 + am1 * cos_w + sqrt_a_2a),
            -2.0 * a * (am1 + ap1 * cos_w),
            a * (ap1 + am1 * cos_w - sqrt_a_2a),
            ap1 - am1 * cos_w + sqrt_a_2a,
            2.0 * (am1 - ap1 * cos_w),
            ap1 - am1 * cos_w - sqrt_a_2a,
        )
    }
}

/// Lookahead 限幅器（立体声联动）：提前看到峰值，压低延迟后的输出。
struct Limiter {
    delay_l: Vec<f32>,
    delay_r: Vec<f32>,
    pos: usize,
    peak: f32,
    gain: f32,
    release: f32,
    ceiling: f32,
}

impl Limiter {
    fn new(rate: f32, ceiling: f32) -> Self {
        let look = ((rate * 0.0015).round() as usize).max(1);
        Self {
            delay_l: vec![0.0; look],
            delay_r: vec![0.0; look],
            pos: 0,
            peak: 0.0,
            gain: 1.0,
            release: (-1.0 / (rate.max(1.0) * 0.12)).exp(),
            ceiling,
        }
    }

    fn set_ceiling(&mut self, ceiling: f32) {
        self.ceiling = ceiling.clamp(0.5, 1.0);
    }

    fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let peak = l.abs().max(r.abs());
        self.peak = (self.peak * self.release).max(peak);
        let target = if self.peak > self.ceiling {
            self.ceiling / self.peak
        } else {
            1.0
        };
        if target < self.gain {
            self.gain = target;
        } else {
            self.gain += (target - self.gain) * 0.002;
        }
        let out_l = self.delay_l[self.pos] * self.gain;
        let out_r = self.delay_r[self.pos] * self.gain;
        self.delay_l[self.pos] = l;
        self.delay_r[self.pos] = r;
        self.pos = (self.pos + 1) % self.delay_l.len();
        (soft_clip(out_l), soft_clip(out_r))
    }
}

/// 包在解码源外的音效处理层（音效预设 + 空间渲染 + 多声道布局映射）。
pub struct ProfileSource<S> {
    inner: S,
    /// 与后端共享的当前模式（原子值 = [`SoundProfile::as_u8`]）。
    profile: Arc<AtomicU8>,
    /// 与后端共享的空间渲染参数（门面写、音频线程读）。
    spatial: Arc<SpatialControl>,
    spatial_proc: SpatialProcessor,
    /// 当前已生效的模式。
    applied: u8,
    /// 输入声道数（1 / 2 / 其余原样放行）。
    input_channels: usize,
    /// 输出声道数（单声道源在音效层展开为双声道；多声道设备按布局输出）。
    out_channels: usize,
    /// 输出布局（2 声道设备为 Stereo，6/8 声道设备映射 5.1/7.1）。
    layout: OutputLayout,
    /// 当前模式参数（平滑后的实际值）与目标值。
    cur: PresetParams,
    target: PresetParams,
    /// 控制块计数（每 16 帧更新一次参数与滤波器系数）。
    frame_count: usize,
    rate: f32,
    /// 交叉 / 去相关延迟线（左右声道）。
    delay_l: Vec<f32>,
    delay_r: Vec<f32>,
    delay_pos: usize,
    /// 多声道后置 / 侧置延迟线（约 12ms）与 LFE 低通状态。
    rear_l: Vec<f32>,
    rear_r: Vec<f32>,
    rear_pos: usize,
    lfe_state: f32,
    lfe_alpha: f32,
    /// 搁架 EQ（左右声道）。
    eq_low_l: Biquad,
    eq_low_r: Biquad,
    eq_high_l: Biquad,
    eq_high_r: Biquad,
    limiter: Limiter,
    /// 输出帧缓冲（最多 8 声道，逐样本吐出）。
    pending: [f32; 8],
    pending_len: usize,
    pending_pos: usize,
}

impl<S: Source<Item = f32>> ProfileSource<S> {
    /// 包装一个解码源；`profile` 与后端共享，之后改模式即时生效。
    pub fn new(inner: S, profile: Arc<AtomicU8>) -> Self {
        Self::new_with(inner, profile, Arc::new(SpatialControl::new()), 2)
    }

    /// 带空间渲染参数与设备声道数的构造（后端使用）。
    pub(crate) fn new_with(
        inner: S,
        profile: Arc<AtomicU8>,
        spatial: Arc<SpatialControl>,
        device_channels: u16,
    ) -> Self {
        Self::new_with_hrtf(
            inner,
            profile,
            spatial,
            device_channels,
            crate::hrtf::shared_hrtf(),
        )
    }

    /// 带共享 HRTF 数据集的构造（外部数据集卷积）。
    pub(crate) fn new_with_hrtf(
        inner: S,
        profile: Arc<AtomicU8>,
        spatial: Arc<SpatialControl>,
        device_channels: u16,
        hrtf: crate::hrtf::SharedHrtf,
    ) -> Self {
        let input_channels = inner.channels().get() as usize;
        let layout = OutputLayout::from_channels(device_channels);
        let out_channels = if input_channels > 2 {
            input_channels
        } else {
            layout.channels()
        };
        let rate = inner.sample_rate().get() as f32;
        let applied = profile.load(Ordering::Relaxed);
        let params = SoundProfile::from_u8(applied).params();
        // 延迟线按 2ms 上限分配，读指针按当前延迟毫秒数动态偏移。
        let delay_len = ((rate * 0.002).round() as usize).max(1);
        let rear_len = ((rate * 0.015).round() as usize).max(1);
        let lfe_alpha =
            (1.0 - (-std::f32::consts::TAU * 80.0 / rate.max(1.0)).exp()).clamp(1e-4, 1.0);
        let mut src = Self {
            inner,
            profile,
            spatial,
            spatial_proc: SpatialProcessor::new_with_hrtf(rate, hrtf),
            applied,
            input_channels,
            out_channels,
            layout,
            cur: params,
            target: params,
            frame_count: 0,
            rate,
            delay_l: vec![0.0; delay_len],
            delay_r: vec![0.0; delay_len],
            delay_pos: 0,
            rear_l: vec![0.0; rear_len],
            rear_r: vec![0.0; rear_len],
            rear_pos: 0,
            lfe_state: 0.0,
            lfe_alpha,
            eq_low_l: Biquad::identity(),
            eq_low_r: Biquad::identity(),
            eq_high_l: Biquad::identity(),
            eq_high_r: Biquad::identity(),
            limiter: Limiter::new(rate, params.ceiling),
            pending: [0.0; 8],
            pending_len: 0,
            pending_pos: 0,
        };
        src.rebuild_eq();
        src
    }

    fn delay_samples(&self, ms: f32) -> usize {
        let len = self.delay_l.len();
        ((self.rate * ms / 1000.0).round() as usize).clamp(1, len)
    }

    fn update_params(&mut self, profile: SoundProfile) {
        if profile.as_u8() != self.applied {
            self.applied = profile.as_u8();
            self.target = profile.params();
            if profile == SoundProfile::Standard {
                self.cur = self.target;
                self.limiter.set_ceiling(self.cur.ceiling);
                self.rebuild_eq();
            }
        }
        if self.cur != self.target {
            self.cur.blend(&self.target, 0.35);
            if (self.cur.width - self.target.width).abs() < 1e-4
                && (self.cur.cross_gain - self.target.cross_gain).abs() < 1e-4
                && (self.cur.low_shelf_db - self.target.low_shelf_db).abs() < 1e-3
                && (self.cur.high_shelf_db - self.target.high_shelf_db).abs() < 1e-3
                && (self.cur.headroom - self.target.headroom).abs() < 1e-4
                && (self.cur.cross_delay_ms - self.target.cross_delay_ms).abs() < 1e-3
                && (self.cur.mono_delay_ms - self.target.mono_delay_ms).abs() < 1e-3
            {
                self.cur = self.target;
            }
            self.limiter.set_ceiling(self.cur.ceiling);
            self.rebuild_eq();
        }
    }

    fn rebuild_eq(&mut self) {
        let rate = self.rate;
        self.eq_low_l
            .set_low_shelf(self.cur.low_fc, self.cur.low_shelf_db, rate);
        self.eq_low_r
            .set_low_shelf(self.cur.low_fc, self.cur.low_shelf_db, rate);
        self.eq_high_l
            .set_high_shelf(self.cur.high_fc, self.cur.high_shelf_db, rate);
        self.eq_high_r
            .set_high_shelf(self.cur.high_fc, self.cur.high_shelf_db, rate);
    }

    /// 单声道输入 → 双声道输出（标准模式双单声道复制；其余按参数做去相关展宽）。
    fn process_mono_frame(&mut self, x: f32) -> (f32, f32) {
        if self.applied == SoundProfile::Standard.as_u8() || self.cur.is_neutral() {
            return (x, x);
        }
        let y = self.eq_low_l.process(x);
        let y = self.eq_high_l.process(y);
        let delay = self.delay_samples(self.cur.mono_delay_ms);
        let len = self.delay_l.len();
        let read = (self.delay_pos + len - delay) % len;
        let d = self.delay_l[read];
        self.delay_l[self.delay_pos] = y;
        self.delay_r[self.delay_pos] = y;
        self.delay_pos = (self.delay_pos + 1) % len;
        let spread = if self.cur.cross_gain > 0.0 {
            self.cur.cross_gain
        } else {
            (self.cur.width - 1.0) * 0.5
        };
        let head = self.cur.headroom;
        let l = (y + spread * d) * head;
        let r = (y - spread * d) * head;
        self.limiter.process(l, r)
    }

    /// 立体声帧处理。
    fn process_stereo_frame(&mut self, l: f32, r: f32) -> (f32, f32) {
        let (mut ol, mut or) = if self.cur.cross_gain > 0.0 {
            let delay = self.delay_samples(self.cur.cross_delay_ms);
            let len = self.delay_l.len();
            let read = (self.delay_pos + len - delay) % len;
            let dl = self.delay_r[read];
            let dr = self.delay_l[read];
            self.delay_l[self.delay_pos] = l;
            self.delay_r[self.delay_pos] = r;
            self.delay_pos = (self.delay_pos + 1) % len;
            let g = self.cur.cross_gain;
            (l + g * dl, r + g * dr)
        } else if (self.cur.width - 1.0).abs() > 1e-4 {
            let mid = (l + r) * 0.5;
            let side = (l - r) * 0.5 * self.cur.width;
            (mid + side, mid - side)
        } else {
            (l, r)
        };
        if self.cur.low_shelf_db.abs() > 1e-4 || self.cur.high_shelf_db.abs() > 1e-4 {
            ol = self.eq_high_l.process(self.eq_low_l.process(ol));
            or = self.eq_high_r.process(self.eq_low_r.process(or));
        }
        let head = self.cur.headroom;
        self.limiter.process(ol * head, or * head)
    }

    /// 按输出布局把处理好的立体声帧映射成 2 / 6 / 8 声道，写入 pending 并返回首样本。
    fn map_output(&mut self, l: f32, r: f32, cur: SoundProfile) -> f32 {
        if self.layout == OutputLayout::Stereo {
            self.pending[0] = soft_clip(l);
            self.pending[1] = soft_clip(r);
            self.pending_len = 2;
            self.pending_pos = 1;
            return self.pending[0];
        }
        let standard = cur == SoundProfile::Standard;
        let rear_gain = if standard {
            0.0
        } else {
            match cur {
                SoundProfile::Surround => 0.8,
                SoundProfile::Stereo => 0.35,
                SoundProfile::HiFi => 0.35,
                SoundProfile::Bass => 0.4,
                SoundProfile::Standard => 0.0,
            }
        };
        let rear_delay = ((self.rate * 0.012).round() as usize).clamp(1, self.rear_l.len());
        let len = self.rear_l.len();
        let read = (self.rear_pos + len - rear_delay) % len;
        let dl = self.rear_l[read];
        let dr = self.rear_r[read];
        self.rear_l[self.rear_pos] = l;
        self.rear_r[self.rear_pos] = r;
        self.rear_pos = (self.rear_pos + 1) % len;
        let mut frame = [0.0f32; 8];
        frame[0] = l;
        frame[1] = r;
        if !standard {
            let mono = (l + r) * 0.5;
            self.lfe_state += (mono - self.lfe_state) * self.lfe_alpha;
            frame[2] = mono * 0.5;
            frame[3] = self.lfe_state * 0.75;
            frame[4] = dl * rear_gain;
            frame[5] = dr * rear_gain;
            if self.layout == OutputLayout::Surround71 {
                frame[6] = (l - r) * 0.4;
                frame[7] = (r - l) * 0.4;
            }
        }
        let n = self.layout.channels();
        for i in 0..n {
            self.pending[i] = soft_clip(frame[i]);
        }
        self.pending_len = n;
        self.pending_pos = 1;
        self.pending[0]
    }
}

/// 输出限幅：小信号线性，越界夹到 `[-1, 1]`，非有限值归零。
fn soft_clip(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    x.clamp(-1.0, 1.0)
}

impl<S: Source<Item = f32>> Iterator for ProfileSource<S> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.pending_pos < self.pending_len {
            let v = self.pending[self.pending_pos];
            self.pending_pos += 1;
            return Some(v);
        }
        // >2 声道输入原样放行（不改声道布局，由 rodio mixer 做统一转换）。
        if self.input_channels > 2 {
            return self.inner.next();
        }
        let cur = SoundProfile::from_u8(self.profile.load(Ordering::Relaxed));
        if cur.as_u8() != self.applied {
            self.update_params(cur);
        }
        let render = self.spatial.get();
        let spatial_active = render.is_active();
        // 标准模式立体声 + 立体声设备 + 无空间效果：逐位透传。
        if cur == SoundProfile::Standard
            && self.input_channels == 2
            && self.layout == OutputLayout::Stereo
            && !spatial_active
        {
            return self.inner.next();
        }
        let (in_l, in_r) = if self.input_channels == 1 {
            let x = self.inner.next()?;
            (x, x)
        } else {
            let l = self.inner.next()?;
            let r = self.inner.next().unwrap_or(0.0);
            (l, r)
        };
        self.frame_count += 1;
        if self.frame_count.is_multiple_of(16) {
            self.update_params(cur);
        }
        let (l, r) = if cur == SoundProfile::Standard {
            (in_l, in_r)
        } else if self.input_channels == 1 {
            self.process_mono_frame(in_l)
        } else {
            self.process_stereo_frame(in_l, in_r)
        };
        let (l, r) = if spatial_active {
            self.spatial_proc.process(l, r, &render)
        } else {
            (l, r)
        };
        Some(self.map_output(l, r, cur))
    }
}

impl<S: Source<Item = f32>> Source for ProfileSource<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }

    fn channels(&self) -> ChannelCount {
        NonZero::new(self.out_channels as u16).unwrap_or_else(|| NonZero::new(1).unwrap())
    }

    fn sample_rate(&self) -> SampleRate {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
}

/// 构造共享模式句柄（默认标准）。
pub fn shared_profile(profile: SoundProfile) -> Arc<AtomicU8> {
    Arc::new(AtomicU8::new(profile.as_u8()))
}

impl crate::Audio {
    /// 当前音效模式（默认 [`SoundProfile::Standard`]）。
    pub fn profile(&self) -> SoundProfile {
        self.backend.profile()
    }

    /// 切换音效模式：改共享原子值，**在播的声音立即生效**，不需要重播。
    pub fn set_profile(&mut self, profile: SoundProfile) {
        if self.backend.profile() == profile {
            return;
        }
        self.backend.set_profile(profile);
    }

    /// 按名字切换音效模式；未知名字记一条错误并返回 `false`（模式保持不变）。
    pub fn set_profile_name(&mut self, name: &str) -> bool {
        let Some(profile) = SoundProfile::parse(name) else {
            self.note_error(format!(
                "未知音效模式 `{name}`（可选 standard / stereo / surround / hifi / bass）"
            ));
            return false;
        };
        self.set_profile(profile);
        true
    }
}

#[cfg(test)]
#[path = "profile_tests.rs"]
mod tests;
