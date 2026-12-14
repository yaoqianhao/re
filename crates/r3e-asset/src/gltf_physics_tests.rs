//! `KHR_physics_rigid_bodies` 解析的契约测试：质量三态、碰撞体尺寸、过滤对称性。
//!
//! 从 `gltf_physics.rs` 的 `mod tests` 拆出（该文件已到 800 行阈值）：语义不变，
//! 只把测试挪到单独文件，让正文继续有增行余地。

use super::*;

fn sample() -> Value {
    serde_json::json!({
        "nodes": [
            { "name": "ground", "extensions": { "KHR_physics_rigid_bodies": {
                "collider": { "geometry": { "shape": 0 }, "physicsMaterial": 0, "collisionFilter": 0 }
            } } },
            { "name": "ball", "extensions": { "KHR_physics_rigid_bodies": {
                "motion": { "mass": 0.5, "linearVelocity": [0, 1, 0] },
                "collider": { "geometry": { "shape": 1 } }
            } } },
            { "name": "hinge", "extensions": { "KHR_physics_rigid_bodies": {
                "motion": { "isKinematic": true },
                "joint": { "connectedNode": 1, "joint": 0, "enableCollision": true }
            } } }
        ],
        "shapes": [
            { "type": "plane", "plane": {} },
            { "type": "sphere", "sphere": { "radius": 0.5 } }
        ],
        "extensions": { "KHR_physics_rigid_bodies": {
            "physicsMaterials": [{ "staticFriction": 0.9, "restitution": 0.1 }],
            "collisionFilters": [{ "collisionSystems": ["default"], "notCollideWithSystems": ["ghost"] }],
            "physicsJoints": [{ "limits": [{ "angularAxes": [0], "min": -1, "max": 1 }] }]
        } }
    })
}

#[test]
fn parses_bodies_and_materials() {
    let scene = parse(&sample());
    assert_eq!(scene.bodies.len(), 3);
    assert_eq!(scene.collider_count(), 2);
    assert_eq!(scene.joint_count(), 1);
    assert_eq!(scene.materials[0].static_friction, 0.9);
    assert!(scene.bodies[1].is_dynamic());
    assert!(scene.bodies[2].is_kinematic());
    assert!(scene.bodies[2].joint.unwrap().enable_collision);
}

#[test]
fn missing_motion_is_static() {
    let scene = parse(&sample());
    assert!(!scene.bodies[0].is_dynamic());
    assert!(!scene.bodies[0].is_kinematic());
}

#[test]
fn omitted_mass_is_engine_computed_not_infinite() {
    // 规范正文：省略 mass / 惯量 → 引擎按碰撞几何体积算。压成 0 就等于把
    // 每个「没写质量」的刚体变成不可推动的无限质量体（本次订正前的行为）。
    let doc = serde_json::json!({
        "nodes": [{ "extensions": { "KHR_physics_rigid_bodies": { "motion": {} } } }]
    });
    let motion = parse(&doc).bodies[0].motion.unwrap();
    assert_eq!(motion.mass, None, "省略必须留 None，不能填缺省值");
    assert!(!motion.infinite_mass());
    assert_eq!(motion.declared_mass(), None);
    // schema 显式给的三条缺省
    assert!(!motion.is_kinematic);
    assert_eq!(motion.gravity_factor, 1.0);
    assert_eq!(motion.linear_velocity, [0.0; 3]);
}

#[test]
fn explicit_zero_mass_means_infinite() {
    let doc = serde_json::json!({
        "nodes": [{ "extensions": { "KHR_physics_rigid_bodies": {
            "motion": { "mass": 0 }
        } } }]
    });
    let motion = parse(&doc).bodies[0].motion.unwrap();
    assert_eq!(motion.mass, Some(0.0), "显式 0 要保住，不能被当成省略");
    assert!(motion.infinite_mass());
    assert_eq!(motion.declared_mass(), None);
}

#[test]
fn declared_mass_and_kinematic_are_distinguished() {
    let doc = serde_json::json!({
        "nodes": [
            { "extensions": { "KHR_physics_rigid_bodies": {
                "motion": { "mass": 2.5, "gravityFactor": 0 }
            } } },
            { "extensions": { "KHR_physics_rigid_bodies": {
                "motion": { "isKinematic": true, "mass": 2.5 }
            } } }
        ]
    });
    let scene = parse(&doc);
    let solid = scene.bodies[0].motion.unwrap();
    assert_eq!(solid.declared_mass(), Some(2.5));
    assert!(!solid.infinite_mass());
    assert_eq!(solid.gravity_factor, 0.0, "显式 0 倍重力要保住");
    // 运动学：质量写了也按无限算（正文「infinite mass」），但数值仍保留
    let kin = scene.bodies[1].motion.unwrap();
    assert!(kin.infinite_mass());
    assert_eq!(kin.declared_mass(), Some(2.5));
    assert!(scene.bodies[1].is_kinematic());
    assert!(!scene.bodies[1].is_dynamic());
}

#[test]
fn zero_inertia_component_is_kept_for_infinite_axis() {
    let doc = serde_json::json!({
        "nodes": [{ "extensions": { "KHR_physics_rigid_bodies": {
            "motion": { "inertiaDiagonal": [1, 0, 2] }
        } } }]
    });
    let motion = parse(&doc).bodies[0].motion.unwrap();
    assert_eq!(motion.inertia_diagonal, Some([1.0, 0.0, 2.0]));
}

#[test]
fn joint_limits_default_to_infinite_stiffness_and_bounds() {
    let scene = parse(&sample());
    let limit = &scene.joints[0].limits[0];
    assert_eq!(limit.angular_axes, vec![0]);
    assert!(limit.linear_axes.is_empty());
    assert_eq!(limit.stiffness, f32::INFINITY);
    assert_eq!(limit.min, -1.0);
}

#[test]
fn out_of_range_material_is_dropped_with_warning() {
    let mut doc = sample();
    doc["nodes"][0]["extensions"]["KHR_physics_rigid_bodies"]["collider"]["physicsMaterial"] =
        serde_json::json!(7);
    let scene = parse(&doc);
    assert!(scene.bodies[0]
        .collider
        .as_ref()
        .unwrap()
        .material
        .is_none());
    assert!(scene.warnings.iter().any(|w| w.contains("physicsMaterial")));
}

#[test]
fn collision_filter_is_symmetric() {
    let a = CollisionFilter {
        systems: vec!["player".into()],
        ..Default::default()
    };
    let b = CollisionFilter {
        systems: vec!["ghost".into()],
        not_collide_with: vec!["player".into()],
        ..Default::default()
    };
    assert!(!a.collides_with(&b));
    assert!(!b.collides_with(&a));
    let c = CollisionFilter {
        systems: vec!["prop".into()],
        collide_with: vec!["player".into()],
        ..Default::default()
    };
    assert!(a.collides_with(&c));
    let d = CollisionFilter {
        systems: vec!["prop".into()],
        collide_with: vec!["enemy".into()],
        ..Default::default()
    };
    assert!(!a.collides_with(&d), "opt-in 不含 player 时不碰");
}

#[test]
fn collider_size_respects_scale_and_zero_scale() {
    let shapes = crate::gltf_shapes::parse(&serde_json::json!({
        "shapes": [{ "type": "box", "box": { "size": [2, 2, 2] } }]
    }));
    let g = ColliderGeometry::Shape { shape: 0 };
    let s = collider_size(&g, &shapes, [-2.0, 1.0, 0.5]).unwrap();
    assert_eq!(s.half_extents, [2.0, 1.0, 0.5]);
    assert_eq!(collider_size(&g, &shapes, [0.0, 0.0, 0.0]), None);
    assert_eq!(
        collider_size(
            &ColliderGeometry::Mesh {
                mesh: 0,
                convex_hull: true
            },
            &shapes,
            [1.0; 3]
        ),
        None
    );
}

#[test]
fn combine_rules_behave() {
    assert!((CombineRule::Average.combine(0.2, 0.4) - 0.3).abs() < 1e-7);
    assert_eq!(CombineRule::Minimum.combine(0.2, 0.4), 0.2);
    assert_eq!(CombineRule::Maximum.combine(0.2, 0.4), 0.4);
    assert!((CombineRule::Multiply.combine(0.2, 0.4) - 0.08).abs() < 1e-6);
}

// ---- D-1b 判据 1：limits[] → 四类关节映射（D1B_PLAN §2.2）----

fn joint_with(limits: serde_json::Value) -> PhysicsJoint {
    let doc = serde_json::json!({
        "nodes": [],
        "extensions": { "KHR_physics_rigid_bodies": { "physicsJoints": [limits] } }
    });
    parse(&doc).joints[0].clone()
}

#[test]
fn joint_kind_mapping_covers_four_types() {
    // 六轴全锁 → fixed
    let all_locked = joint_with(serde_json::json!({ "limits": [
        { "linearAxes": [0, 1, 2], "min": 0, "max": 0 },
        { "angularAxes": [0, 1, 2], "min": 0, "max": 0 }
    ] }));
    let (kind, limit) = joint_kind_of(&all_locked);
    assert_eq!(kind, "fixed");
    assert_eq!(limit, None);

    // 单角轴解锁带限位 → revolute（其余轴锁）
    let hinge = joint_with(serde_json::json!({ "limits": [
        { "linearAxes": [0, 1, 2], "min": 0, "max": 0 },
        { "angularAxes": [0], "min": -1, "max": 1 },
        { "angularAxes": [1, 2], "min": 0, "max": 0 }
    ] }));
    let (kind, limit) = joint_kind_of(&hinge);
    assert_eq!(kind, "revolute");
    assert_eq!(limit, Some((-1.0, 1.0)));

    // 单线性轴解锁 → prismatic
    let slider = joint_with(serde_json::json!({ "limits": [
        { "linearAxes": [1], "min": 0, "max": 2 },
        { "linearAxes": [0, 2], "min": 0, "max": 0 },
        { "angularAxes": [0, 1, 2], "min": 0, "max": 0 }
    ] }));
    let (kind, limit) = joint_kind_of(&slider);
    assert_eq!(kind, "prismatic");
    assert_eq!(limit, Some((0.0, 2.0)));

    // ≥2 角轴解锁 → spherical（limits 忽略）
    let ball = joint_with(serde_json::json!({ "limits": [
        { "linearAxes": [0, 1, 2], "min": 0, "max": 0 },
        { "angularAxes": [0, 1], "min": -1, "max": 1 }
    ] }));
    let (kind, limit) = joint_kind_of(&ball);
    assert_eq!(kind, "spherical");
    assert_eq!(limit, None);

    // 无 limits（自由关节）→ spherical
    let free = joint_with(serde_json::json!({}));
    let (kind, limit) = joint_kind_of(&free);
    assert_eq!(kind, "spherical");
    assert_eq!(limit, None);
}
