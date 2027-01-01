//! 单条在播实例的空间 DSP：外部 HRTF 数据集卷积（缺失时回退合成 HRIR：
//! 分数 ITD + 头影 + 耳廓陷波 FIR）、遮挡 / 距离低通、独立早期反射 tap、混响区。
//!
//! 从 `spatial_fx.rs` 拆出：早期反射 tap 接入后原文件逼近 800 行门禁，DSP 处理
//! 与纯数学参数层分离更利于各自演进。

use crate::spatial_fx::{SpatialRender, MAX_ITD_MS, MAX_REFLECTION_DELAY_MS};

struct Comb {
    buf: Vec<f32>,
    idx: usize,
    damp: f32,
    feedback: f32,
}

impl Comb {
    fn new(len: usize, feedback: f32) -> Self {
        Self {
            buf: vec![0.0; len.max(1)],
            idx: 0,
            damp: 0.0,
            feedback,
        }
    }

    fn process(&mut self, input: f32) -> f32 {
        let out = self.buf[self.idx];
        self.damp += (out - self.damp) * 0.35;
        self.buf[self.idx] = input + self.damp * self.feedback;
        self.idx = (self.idx + 1) % self.buf.len();
        out
    }
}

struct Allpass {
    buf: Vec<f32>,
    idx: usize,
}

impl Allpass {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len.max(1)],
            idx: 0,
        }
    }

    fn process(&mut self, input: f32) -> f32 {
        let out = self.buf[self.idx];
        self.buf[self.idx] = input + out * 0.5;
        self.idx = (self.idx + 1) % self.buf.len();
        -input + out
    }
}

/// 轻量 Schroeder 混响（左右各 2 梳状 + 1 全通，带阻尼反馈）。
struct Reverb {
    combs_l: [Comb; 2],
    combs_r: [Comb; 2],
    allpass_l: Allpass,
    allpass_r: Allpass,
}

impl Reverb {
    fn new(rate: f32) -> Self {
        let len = |ms: f32| (rate * ms / 1000.0).round().max(1.0) as usize;
        Self {
            combs_l: [Comb::new(len(29.7), 0.78), Comb::new(len(37.1), 0.76)],
            combs_r: [Comb::new(len(31.1), 0.78), Comb::new(len(39.3), 0.76)],
            allpass_l: Allpass::new(len(5.0)),
            allpass_r: Allpass::new(len(1.7)),
        }
    }

    fn process(&mut self, l: f32, r: f32, wet: f32) -> (f32, f32) {
        if wet <= 0.002 {
            return (l, r);
        }
        let input = (l + r) * 0.5;
        let wl = (self.combs_l[0].process(input) + self.combs_l[1].process(input)) * 0.5;
        let wr = (self.combs_r[0].process(input) + self.combs_r[1].process(input)) * 0.5;
        let wl = self.allpass_l.process(wl);
        let wr = self.allpass_r.process(wr);
        (l + wl * wet, r + wr * wet)
    }
}

const PINNA_TAPS: usize = 16;
/// 外部 HRTF 数据集卷积环形历史长度（也是最大 taps 上限）。
const MAX_HRTF_TAPS: usize = 256;

/// 单条在播实例的空间 DSP：外部 HRTF 数据集卷积（缺失时回退合成 HRIR：
/// 分数 ITD + 头影 + 耳廓陷波 FIR）、遮挡 / 距离低通、独立早期反射 tap、混响区。
pub struct SpatialProcessor {
    rate: f32,
    target: SpatialRender,
    cur: SpatialRender,
    frames: usize,
    /// 外部 HRTF 数据集共享句柄；`None` 时走内置合成 HRIR。
    hrtf_shared: crate::hrtf::SharedHrtf,
    dataset_mode: bool,
    ds_l: Vec<f32>,
    ds_r: Vec<f32>,
    ds_hist: Vec<f32>,
    ds_pos: usize,
    /// 双耳远耳延迟线（最大 ~1ms）。
    delay: Vec<f32>,
    delay_pos: usize,
    /// 远耳头影低通状态。
    far_lp: f32,
    /// 耳廓 / 头影短 FIR（左右声道）与输入历史环。
    pinna_l: [f32; PINNA_TAPS],
    pinna_r: [f32; PINNA_TAPS],
    hist_l: [f32; PINNA_TAPS],
    hist_r: [f32; PINNA_TAPS],
    hist_pos: usize,
    /// 距离 / 遮挡低通（左右声道一阶低通状态）。
    lp_l: f32,
    lp_r: f32,
    lp_alpha: f32,
    /// 独立早期反射 tap：输入历史环、读写位置与反射路径低通状态。
    er_buf: Vec<f32>,
    er_pos: usize,
    er_lp_l: f32,
    er_lp_r: f32,
    er_lp_alpha: f32,
    reverb: Reverb,
}

impl SpatialProcessor {
    pub fn new(rate: f32) -> Self {
        Self::new_with_hrtf(rate, crate::hrtf::shared_hrtf())
    }

    /// 带共享 HRTF 数据集的构造（在播处理器共用同一句柄，切换数据集立即生效）。
    pub fn new_with_hrtf(rate: f32, hrtf_shared: crate::hrtf::SharedHrtf) -> Self {
        let rate = if rate.is_finite() && rate > 1000.0 {
            rate
        } else {
            44_100.0
        };
        let delay_len = ((rate * 0.0012).round() as usize).max(2);
        let er_len = ((rate * (MAX_REFLECTION_DELAY_MS + 10.0) / 1000.0).round() as usize).max(8);
        let mut src = Self {
            rate,
            target: SpatialRender::neutral(),
            cur: SpatialRender::neutral(),
            frames: 0,
            hrtf_shared,
            dataset_mode: false,
            ds_l: Vec::new(),
            ds_r: Vec::new(),
            ds_hist: vec![0.0; MAX_HRTF_TAPS],
            ds_pos: 0,
            delay: vec![0.0; delay_len],
            delay_pos: 0,
            far_lp: 0.0,
            pinna_l: [1.0; PINNA_TAPS],
            pinna_r: [1.0; PINNA_TAPS],
            hist_l: [0.0; PINNA_TAPS],
            hist_r: [0.0; PINNA_TAPS],
            hist_pos: 0,
            lp_l: 0.0,
            lp_r: 0.0,
            lp_alpha: 1.0,
            er_buf: vec![0.0; er_len],
            er_pos: 0,
            er_lp_l: 0.0,
            er_lp_r: 0.0,
            er_lp_alpha: 1.0,
            reverb: Reverb::new(rate),
        };
        src.pinna_l[1..].fill(0.0);
        src.pinna_r[1..].fill(0.0);
        src
    }

    /// 中性直通快速判断：当前与目标都不活跃。
    pub fn is_idle(&self, target: &SpatialRender) -> bool {
        !self.cur.is_active() && !target.is_active()
    }

    fn lowpass_alpha(&self, hz: f32) -> f32 {
        let fc = hz.max(200.0);
        (1.0 - (-std::f32::consts::TAU * fc / self.rate).exp()).clamp(1e-4, 1.0)
    }

    fn update_control(&mut self, target: &SpatialRender) {
        let t = target.sanitized();
        if t != self.target {
            self.target = t;
        }
        if self.cur != self.target {
            self.cur.blend(&self.target, 0.25);
            if (self.cur.pan - self.target.pan).abs() < 1e-3
                && (self.cur.itd_ms - self.target.itd_ms).abs() < 1e-3
                && (self.cur.lowpass_hz - self.target.lowpass_hz).abs() < 5.0
                && (self.cur.reverb_wet - self.target.reverb_wet).abs() < 1e-3
                && (self.cur.elevation - self.target.elevation).abs() < 1e-3
                && (self.cur.early_reflection - self.target.early_reflection).abs() < 1e-3
                && (self.cur.reflection_delay_ms - self.target.reflection_delay_ms).abs() < 0.05
                && (self.cur.reflection_pan - self.target.reflection_pan).abs() < 1e-3
                && (self.cur.reflection_lowpass_hz - self.target.reflection_lowpass_hz).abs() < 5.0
            {
                self.cur = self.target;
            }
            self.lp_alpha = self.lowpass_alpha(self.cur.lowpass_hz);
            self.er_lp_alpha = self.lowpass_alpha(self.cur.reflection_lowpass_hz);
            self.rebuild_pinna();
            self.rebuild_dataset();
        }
    }

    /// 按当前声像 / 仰角从外部 HRTF 网格插值出左右耳 HRIR；无数据集时回退合成路径。
    fn rebuild_dataset(&mut self) {
        let Some(ds) = self
            .hrtf_shared
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(std::sync::Arc::clone))
        else {
            self.dataset_mode = false;
            self.ds_l.clear();
            self.ds_r.clear();
            return;
        };
        if !self.cur.hrtf {
            self.dataset_mode = false;
            return;
        }
        let az = self.cur.pan.clamp(-1.0, 1.0) * 90.0;
        let el = self.cur.elevation.clamp(-1.0, 1.0) * 90.0;
        ds.interpolate(az, el, self.rate, &mut self.ds_l, &mut self.ds_r);
        self.ds_l.truncate(MAX_HRTF_TAPS);
        self.ds_r.truncate(MAX_HRTF_TAPS);
        self.dataset_mode = !self.ds_l.is_empty();
    }

    /// 生成合成 HRIR 的耳廓 / 头影短 FIR：仰角决定陷波中心频率，高频形成方向线索。
    fn rebuild_pinna(&mut self) {
        self.pinna_l = [0.0; PINNA_TAPS];
        self.pinna_r = [0.0; PINNA_TAPS];
        self.pinna_l[0] = 1.0;
        self.pinna_r[0] = 1.0;
        let elev = self.cur.elevation.clamp(-1.0, 1.0);
        let notch_hz = (7000.0 - 2800.0 * elev).clamp(4200.0, 9800.0);
        let delay = ((self.rate / notch_hz).round() as usize).clamp(2, PINNA_TAPS / 2 - 1);
        let depth = 0.34 + 0.14 * elev.abs();
        self.pinna_l[delay] = -depth;
        self.pinna_r[delay] = -depth;
        let echo = delay * 2;
        if echo < PINNA_TAPS {
            self.pinna_l[echo] = 0.12;
            self.pinna_r[echo] = 0.12;
        }
        let norm = 1.0 / (1.0 + depth + 0.12);
        for k in 0..PINNA_TAPS {
            self.pinna_l[k] *= norm;
            self.pinna_r[k] *= norm;
        }
    }

    /// 独立早期反射：把干声延迟一帧往返时间后经反射低通，按反射声像叠加回左右声道。
    fn early_reflection(&mut self, dry: f32) -> (f32, f32) {
        let len = self.er_buf.len();
        self.er_buf[self.er_pos] = dry;
        let delay_samples = ((self.cur.reflection_delay_ms / 1000.0) * self.rate).round() as usize;
        let d = delay_samples.clamp(1, len - 1);
        let read = (self.er_pos + len - d) % len;
        let tap = self.er_buf[read];
        self.er_pos = (self.er_pos + 1) % len;
        self.er_lp_l += (tap - self.er_lp_l) * self.er_lp_alpha;
        self.er_lp_r += (tap - self.er_lp_r) * self.er_lp_alpha;
        let g = self.cur.early_reflection.clamp(0.0, 1.0);
        let pan = self.cur.reflection_pan.clamp(-1.0, 1.0);
        let angle = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
        let gl = angle.cos() * std::f32::consts::SQRT_2;
        let gr = angle.sin() * std::f32::consts::SQRT_2;
        (self.er_lp_l * g * gl, self.er_lp_r * g * gr)
    }

    /// 处理一帧立体声；输入输出均为左右声道。
    pub fn process(&mut self, mut l: f32, mut r: f32, target: &SpatialRender) -> (f32, f32) {
        if self.is_idle(target) {
            self.target = target.sanitized();
            self.cur = self.target;
            return (l, r);
        }
        if self.frames.is_multiple_of(16) {
            self.update_control(target);
        }
        self.frames = self.frames.wrapping_add(1);
        let dry = (l + r) * 0.5;

        // 1) 双耳渲染：优先外部 HRTF 数据集卷积，缺失时回退内置合成 HRIR。
        if self.cur.hrtf && self.dataset_mode && !self.ds_l.is_empty() {
            let m = dry;
            self.ds_hist[self.ds_pos] = m;
            let taps = self.ds_l.len().min(self.ds_r.len()).min(MAX_HRTF_TAPS);
            let mut ol = 0.0;
            let mut or = 0.0;
            for k in 0..taps {
                let idx = (self.ds_pos + MAX_HRTF_TAPS - k) % MAX_HRTF_TAPS;
                let x = self.ds_hist[idx];
                ol += self.ds_l[k] * x;
                or += self.ds_r[k] * x;
            }
            self.ds_pos = (self.ds_pos + 1) % MAX_HRTF_TAPS;
            l = ol;
            r = or;
        } else {
            // 1a) 声像 / 合成双耳
            let pan = self.cur.pan;
            if pan.abs() > 0.01 {
                let m = dry;
                let a = pan.abs();
                if self.cur.hrtf {
                    // 分数延迟 ITD：整数延迟 + 线性插值，避免低采样率下时间差量化成台阶。
                    let delay_f = (self.rate * self.cur.itd_ms.min(MAX_ITD_MS) / 1000.0)
                        .clamp(0.0, (self.delay.len() - 2) as f32);
                    let d0 = delay_f.floor() as usize;
                    let frac = delay_f - d0 as f32;
                    let len = self.delay.len();
                    let i0 = (self.delay_pos + len - d0) % len;
                    let i1 = (self.delay_pos + len - d0 - 1) % len;
                    let delayed = self.delay[i0] * (1.0 - frac) + self.delay[i1] * frac;
                    self.delay[self.delay_pos] = m;
                    self.delay_pos = (self.delay_pos + 1) % len;
                    // 头影：远耳衰减 + 低通（声像越偏，截止越低）。
                    let shadow_fc = (14_000.0 * (1.0 - 0.82 * a)).clamp(1500.0, 14_000.0);
                    let alpha = (1.0 - (-std::f32::consts::TAU * shadow_fc / self.rate).exp())
                        .clamp(1e-3, 1.0);
                    self.far_lp += (delayed - self.far_lp) * alpha;
                    let far = self.far_lp * (1.0 - 0.45 * a);
                    if pan > 0.0 {
                        l = far;
                        r = m;
                    } else {
                        l = m;
                        r = far;
                    }
                } else {
                    let angle = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
                    let gl = angle.cos() * std::f32::consts::SQRT_2;
                    let gr = angle.sin() * std::f32::consts::SQRT_2;
                    l = m * gl;
                    r = m * gr;
                }
            }

            // 1b) 耳廓 / 头影短 FIR 卷积（合成 HRIR 的方向染色；仰角 / 声像变化时更新系数）
            if self.cur.hrtf && (pan.abs() > 0.01 || self.cur.elevation.abs() > 0.01) {
                self.hist_l[self.hist_pos] = l;
                self.hist_r[self.hist_pos] = r;
                let mut fl = 0.0;
                let mut fr = 0.0;
                for k in 0..PINNA_TAPS {
                    let idx = (self.hist_pos + PINNA_TAPS - k) % PINNA_TAPS;
                    fl += self.pinna_l[k] * self.hist_l[idx];
                    fr += self.pinna_r[k] * self.hist_r[idx];
                }
                self.hist_pos = (self.hist_pos + 1) % PINNA_TAPS;
                l = fl;
                r = fr;
            }
        }

        // 2) 距离空气吸收 / 遮挡低通
        if self.cur.lowpass_hz < 19_500.0 {
            self.lp_l += (l - self.lp_l) * self.lp_alpha;
            self.lp_r += (r - self.lp_r) * self.lp_alpha;
            l = self.lp_l;
            r = self.lp_r;
        }

        // 2.5) 独立早期反射 tap（不依赖混响，可单独调强度 / 延迟 / 低通 / 声像）
        if self.cur.early_reflection > 1e-3 && self.cur.reflection_delay_ms > 0.0 {
            let (el, er) = self.early_reflection(dry);
            l += el;
            r += er;
        }

        // 3) 混响区
        let (ol, or) = self.reverb.process(l, r, self.cur.reverb_wet);
        (finite(ol), finite(or))
    }
}

fn finite(x: f32) -> f32 {
    if x.is_finite() {
        x.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}
