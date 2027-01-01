//! `r3e-audio` 门面与后端单测（从 lib.rs 拆出，避免主文件超行数上限）。

use super::*;
use std::cell::RefCell;
use std::io::Write;
use std::rc::Rc;

/// 测试 wav：16-bit 单声道 8kHz 正弦，20ms 就够解码器认格式。
pub(crate) fn write_test_wav(tag: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("r3e_audio_test_{}_{tag}.wav", std::process::id()));
    let rate: u32 = 8000;
    let samples: u32 = rate / 50; // 20ms
    let data_len = samples * 2;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..samples {
        let t = i as f32 / rate as f32;
        let s = (t * 440.0 * std::f32::consts::TAU).sin() * 0.2;
        bytes.extend_from_slice(&((s * i16::MAX as f32) as i16).to_le_bytes());
    }
    std::fs::write(&path, bytes).expect("写测试 wav");
    path
}

fn write_garbage(tag: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("r3e_audio_test_{}_{tag}.bin", std::process::id()));
    let mut f = File::create(&path).expect("写垃圾文件");
    f.write_all(b"this is definitely not audio").expect("写入");
    path
}

#[derive(Default)]
pub(crate) struct MockState {
    playing: Vec<(String, f32, bool)>,
    /// 最近下发的倍速（多普勒落点）。
    speeds: Vec<(String, f32)>,
    stops: u32,
    plays: u32,
}

impl MockState {
    pub(crate) fn volume_of(&self, key: &str) -> Option<f32> {
        self.playing
            .iter()
            .find(|(k, _, _)| k == key)
            .map(|(_, v, _)| *v)
    }

    fn speed_of(&self, key: &str) -> Option<f32> {
        self.speeds
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, s)| *s)
    }
}

struct MockBackend {
    state: Rc<RefCell<MockState>>,
}

impl MockBackend {
    fn new() -> (Self, Rc<RefCell<MockState>>) {
        let state = Rc::new(RefCell::new(MockState::default()));
        (
            Self {
                state: state.clone(),
            },
            state,
        )
    }
}

impl AudioBackend for MockBackend {
    fn name(&self) -> &'static str {
        "mock"
    }

    fn play(
        &mut self,
        key: &str,
        _file: File,
        volume: f32,
        looping: bool,
    ) -> Result<(), AudioError> {
        let mut state = self.state.borrow_mut();
        state.plays += 1;
        state.playing.retain(|(k, _, _)| k != key);
        state.playing.push((key.to_string(), volume, looping));
        Ok(())
    }

    fn stop(&mut self, key: &str) -> bool {
        let mut state = self.state.borrow_mut();
        let before = state.playing.len();
        state.playing.retain(|(k, _, _)| k != key);
        let hit = state.playing.len() != before;
        if hit {
            state.stops += 1;
        }
        hit
    }

    fn stop_all(&mut self) {
        let mut state = self.state.borrow_mut();
        state.stops += state.playing.len() as u32;
        state.playing.clear();
    }

    fn pause(&mut self, _key: &str) -> bool {
        false
    }

    fn resume(&mut self, _key: &str) -> bool {
        false
    }

    fn set_volume(&mut self, key: &str, volume: f32) -> bool {
        let mut state = self.state.borrow_mut();
        match state.playing.iter_mut().find(|(k, _, _)| k == key) {
            Some(entry) => {
                entry.1 = volume;
                true
            }
            None => false,
        }
    }

    fn set_speed(&mut self, key: &str, speed: f32) -> bool {
        let mut state = self.state.borrow_mut();
        if !state.playing.iter().any(|(k, _, _)| k == key) {
            return false;
        }
        state.speeds.retain(|(k, _)| k != key);
        state.speeds.push((key.to_string(), speed));
        true
    }

    fn supports_speed(&self) -> bool {
        true
    }

    fn is_playing(&mut self, key: &str) -> bool {
        self.state.borrow().playing.iter().any(|(k, _, _)| k == key)
    }

    fn is_paused(&mut self, _key: &str) -> bool {
        false
    }

    fn active_keys(&mut self) -> Vec<String> {
        self.state
            .borrow()
            .playing
            .iter()
            .map(|(k, _, _)| k.clone())
            .collect()
    }

    fn update(&mut self) -> Vec<String> {
        Vec::new()
    }
}

pub(crate) fn mock_audio() -> (Audio, Rc<RefCell<MockState>>) {
    let (backend, state) = MockBackend::new();
    (Audio::from_backend(Box::new(backend)), state)
}

#[test]
fn voice_cap_evicts_non_looping_and_rejects_when_all_looping() {
    let (mut audio, _state) = mock_audio();
    let wav = write_test_wav("voices");
    for i in 0..MAX_VOICES {
        audio
            .play(&format!("v{i}"), &wav, 0.5, i == 0)
            .expect("声部上限内应可播放");
    }
    assert_eq!(audio.active_count(), MAX_VOICES);
    audio
        .play("extra", &wav, 0.5, false)
        .expect("应挤掉非循环声部");
    assert_eq!(audio.active_count(), MAX_VOICES);
    assert!(audio.keys().contains(&"extra".to_string()));
    assert!(
        audio.keys().contains(&"v0".to_string()),
        "循环声部应优先保留"
    );

    let (mut all_loop, _state2) = mock_audio();
    for i in 0..MAX_VOICES {
        all_loop
            .play(&format!("l{i}"), &wav, 0.5, true)
            .expect("循环声部可播放");
    }
    let err = all_loop
        .play("overflow", &wav, 0.5, false)
        .expect_err("全循环声部时应拒绝新声部");
    assert!(err.message().contains("上限"), "{err}");
    let _ = std::fs::remove_file(&wav);
}

#[test]
fn mix_headroom_reduces_per_voice_gain_with_many_voices() {
    let (mut audio, state) = mock_audio();
    let wav = write_test_wav("headroom");
    audio.play("one", &wav, 0.8, true).unwrap();
    assert!((state.borrow().volume_of("one").unwrap() - 0.8).abs() < 1e-4);
    for i in 0..19 {
        audio.play(&format!("h{i}"), &wav, 0.8, true).unwrap();
    }
    let v = state.borrow().volume_of("one").unwrap();
    assert!(v < 0.6 && v > 0.1, "多声部应降低单路增益：{v}");
    for i in 0..19 {
        audio.stop(&format!("h{i}"));
    }
    let v2 = state.borrow().volume_of("one").unwrap();
    assert!((v2 - 0.8).abs() < 1e-4, "声部减少后应恢复：{v2}");
    let _ = std::fs::remove_file(&wav);
}

#[test]
fn missing_file_returns_error_and_is_recorded() {
    let mut audio = Audio::silent("测试注入：无音频设备");
    let err = audio
        .play("boom", "Z:/no/such/dir/none.wav", 1.0, false)
        .expect_err("缺失文件必须报错");
    assert!(err.message().contains("打开音频文件失败"), "{err}");
    assert_eq!(audio.error_count(), 1);
    assert!(audio
        .last_error()
        .expect("必须有最近错误")
        .contains("打开音频文件失败"));
    assert_eq!(audio.active_count(), 0);
}

#[test]
fn invalid_content_returns_error_not_panic() {
    let garbage = write_garbage("decode");
    let mut audio = Audio::silent("测试注入：无音频设备");
    let err = audio
        .play("bad", &garbage, 1.0, false)
        .expect_err("非音频内容必须报错");
    assert!(err.message().contains("解码音频失败"), "{err}");
    let _ = std::fs::remove_file(&garbage);
}

#[test]
fn volume_is_clamped_at_boundaries() {
    let wav = write_test_wav("clamp");
    let (mut audio, state) = mock_audio();

    audio.set_master_volume(2.0);
    assert_eq!(audio.master_volume(), MAX_VOLUME);
    audio.set_master_volume(-0.5);
    assert_eq!(audio.master_volume(), 0.0);
    audio.set_master_volume(f32::NAN);
    assert_eq!(audio.master_volume(), 0.0);
    audio.set_master_volume(1.0);
    assert_eq!(audio.master_volume(), 1.0);

    audio.play("hit", &wav, 5.0, false).expect("播放应成功");
    // 有效音量 = clamp(5.0) * 1.0 = 1.0
    assert_eq!(state.borrow().playing[0].1, 1.0);

    // 单条音量同样夹到 0–1
    assert!(audio.set_volume("hit", 3.0));
    assert_eq!(state.borrow().playing[0].1, 1.0);
    assert!(audio.set_volume("hit", -2.0));
    assert_eq!(state.borrow().playing[0].1, 0.0);
    // 总音量 0.5 时下发值是 0.5 × 单条
    assert!(audio.set_volume("hit", 1.0));
    audio.set_master_volume(0.5);
    assert_eq!(state.borrow().playing[0].1, 0.5);

    let _ = std::fs::remove_file(&wav);
}

#[test]
fn duplicate_key_restarts_instead_of_stacking() {
    let wav = write_test_wav("dupe");
    let (mut audio, state) = mock_audio();

    audio.play("hit", &wav, 1.0, false).expect("首次播放");
    audio.play("hit", &wav, 1.0, false).expect("重播");
    assert_eq!(audio.active_count(), 1, "同名 key 只能有一个实例");
    assert_eq!(state.borrow().plays, 2);
    assert_eq!(state.borrow().stops, 1, "旧实例必须被停掉");

    let _ = std::fs::remove_file(&wav);
}

#[test]
fn loop_toggle_restarts_and_is_idempotent() {
    let wav = write_test_wav("loop");
    let (mut audio, state) = mock_audio();

    audio.play("pad", &wav, 0.5, false).expect("播放");
    assert!(audio.set_loop("pad", true));
    assert_eq!(state.borrow().plays, 2, "开循环需要重播一次");
    assert!(state.borrow().playing[0].2, "重播实例应带循环标志");
    // 同值重复设置不重播
    assert!(audio.set_loop("pad", true));
    assert_eq!(state.borrow().plays, 2);
    assert!(audio.set_loop("pad", false));
    assert_eq!(state.borrow().plays, 3);
    // 不存在的 key 返回 false
    assert!(!audio.set_loop("ghost", true));

    let _ = std::fs::remove_file(&wav);
}

#[test]
fn silent_backend_accepts_valid_file_without_playing() {
    let wav = write_test_wav("silent");
    let mut audio = Audio::silent("测试注入：无音频设备");
    assert!(!audio.device_available());
    assert_eq!(audio.backend_name(), "silent");

    // 解码通过 → Ok（静默降级），但不登记成「在播」
    audio
        .play("beep", &wav, 0.8, false)
        .expect("静默模式应接受");
    assert!(!audio.is_playing("beep"));
    assert_eq!(audio.active_count(), 0);
    assert_eq!(audio.error_count(), 0, "降级不算错误");
    assert!(audio.last_error().expect("降级原因").contains("无音频设备"));

    let _ = std::fs::remove_file(&wav);
}

#[test]
fn disabled_channel_rejects_play_and_stops_all() {
    let wav = write_test_wav("disable");
    let (mut audio, state) = mock_audio();

    audio.set_enabled(false);
    assert!(audio.play("hit", &wav, 1.0, false).is_err());
    assert_eq!(audio.error_count(), 1);

    audio.set_enabled(true);
    audio.play("hit", &wav, 1.0, false).expect("重新开启后能播");
    assert_eq!(audio.active_count(), 1);
    audio.set_enabled(false);
    assert_eq!(audio.active_count(), 0, "关闭必须停掉在播实例");
    assert_eq!(state.borrow().stops, 1);

    let _ = std::fs::remove_file(&wav);
}

#[test]
fn empty_key_is_rejected() {
    let wav = write_test_wav("empty");
    let (mut audio, _state) = mock_audio();
    assert!(audio.play("  ", &wav, 1.0, false).is_err());
    let _ = std::fs::remove_file(&wav);
}

#[test]
fn finished_sounds_are_reaped() {
    struct FinishingBackend {
        finished: bool,
    }
    impl AudioBackend for FinishingBackend {
        fn name(&self) -> &'static str {
            "finishing"
        }
        fn play(
            &mut self,
            _key: &str,
            _file: File,
            _volume: f32,
            _looping: bool,
        ) -> Result<(), AudioError> {
            self.finished = false;
            Ok(())
        }
        fn stop(&mut self, _key: &str) -> bool {
            false
        }
        fn stop_all(&mut self) {}
        fn pause(&mut self, _key: &str) -> bool {
            false
        }
        fn resume(&mut self, _key: &str) -> bool {
            false
        }
        fn set_volume(&mut self, _key: &str, _volume: f32) -> bool {
            false
        }
        fn is_playing(&mut self, _key: &str) -> bool {
            !self.finished
        }
        fn is_paused(&mut self, _key: &str) -> bool {
            false
        }
        fn active_keys(&mut self) -> Vec<String> {
            Vec::new()
        }
        fn update(&mut self) -> Vec<String> {
            if self.finished {
                return Vec::new();
            }
            self.finished = true;
            vec!["once".to_string()]
        }
    }

    let wav = write_test_wav("reap");
    let mut audio = Audio::from_backend(Box::new(FinishingBackend { finished: true }));
    audio.play("once", &wav, 1.0, false).expect("播放");
    assert_eq!(audio.active_count(), 1);
    let reaped = audio.update();
    assert_eq!(reaped, vec!["once".to_string()]);
    assert_eq!(audio.active_count(), 0);

    let _ = std::fs::remove_file(&wav);
}

// ------------------------------------------------------------------
// 空间化音频（§12 第十项）：叠加语义、下发、降级、边界
// ------------------------------------------------------------------

pub(crate) fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

#[test]
fn spatial_未注册声源语义完全不变() {
    let wav = write_test_wav("spatial_plain");
    let (mut audio, state) = mock_audio();
    audio.set_master_volume(0.5);
    audio.play("hit", &wav, 1.0, false).expect("播放应成功");
    assert!(near(state.borrow().volume_of("hit").expect("在播"), 0.5));

    // 注册另一条声源 + 推进听者帧：老实例音量不该被碰
    assert!(audio.attach_spatial("far", SpatialSettings::new(1.0, 10.0)));
    audio.set_listener(ListenerPose::from_position([0.0, 0.0, 0.0]));
    assert_eq!(audio.tick_spatial(0.016), 1);
    assert!(near(state.borrow().volume_of("hit").expect("在播"), 0.5));
    assert_eq!(audio.spatial_gain("hit"), 1.0);
    assert_eq!(audio.spatial_rate("hit"), 1.0);
    assert_eq!(audio.spatial_distance("hit"), None);
    // 平面语义：倍速恒 1.0，从未下发过变速
    assert_eq!(state.borrow().speed_of("hit"), None);

    let _ = std::fs::remove_file(&wav);
}

#[test]
fn spatial_距离越远下发音量越低() {
    let wav = write_test_wav("spatial_falloff");
    let (mut audio, state) = mock_audio();
    audio.set_listener(ListenerPose::from_position([0.0, 0.0, 0.0]));
    assert!(audio.attach_spatial("hit", SpatialSettings::new(1.0, 20.0)));
    audio.play("hit", &wav, 1.0, false).expect("播放应成功");

    audio.set_source_position("hit", [0.0, 0.0, 3.0]);
    audio.tick_spatial(0.5);
    let near_volume = state.borrow().volume_of("hit").expect("应已下发");

    audio.set_source_position("hit", [0.0, 0.0, 15.0]);
    audio.tick_spatial(0.5);
    let far_volume = state.borrow().volume_of("hit").expect("应已下发");

    assert!(
        near_volume > far_volume,
        "近处应比远处响：{near_volume} vs {far_volume}"
    );
    assert!((0.0..=1.0).contains(&near_volume));
    assert!((0.0..=1.0).contains(&far_volume));
    assert!(near(audio.spatial_distance("hit").expect("有距离"), 15.0));
    assert!(near(audio.spatial_gain("hit"), far_volume / 1.0));

    // 超出 max_distance → 完全听不见（增益 0，而不是"很小声"）
    audio.set_source_position("hit", [0.0, 0.0, 25.0]);
    audio.tick_spatial(0.5);
    assert_eq!(audio.spatial_gain("hit"), 0.0);
    assert_eq!(state.borrow().volume_of("hit"), Some(0.0));

    let _ = std::fs::remove_file(&wav);
}

#[test]
fn spatial_关掉后回到平面音量() {
    let wav = write_test_wav("spatial_off");
    let (mut audio, state) = mock_audio();
    audio.set_listener(ListenerPose::from_position([0.0, 0.0, 0.0]));
    assert!(audio.attach_spatial("hit", SpatialSettings::new(1.0, 10.0)));
    audio.play("hit", &wav, 1.0, false).expect("播放应成功");

    audio.set_source_position("hit", [0.0, 0.0, 9.0]);
    audio.tick_spatial(0.5);
    let quiet = state.borrow().volume_of("hit").expect("应已下发");
    assert!(quiet < 1.0, "远处应先衰减：{quiet}");

    assert!(audio.spatial_enabled());
    audio.set_spatial_enabled(false);
    assert!(!audio.spatial_enabled());
    // 关掉即刻拉回平面值，不必等下一帧
    assert!(near(
        state.borrow().volume_of("hit").expect("应已下发"),
        1.0
    ));
    assert_eq!(audio.spatial_gain("hit"), 1.0);
    assert_eq!(audio.spatial_rate("hit"), 1.0);

    audio.tick_spatial(0.5);
    assert!(near(
        state.borrow().volume_of("hit").expect("应已下发"),
        1.0
    ));

    // 再打开：按当前位姿重新衰减
    audio.set_spatial_enabled(true);
    assert!(state.borrow().volume_of("hit").expect("应已下发") < 1.0);

    let _ = std::fs::remove_file(&wav);
}

#[test]
fn spatial_解除注册恢复平面音量与倍速() {
    let wav = write_test_wav("spatial_detach");
    let (mut audio, state) = mock_audio();
    audio.set_listener(ListenerPose::from_position([0.0, 0.0, 0.0]));
    assert!(audio.attach_spatial("hit", SpatialSettings::new(1.0, 10.0)));
    audio.play("hit", &wav, 1.0, false).expect("播放应成功");
    audio.set_source_position("hit", [0.0, 0.0, 8.0]);
    audio.tick_spatial(0.5);
    assert!(state.borrow().volume_of("hit").expect("在播") < 1.0);

    assert!(audio.detach_spatial("hit"));
    assert_eq!(audio.spatial_count(), 0);
    assert!(near(state.borrow().volume_of("hit").expect("在播"), 1.0));
    assert_eq!(state.borrow().speed_of("hit"), Some(1.0));
    // 幂等：再解一次返回 false，不 panic
    assert!(!audio.detach_spatial("hit"));
    // 解除注册不等于停止播放
    assert_eq!(audio.active_count(), 1);

    let _ = std::fs::remove_file(&wav);
}

#[test]
fn spatial_静默后端长时间推进不_panic() {
    let wav = write_test_wav("spatial_silent");
    let mut audio = Audio::silent("测试注入：无音频设备");
    assert!(!audio.supports_speed(), "静默后端不该声称支持变速");
    assert!(audio.attach_spatial("env", SpatialSettings::new(0.5, 30.0)));
    audio
        .play("env", &wav, 1.0, true)
        .expect("静默后端也应解码通过");

    audio.set_listener(ListenerPose::new([1.0, 2.0, 3.0], [0.0, 0.0, -1.0]));
    for i in 0..200 {
        audio.set_source_position("env", [i as f32 * 0.5, 0.0, 5.0]);
        assert_eq!(audio.tick_spatial(0.016), 1);
    }
    let gain = audio.spatial_gain("env");
    let rate = audio.spatial_rate("env");
    assert!(gain.is_finite() && (0.0..=1.0).contains(&gain), "{gain}");
    assert!(rate.is_finite() && rate > 0.0, "{rate}");
    let line = audio.spatial_status_line();
    assert!(line.contains("不支持"), "{line}");
    assert_eq!(audio.error_count(), 0, "没声卡不算脚本错误");
    assert_eq!(audio.active_count(), 0, "静默后端不登记在播实例");

    let _ = std::fs::remove_file(&wav);
}

#[test]
fn spatial_声源数量有上限且可覆盖更新() {
    let mut audio = Audio::silent("测试注入：无音频设备");
    for i in 0..MAX_SPATIAL_SOURCES {
        assert!(
            audio.attach_spatial(&format!("s{i}"), SpatialSettings::default()),
            "第 {i} 条应注册成功"
        );
    }
    assert_eq!(audio.spatial_count(), MAX_SPATIAL_SOURCES);

    // 超限：拒绝并记账，不 panic、不挤掉已有声源
    assert!(!audio.attach_spatial("overflow", SpatialSettings::default()));
    assert_eq!(audio.spatial_count(), MAX_SPATIAL_SOURCES);
    assert_eq!(audio.error_count(), 1);
    assert!(audio.last_error().expect("应有错误").contains("上限"));

    // 空 key 直接拒绝
    assert!(!audio.attach_spatial("   ", SpatialSettings::default()));

    // 已注册的可以改设置（不占新名额、保留位姿）
    audio.set_source_position("s0", [1.0, 2.0, 3.0]);
    assert!(audio.attach_spatial("s0", SpatialSettings::new(2.0, 8.0)));
    assert_eq!(audio.spatial_count(), MAX_SPATIAL_SOURCES);
    assert_eq!(audio.source_position("s0"), Some([1.0, 2.0, 3.0]));
    assert!(near(
        audio.spatial_settings("s0").expect("有设置").max_distance,
        8.0
    ));

    // 清空后能重新注册（配额释放）
    audio.clear_spatial();
    assert_eq!(audio.spatial_count(), 0);
    assert!(audio.attach_spatial("fresh", SpatialSettings::default()));
}

#[test]
fn spatial_非法参数被收敛而不是产生_nan() {
    let mut audio = Audio::silent("测试注入：无音频设备");
    assert!(audio.attach_spatial(
        "bad",
        SpatialSettings {
            min_distance: f32::NAN,
            max_distance: -3.0,
            doppler_factor: f32::INFINITY,
            speed_of_sound: 0.0,
            ..SpatialSettings::default()
        }
    ));
    let settings = audio.spatial_settings("bad").expect("有设置");
    assert!(
        settings.max_distance > settings.min_distance,
        "{settings:?}"
    );
    assert!(settings.speed_of_sound > 1.0, "{settings:?}");

    // 非有限坐标 → 退回原点，不进距离公式
    audio.set_source_position("bad", [f32::NAN, 0.0, 0.0]);
    assert_eq!(audio.source_position("bad"), Some([0.0, 0.0, 0.0]));
    // 非法听者位姿 → 退回默认
    audio.set_listener(ListenerPose::new(
        [f32::INFINITY, 0.0, 0.0],
        [0.0, 0.0, 0.0],
    ));
    assert_eq!(audio.listener().position, [0.0, 0.0, 0.0]);
    assert_eq!(audio.listener().forward, [0.0, 0.0, -1.0]);

    // 非法 dt 不产生 NaN 增益 / 负倍速
    audio.tick_spatial(f32::NAN);
    audio.tick_spatial(-1.0);
    audio.tick_spatial(0.0);
    let gain = audio.spatial_gain("bad");
    let rate = audio.spatial_rate("bad");
    assert!(gain.is_finite() && (0.0..=1.0).contains(&gain), "{gain}");
    assert!(rate.is_finite() && rate > 0.0, "{rate}");
    // 未注册的 key 一律按平面值
    assert_eq!(audio.spatial_gain("nope"), 1.0);
    assert_eq!(audio.spatial_rate("nope"), 1.0);
    assert_eq!(audio.spatial_distance("nope"), None);
    assert!(!audio.set_source_position("nope", [1.0, 0.0, 0.0]));
    assert!(!audio.set_spatial_settings("nope", SpatialSettings::default()));
}

#[test]
fn spatial_节点绑定可查询且有序() {
    let mut audio = Audio::silent("测试注入：无音频设备");
    assert!(audio.attach_spatial_node("drum", "drum_node", SpatialSettings::default()));
    assert!(audio.attach_spatial_node("bell", "bell_node", SpatialSettings::default()));
    assert!(audio.attach_spatial("plain", SpatialSettings::default()));

    assert_eq!(audio.spatial_node("bell"), Some("bell_node"));
    assert_eq!(audio.spatial_node("plain"), None);
    assert_eq!(audio.spatial_node("missing"), None);
    assert_eq!(
        audio.spatial_keys(),
        vec!["bell".to_string(), "drum".to_string(), "plain".to_string()]
    );
    assert_eq!(
        audio.spatial_bindings(),
        vec![
            ("bell".to_string(), "bell_node".to_string()),
            ("drum".to_string(), "drum_node".to_string()),
        ]
    );

    // 空节点名 = 解绑（声源仍在，只是不再由节点驱动）
    assert!(audio.attach_spatial_node("bell", "  ", SpatialSettings::default()));
    assert_eq!(audio.spatial_node("bell"), None);
    assert_eq!(audio.spatial_bindings().len(), 1);

    let line = audio.spatial_status_line();
    assert!(line.contains("听者") && line.contains("声源 3"), "{line}");
}

#[test]
fn spatial_多普勒倍速随靠近抬高并下发() {
    let wav = write_test_wav("spatial_doppler");
    let (mut audio, state) = mock_audio();
    assert!(audio.supports_speed());
    audio.set_listener(ListenerPose::from_position([0.0, 0.0, 0.0]));
    assert!(audio.attach_spatial("pass", SpatialSettings::new(1.0, 100.0)));
    audio.play("pass", &wav, 1.0, false).expect("播放应成功");

    // 以 10 m/s 沿 -Z 冲向听者（每帧 0.1s 走 1m）
    let mut z = 60.0_f32;
    for _ in 0..40 {
        z -= 1.0;
        audio.set_source_position("pass", [0.0, 0.0, z]);
        audio.tick_spatial(0.1);
    }
    let rate = state.borrow().speed_of("pass").expect("应已下发倍速");
    assert!(rate > 1.0, "冲过来音高应升：{rate}");
    assert!(rate <= MAX_DOPPLER_SHIFT + 1e-4, "{rate}");

    // 掉头远离 → 音高降回去
    for _ in 0..60 {
        z += 1.0;
        audio.set_source_position("pass", [0.0, 0.0, z]);
        audio.tick_spatial(0.1);
    }
    let rate = state.borrow().speed_of("pass").expect("应已下发倍速");
    assert!(rate < 1.0, "远离音高应降：{rate}");
    assert!(rate >= 1.0 / MAX_DOPPLER_SHIFT - 1e-4, "{rate}");

    let _ = std::fs::remove_file(&wav);
}

#[test]
fn spatial_render_p3_reflects_pan_distance_lowpass_and_reverb() {
    let mut audio = Audio::silent("测试注入：无音频设备");
    audio.set_listener(ListenerPose::new([0.0, 0.0, 0.0], [0.0, 0.0, -1.0]));
    assert!(audio.attach_spatial("p3", SpatialSettings::new(1.0, 21.0)));
    assert!(audio.set_spatial_fx("p3", 0.8, 0.5, 30.0, true));
    assert_eq!(audio.spatial_fx("p3"), Some((0.8, 0.5, 30.0, true)));
    assert!(!audio.set_spatial_fx("missing", 0.5, 0.5, 5.0, true));
    assert!(audio.set_source_position("p3", [10.0, 0.0, 0.0]));
    audio.tick_spatial(0.016);
    let r = audio.spatial_render_of("p3");
    assert!(r.pan > 0.9, "声源在右：{}", r.pan);
    assert!(r.lowpass_hz < 8000.0, "远处应低通：{}", r.lowpass_hz);
    assert!(r.reverb_wet > 0.05, "混响区内应有湿声：{}", r.reverb_wet);
    assert!(r.hrtf && r.is_active());

    // 关掉 P3 效果 → 只剩声像；关掉空间化 → 全中性
    assert!(audio.set_spatial_fx("p3", 0.0, 0.0, 30.0, false));
    let r = audio.spatial_render_of("p3");
    assert_eq!(r.lowpass_hz, 20000.0);
    assert_eq!(r.reverb_wet, 0.0);
    assert!(!r.hrtf);
    assert!(r.pan > 0.9);
    // 遮挡：衰减 + 高频吸收低通
    assert!(audio.set_spatial_occlusion("p3", 1.0));
    assert_eq!(audio.spatial_occlusion("p3"), Some(1.0));
    assert!(!audio.set_spatial_occlusion("missing", 1.0));
    audio.tick_spatial(0.016);
    let occ = audio.spatial_render_of("p3");
    assert!(
        occ.lowpass_hz <= 1700.0,
        "遮挡应压低低通：{}",
        occ.lowpass_hz
    );
    let src = audio.spatial.get("p3").expect("已注册");
    assert!(src.gain <= 1.0);
    audio.set_spatial_enabled(false);
    assert!(!audio.spatial_render_of("p3").is_active());
    assert_eq!(audio.output_channels(), 2);
    assert_eq!(audio.output_layout_name(), "stereo");
}
