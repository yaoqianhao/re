//! P3 空间渲染：轻量双耳（ITD + ILD + 头影低通）、距离空气吸收低通、混响区、
//! 独立早期反射 tap。
//!
//! 纯 DSP 参数层，不碰设备：每条在播实例在 [`crate::profile::ProfileSource`] 里持有一个
//! [`SpatialProcessor`]，门面每帧把算好的 [`SpatialRender`] 写进共享 [`SpatialControl`]。
//! 未注册 / 关闭空间化时渲染值是中性（pan=0、低通 20kHz、混响 0），处理层直接透传。

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::spatial::{ListenerPose, SpatialSettings};

pub use crate::spatial_processor::SpatialProcessor;

/// 低通完全打开时的截止频率（Hz）。
pub const NEUTRAL_LOWPASS_HZ: f32 = 20_000.0;
/// 最大双耳时间差（毫秒，约 ±90°）。
pub const MAX_ITD_MS: f32 = 0.65;
/// 早期反射延迟上限（毫秒）；处理器延迟线按它 + 余量分配。
pub const MAX_REFLECTION_DELAY_MS: f32 = 90.0;
/// 反射路径低通的下限（Hz）。
pub const MIN_REFLECTION_LOWPASS_HZ: f32 = 1200.0;
/// 早期反射 tap 相对多路径反射能量的比例（其余留在混响湿声里）。
pub const EARLY_REFLECTION_SCALE: f32 = 0.7;
/// 反射能量叠加到混响湿声的比例（独立早期反射 tap 承担主要瞬态）。
pub const REFLECTION_REVERB_SCALE: f32 = 0.2;

/// 单条声源当前帧的空间渲染参数（由门面按听者 / 声源位姿算好）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialRender {
    /// 左右声像：-1 最左，0 正前/正后，+1 最右。
    pub pan: f32,
    /// 双耳时间差（毫秒，0..=[`MAX_ITD_MS`]）。
    pub itd_ms: f32,
    /// 距离空气吸收低通截止频率（Hz，200..=20000）。
    pub lowpass_hz: f32,
    /// 混响湿声比例（0..=1）。
    pub reverb_wet: f32,
    /// 声源仰角（-1 正下 .. 0 水平 .. +1 正上），驱动耳廓陷波 FIR。
    pub elevation: f32,
    /// 是否启用轻量双耳（关掉只做等功率声像）。
    pub hrtf: bool,
    /// 独立早期反射 tap 强度（0..=1）。
    pub early_reflection: f32,
    /// 早期反射延迟（毫秒，0..=[`MAX_REFLECTION_DELAY_MS`]）。
    pub reflection_delay_ms: f32,
    /// 早期反射声像（-1 左 .. +1 右）。
    pub reflection_pan: f32,
    /// 反射路径低通截止频率（Hz，[`MIN_REFLECTION_LOWPASS_HZ`]..=20000）。
    pub reflection_lowpass_hz: f32,
}

impl Default for SpatialRender {
    fn default() -> Self {
        Self::neutral()
    }
}

impl SpatialRender {
    /// 中性渲染：不改声像、不低通、不混响、无早期反射。
    pub const fn neutral() -> Self {
        Self {
            pan: 0.0,
            itd_ms: 0.0,
            lowpass_hz: NEUTRAL_LOWPASS_HZ,
            reverb_wet: 0.0,
            elevation: 0.0,
            hrtf: false,
            early_reflection: 0.0,
            reflection_delay_ms: 0.0,
            reflection_pan: 0.0,
            reflection_lowpass_hz: NEUTRAL_LOWPASS_HZ,
        }
    }

    /// 是否产生可听变化（全中性时处理层可以走直通快路径）。
    pub fn is_active(&self) -> bool {
        self.pan.abs() > 1e-3
            || self.lowpass_hz < 19_500.0
            || self.reverb_wet > 5e-3
            || self.elevation.abs() > 0.01
            || self.hrtf
            || self.early_reflection > 5e-3
    }

    pub(crate) fn sanitized(self) -> Self {
        Self {
            pan: if self.pan.is_finite() {
                self.pan.clamp(-1.0, 1.0)
            } else {
                0.0
            },
            itd_ms: if self.itd_ms.is_finite() {
                self.itd_ms.clamp(0.0, MAX_ITD_MS)
            } else {
                0.0
            },
            lowpass_hz: if self.lowpass_hz.is_finite() {
                self.lowpass_hz.clamp(200.0, NEUTRAL_LOWPASS_HZ)
            } else {
                NEUTRAL_LOWPASS_HZ
            },
            reverb_wet: if self.reverb_wet.is_finite() {
                self.reverb_wet.clamp(0.0, 1.0)
            } else {
                0.0
            },
            elevation: if self.elevation.is_finite() {
                self.elevation.clamp(-1.0, 1.0)
            } else {
                0.0
            },
            hrtf: self.hrtf,
            early_reflection: if self.early_reflection.is_finite() {
                self.early_reflection.clamp(0.0, 1.0)
            } else {
                0.0
            },
            reflection_delay_ms: if self.reflection_delay_ms.is_finite() {
                self.reflection_delay_ms.clamp(0.0, MAX_REFLECTION_DELAY_MS)
            } else {
                0.0
            },
            reflection_pan: if self.reflection_pan.is_finite() {
                self.reflection_pan.clamp(-1.0, 1.0)
            } else {
                0.0
            },
            reflection_lowpass_hz: if self.reflection_lowpass_hz.is_finite() {
                self.reflection_lowpass_hz.clamp(200.0, NEUTRAL_LOWPASS_HZ)
            } else {
                NEUTRAL_LOWPASS_HZ
            },
        }
    }

    pub(crate) fn blend(&mut self, target: &SpatialRender, alpha: f32) {
        let a = alpha.clamp(0.0, 1.0);
        self.pan += (target.pan - self.pan) * a;
        self.itd_ms += (target.itd_ms - self.itd_ms) * a;
        self.lowpass_hz += (target.lowpass_hz - self.lowpass_hz) * a;
        self.reverb_wet += (target.reverb_wet - self.reverb_wet) * a;
        self.elevation += (target.elevation - self.elevation) * a;
        self.early_reflection += (target.early_reflection - self.early_reflection) * a;
        self.reflection_delay_ms += (target.reflection_delay_ms - self.reflection_delay_ms) * a;
        self.reflection_pan += (target.reflection_pan - self.reflection_pan) * a;
        self.reflection_lowpass_hz +=
            (target.reflection_lowpass_hz - self.reflection_lowpass_hz) * a;
        self.hrtf = target.hrtf;
    }
}

/// 跨线程共享的空间渲染参数（门面写、音频线程读）。
pub struct SpatialControl {
    pan: AtomicU32,
    itd_ms: AtomicU32,
    lowpass_hz: AtomicU32,
    reverb_wet: AtomicU32,
    elevation: AtomicU32,
    hrtf: AtomicBool,
    early_reflection: AtomicU32,
    reflection_delay_ms: AtomicU32,
    reflection_pan: AtomicU32,
    reflection_lowpass_hz: AtomicU32,
}

impl SpatialControl {
    pub fn new() -> Self {
        Self::from_render(SpatialRender::neutral())
    }

    pub fn from_render(render: SpatialRender) -> Self {
        let r = render.sanitized();
        Self {
            pan: AtomicU32::new(r.pan.to_bits()),
            itd_ms: AtomicU32::new(r.itd_ms.to_bits()),
            lowpass_hz: AtomicU32::new(r.lowpass_hz.to_bits()),
            reverb_wet: AtomicU32::new(r.reverb_wet.to_bits()),
            elevation: AtomicU32::new(r.elevation.to_bits()),
            hrtf: AtomicBool::new(r.hrtf),
            early_reflection: AtomicU32::new(r.early_reflection.to_bits()),
            reflection_delay_ms: AtomicU32::new(r.reflection_delay_ms.to_bits()),
            reflection_pan: AtomicU32::new(r.reflection_pan.to_bits()),
            reflection_lowpass_hz: AtomicU32::new(r.reflection_lowpass_hz.to_bits()),
        }
    }

    pub fn set(&self, render: SpatialRender) {
        let r = render.sanitized();
        self.pan.store(r.pan.to_bits(), Ordering::Relaxed);
        self.itd_ms.store(r.itd_ms.to_bits(), Ordering::Relaxed);
        self.lowpass_hz
            .store(r.lowpass_hz.to_bits(), Ordering::Relaxed);
        self.reverb_wet
            .store(r.reverb_wet.to_bits(), Ordering::Relaxed);
        self.elevation
            .store(r.elevation.to_bits(), Ordering::Relaxed);
        self.hrtf.store(r.hrtf, Ordering::Relaxed);
        self.early_reflection
            .store(r.early_reflection.to_bits(), Ordering::Relaxed);
        self.reflection_delay_ms
            .store(r.reflection_delay_ms.to_bits(), Ordering::Relaxed);
        self.reflection_pan
            .store(r.reflection_pan.to_bits(), Ordering::Relaxed);
        self.reflection_lowpass_hz
            .store(r.reflection_lowpass_hz.to_bits(), Ordering::Relaxed);
    }

    pub fn get(&self) -> SpatialRender {
        SpatialRender {
            pan: f32::from_bits(self.pan.load(Ordering::Relaxed)),
            itd_ms: f32::from_bits(self.itd_ms.load(Ordering::Relaxed)),
            lowpass_hz: f32::from_bits(self.lowpass_hz.load(Ordering::Relaxed)),
            reverb_wet: f32::from_bits(self.reverb_wet.load(Ordering::Relaxed)),
            elevation: f32::from_bits(self.elevation.load(Ordering::Relaxed)),
            hrtf: self.hrtf.load(Ordering::Relaxed),
            early_reflection: f32::from_bits(self.early_reflection.load(Ordering::Relaxed)),
            reflection_delay_ms: f32::from_bits(self.reflection_delay_ms.load(Ordering::Relaxed)),
            reflection_pan: f32::from_bits(self.reflection_pan.load(Ordering::Relaxed)),
            reflection_lowpass_hz: f32::from_bits(
                self.reflection_lowpass_hz.load(Ordering::Relaxed),
            ),
        }
    }
}

impl Default for SpatialControl {
    fn default() -> Self {
        Self::new()
    }
}

/// 距离空气吸收低通截止频率：越远越闷；`air_absorption=0` 时恒 20kHz。
pub fn lowpass_cutoff(distance: f32, settings: SpatialSettings) -> f32 {
    let s = settings.sanitized();
    if !distance.is_finite() || s.air_absorption <= 1e-3 {
        return NEUTRAL_LOWPASS_HZ;
    }
    let span = (s.max_distance - s.min_distance).max(1e-3);
    let t = ((distance - s.min_distance) / span).clamp(0.0, 1.0);
    let ratio = (1000.0_f32 / NEUTRAL_LOWPASS_HZ).powf(t * s.air_absorption);
    (NEUTRAL_LOWPASS_HZ * ratio).clamp(400.0, NEUTRAL_LOWPASS_HZ)
}

/// 混响区湿声比例：声源越靠近听者（进入半径内）湿声越强；半径外为 0。
pub fn reverb_wet(distance: f32, settings: SpatialSettings) -> f32 {
    let s = settings.sanitized();
    if !distance.is_finite() || s.reverb_send <= 1e-3 {
        return 0.0;
    }
    let t = (distance / s.reverb_radius).clamp(0.0, 1.0);
    let proximity = 1.0 - smoothstep(t);
    (s.reverb_send * proximity).clamp(0.0, 1.0)
}

/// 早期反射延迟（毫秒）：反射路径比直达多走约半个直达距离，按声速折算。
pub fn reflection_delay_ms(distance: f32) -> f32 {
    if !distance.is_finite() || distance <= 0.0 {
        return 4.0;
    }
    ((distance * 0.5 / crate::spatial::DEFAULT_SPEED_OF_SOUND) * 1000.0)
        .clamp(4.0, MAX_REFLECTION_DELAY_MS)
}

/// 反射路径低通截止频率：路径越长空气吸收越重；无反射时恒中性。
pub fn reflection_lowpass(distance: f32, settings: SpatialSettings) -> f32 {
    let s = settings.sanitized();
    if s.reflection <= 1e-3 {
        return NEUTRAL_LOWPASS_HZ;
    }
    let span = (s.max_distance - s.min_distance).max(1e-3);
    let t = if distance.is_finite() {
        ((distance - s.min_distance) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let strength = 0.35 + 0.65 * s.air_absorption;
    (9000.0 * (2200.0_f32 / 9000.0).powf(t * strength)).clamp(MIN_REFLECTION_LOWPASS_HZ, 9000.0)
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// 听者右向量（`forward × up`，forward 为 -Z 时得到 +X）。
pub fn listener_right(forward: [f32; 3]) -> [f32; 3] {
    let r = cross(forward, [0.0, 1.0, 0.0]);
    let len = (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]).sqrt();
    if len.is_finite() && len > 1e-5 {
        [r[0] / len, r[1] / len, r[2] / len]
    } else {
        [1.0, 0.0, 0.0]
    }
}

/// 声源相对听者朝向的左右声像（-1 左 .. +1 右）。
pub fn pan_from_listener(source: [f32; 3], listener: ListenerPose) -> f32 {
    if !source.iter().all(|v| v.is_finite()) {
        return 0.0;
    }
    let d = [
        source[0] - listener.position[0],
        source[1] - listener.position[1],
        source[2] - listener.position[2],
    ];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if !len.is_finite() || len < 1e-4 {
        return 0.0;
    }
    let right = listener_right(listener.forward);
    let pan = (d[0] * right[0] + d[1] * right[1] + d[2] * right[2]) / len;
    if pan.is_finite() {
        pan.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// 双耳时间差（毫秒）：与声像绝对值成正比。
pub fn itd_ms(pan: f32) -> f32 {
    MAX_ITD_MS * pan.abs().clamp(0.0, 1.0)
}

/// 遮挡高频吸收低通：遮挡越重截止越低（低频仍能绕射通过）；无遮挡恒 20kHz。
pub fn occlusion_lowpass(occlusion: f32) -> f32 {
    if !occlusion.is_finite() || occlusion <= 1e-3 {
        return NEUTRAL_LOWPASS_HZ;
    }
    let occ = occlusion.clamp(0.0, 1.0);
    (NEUTRAL_LOWPASS_HZ * (1600.0_f32 / NEUTRAL_LOWPASS_HZ).powf(occ))
        .clamp(400.0, NEUTRAL_LOWPASS_HZ)
}

/// 遮挡音量衰减：完全遮挡约剩 30% 能量（配合低通听感为「隔墙发闷」）。
pub fn occlusion_gain(occlusion: f32) -> f32 {
    if !occlusion.is_finite() {
        return 1.0;
    }
    (1.0 - 0.7 * occlusion.clamp(0.0, 1.0)).clamp(0.3, 1.0)
}

/// 声源相对听者的仰角（-1 正下 .. 0 水平 .. +1 正上），供耳廓陷波 FIR 使用。
pub fn elevation_from_listener(source: [f32; 3], listener: ListenerPose) -> f32 {
    if !source.iter().all(|v| v.is_finite()) {
        return 0.0;
    }
    let d = [
        source[0] - listener.position[0],
        source[1] - listener.position[1],
        source[2] - listener.position[2],
    ];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if !len.is_finite() || len < 1e-4 {
        return 0.0;
    }
    let e = d[1] / len;
    if e.is_finite() {
        e.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// 由距离 + 声像 + 仰角 + 设置组装一帧渲染参数（距离低通与遮挡低通取更闷者）。
///
/// 多路径反射拆成两路：独立早期反射 tap（[`SpatialRender::early_reflection`]，
/// 延迟 / 低通 / 声像单独可控）与混响湿声增量（[`REFLECTION_REVERB_SCALE`]）。
pub fn spatial_render(
    distance: f32,
    pan: f32,
    elevation: f32,
    settings: SpatialSettings,
) -> SpatialRender {
    let s = settings.sanitized();
    let lp = lowpass_cutoff(distance, s)
        .min(occlusion_lowpass(s.occlusion))
        .min(s.medium_lowpass_hz);
    let pan = if pan.is_finite() {
        pan.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let refl = s.reflection.clamp(0.0, 1.0);
    let (early, delay, rpan, rlp) = if refl > 1e-3 {
        (
            (EARLY_REFLECTION_SCALE * refl).clamp(0.0, 1.0),
            reflection_delay_ms(distance),
            (-pan * 0.6).clamp(-1.0, 1.0),
            reflection_lowpass(distance, s).min(s.medium_lowpass_hz),
        )
    } else {
        (0.0, 0.0, 0.0, NEUTRAL_LOWPASS_HZ)
    };
    SpatialRender {
        pan,
        itd_ms: itd_ms(pan),
        lowpass_hz: lp,
        reverb_wet: (reverb_wet(distance, s) + REFLECTION_REVERB_SCALE * refl).clamp(0.0, 1.0),
        elevation: if elevation.is_finite() {
            elevation.clamp(-1.0, 1.0)
        } else {
            0.0
        },
        hrtf: s.hrtf,
        early_reflection: early,
        reflection_delay_ms: delay,
        reflection_pan: rpan,
        reflection_lowpass_hz: rlp,
    }
}

/// 输出声道布局（由设备声道数决定；2 声道设备退回立体声）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputLayout {
    /// FL / FR。
    Stereo,
    /// FL / FR / FC / LFE / RL / RR（5.1）。
    Surround51,
    /// FL / FR / FC / LFE / RL / RR / SL / SR（7.1）。
    Surround71,
}

impl OutputLayout {
    /// 按设备输出声道数选择布局：>=8 → 7.1，6/7 → 5.1，其余 → 立体声。
    pub fn from_channels(channels: u16) -> Self {
        if channels >= 8 {
            Self::Surround71
        } else if channels >= 6 {
            Self::Surround51
        } else {
            Self::Stereo
        }
    }

    pub fn channels(self) -> usize {
        match self {
            Self::Stereo => 2,
            Self::Surround51 => 6,
            Self::Surround71 => 8,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Stereo => "stereo",
            Self::Surround51 => "5.1",
            Self::Surround71 => "7.1",
        }
    }
}

#[cfg(test)]
#[path = "spatial_fx_tests.rs"]
mod tests;
