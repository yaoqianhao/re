use super::*;

#[test]
fn g4_p2_capture_source_serde_and_dimensions() {
    // 老格式（无 kind）必须落到 File 变体。
    let legacy = r#"{"source":{"equirect":"sky.hdr","face_size":64,"mip_levels":4}}"#;
    let p: SceneProbe = serde_json::from_str(legacy).unwrap();
    assert!(!p.source.is_capture(), "老格式应解析为 File");
    assert_eq!(p.source.dimensions(), (64, 4));

    // 新格式（kind=capture）落到 Capture 变体。
    let capture =
        r#"{"source":{"kind":"capture","face_size":32,"refresh_every":10,"mip_levels":3}}"#;
    let p: SceneProbe = serde_json::from_str(capture).unwrap();
    assert!(p.source.is_capture(), "capture 格式应解析为 Capture");
    assert_eq!(p.source.dimensions(), (32, 3));

    // 回合往返。
    let json = serde_json::to_string(&p).unwrap();
    let back: SceneProbe = serde_json::from_str(&json).unwrap();
    assert_eq!(back.source, p.source);
}

#[test]
fn g4_p2_black_probe_has_valid_mip_chain() {
    let black = PrefilteredEnv::black(32, 4);
    assert_eq!(black.mip_levels(), 4);
    assert_eq!(black.base().face_size(), 32);
    assert_eq!(black.mip(3).face_size(), 4);
    for level in 0..4 {
        let face = black.mip(level).face(0);
        assert_eq!(face.pixels(), &vec![[0.0; 3]; face.width() * face.height()]);
    }
    // 收敛：非法尺寸/层数不 panic。
    let degenerate = PrefilteredEnv::black(0, 0);
    assert!(degenerate.mip_levels() >= 1);
}
