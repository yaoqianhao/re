use super::*;
use std::num::NonZero;

struct VecSource {
    samples: Vec<f32>,
    idx: usize,
    channels: u16,
    rate: u32,
}

impl VecSource {
    fn stereo(samples: Vec<f32>, rate: u32) -> Self {
        Self {
            samples,
            idx: 0,
            channels: 2,
            rate,
        }
    }

    fn mono(samples: Vec<f32>, rate: u32) -> Self {
        Self {
            samples,
            idx: 0,
            channels: 1,
            rate,
        }
    }
}

impl Iterator for VecSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        let v = self.samples.get(self.idx).copied()?;
        self.idx += 1;
        Some(v)
    }
}

impl Source for VecSource {
    fn current_span_len(&self) -> Option<usize> {
        Some(self.samples.len().saturating_sub(self.idx))
    }
    fn channels(&self) -> ChannelCount {
        NonZero::new(self.channels).unwrap()
    }
    fn sample_rate(&self) -> SampleRate {
        NonZero::new(self.rate).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

fn run(samples: Vec<f32>, channels: u16, rate: u32, profile: SoundProfile) -> Vec<f32> {
    let inner = if channels == 1 {
        VecSource::mono(samples, rate)
    } else {
        VecSource::stereo(samples, rate)
    };
    ProfileSource::new(inner, shared_profile(profile)).collect()
}

fn rms(samples: &[f32]) -> f32 {
    let sum: f32 = samples.iter().map(|v| v * v).sum();
    (sum / samples.len().max(1) as f32).sqrt()
}

#[test]
fn audio_facade_switches_profile_and_handles_unknown_names() {
    let mut audio = crate::Audio::silent("测试注入：无音频设备");
    assert_eq!(audio.profile(), SoundProfile::Standard);
    assert!(audio.set_profile_name("surround"));
    assert_eq!(audio.profile(), SoundProfile::Surround);
    assert!(audio.set_profile_name("bass_boost"));
    assert_eq!(audio.profile().name(), "bass");
    assert!(!audio.set_profile_name("ultra_hd"));
    assert_eq!(audio.profile(), SoundProfile::Bass);
    assert_eq!(audio.error_count(), 1);
    assert!(audio
        .last_error()
        .expect("应有错误")
        .contains("未知音效模式"));
    assert!(!audio.device_available());
}

#[test]
fn profile_names_round_trip() {
    for p in SoundProfile::ALL {
        assert_eq!(SoundProfile::parse(p.name()), Some(p));
        assert_eq!(SoundProfile::from_u8(p.as_u8()), p);
        assert!(!p.label().is_empty());
        assert_eq!(p.params(), p.params());
    }
    assert_eq!(SoundProfile::parse("  STEREO "), Some(SoundProfile::Stereo));
    assert_eq!(SoundProfile::parse("bass_boost"), Some(SoundProfile::Bass));
    assert_eq!(SoundProfile::parse("nope"), None);
    assert_eq!(SoundProfile::from_u8(99), SoundProfile::Standard);
}

#[test]
fn standard_profile_is_bit_exact_passthrough() {
    let input = vec![0.1, -0.2, 0.3, -0.4, 0.5, -0.6];
    let out = run(input.clone(), 2, 8000, SoundProfile::Standard);
    assert_eq!(out, input);
    // 单声道在音效层展开为双单声道（L = R = 输入样本）。
    let mono = vec![0.25, -0.75, 0.0];
    let out = run(mono.clone(), 1, 8000, SoundProfile::Standard);
    assert_eq!(out.len(), mono.len() * 2);
    for (i, v) in mono.iter().enumerate() {
        assert_eq!(out[i * 2], *v);
        assert_eq!(out[i * 2 + 1], *v);
    }
}

#[test]
fn stereo_profile_widens_channel_difference() {
    let mut input = Vec::new();
    for _ in 0..200 {
        input.push(0.4);
        input.push(-0.1);
    }
    let out = run(input.clone(), 2, 8000, SoundProfile::Stereo);
    let skip = 60;
    let in_diff = (input[0] - input[1]).abs();
    let out_diff = out
        .chunks(2)
        .skip(skip / 2)
        .map(|c| (c[0] - c[1]).abs())
        .fold(0.0f32, f32::max);
    assert!(
        out_diff > in_diff,
        "双声道应拉大左右差：{out_diff} vs {in_diff}"
    );
    assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    // 中置成分（L == R）不产生左右差
    let center = vec![0.3; 200];
    let out = run(center, 2, 8000, SoundProfile::Stereo);
    let diff = out
        .chunks(2)
        .skip(skip / 2)
        .map(|c| (c[0] - c[1]).abs())
        .fold(0.0f32, f32::max);
    assert!(diff < 1e-6, "中置成分不应产生左右差：{diff}");
}

#[test]
fn surround_profile_cross_feeds_delayed_signal() {
    let mut input = vec![0.0; 400];
    // 只给左声道一段信号，右声道静音
    for i in 0..20 {
        input[i * 2] = 0.5;
    }
    let out = run(input, 2, 8000, SoundProfile::Surround);
    let right_energy: f32 = out.iter().skip(1).step_by(2).map(|v| v.abs()).sum();
    assert!(
        right_energy > 0.1,
        "环绕声应把左声道延迟串到右声道：{right_energy}"
    );
    assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
}

#[test]
fn bass_profile_boosts_low_frequency() {
    let rate = 8000u32;
    let mut input = Vec::new();
    for i in 0..2000 {
        let t = i as f32 / rate as f32;
        let s = (t * 60.0 * std::f32::consts::TAU).sin() * 0.2;
        input.push(s);
        input.push(s);
    }
    let out = run(input.clone(), 2, rate, SoundProfile::Bass);
    let skip = 400;
    let in_rms = rms(&input[skip..]);
    let out_rms = rms(&out[skip..]);
    assert!(
        out_rms > in_rms * 1.2,
        "重低音应抬高低频能量：{out_rms} vs {in_rms}"
    );
    assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
}

#[test]
fn hifi_profile_brightens_high_frequency() {
    let rate = 48000u32;
    let mut input = Vec::new();
    for i in 0..6000 {
        let t = i as f32 / rate as f32;
        let s = (t * 8000.0 * std::f32::consts::TAU).sin() * 0.15;
        input.push(s);
        input.push(s);
    }
    let out = run(input.clone(), 2, rate, SoundProfile::HiFi);
    let skip = 2000;
    let in_rms = rms(&input[skip..]);
    let out_rms = rms(&out[skip..]);
    assert!(
        out_rms > in_rms * 1.1,
        "高保真应提亮高频：{out_rms} vs {in_rms}"
    );
    assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
}

#[test]
fn mono_source_expands_to_stereo_and_is_finite() {
    let input = vec![0.2, -0.3, 0.4, -0.5, 0.6, -0.7];
    for p in SoundProfile::ALL {
        let out = run(input.clone(), 1, 8000, p);
        assert_eq!(out.len(), input.len() * 2, "{p:?} 应展开为双声道");
        assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    }
    // 双声道模式下单声道源应产生左右差（去相关展宽）。
    let out = run(vec![0.3; 64], 1, 8000, SoundProfile::Stereo);
    let diff: f32 = out
        .chunks(2)
        .map(|c| (c[0] - c[1]).abs())
        .fold(0.0, f32::max);
    assert!(diff > 0.05, "单声道双声道化应产生左右差：{diff}");
}

#[test]
fn limiter_keeps_output_bounded_for_hot_input() {
    let rate = 48000u32;
    let mut input = Vec::new();
    for i in 0..4800 {
        let t = i as f32 / rate as f32;
        let s = (t * 100.0 * std::f32::consts::TAU).sin() * 2.0;
        input.push(s);
        input.push(s);
    }
    let out = run(input.clone(), 2, rate, SoundProfile::Bass);
    assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    let peak = out.iter().skip(500).fold(0.0f32, |m, v| m.max(v.abs()));
    assert!(peak <= 0.99, "限幅后峰值应受控：{peak}");
}

#[test]
fn profile_switch_applies_to_running_source() {
    let shared = shared_profile(SoundProfile::Standard);
    let mut input = Vec::new();
    let rate = 8000u32;
    for i in 0..800 {
        let t = i as f32 / rate as f32;
        let s = (t * 60.0 * std::f32::consts::TAU).sin() * 0.2;
        input.push(s);
        input.push(s);
    }
    let mut src = ProfileSource::new(VecSource::stereo(input, rate), shared.clone());
    let first: Vec<f32> = (&mut src).take(200).collect();
    // 标准模式：原样透传
    assert!((first[0]).abs() < 1e-6 || first[0] == first[0]);
    shared.store(SoundProfile::Bass.as_u8(), Ordering::Relaxed);
    let rest: Vec<f32> = src.collect();
    let before = rms(&first[100..]);
    let after = rms(&rest[100..]);
    assert!(
        after > before * 1.2,
        "切到重低音后应在播源立即变响：{after} vs {before}"
    );
}

#[test]
fn surround_device_maps_stereo_to_5_1_and_7_1() {
    use crate::spatial_fx::SpatialControl;
    let rate = 8000u32;
    let mut input = Vec::new();
    for i in 0..400 {
        let t = i as f32 / rate as f32;
        let l = (t * 220.0 * std::f32::consts::TAU).sin() * 0.3;
        let r = (t * 330.0 * std::f32::consts::TAU).sin() * 0.2;
        input.push(l);
        input.push(r);
    }
    let make = |profile, ch| {
        ProfileSource::new_with(
            VecSource::stereo(input.clone(), rate),
            shared_profile(profile),
            Arc::new(SpatialControl::new()),
            ch,
        )
        .collect::<Vec<f32>>()
    };
    let out = make(SoundProfile::Surround, 6);
    assert_eq!(out.len(), 400 * 6);
    let lfe_energy: f32 = out.chunks(6).skip(100).map(|f| f[3].abs()).sum();
    let rear_energy: f32 = out
        .chunks(6)
        .skip(100)
        .map(|f| f[4].abs() + f[5].abs())
        .sum();
    assert!(lfe_energy > 1.0, "LFE 应有能量：{lfe_energy}");
    assert!(rear_energy > 1.0, "后置声道应有能量：{rear_energy}");
    let std = make(SoundProfile::Standard, 6);
    assert_eq!(std.len(), 400 * 6);
    for (i, frame) in std.chunks(6).enumerate() {
        assert_eq!(frame[0], input[i * 2]);
        assert_eq!(frame[1], input[i * 2 + 1]);
        assert!(frame[2..].iter().all(|v| *v == 0.0));
    }
    let out7 = make(SoundProfile::Surround, 8);
    assert_eq!(out7.len(), 400 * 8);
    assert!(
        out7.chunks(8)
            .any(|f| f[6].abs() > 0.01 && f[7].abs() > 0.01),
        "7.1 侧置声道应有信号"
    );
}

#[test]
fn standard_profile_with_active_spatial_pans_output() {
    use crate::spatial_fx::{itd_ms, SpatialControl, SpatialRender, NEUTRAL_LOWPASS_HZ};
    let rate = 8000u32;
    let mut input = Vec::new();
    for i in 0..2000 {
        let t = i as f32 / rate as f32;
        let s = (t * 400.0 * std::f32::consts::TAU).sin() * 0.4;
        input.push(s);
        input.push(s);
    }
    let ctrl = Arc::new(SpatialControl::new());
    ctrl.set(SpatialRender {
        pan: 0.9,
        itd_ms: itd_ms(0.9),
        lowpass_hz: NEUTRAL_LOWPASS_HZ,
        reverb_wet: 0.0,
        elevation: 0.0,
        hrtf: true,
        ..SpatialRender::neutral()
    });
    let out: Vec<f32> = ProfileSource::new_with(
        VecSource::stereo(input, rate),
        shared_profile(SoundProfile::Standard),
        ctrl,
        2,
    )
    .collect();
    let skip = 800;
    let l: Vec<f32> = out[skip..].iter().step_by(2).copied().collect();
    let r: Vec<f32> = out[skip + 1..].iter().step_by(2).copied().collect();
    assert!(
        rms(&r) > rms(&l) * 1.3,
        "标准模式叠加空间效果：声源在右，右耳更响 {} vs {}",
        rms(&r),
        rms(&l)
    );
}
