//! P0.5a：core 层的碰撞门类 / 频道 / 基础属性序列化与旧场景兼容。

use r3e_core::{
    ChannelMask, ChannelRegistry, CharacterAttributes, CharacterSpec, CollisionClass, ObjectDesc,
    PhysicsDesc, Scene,
};

#[test]
fn collision_class_derives_from_body_unless_explicit() {
    let mut p = PhysicsDesc::default();
    assert_eq!(p.collision_class(), CollisionClass::Solid);
    p.body = "static".into();
    assert_eq!(p.collision_class(), CollisionClass::Solid);
    p.body = "kinematic".into();
    assert_eq!(p.collision_class(), CollisionClass::Channel);
    p.collision = Some(CollisionClass::Sensor);
    assert_eq!(p.collision_class(), CollisionClass::Sensor);
    for (s, want) in [
        ("none", CollisionClass::None),
        ("solid", CollisionClass::Solid),
        ("channel", CollisionClass::Channel),
        ("sensor", CollisionClass::Sensor),
    ] {
        assert_eq!(CollisionClass::parse(s), Some(want));
        assert_eq!(want.as_str(), s);
    }
}

#[test]
fn new_fields_are_omitted_for_old_shape_scenes() {
    let mut scene = Scene::new();
    // 不声明新字段：channels 缺省、character 为 None、physics.collision 为 None。
    scene
        .spawn(ObjectDesc {
            name: "plain".into(),
            physics: Some(PhysicsDesc {
                body: "static".into(),
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    let json = scene.to_json_string().unwrap();
    assert!(!json.contains("\"channels\""), "缺省频道不该落盘: {json}");
    assert!(!json.contains("\"collision\""), "缺省门类不该落盘: {json}");
    assert!(!json.contains("\"character\""), "无角色不该落盘: {json}");
    assert!(
        !json.contains("base_attributes"),
        "缺省基础属性不该落盘: {json}"
    );
    let node = scene.iter().next().unwrap();
    assert_eq!(node.channels, vec!["default".to_string()]);
    assert!(node.character.is_none());
}

#[test]
fn channels_collision_character_roundtrip() {
    let src = r#"{
      "name": "ch",
      "objects": [
        {
          "name": "red_sensor",
          "channels": [" red ", "red", "", "blue"],
          "physics": { "body": "static", "collision": "sensor" }
        },
        {
          "name": "star",
          "channels": ["*"],
          "physics": { "body": "kinematic" }
        },
        {
          "name": "hero",
          "character": {
            "radius": 0.35,
            "base_attributes": { "mass": 2.5, "strength": 3.0, "extra": { "agility": 1.2 } }
          }
        }
      ]
    }"#;
    let scene = Scene::from_json_str(src).expect("解析场景");
    let red = scene.find("red_sensor").unwrap();
    assert_eq!(red.channels, vec!["red".to_string(), "blue".to_string()]);
    assert_eq!(
        red.physics.as_ref().unwrap().collision,
        Some(CollisionClass::Sensor)
    );
    let star = scene.find("star").unwrap();
    assert_eq!(star.channels, vec!["*".to_string()]);
    assert_eq!(
        star.physics.as_ref().unwrap().collision_class(),
        CollisionClass::Channel,
        "kinematic 缺省推导为 Channel"
    );
    let hero = scene.find("hero").unwrap();
    let spec = hero.character.as_ref().expect("角色配置");
    assert_eq!(spec.radius, 0.35);
    assert_eq!(spec.base_attributes.mass, 2.5);
    assert_eq!(spec.base_attributes.strength, 3.0);
    assert_eq!(spec.base_attributes.extra.get("agility"), Some(&1.2));

    // 保存后回读，字段与含义都保留；缺省值仍不写出。
    let saved = scene.to_json_string().unwrap();
    assert!(
        saved.contains("\"collision\": \"sensor\"") || saved.contains("\"collision\":\"sensor\"")
    );
    assert!(saved.contains("base_attributes"));
    let reloaded = Scene::from_json_str(&saved).expect("回读场景");
    assert_eq!(
        reloaded.find("red_sensor").unwrap().channels,
        vec!["red".to_string(), "blue".to_string()]
    );
    assert_eq!(
        reloaded
            .find("hero")
            .unwrap()
            .character
            .as_ref()
            .unwrap()
            .base_attributes,
        spec.base_attributes
    );
    assert_eq!(
        reloaded.find("star").unwrap().channels,
        vec!["*".to_string()]
    );
}

#[test]
fn empty_channels_fall_back_to_default() {
    let scene = Scene::from_json_str(
        r#"{"name":"e","objects":[{"name":"a","channels":[]},{"name":"b","channels":[" "]}]}"#,
    )
    .unwrap();
    for name in ["a", "b"] {
        assert_eq!(
            scene.find(name).unwrap().channels,
            vec!["default".to_string()]
        );
    }
}

#[test]
fn character_base_attributes_default_and_validation() {
    let mut scene = Scene::new();
    scene
        .spawn(ObjectDesc {
            name: "c".into(),
            character: Some(CharacterSpec {
                radius: 0.3,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    let json = scene.to_json_string().unwrap();
    assert!(
        !json.contains("base_attributes"),
        "缺省 1/1 基础属性不该序列化: {json}"
    );
    let spec = scene.find("c").unwrap().character.clone().unwrap();
    assert_eq!(spec.base_attributes, CharacterAttributes::default());
    assert!(spec.validate().is_ok());

    let mut bad = spec.clone();
    bad.base_attributes.mass = 0.0;
    assert!(bad.validate().is_err());
    bad.base_attributes.mass = f32::NAN;
    assert!(bad.validate().is_err());
    bad.base_attributes.mass = 1.0;
    bad.base_attributes.strength = -1.0;
    assert!(bad.validate().is_err());
    bad.base_attributes.strength = 1.0;
    bad.base_attributes.extra.insert("x".into(), f32::INFINITY);
    assert!(bad.validate().is_err());

    let mut custom = spec;
    custom.base_attributes.mass = 4.0;
    let mut scene2 = Scene::new();
    scene2
        .spawn(ObjectDesc {
            name: "c2".into(),
            character: Some(custom.clone()),
            ..Default::default()
        })
        .unwrap();
    let json2 = scene2.to_json_string().unwrap();
    assert!(json2.contains("base_attributes"));
    let reloaded = Scene::from_json_str(&json2).unwrap();
    assert_eq!(
        reloaded
            .find("c2")
            .unwrap()
            .character
            .as_ref()
            .unwrap()
            .base_attributes,
        custom.base_attributes
    );
}

#[test]
fn star_and_registry_mask_semantics() {
    let reg = ChannelRegistry::from_names(["red", "blue"]).unwrap();
    let all = ChannelMask::from_names(&["*".to_string()], &reg).unwrap();
    assert_eq!(all, ChannelMask::ALL);
    let red = reg.mask_of("red");
    let blue = reg.mask_of("blue");
    assert!(!red.contains_any(blue));
    assert!(red.contains_any(reg.mask_of("red")));
    assert!(red.contains_any(ChannelMask::ALL));
}

#[test]
fn light_channels_default_omitted_and_roundtrip() {
    let mut scene = Scene::new();
    assert_eq!(scene.light.channels, vec!["default".to_string()]);
    let plain = scene.to_json_string().unwrap();
    assert!(
        !plain.contains("\"channels\""),
        "缺省灯光频道不该落盘: {plain}"
    );

    scene.light.channels = vec![" red ".to_string(), "red".to_string()];
    scene.lights.push(r3e_core::LocalLight::point(
        "lamp",
        [1.0, 2.0, 3.0],
        [1.0, 1.0, 1.0],
        2.0,
    ));
    scene.lights[0].channels = vec!["*".to_string()];
    let json = scene.to_json_string().unwrap();
    assert!(json.contains("\"red\""), "方向光频道应落盘: {json}");
    assert!(json.contains("\"*\""), "局部光星号频道应落盘: {json}");
    let reloaded = Scene::from_json_str(&json).unwrap();
    assert_eq!(reloaded.light.channels, vec!["red".to_string()]);
    assert_eq!(reloaded.lights[0].channels, vec!["*".to_string()]);
    let reg = reloaded.channel_registry();
    assert!(reg.contains("red"));
    assert!(reg.contains("default"));
}

#[test]
fn old_light_json_without_channels_uses_default_and_sanitizes_empty() {
    let src = r#"{
      "name": "old_lights",
      "light": { "intensity": 1.0 },
      "lights": [
        { "key": "a" },
        { "key": "b", "channels": ["", "  "] }
      ]
    }"#;
    let scene = Scene::from_json_str(src).expect("解析旧灯光场景");
    assert_eq!(scene.light.channels, vec!["default".to_string()]);
    assert_eq!(scene.lights[0].channels, vec!["default".to_string()]);
    assert_eq!(scene.lights[1].channels, vec!["default".to_string()]);
    let mut sanitized = r3e_core::LocalLight::point("c", [0.0; 3], [1.0; 3], 1.0);
    sanitized.channels.clear();
    assert_eq!(
        sanitized.sanitized().channels,
        vec!["default".to_string()],
        "空频道收敛回缺省"
    );
}
