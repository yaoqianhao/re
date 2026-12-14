//! D-1b 判据 2 + 判据 10：`PhysicsDesc::joint` 的序列化与零迁移。
//!
//! * 带 `joint` 的描述序列化含 `connectTo` / `kind`，反序列化回来逐字段相等；
//! * **不带** `joint` 的描述序列化结果与没有该字段前的旧结构逐字节一致
//!   （`skip_serializing_if` 保证，旧场景 byte 不变）；
//! * 未知 `kind` 不在反序列化期拒绝——装配期按 skipped 处理，坏值不让资产失败。

use r3e_core::{JointDesc, PhysicsDesc};

#[test]
fn physics_desc_joint_serialization_roundtrip() {
    let desc = PhysicsDesc {
        joint: Some(JointDesc {
            connect_to: "door_frame".into(),
            kind: "revolute".into(),
            limit_min: Some(-1.5),
            limit_max: Some(1.5),
            enable_collision: false,
        }),
        ..Default::default()
    };
    let json = serde_json::to_string(&desc).expect("序列化失败");
    assert!(
        json.contains("connectTo"),
        "对端字段名必须是 connectTo：{json}"
    );
    assert!(json.contains("revolute"), "类型必须进 JSON：{json}");
    assert!(
        !json.contains("enableCollision"),
        "缺省 false 不序列化：{json}"
    );

    let back: PhysicsDesc = serde_json::from_str(&json).expect("反序列化失败");
    let joint = back.joint.expect("joint 必须回来");
    assert_eq!(joint.connect_to, "door_frame");
    assert_eq!(joint.kind, "revolute");
    assert_eq!(joint.limit_min, Some(-1.5));
    assert_eq!(joint.limit_max, Some(1.5));
    assert!(!joint.enable_collision);
}

#[test]
fn old_scenes_serialize_without_joint_field() {
    // 没有 joint 时不能出现该键：旧场景 byte 不变（零迁移的核心保证）。
    let desc = PhysicsDesc::default();
    let json = serde_json::to_string(&desc).expect("序列化失败");
    assert!(!json.contains("joint"), "缺省描述不得出现 joint 键：{json}");
    assert!(!json.contains("connectTo"), "更不能出现 connectTo：{json}");

    // 显式 enable_collision = true 才序列化。
    let desc = PhysicsDesc {
        joint: Some(JointDesc {
            connect_to: "a".into(),
            kind: "fixed".into(),
            limit_min: None,
            limit_max: None,
            enable_collision: true,
        }),
        ..Default::default()
    };
    let json = serde_json::to_string(&desc).expect("序列化失败");
    assert!(
        json.contains("enableCollision"),
        "显式 true 必须写出来：{json}"
    );
}

#[test]
fn joint_kind_validation_matches_the_four_types() {
    let mut joint = JointDesc {
        connect_to: "x".into(),
        kind: "revolute".into(),
        limit_min: None,
        limit_max: None,
        enable_collision: false,
    };
    assert!(joint.is_known_kind());
    for kind in ["fixed", "prismatic", "spherical"] {
        joint.kind = kind.into();
        assert!(joint.is_known_kind(), "{kind} 应当合法");
    }
    joint.kind = "helical".into();
    assert!(!joint.is_known_kind(), "未知类型要能被装配识别并跳过");
}
