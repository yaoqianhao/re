use super::*;

fn rms(xs: &[f32]) -> f32 {
    (xs.iter().map(|v| v * v).sum::<f32>() / xs.len().max(1) as f32).sqrt()
}

#[test]
fn lowpass_cutoff_drops_with_distance_and_respects_strength() {
    let s = SpatialSettings::new(1.0, 21.0);
    let near = lowpass_cutoff(1.0, s);
    let far = lowpass_cutoff(21.0, s);
    assert!(
        (near - NEUTRAL_LOWPASS_HZ).abs() < 1e-3,
        "近处应全开：{near}"
    );
    assert!(far < 3000.0, "远处应明显变闷：{far}");
    let off = SpatialSettings {
        air_absorption: 0.0,
        ..s
    };
    assert!((lowpass_cutoff(21.0, off) - NEUTRAL_LOWPASS_HZ).abs() < 1e-3);
    assert_eq!(lowpass_cutoff(f32::NAN, s), NEUTRAL_LOWPASS_HZ);
}

#[test]
fn reverb_wet_ramps_inside_radius_and_is_zero_outside() {
    let s = SpatialSettings {
        reverb_send: 0.6,
        reverb_radius: 10.0,
        ..SpatialSettings::default()
    };
    assert!((reverb_wet(0.0, s) - 0.6).abs() < 1e-3, "听者处湿声最大");
    let mid = reverb_wet(5.0, s);
    assert!(mid > 0.1 && mid < 0.5, "半径内应平滑过渡：{mid}");
    assert_eq!(reverb_wet(10.0, s), 0.0, "半径边界应为 0");
    assert_eq!(reverb_wet(50.0, s), 0.0);
    let off = SpatialSettings {
        reverb_send: 0.0,
        ..s
    };
    assert_eq!(reverb_wet(1.0, off), 0.0);
}

#[test]
fn pan_from_listener_left_right_front_back() {
    let listener = ListenerPose::new([0.0, 0.0, 0.0], [0.0, 0.0, -1.0]);
    assert!((pan_from_listener([5.0, 0.0, 0.0], listener) - 1.0).abs() < 1e-4);
    assert!((pan_from_listener([-5.0, 0.0, 0.0], listener) + 1.0).abs() < 1e-4);
    assert!(pan_from_listener([0.0, 0.0, -5.0], listener).abs() < 1e-4);
    // 听者转向 +X（forward = +X）后，原 +X 声源应回到正前方
    let turned = ListenerPose::new([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
    assert!(pan_from_listener([5.0, 0.0, 0.0], turned).abs() < 1e-4);
    assert!(pan_from_listener([0.0, 0.0, 5.0], turned) > 0.9);
    assert_eq!(pan_from_listener([f32::NAN, 0.0, 0.0], listener), 0.0);
    assert_eq!(itd_ms(1.0), MAX_ITD_MS);
    assert_eq!(itd_ms(0.0), 0.0);
}

#[test]
fn spatial_control_round_trips_render() {
    let c = SpatialControl::new();
    assert!(!c.get().is_active());
    let r = SpatialRender {
        pan: 0.5,
        itd_ms: 0.3,
        lowpass_hz: 3000.0,
        reverb_wet: 0.4,
        elevation: 0.3,
        hrtf: true,
        early_reflection: 0.35,
        reflection_delay_ms: 18.0,
        reflection_pan: -0.4,
        reflection_lowpass_hz: 5200.0,
    };
    c.set(r);
    let got = c.get();
    assert!((got.pan - 0.5).abs() < 1e-5);
    assert!((got.lowpass_hz - 3000.0).abs() < 1e-3);
    assert!((got.reverb_wet - 0.4).abs() < 1e-5);
    assert!((got.early_reflection - 0.35).abs() < 1e-5);
    assert!((got.reflection_delay_ms - 18.0).abs() < 1e-3);
    assert!((got.reflection_pan + 0.4).abs() < 1e-5);
    assert!((got.reflection_lowpass_hz - 5200.0).abs() < 1e-2);
    assert!(got.hrtf && got.is_active());
}

#[test]
fn hrtf_pans_energy_and_delays_far_ear() {
    let rate = 48_000.0;
    let mut p = SpatialProcessor::new(rate);
    let render = SpatialRender {
        pan: 0.9,
        itd_ms: itd_ms(0.9),
        lowpass_hz: NEUTRAL_LOWPASS_HZ,
        reverb_wet: 0.0,
        elevation: 0.0,
        hrtf: true,
        ..SpatialRender::neutral()
    };
    // 前 64 帧只用于让平滑收敛
    for i in 0..256 {
        let t = i as f32 / rate;
        let x = (t * 1000.0 * std::f32::consts::TAU).sin() * 0.4;
        let _ = p.process(x, x, &render);
    }
    let mut left = Vec::new();
    let mut right = Vec::new();
    for i in 0..2400 {
        let t = i as f32 / rate;
        let x = (t * 1000.0 * std::f32::consts::TAU).sin() * 0.4;
        let (l, r) = p.process(x, x, &render);
        left.push(l);
        right.push(r);
    }
    assert!(
        rms(&right) > rms(&left) * 1.3,
        "声源在右：右耳应明显更响（{} vs {}）",
        rms(&right),
        rms(&left)
    );
    assert!(left
        .iter()
        .chain(right.iter())
        .all(|v| v.is_finite() && v.abs() <= 1.0));
}

#[test]
fn distance_lowpass_and_reverb_change_output() {
    let rate = 48_000.0;
    let mut p = SpatialProcessor::new(rate);
    let render = SpatialRender {
        pan: 0.0,
        itd_ms: 0.0,
        lowpass_hz: 800.0,
        reverb_wet: 0.5,
        elevation: 0.0,
        hrtf: true,
        ..SpatialRender::neutral()
    };
    let mut dry = Vec::new();
    let mut wet = Vec::new();
    for i in 0..4800 {
        let t = i as f32 / rate;
        let x = (t * 6000.0 * std::f32::consts::TAU).sin() * 0.3;
        if i >= 2400 {
            dry.push(x);
        }
        let (l, _) = p.process(x, x, &render);
        if i >= 2400 {
            wet.push(l);
        }
    }
    assert!(
        rms(&wet) < rms(&dry) * 0.35,
        "6kHz 信号经 800Hz 低通应大幅衰减：{} vs {}",
        rms(&wet),
        rms(&dry)
    );
    // 混响应留下尾音：输入静音后仍有非零湿声
    let mut tail = 0.0f32;
    for _ in 0..4000 {
        let (l, r) = p.process(0.0, 0.0, &render);
        tail = tail.max(l.abs()).max(r.abs());
    }
    assert!(tail > 0.005, "混响应有尾音：{tail}");
    assert!(tail.is_finite() && tail <= 1.0);
}

#[test]
fn occlusion_muffles_and_attenuates() {
    assert_eq!(occlusion_lowpass(0.0), NEUTRAL_LOWPASS_HZ);
    let lp = occlusion_lowpass(1.0);
    assert!((400.0..=1700.0).contains(&lp), "完全遮挡应强低通：{lp}");
    assert!(occlusion_gain(0.0) == 1.0);
    assert!((occlusion_gain(1.0) - 0.3).abs() < 1e-4);
    assert_eq!(occlusion_gain(f32::NAN), 1.0);
    let s = SpatialSettings {
        occlusion: 1.0,
        ..SpatialSettings::default()
    };
    let r = spatial_render(1.0, 0.0, 0.0, s);
    assert!(r.lowpass_hz <= 1700.0, "遮挡应压过低通：{}", r.lowpass_hz);
    let clear = SpatialSettings::default();
    let r0 = spatial_render(1.0, 0.0, 0.0, clear);
    assert_eq!(r0.lowpass_hz, NEUTRAL_LOWPASS_HZ);
}

#[test]
fn elevation_from_listener_and_pinna_fir_color_output() {
    let listener = ListenerPose::new([0.0, 0.0, 0.0], [0.0, 0.0, -1.0]);
    assert!(elevation_from_listener([0.0, 5.0, 0.0], listener) > 0.9);
    assert!(elevation_from_listener([0.0, -5.0, 0.0], listener) < -0.9);
    assert!(elevation_from_listener([0.0, 0.0, -5.0], listener).abs() < 1e-4);

    let rate = 48_000.0;
    let run_elev = |elev: f32| {
        let mut p = SpatialProcessor::new(rate);
        let render = SpatialRender {
            pan: 0.0,
            itd_ms: 0.0,
            lowpass_hz: NEUTRAL_LOWPASS_HZ,
            reverb_wet: 0.0,
            elevation: elev,
            hrtf: true,
            ..SpatialRender::neutral()
        };
        let mut out = Vec::new();
        for i in 0..2400 {
            let t = i as f32 / rate;
            let x = (t * 6500.0 * std::f32::consts::TAU).sin() * 0.25;
            let (l, _) = p.process(x, x, &render);
            if i >= 1200 {
                out.push(l);
            }
        }
        out
    };
    let up = run_elev(0.9);
    let down = run_elev(-0.9);
    assert!(up.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    assert!(down.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    let diff: f32 = up
        .iter()
        .zip(down.iter())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(diff > 0.05, "仰角应改变耳廓 FIR 染色：{diff}");
}

#[test]
fn external_hrtf_dataset_convolution_differs_from_synthetic() {
    use crate::hrtf::{HrtfDataset, SharedHrtf};
    use std::sync::{Arc, Mutex};
    let manifest =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/audio/hrtf/hrtf.txt");
    let ds = Arc::new(HrtfDataset::load(&manifest).expect("演示数据集"));
    let shared: SharedHrtf = Arc::new(Mutex::new(Some(ds)));

    let render = SpatialRender {
        pan: 0.8,
        itd_ms: itd_ms(0.8),
        lowpass_hz: NEUTRAL_LOWPASS_HZ,
        reverb_wet: 0.0,
        elevation: 0.4,
        hrtf: true,
        ..SpatialRender::neutral()
    };
    let rate = 48_000.0;
    let run = |mut p: SpatialProcessor| {
        let mut out = Vec::new();
        for i in 0..2400 {
            let t = i as f32 / rate;
            let x = (t * 2200.0 * std::f32::consts::TAU).sin() * 0.3;
            let (l, r) = p.process(x, x, &render);
            if i >= 1200 {
                out.push((l, r));
            }
        }
        out
    };
    let ds_out = run(SpatialProcessor::new_with_hrtf(rate, shared));
    let syn_out = run(SpatialProcessor::new(rate));
    assert!(ds_out.iter().all(|(l, r)| l.is_finite() && r.is_finite()));
    assert!(
        ds_out.iter().any(|(l, r)| (l - r).abs() > 0.05),
        "外部 HRTF 应产生左右耳差异"
    );
    let diff: f32 = ds_out
        .iter()
        .zip(syn_out.iter())
        .map(|((a, _), (b, _))| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(diff > 0.01, "数据集卷积应与合成 HRIR 不同：{diff}");
}

#[test]
fn reflection_adds_reverb_wet_and_early_tap() {
    let s = SpatialSettings {
        reflection: 1.0,
        hrtf: false,
        ..SpatialSettings::default()
    };
    let r = spatial_render(1.0, 0.0, 0.0, s);
    let zero = SpatialSettings {
        reflection: 0.0,
        hrtf: false,
        ..SpatialSettings::default()
    };
    let base = spatial_render(1.0, 0.0, 0.0, zero).reverb_wet;
    assert!(
        r.reverb_wet >= base + 0.19,
        "反射应叠加混响湿声：{}",
        r.reverb_wet
    );
    assert!(
        (r.early_reflection - EARLY_REFLECTION_SCALE).abs() < 1e-4,
        "独立早期反射 tap 应随反射能量开启：{}",
        r.early_reflection
    );
    assert!(
        r.reflection_delay_ms >= 4.0 && r.reflection_delay_ms <= MAX_REFLECTION_DELAY_MS,
        "反射延迟应在合法区间：{}",
        r.reflection_delay_ms
    );
    assert!(
        r.reflection_lowpass_hz < NEUTRAL_LOWPASS_HZ,
        "反射路径应比直达更闷：{}",
        r.reflection_lowpass_hz
    );
    assert!(r.is_active());
    let zero_r = spatial_render(1.0, 0.0, 0.0, zero);
    assert_eq!(zero_r.early_reflection, 0.0);
    assert_eq!(zero_r.reflection_delay_ms, 0.0);
    assert_eq!(zero_r.reflection_lowpass_hz, NEUTRAL_LOWPASS_HZ);
}

#[test]
fn early_reflection_tap_produces_delayed_echo_and_respects_pan() {
    let rate = 48_000.0;
    let render = SpatialRender {
        pan: 0.0,
        itd_ms: 0.0,
        lowpass_hz: NEUTRAL_LOWPASS_HZ,
        reverb_wet: 0.0,
        elevation: 0.0,
        hrtf: false,
        early_reflection: 0.6,
        reflection_delay_ms: 10.0,
        reflection_pan: 0.8,
        reflection_lowpass_hz: NEUTRAL_LOWPASS_HZ,
    };
    let mut p = SpatialProcessor::new(rate);
    // 先让控制参数收敛
    for _ in 0..32 {
        let _ = p.process(0.0, 0.0, &render);
    }
    let delay_samples = (rate * 0.010).round() as usize;
    let mut left_peak = 0.0f32;
    let mut right_peak = 0.0f32;
    let mut echo_left = 0.0f32;
    let mut echo_right = 0.0f32;
    for i in 0..(delay_samples + 400) {
        let x = if i == 0 { 0.5 } else { 0.0 };
        let (l, r) = p.process(x, x, &render);
        left_peak = left_peak.max(l.abs());
        right_peak = right_peak.max(r.abs());
        if i >= delay_samples && i < delay_samples + 64 {
            echo_left = echo_left.max(l.abs());
            echo_right = echo_right.max(r.abs());
        }
    }
    assert!(
        echo_right > echo_left * 1.2,
        "反射声像偏右：左 {echo_left} / 右 {echo_right}"
    );
    assert!(
        right_peak > 0.1 && left_peak > 0.05,
        "早期反射应叠加可听回波：{left_peak} / {right_peak}"
    );
}

#[test]
fn idle_processor_is_bit_exact_passthrough() {
    let mut p = SpatialProcessor::new(44_100.0);
    let neutral = SpatialRender::neutral();
    for i in 0..64 {
        let x = i as f32 * 0.01;
        let (l, r) = p.process(x, -x, &neutral);
        assert_eq!(l, x);
        assert_eq!(r, -x);
    }
}

#[test]
fn spatial_channel_inactive_fades_source_and_mutes_until_reactivated() {
    use crate::audio_tests::{mock_audio, near, write_test_wav};
    let wav = write_test_wav("spatial_channel");
    let (mut audio, state) = mock_audio();
    audio.set_listener(ListenerPose::from_position([0.0, 0.0, 0.0]));
    assert!(audio.attach_spatial("hit", SpatialSettings::new(1.0, 20.0)));
    audio.play("hit", &wav, 1.0, false).expect("播放应成功");
    audio.set_source_position("hit", [0.0, 0.0, 2.0]);
    audio.tick_spatial(0.016);
    let normal = state.borrow().volume_of("hit").expect("应已下发");
    assert!(normal > 0.0 && audio.spatial_debug("hit").contains("频道 开"));

    // 异频道：先按淡出斜坡衰减（不爆音），经过 CHANNEL_FADE_SECS 后归零
    assert!(audio.set_spatial_channel_active("hit", false));
    assert_eq!(audio.spatial_channel_active("hit"), Some(false));
    assert!(audio.spatial_debug("hit").contains("频道 关"));
    audio.tick_spatial(0.016);
    let mid = audio.spatial_gain("hit");
    assert!(mid > 0.0 && mid < normal, "淡出首帧应处于中间值：{mid}");
    for _ in 0..14 {
        audio.tick_spatial(0.016);
    }
    assert_eq!(audio.spatial_gain("hit"), 0.0, "淡出完成后必须静音");
    assert_eq!(state.borrow().volume_of("hit"), Some(0.0));
    assert!(!audio.spatial_render_of("hit").is_active());

    // 回到听者频道：按淡入斜坡恢复距离衰减音量与调试标记
    assert!(audio.set_spatial_channel_active("hit", true));
    assert_eq!(audio.spatial_channel_active("hit"), Some(true));
    audio.tick_spatial(0.016);
    assert!(audio.spatial_gain("hit") > 0.0);
    for _ in 0..14 {
        audio.tick_spatial(0.016);
    }
    let back = state.borrow().volume_of("hit").expect("应已下发");
    assert!(back > 0.0 && near(back, normal), "{back} vs {normal}");
    assert!(audio.spatial_debug("hit").contains("频道 开"));

    // 关闭空间音频（平面混音）时不受频道静音影响；未注册 key 返回 false
    assert!(audio.set_spatial_channel_active("hit", false));
    audio.set_spatial_enabled(false);
    assert_eq!(audio.spatial_gain("hit"), 1.0);
    assert!(near(
        state.borrow().volume_of("hit").expect("应已下发"),
        1.0
    ));
    assert!(!audio.set_spatial_channel_active("missing", false));
    assert_eq!(audio.spatial_channel_active("missing"), None);
    let _ = std::fs::remove_file(&wav);
}

#[test]
fn reflection_geometry_gain_and_listener_channel_override() {
    use crate::audio_tests::mock_audio;
    let (mut audio, _state) = mock_audio();
    audio.set_listener(ListenerPose::from_position([0.0, 0.0, 0.0]));
    assert!(audio.attach_spatial("s", SpatialSettings::new(1.0, 30.0)));
    audio.set_source_position("s", [3.0, 0.0, 0.0]);
    audio.set_spatial_reflection("s", 0.8);
    audio.tick_spatial(0.016);

    // 几何覆盖：延迟 / 低通直接进入渲染参数
    assert!(audio.set_spatial_reflection_geometry("s", Some(22.0), Some(3200.0)));
    let r = audio.spatial_render_of("s");
    assert!((r.reflection_delay_ms - 22.0).abs() < 1e-3);
    assert!((r.reflection_lowpass_hz - 3200.0).abs() < 1e-2);
    assert!(r.early_reflection > 0.4);

    // 全局反射强度：0 关闭反射，0.5 折半
    audio.set_reflection_gain(0.0);
    assert_eq!(audio.reflection_gain(), 0.0);
    let off = audio.spatial_render_of("s");
    assert_eq!(off.early_reflection, 0.0);
    assert_eq!(
        off.reverb_wet,
        spatial_render(
            3.0,
            0.0,
            0.0,
            SpatialSettings {
                reflection: 0.0,
                ..audio.spatial_settings("s").unwrap()
            }
        )
        .reverb_wet
    );
    audio.set_reflection_gain(0.5);
    let half = audio.spatial_render_of("s");
    assert!(half.early_reflection > 0.2 && half.early_reflection < 0.4);
    audio.set_reflection_gain(1.0);

    // 探针开关与统计摘要
    assert!(audio.probe_enabled());
    audio.set_probe_enabled(false);
    assert!(!audio.probe_enabled());
    audio.set_probe_stats("LOD 中 · 射线 16");
    assert_eq!(audio.probe_stats(), "LOD 中 · 射线 16");

    // 听者频道覆盖：逗号分隔、空串清除、生效串优先覆盖
    audio.set_listener_channel_effective(vec!["default".to_string()]);
    assert_eq!(audio.listener_channel_text(), "default");
    assert!(audio.set_listener_channel("other, extra"));
    assert_eq!(
        audio.listener_channel_override(),
        Some(vec!["other".to_string(), "extra".to_string()])
    );
    assert_eq!(audio.listener_channel_text(), "other,extra");
    assert!(audio.set_listener_channel("  "));
    assert_eq!(audio.listener_channel_override(), None);
    assert_eq!(audio.listener_channel_text(), "default");
}

#[test]
fn medium_absorption_and_lowpass_reach_gain_and_render() {
    use crate::audio_tests::mock_audio;
    let (mut audio, _state) = mock_audio();
    audio.set_listener(ListenerPose::from_position([0.0, 0.0, 0.0]));
    assert!(audio.attach_spatial("s", SpatialSettings::new(1.0, 30.0)));
    audio.set_source_position("s", [3.0, 0.0, 0.0]);
    audio.tick_spatial(0.016);
    let dry_gain = audio.spatial_gain("s");
    let dry_render = audio.spatial_render_of("s");

    // 介质：吸收 0.5 → 增益减半；低通 800 Hz 压低直达成与反射低通
    assert!(audio.set_spatial_medium("s", 0.5, 800.0));
    assert_eq!(audio.spatial_medium("s"), Some((0.5, 800.0)));
    let wet_gain = audio.spatial_gain("s");
    assert!(
        (wet_gain - dry_gain * 0.5).abs() < 1e-4,
        "wet={wet_gain} dry={dry_gain}"
    );
    let wet_render = audio.spatial_render_of("s");
    assert!(wet_render.lowpass_hz <= 800.0 + 1e-3);
    assert!(wet_render.lowpass_hz <= dry_render.lowpass_hz + 1e-3);
    assert!(wet_render.reflection_lowpass_hz <= 800.0 + 1e-3);

    // 非法低通回落中性，吸收夹到 0..1
    assert!(audio.set_spatial_medium("s", 2.0, -5.0));
    let (abs, lp) = audio.spatial_medium("s").unwrap();
    assert_eq!(abs, 1.0);
    assert_eq!(lp, NEUTRAL_LOWPASS_HZ);
    assert!(!audio.set_spatial_medium("missing", 0.5, 800.0));
}
