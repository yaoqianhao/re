//! B7a L4：场景 `volumetric_fog` 段的载入 / 往返 / 零迁移契约。

use r3e_core::{Scene, VolumetricFogSettings};

#[test]
fn missing_volumetric_fog_keeps_none() {
    let scene = Scene::from_json_str(r#"{"name":"legacy"}"#).unwrap();
    assert!(scene.volumetric_fog.is_none());
    // 旧场景保存后不该凭空长出这一段
    let saved = scene.to_json_pretty().unwrap();
    assert!(!saved.contains("volumetric_fog"), "{saved}");
}

#[test]
fn neutral_volumetric_fog_is_filtered_out() {
    let src = r#"{
        "volumetric_fog": { "density": 0.0 }
    }"#;
    let scene = Scene::from_json_str(src).unwrap();
    assert!(scene.volumetric_fog.is_none());
    assert!(!scene.to_json_string().unwrap().contains("volumetric_fog"));
}

#[test]
fn volumetric_fog_settings_roundtrip() {
    let src = r#"{
        "volumetric_fog": {
            "density": 0.42,
            "scatter_color": [0.3, 0.6, 0.9],
            "noise_scale": 0.5,
            "time_scale": 0.1,
            "absorption": 1.4,
            "height_top": 4.0,
            "height_falloff": 1.5,
            "max_distance": 24.0,
            "steps": 28
        }
    }"#;
    let scene = Scene::from_json_str(src).unwrap();
    let v = scene.volumetric_fog.unwrap();
    assert_eq!(v.density, 0.42);
    assert_eq!(v.scatter_color, [0.3, 0.6, 0.9]);
    assert_eq!(v.steps, 28);

    let saved = scene.to_json_string().unwrap();
    let restored = Scene::from_json_str(&saved).unwrap();
    assert_eq!(restored.volumetric_fog, Some(v));
}

#[test]
fn volumetric_fog_sanitizes_on_load() {
    let src = r#"{
        "volumetric_fog": {
            "density": 99.0,
            "steps": 999,
            "noise_scale": -3.0
        }
    }"#;
    let scene = Scene::from_json_str(src).unwrap();
    let v = scene.volumetric_fog.unwrap();
    assert_eq!(v.density, 8.0);
    assert_eq!(v.steps, r3e_core::MAX_VOLFOG_STEPS);
    assert_eq!(v.noise_scale, 0.01);
    // 缺省字段仍取默认
    assert_eq!(
        v.scatter_color,
        VolumetricFogSettings::default().scatter_color
    );
}

#[test]
fn b13_fluid_only_scene_is_not_filtered_out() {
    let src = r#"{
        "volumetric_fog": {
            "density": 0.0,
            "fluid": { "enabled": true, "source_mode": "programmatic" }
        }
    }"#;
    let scene = Scene::from_json_str(src).unwrap();
    let v = scene.volumetric_fog.unwrap();
    assert!(v.fluid.enabled, "仅开 fluid 的段不应被过滤");
    assert!(!v.is_neutral());
}
