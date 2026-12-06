//! B6 L3 雾体积在场景层的链路：文件 → 场景 → JSON 保存 → 重新加载。
//!
//! 1. 不写 `fog_volumes` / density=0 时场景保持空表——老场景零迁移；
//! 2. 非法数值载入时收敛；
//! 3. 写进去的体积参数原样保存回 JSON，再载入逐字段一致。

use r3e_core::{fog_volume_factor, FogVolume, FogVolumeShape, Scene};

fn scene_json_with_volumes(volumes: &str) -> String {
    format!(
        r#"{{
  "camera": {{ "position": [0.0, 1.0, 5.0], "target": [0.0, 0.0, 0.0] }},
  "objects": [{{ "name": "ball", "mesh": "cube" }}],
  "fog_volumes": {volumes}
}}"#
    )
}

#[test]
fn missing_volumes_keeps_empty() {
    let scene = Scene::new();
    assert!(scene.fog_volumes.is_empty());
    assert!(
        scene.to_scene_file().fog_volumes.is_empty(),
        "不该凭空写出 fog_volumes 段"
    );
}

#[test]
fn neutral_volumes_are_filtered_out() {
    let scene = Scene::from_json_str(&scene_json_with_volumes(
        r#"[{"shape":"none","density":0.8},{"shape":"box","density":0.0}]"#,
    ))
    .expect("载入");
    assert!(scene.fog_volumes.is_empty(), "关闭态体积应被归一掉");
    assert!(scene.to_scene_file().fog_volumes.is_empty());
}

#[test]
fn scene_load_sanitizes_volumes() {
    let scene = Scene::from_json_str(&scene_json_with_volumes(
        r#"[{"shape":"box","center":[0,-1,2],"extents":[2,0,3],"feather":5,"density":7,"color":[0.5,-0.2,0.3]}]"#,
    ))
    .expect("载入");
    let v = scene.fog_volumes[0];
    assert_eq!(v.shape, FogVolumeShape::Box);
    assert!(v.center.iter().all(|x| x.is_finite()));
    assert!(v.extents.iter().all(|x| *x >= 1.0e-3), "{:?}", v.extents);
    assert!(v.color.iter().all(|x| x.is_finite() && *x >= 0.0));
    assert_eq!(v.feather, 1.0);
    assert_eq!(v.density, 1.0);
}

#[test]
fn volume_settings_roundtrip() {
    for shape in [FogVolumeShape::Box, FogVolumeShape::Sphere] {
        let volume = FogVolume {
            shape,
            center: [1.0, 2.0, 3.0],
            extents: [4.0, 1.5, 0.8],
            feather: 0.3,
            density: 0.65,
            color: [0.4, 0.55, 0.7],
        };
        let mut scene = Scene::new();
        scene.fog_volumes = vec![volume];
        let text = serde_json::to_string(&scene.to_scene_file()).expect("序列化");
        let loaded = Scene::from_json_str(&text).expect("重新载入");
        assert_eq!(loaded.fog_volumes, vec![volume], "{shape:?} 往返逐字段一致");
        let center_factor = fog_volume_factor(&volume, [1.0, 2.0, 3.0]);
        assert!((center_factor - 0.65).abs() < 1e-5);
    }
}
