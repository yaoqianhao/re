//! L3 场景雾在场景层的链路：文件 → 场景 → JSON 保存 → 重新加载。
//!
//! 关心三件事（与 postfx_scene.rs 同构）：
//! 1. 不写 `fog` 段 / mode=none 时场景保持 `None`——老场景不能被雾悄悄改掉；
//! 2. 场景文件里的非法数值在载入那一刻被 `sanitized()` 收敛；
//! 3. 写进去的雾参数能原样保存回 JSON，再载入逐字段一致。

use r3e_core::{Scene, SceneFogMode, SceneFogSettings};

fn scene_json_with_fog(fog: &str) -> String {
    format!(
        r#"{{
  "camera": {{ "position": [0.0, 1.0, 5.0], "target": [0.0, 0.0, 0.0] }},
  "objects": [{{ "name": "ball", "mesh": "cube" }}],
  "fog": {fog}
}}"#
    )
}

/// 没写 fog 段时场景保持 None，渲染层整段跳过。
#[test]
fn missing_fog_keeps_none() {
    let mut scene = Scene::new();
    scene
        .spawn(r3e_core::ObjectDesc {
            name: "ball".into(),
            mesh: Some("cube".into()),
            ..Default::default()
        })
        .expect("spawn");
    assert!(scene.fog.is_none());
    assert!(
        scene.to_scene_file().fog.is_none(),
        "不该凭空写出 fog 段"
    );
}

/// mode=none 归一回 None：与不写段等价，不写回 JSON。
#[test]
fn explicit_none_mode_normalizes_to_none() {
    let scene = Scene::from_json_str(&scene_json_with_fog(
        r#"{ "mode": "none", "color": [0.9, 0.9, 0.9] }"#,
    ))
    .expect("载入场景");
    assert!(scene.fog.is_none(), "mode=none 应归一为 None");
    assert!(scene.to_scene_file().fog.is_none());
}

/// 只写 mode 时其余字段回落到缺省值，不是整段归零。
#[test]
fn partial_fog_uses_field_defaults() {
    let scene =
        Scene::from_json_str(&scene_json_with_fog(r#"{ "mode": "linear" }"#)).expect("载入场景");
    let fog = scene.fog.expect("写了 fog 段就该是 Some");
    let d = SceneFogSettings::default();
    assert_eq!(fog.mode, SceneFogMode::Linear);
    assert_eq!(fog.color, d.color);
    assert_eq!(fog.near, d.near);
    assert_eq!(fog.far, d.far);
}

/// 非法值在载入时收敛：NaN 回缺省、far<=near 拉大、密度/羽化夹到合法区间。
#[test]
fn scene_load_sanitizes_fog() {
    let scene = Scene::from_json_str(&scene_json_with_fog(
        r#"{ "mode": "exp2", "color": [0.5, -1.0, 0.3], "near": 10.0, "far": 2.0,
             "density": 100.0, "falloff": -5.0 }"#,
    ))
    .expect("载入场景");
    let fog = scene.fog.expect("Some");
    assert_eq!(fog.mode, SceneFogMode::Exp2);
    assert!(fog.color.iter().all(|v| v.is_finite() && *v >= 0.0));
    assert!(fog.far > fog.near, "far 应被拉到 near 之上");
    assert!(fog.density <= 4.0);
    assert!(fog.falloff >= 0.01);
}

/// 各模式完整参数往返：存 JSON → 重新载入逐字段一致。
#[test]
fn fog_settings_roundtrip() {
    for mode in [
        SceneFogMode::Linear,
        SceneFogMode::Exp,
        SceneFogMode::Exp2,
        SceneFogMode::Height,
    ] {
        let fog = SceneFogSettings {
            mode,
            color: [0.25, 0.45, 0.65],
            extinction_color: [0.05, 0.05, 0.1],
            near: 4.0,
            far: 45.0,
            density: 0.08,
            height: 1.5,
            falloff: 3.0,
        };
        let mut scene = Scene::new();
        scene.fog = Some(fog);
        let text = serde_json::to_string(&scene.to_scene_file()).expect("序列化");
        let loaded = Scene::from_json_str(&text).expect("重新载入");
        assert_eq!(loaded.fog, Some(fog), "{mode:?} 往返应逐字段一致");
    }
}
