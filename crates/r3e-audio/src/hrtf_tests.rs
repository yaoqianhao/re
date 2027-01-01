use super::*;
use crate::Audio;

#[test]
fn loads_demo_dataset_and_interpolates() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/audio/hrtf/hrtf.txt");
    let ds = HrtfDataset::load(&manifest).expect("演示 HRTF 数据集应可加载");
    assert_eq!(ds.sample_rate, 48_000);
    assert!(ds.azimuths.len() >= 3 && ds.elevations.len() >= 3);
    assert!(ds.taps >= 16 && ds.taps <= 256);
    assert!(ds.info().contains("taps"));

    let mut l0 = Vec::new();
    let mut r0 = Vec::new();
    ds.interpolate(0.0, 0.0, 48_000.0, &mut l0, &mut r0);
    assert_eq!(l0.len(), ds.taps);
    assert_eq!(r0.len(), ds.taps);
    assert!(l0.iter().all(|v| v.is_finite()) && r0.iter().all(|v| v.is_finite()));

    // 左右方向插值结果应不同（左耳 / 右耳延迟与衰减不同）
    let mut ll = Vec::new();
    let mut lr = Vec::new();
    ds.interpolate(-90.0, 0.0, 48_000.0, &mut ll, &mut lr);
    assert!(ll != l0 || lr != r0);

    // 重采样到 44.1k 后长度按比例变化
    let mut l44 = Vec::new();
    let mut r44 = Vec::new();
    ds.interpolate(0.0, 0.0, 44_100.0, &mut l44, &mut r44);
    assert!(l44.len() < ds.taps && !l44.is_empty());

    // 超出网格范围时夹到边缘
    let mut lx = Vec::new();
    let mut rx = Vec::new();
    ds.interpolate(999.0, -999.0, 48_000.0, &mut lx, &mut rx);
    assert_eq!(lx.len(), ds.taps);
}

#[test]
fn load_errors_are_reported() {
    assert!(HrtfDataset::load(Path::new("__missing_hrtf__.txt")).is_err());
    let tmp = std::env::temp_dir().join("r3e_hrtf_bad_manifest.txt");
    fs::write(&tmp, "rate 48000\naz 0\nel 0\n").unwrap();
    let err = HrtfDataset::load(&tmp).unwrap_err();
    assert!(err.contains("不符"), "{err}");
    let _ = fs::remove_file(&tmp);
}

#[test]
fn read_wav_supports_pcm16_and_rejects_garbage() {
    let dir = std::env::temp_dir();
    let path = dir.join("r3e_hrtf_test_tone.wav");
    let samples: [i16; 4] = [0, 16384, -16384, 0];
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36u32 + 8).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&48_000u32.to_le_bytes());
    bytes.extend_from_slice(&96_000u32.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(samples.len() as u32 * 2).to_le_bytes());
    for s in samples {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    fs::write(&path, &bytes).unwrap();
    let got = read_wav_mono(&path).unwrap();
    assert_eq!(got.len(), 4);
    assert!((got[1] - 0.5).abs() < 1e-4);
    assert!((got[2] + 0.5).abs() < 1e-4);
    let _ = fs::remove_file(&path);
    assert!(read_wav_mono(Path::new("__missing__.wav")).is_err());
}

#[test]
fn hrtf_choice_and_spatial_persist_in_config() {
    let path = std::env::temp_dir().join("r3e_p6_audio_config.json");
    let _ = fs::remove_file(&path);
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/audio/hrtf/hrtf.txt");
    let mut audio = Audio::silent("test");
    audio.set_config_path(&path);
    audio.set_spatial_enabled(false);
    assert!(audio.load_hrtf_dataset(&manifest));
    assert_eq!(audio.hrtf_choice(), "demo");
    assert!(audio.save_config());
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"hrtf\": \"demo\""), "{text}");
    assert!(text.contains("\"spatial_enabled\": false"), "{text}");

    let mut reloaded = Audio::silent("test");
    reloaded.set_config_path(&path);
    assert!(reloaded.load_config());
    assert_eq!(reloaded.hrtf_choice(), "demo");
    assert!(reloaded.hrtf_info().contains("demo-hrtf"));
    assert!(!reloaded.spatial_enabled());

    reloaded.clear_hrtf_dataset();
    assert_eq!(reloaded.hrtf_choice(), "builtin");
    assert!(reloaded.save_config());
    let mut builtin = Audio::silent("test");
    builtin.set_config_path(&path);
    assert!(builtin.load_config());
    assert_eq!(builtin.hrtf_choice(), "builtin");
    assert!(builtin.hrtf_info().contains("合成"));
    let _ = fs::remove_file(&path);
}

#[test]
fn audio_facade_loads_and_clears_dataset() {
    let mut audio = Audio::silent("test");
    assert!(audio.hrtf_info().contains("合成"));
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/audio/hrtf");
    assert!(audio.load_hrtf_dataset(&dir));
    let info = audio.hrtf_info();
    assert!(
        info.contains("demo-hrtf") && info.contains("taps"),
        "{info}"
    );
    assert!(!audio.load_hrtf_dataset(Path::new("__missing_hrtf_dir__")));
    assert!(audio.hrtf_info().contains("demo-hrtf"));
    audio.clear_hrtf_dataset();
    assert!(audio.hrtf_info().contains("合成"));
}
