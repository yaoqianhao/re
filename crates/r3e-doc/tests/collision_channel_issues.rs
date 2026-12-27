//! P0.5a：频道 / 碰撞门类校验与 StateHash 覆盖。

use r3e_core::{CharacterAttributes, CharacterSpec, CollisionClass, ObjectDesc, PhysicsDesc};
use r3e_doc::{Document, Severity};

fn doc_with_obj(build: impl FnOnce(&mut r3e_core::Scene)) -> Document {
    let mut doc = Document::default();
    doc.write(|s| build(s));
    doc
}

fn error_codes(doc: &Document) -> Vec<&'static str> {
    doc.validate()
        .into_iter()
        .filter(|i| i.severity == Severity::Error)
        .map(|i| i.code)
        .collect()
}

fn spawn_basic(scene: &mut r3e_core::Scene) {
    scene
        .spawn(ObjectDesc {
            name: "n".into(),
            ..Default::default()
        })
        .unwrap();
    scene.update_world_transforms();
}

#[test]
fn invalid_channel_name_is_reported() {
    let doc = doc_with_obj(|s| {
        let id = s
            .spawn(ObjectDesc {
                name: "bad".into(),
                channels: Some(vec!["has space".into()]),
                ..Default::default()
            })
            .unwrap();
        let _ = id;
        s.update_world_transforms();
    });
    let codes = error_codes(&doc);
    assert!(codes.contains(&"channels.invalid"), "实得 {codes:?}");
}

#[test]
fn node_channel_overflow_is_reported() {
    let doc = doc_with_obj(|s| {
        let many: Vec<String> = (0..65).map(|i| format!("ch{i}")).collect();
        s.spawn(ObjectDesc {
            name: "many".into(),
            channels: Some(many),
            ..Default::default()
        })
        .unwrap();
        s.update_world_transforms();
    });
    let codes = error_codes(&doc);
    assert!(codes.contains(&"channels.too_many"), "实得 {codes:?}");
}

#[test]
fn scene_channel_registry_overflow_is_reported() {
    let doc = doc_with_obj(|s| {
        for i in 0..64 {
            s.spawn(ObjectDesc {
                name: format!("n{i}"),
                channels: Some(vec![format!("c{i}")]),
                ..Default::default()
            })
            .unwrap();
        }
        s.update_world_transforms();
    });
    let codes = error_codes(&doc);
    assert!(
        codes.contains(&"channels.registry_overflow"),
        "实得 {codes:?}"
    );
    assert!(!codes.contains(&"channels.too_many"));
}

#[test]
fn solid_with_kinematic_body_is_reported() {
    let doc = doc_with_obj(|s| {
        s.spawn(ObjectDesc {
            name: "conflict".into(),
            physics: Some(PhysicsDesc {
                body: "kinematic".into(),
                collision: Some(CollisionClass::Solid),
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
        s.update_world_transforms();
    });
    let codes = error_codes(&doc);
    assert!(
        codes.contains(&"physics.collision.solid_kinematic"),
        "实得 {codes:?}"
    );
}

#[test]
fn valid_channels_and_classes_are_quiet() {
    let doc = doc_with_obj(|s| {
        s.spawn(ObjectDesc {
            name: "ok".into(),
            channels: Some(vec!["red".into(), "blue".into()]),
            physics: Some(PhysicsDesc {
                body: "kinematic".into(),
                collision: Some(CollisionClass::Channel),
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
        s.spawn(ObjectDesc {
            name: "star".into(),
            channels: Some(vec!["*".into()]),
            ..Default::default()
        })
        .unwrap();
        s.update_world_transforms();
    });
    let codes = error_codes(&doc);
    assert!(codes.is_empty(), "合法场景不该报错：{codes:?}");
}

#[test]
fn state_hash_covers_channels_collision_and_attributes() {
    let base = doc_with_obj(spawn_basic);
    let base_hash = base.state_hash();

    let with_channel = doc_with_obj(|s| {
        s.spawn(ObjectDesc {
            name: "n".into(),
            channels: Some(vec!["red".into()]),
            ..Default::default()
        })
        .unwrap();
        s.update_world_transforms();
    });
    assert_ne!(base_hash, with_channel.state_hash(), "频道应进 StateHash");

    let with_collision = doc_with_obj(|s| {
        s.spawn(ObjectDesc {
            name: "n".into(),
            physics: Some(PhysicsDesc {
                body: "static".into(),
                collision: Some(CollisionClass::Sensor),
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
        s.update_world_transforms();
    });
    assert_ne!(
        base_hash,
        with_collision.state_hash(),
        "碰撞门类应进 StateHash"
    );

    let with_attr = doc_with_obj(|s| {
        let spec = CharacterSpec {
            base_attributes: CharacterAttributes {
                mass: 3.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let id = s
            .spawn(ObjectDesc {
                name: "n".into(),
                character: Some(spec),
                ..Default::default()
            })
            .unwrap();
        let _ = id;
        s.update_world_transforms();
    });
    assert_ne!(base_hash, with_attr.state_hash(), "基础属性应进 StateHash");
}

#[test]
fn state_hash_covers_light_channels() {
    let base = r3e_doc::Document::default();
    let base_hash = base.state_hash();

    let with_dir = doc_with_obj(|s| s.light.channels = vec!["red".into()]);
    assert_ne!(base_hash, with_dir.state_hash(), "方向光频道应进 StateHash");

    let with_local = doc_with_obj(|s| {
        s.lights
            .push(r3e_core::LocalLight::point("l", [0.0; 3], [1.0; 3], 1.0));
    });
    let plain_local = with_local.state_hash();
    let tinted = doc_with_obj(|s| {
        let mut l = r3e_core::LocalLight::point("l", [0.0; 3], [1.0; 3], 1.0);
        l.channels = vec!["blue".into()];
        s.lights.push(l);
    });
    assert_ne!(plain_local, tinted.state_hash(), "局部光频道应进 StateHash");
}
