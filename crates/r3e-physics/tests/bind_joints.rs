//! D-1b 判据 3 / 6 / 10：`bind_scene` 的关节装配段。
//!
//! * 两端刚体都在场 + 后端支持 → 关节被建（`joints_created` 计数）；
//! * 对端没建上刚体 / 名字找不到 / 类型非法 → `joints_skipped` 计数，不报错；
//! * 旧场景（没有 `joint` 字段）报告 `joints_created == 0`，其余计数与 D-1b 前一致；
//! * 关节约束真实生效：fixed 关节的子体跟随父体（rapier 步进验证）。

use glam::Vec3;
use r3e_core::procedural::ProceduralProvider;
use r3e_core::{JointDesc, ObjectDesc, PhysicsDesc, Scene};
use r3e_physics::{Physics, PhysicsKind};

fn provider() -> ProceduralProvider {
    ProceduralProvider::new()
}

fn rapier() -> Physics {
    Physics::with_kind(PhysicsKind::Rapier, Vec3::new(0.0, -9.81, 0.0), -100.0)
        .expect("rapier 后端应可用")
}

fn dynamic_with_joint(joint: Option<JointDesc>) -> PhysicsDesc {
    PhysicsDesc {
        body: "dynamic".into(),
        mass: 1.0,
        restitution: None,
        friction: None,
        collider: Some("box".into()),
        half_extents: None,
        ccd: None,
        collision: None,
        joint,
    }
}

fn fixed_joint_to(peer: &str) -> Option<JointDesc> {
    Some(JointDesc {
        connect_to: peer.into(),
        kind: "fixed".into(),
        limit_min: None,
        limit_max: None,
        enable_collision: false,
    })
}

fn spawn_pair(scene: &mut Scene, child_joint: Option<JointDesc>) -> (u64, u64) {
    let parent = scene
        .spawn(ObjectDesc {
            name: "anchor".into(),
            mesh: Some("cube".into()),
            position: Some([0.0, 3.0, 0.0]),
            physics: Some(dynamic_with_joint(None)),
            ..Default::default()
        })
        .expect("spawn parent");
    let child = scene
        .spawn(ObjectDesc {
            name: "pendulum".into(),
            mesh: Some("cube".into()),
            position: Some([0.0, 2.0, 0.0]),
            physics: Some(dynamic_with_joint(child_joint)),
            ..Default::default()
        })
        .expect("spawn child");
    scene.update_world_transforms();
    (parent, child)
}

/// 运行时的「装配 → 写回」缩影（与 bind_scene.rs 的 `bind` 同款）。
fn bind(physics: &mut Physics, scene: &mut Scene) -> r3e_physics::BindReport {
    let report = physics.bind_scene(scene, &provider());
    for &(id, handle) in &report.bindings {
        if let Some(node) = scene.get_mut(id) {
            node.body = Some(handle);
        }
    }
    report
}

#[test]
fn bind_scene_creates_joints_after_bodies() {
    let mut physics = rapier();
    let mut scene = Scene::new();
    spawn_pair(&mut scene, fixed_joint_to("anchor"));

    let report = bind(&mut physics, &mut scene);
    assert_eq!(report.created, 2, "两个刚体都要建上");
    assert_eq!(report.joints_created, 1, "关节在刚体之后建");
    assert_eq!(report.joints_skipped, 0);
    assert_eq!(physics.joint_count(), 1);
    assert!(physics.capabilities().joints, "rapier 必须申报 joints");
}

#[test]
fn bind_scene_skips_joints_with_missing_peer() {
    let mut physics = rapier();
    let mut scene = Scene::new();
    // 对端名字不存在
    spawn_pair(&mut scene, fixed_joint_to("ghost"));
    let report = bind(&mut physics, &mut scene);
    assert_eq!(report.joints_created, 0);
    assert_eq!(report.joints_skipped, 1, "对端找不到 → skipped");
    assert_eq!(physics.joint_count(), 0);

    // 未知关节类型同样跳过
    let mut scene = Scene::new();
    spawn_pair(
        &mut scene,
        Some(JointDesc {
            connect_to: "anchor".into(),
            kind: "helical".into(),
            limit_min: None,
            limit_max: None,
            enable_collision: false,
        }),
    );
    let report = bind(&mut physics, &mut scene);
    assert_eq!(report.joints_created, 0);
    assert_eq!(report.joints_skipped, 1, "类型非法 → skipped");
}

#[test]
fn old_scenes_have_zero_joints_in_report() {
    let mut physics = rapier();
    let mut scene = Scene::new();
    // 与 D-1b 之前完全一样的场景声明（无 joint 字段）
    spawn_pair(&mut scene, None);
    let report = bind(&mut physics, &mut scene);
    assert_eq!(report.created, 2);
    assert_eq!(report.joints_created, 0, "没有声明就没有关节");
    assert_eq!(report.joints_skipped, 0);
    assert_eq!(physics.joint_count(), 0);
    // 摘要里也不出现关节段
    assert!(!report.summary().contains("关节"));
}

#[test]
fn rapier_fixed_joint_children_follow_parent() {
    let mut physics = rapier();
    let mut scene = Scene::new();
    let (parent, child) = spawn_pair(&mut scene, fixed_joint_to("anchor"));
    let report = bind(&mut physics, &mut scene);
    assert_eq!(report.joints_created, 1, "fixed 关节必须建上");

    // 给父体一个横向冲量，步进后子体应当跟着走（fixed = 六自由度全锁）。
    let parent_handle = r3e_physics::BodyHandle(scene.get(parent).unwrap().body.unwrap());
    physics.apply_impulse(parent_handle, Vec3::new(2.0, 0.0, 0.0));
    physics.step(1.0 / 60.0, &mut scene);

    let before = scene.get(parent).unwrap().transform.position;
    let child_before = scene.get(child).unwrap().transform.position;
    assert!(
        before.x > 0.005 && (before.x - child_before.x).abs() < 1e-4,
        "fixed 关节的子体必须与父体保持同位移（parent.x={:.4}, child.x={:.4}）",
        before.x,
        child_before.x
    );
}
