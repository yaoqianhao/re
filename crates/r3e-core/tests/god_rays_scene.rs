//! B8：场景 `god_rays` 段的载入 / 往返 / 零迁移契约。

use r3e_core::{GodRaysSettings, Scene};

#[test]
fn missing_god_rays_keeps_none() {
    let scene = Scene::from_json_str(r#"{"name":"legacy"}"#).unwrap();
    assert!(scene.god_rays.is_none());
    let saved = scene.to_json_pretty().unwrap();
    assert!(!saved.contains("god_rays"), "{saved}");
}

#[test]
fn neutral_god_rays_is_filtered_out() {
    let src = r#"{
        "god_rays": { "intensity": 0.0, "samples": 32 }
    }"#;
    let scene = Scene::from_json_str(src).unwrap();
    assert!(scene.god_rays.is_none());
    assert!(!scene.to_json_string().unwrap().contains("god_rays"));
}

#[test]
fn god_rays_settings_roundtrip() {
    let src = r#"{
        "god_rays": {
            "intensity": 0.6,
            "density": 0.95,
            "decay": 0.94,
            "weight": 0.28,
            "exposure": 0.45,
            "samples": 40,
            "threshold": 8.0,
            "sun_radius": 0.09,
            "tint": [1.0, 0.72, 0.35],
            "light_uv": [0.5, 0.1],
            "disk_strength": 1.0
        }
    }"#;
    let scene = Scene::from_json_str(src).unwrap();
    let g = scene.god_rays.unwrap();
    assert_eq!(g.intensity, 0.6);
    assert_eq!(g.samples, 40);
    assert_eq!(g.light_uv, Some([0.5, 0.1]));
    assert_eq!(g.tint, [1.0, 0.72, 0.35]);

    let saved = scene.to_json_string().unwrap();
    let restored = Scene::from_json_str(&saved).unwrap();
    assert_eq!(restored.god_rays, Some(g));
}

#[test]
fn god_rays_sanitizes_on_load() {
    let src = r#"{
        "god_rays": {
            "intensity": 99.0,
            "samples": 999,
            "decay": 2.0,
            "density": -3.0,
            "light_uv": [9.0, -4.0]
        }
    }"#;
    let scene = Scene::from_json_str(src).unwrap();
    let g = scene.god_rays.unwrap();
    assert_eq!(g.intensity, 8.0);
    assert_eq!(g.samples, r3e_core::MAX_GODRAYS_SAMPLES);
    assert_eq!(g.decay, 0.999);
    assert_eq!(g.density, 0.05);
    assert_eq!(g.light_uv, Some([3.0, -2.0]));
    // 缺省字段仍取默认
    assert_eq!(g.tint, GodRaysSettings::default().tint);
}
