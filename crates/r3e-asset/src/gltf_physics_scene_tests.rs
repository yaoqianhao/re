//! [`super::scene_body`] 的契约测试：形状表、质量三态、动画让位、与丢弃原因。
//!
//! 全部是纯函数断言（不建刚体、不碰后端）：映射表一旦错了，运行时再怎么对账也只能
//! 看到「碰撞体尺寸不对」这种二手症状。样本里 **0 个** `KHR_physics_rigid_bodies`，
//! 所以这里是唯一能钉住口径的地方。

use super::*;
use crate::gltf_physics::{Collider, Motion, PhysicsMaterial, Trigger};

/// 十个形状：盒 / 球 / 圆柱 / 圆台 / 胶囊 / 不等胶囊 / 有限平面 / 无限平面 / 网格 / 凸包。
fn shapes() -> Vec<ShapeDef> {
    use ImplicitShape as S;
    let def = |name: &str, shape: S| ShapeDef {
        name: name.to_string(),
        shape,
    };
    vec![
        def(
            "box",
            S::Box {
                size: [2.0, 2.0, 2.0],
            },
        ),
        def("sphere", S::Sphere { radius: 0.5 }),
        def(
            "cyl",
            S::Cylinder {
                height: 2.0,
                radius_top: 0.5,
                radius_bottom: 0.5,
            },
        ),
        def(
            "taper",
            S::Cylinder {
                height: 2.0,
                radius_top: 0.2,
                radius_bottom: 0.6,
            },
        ),
        def(
            "cap",
            S::Capsule {
                height: 1.0,
                radius_top: 0.3,
                radius_bottom: 0.3,
            },
        ),
        def(
            "uneven-cap",
            S::Capsule {
                height: 1.0,
                radius_top: 0.2,
                radius_bottom: 0.4,
            },
        ),
        def(
            "plane",
            S::Plane {
                size_x: Some(4.0),
                size_z: Some(2.0),
                double_sided: false,
            },
        ),
        def(
            "inf-plane",
            S::Plane {
                size_x: None,
                size_z: None,
                double_sided: false,
            },
        ),
        def("mesh", S::Mesh { mesh: 0 }),
        def("hull", S::ConvexMesh { mesh: 0 }),
    ]
}

fn spec(geometry: ColliderGeometry) -> RigidBodySpec {
    RigidBodySpec {
        node: 0,
        collider: Some(Collider {
            geometry,
            material: None,
            filter: None,
        }),
        ..Default::default()
    }
}

fn shape(index: u32) -> ColliderGeometry {
    ColliderGeometry::Shape { shape: index }
}

/// 走一次映射，期望拿到刚体描述（拿不到就把丢弃原因打出来，省得只看 `None` 猜）。
fn body_of(
    spec: &RigidBodySpec,
    scene: &PhysicsScene,
    scale: [f32; 3],
    animated: bool,
) -> (PhysicsDesc, Vec<Note>) {
    match scene_body(spec, scene, &shapes(), scale, animated) {
        Mapping::Body { desc, notes } => (desc, notes),
        Mapping::Dropped(reason) => panic!("本应装配成功，却被丢弃：{}", reason.as_str()),
    }
}

/// 走一次映射，期望拿到**丢弃原因**（不该丢弃时把描述打出来）。
fn dropped_of(spec: &RigidBodySpec, scene: &PhysicsScene, scale: [f32; 3]) -> DropReason {
    match scene_body(spec, scene, &shapes(), scale, false) {
        Mapping::Dropped(reason) => reason,
        Mapping::Body { desc, .. } => panic!("本应丢弃，却装配成了 {desc:?}"),
    }
}

fn assert_half(actual: Option<[f32; 3]>, expected: [f32; 3]) {
    let actual = actual.expect("应有半尺寸");
    for axis in 0..3 {
        assert!(
            (actual[axis] - expected[axis]).abs() <= 1e-4,
            "第 {axis} 轴半尺寸 {} != {}",
            actual[axis],
            expected[axis]
        );
    }
}

#[test]
fn box_and_sphere_map_to_engine_shapes() {
    let scene = PhysicsScene::default();
    // 盒：半尺寸 = size/2 × 实例缩放。`from_node_with` 的显式分支不乘 scale，
    // 所以缩放必须在映射这一层乘好 —— 少乘一次碰撞体就差一个数量级。
    let (boxed, _) = body_of(&spec(shape(0)), &scene, [2.0, 2.0, 2.0], false);
    assert_eq!(boxed.body, "static", "没有 motion 就是静态");
    assert_eq!(boxed.collider.as_deref(), Some("box"));
    assert_half(boxed.half_extents, [2.0, 2.0, 2.0]);

    let (sphere, _) = body_of(&spec(shape(1)), &scene, [1.0, 1.0, 1.0], false);
    assert_eq!(sphere.collider.as_deref(), Some("sphere"));
    assert_half(sphere.half_extents, [0.5; 3]);
}

#[test]
fn cylinder_capsule_and_plane_map_with_notes() {
    let scene = PhysicsScene::default();
    let (cyl, notes) = body_of(&spec(shape(2)), &scene, [1.0; 3], false);
    assert_eq!(cyl.collider.as_deref(), Some("cylinder"));
    assert_half(cyl.half_extents, [0.5, 1.0, 0.5]);
    assert!(notes.is_empty(), "等半径圆柱不该有近似说明");

    let (cap, _) = body_of(&spec(shape(4)), &scene, [1.0; 3], false);
    assert_eq!(cap.collider.as_deref(), Some("capsule"));
    assert_half(cap.half_extents, [0.3, 0.5, 0.3]);

    // 圆台按 max(半径) 近似，必须披露
    let (taper, notes) = body_of(&spec(shape(3)), &scene, [1.0; 3], false);
    assert_eq!(taper.collider.as_deref(), Some("cylinder"));
    assert!(notes.contains(&Note::TaperedAsCylinder));

    let (uneven, notes) = body_of(&spec(shape(5)), &scene, [1.0; 3], false);
    assert!(notes.contains(&Note::UnevenCapsule));
    assert_half(uneven.half_extents, [0.4, 0.5, 0.4]);

    // 有限平面按薄板近似（y 给 1e-3，不能是 0）
    let (plate, notes) = body_of(&spec(shape(6)), &scene, [1.0; 3], false);
    assert_eq!(plate.collider.as_deref(), Some("box"));
    assert!(notes.contains(&Note::PlaneAsPlate));
    assert_half(plate.half_extents, [2.0, 1e-3, 1.0]);
}

#[test]
fn mesh_shapes_leave_sizing_to_the_runtime() {
    let scene = PhysicsScene::default();
    // 隐式形状引用网格：几何在运行时才有（`MeshProvider`），这层只表态「别写死尺寸」
    let (body, notes) = body_of(&spec(shape(8)), &scene, [1.0; 3], false);
    assert_eq!(body.collider, None, "交给 bind_scene 用网格 AABB 推断");
    assert_eq!(body.half_extents, None);
    assert!(notes.contains(&Note::MeshAsBox));

    let (body, notes) = body_of(&spec(shape(9)), &scene, [1.0; 3], false);
    assert_eq!(body.collider, None);
    assert!(notes.contains(&Note::ConvexHullAsBox));

    // collider 直接引用网格（不是 shapes[]）
    let mesh = ColliderGeometry::Mesh {
        mesh: 0,
        convex_hull: true,
    };
    let (body, notes) = body_of(&spec(mesh), &scene, [1.0; 3], false);
    assert_eq!(body.collider, None);
    assert!(notes.contains(&Note::ConvexHullAsBox));
}

#[test]
fn dropped_shapes_report_a_reason() {
    let scene = PhysicsScene::default();
    // 形状下标越界
    assert_eq!(
        dropped_of(&spec(shape(99)), &scene, [1.0; 3]),
        DropReason::NoShape
    );
    // 三轴缩放为 0：规范要求此时禁用形状
    assert_eq!(
        dropped_of(&spec(shape(0)), &scene, [0.0; 3]),
        DropReason::NoShape
    );
    // 无限平面没有有限碰撞体
    assert_eq!(
        dropped_of(&spec(shape(7)), &scene, [1.0; 3]),
        DropReason::InfinitePlane
    );
    // 只有 trigger：触发器不是实心体
    let trigger_only = RigidBodySpec {
        node: 0,
        trigger: Some(Trigger {
            geometry: Some(shape(0)),
            nodes: Vec::new(),
            filter: None,
        }),
        ..Default::default()
    };
    assert_eq!(
        dropped_of(&trigger_only, &scene, [1.0; 3]),
        DropReason::TriggerOnly
    );
    // motion 与 collider 都没有
    let empty = RigidBodySpec {
        node: 0,
        ..Default::default()
    };
    assert_eq!(
        dropped_of(&empty, &scene, [1.0; 3]),
        DropReason::NothingToBind
    );
}

#[test]
fn motion_mass_tri_state_decides_body_kind() {
    let scene = PhysicsScene::default();
    let with_motion = |motion: Motion| RigidBodySpec {
        motion: Some(motion),
        ..spec(shape(1))
    };

    // 声明了正质量：直接用
    let (desc, notes) = body_of(
        &with_motion(Motion {
            mass: Some(2.5),
            ..Default::default()
        }),
        &scene,
        [1.0; 3],
        false,
    );
    assert_eq!(desc.body, "dynamic");
    assert_eq!(desc.mass, 2.5);
    assert!(!notes.contains(&Note::MassFromVolume));

    // 省略质量：按体积 × 1000 kg/m³（球 r=0.5 → 0.5236 m³ → 523.6 kg）
    let (desc, notes) = body_of(&with_motion(Motion::default()), &scene, [1.0; 3], false);
    assert_eq!(desc.body, "dynamic");
    assert!((desc.mass - 523.6).abs() < 0.5, "实得 {}", desc.mass);
    assert!(notes.contains(&Note::MassFromVolume));

    // 显式 0 = 无限：引擎侧没有对应表示，按静态处理并披露
    let (desc, notes) = body_of(
        &with_motion(Motion {
            mass: Some(0.0),
            ..Default::default()
        }),
        &scene,
        [1.0; 3],
        false,
    );
    assert_eq!(desc.body, "static");
    assert!(notes.contains(&Note::InfiniteMassAsStatic));

    // 运动学：声明了质量也还是运动学
    let (desc, _) = body_of(
        &with_motion(Motion {
            is_kinematic: true,
            mass: Some(3.0),
            ..Default::default()
        }),
        &scene,
        [1.0; 3],
        false,
    );
    assert_eq!(desc.body, "kinematic");
    assert_eq!(desc.mass, 3.0);
}

#[test]
fn animated_motion_node_becomes_kinematic() {
    // 规范：动画优先于物理。本仓帧序是「动画 → 物理 → 回写」，直接建成动态体
    // 会被物理覆盖；映射成运动学才能让引擎每帧从节点变换推位置。
    let scene = PhysicsScene::default();
    let spec = RigidBodySpec {
        motion: Some(Motion {
            mass: Some(2.0),
            ..Default::default()
        }),
        ..spec(shape(0))
    };
    let (desc, notes) = body_of(&spec, &scene, [1.0; 3], true);
    assert_eq!(desc.body, "kinematic");
    assert!(notes.contains(&Note::AnimatedAsKinematic));
}

#[test]
fn material_is_written_only_when_declared() {
    let mut scene = PhysicsScene::default();
    scene.materials.push(PhysicsMaterial {
        static_friction: 0.9,
        dynamic_friction: 0.4,
        restitution: 0.1,
        ..Default::default()
    });

    // 没声明材质：两个字段都留 None，让引擎缺省（0.6 / 0.2）生效
    let (plain, _) = body_of(&spec(shape(0)), &scene, [1.0; 3], false);
    assert_eq!(plain.friction, None);
    assert_eq!(plain.restitution, None);

    // 声明了就落值；摩擦取**动摩擦**（单值字段只能装一个）
    let mut declared = spec(shape(0));
    declared.collider.as_mut().unwrap().material = Some(0);
    let (desc, _) = body_of(&declared, &scene, [1.0; 3], false);
    assert_eq!(desc.friction, Some(0.4));
    assert_eq!(desc.restitution, Some(0.1));
}

#[test]
fn collider_with_trigger_is_solid_and_disclosed() {
    let mut spec = spec(shape(0));
    spec.trigger = Some(Trigger {
        geometry: None,
        nodes: Vec::new(),
        filter: None,
    });
    let (desc, notes) = body_of(&spec, &PhysicsScene::default(), [1.0; 3], false);
    assert_eq!(desc.body, "static");
    assert!(
        notes.contains(&Note::TriggerIgnored),
        "同一声明里既有 collider 又有 trigger，触发器语义丢失必须披露"
    );
}

// ---------------------------------------------------------------------------
// 装配视图（MeshRoles）与记账（coverage）——运行时与 --dump-asset 共用这一份
// ---------------------------------------------------------------------------

fn node(index: u32, mesh: Option<u32>) -> NodeAsset {
    NodeAsset {
        index,
        name: format!("n{index}"),
        path: format!("n{index}"),
        parent: None,
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        mesh,
        visible: true,
    }
}

#[test]
fn mesh_roles_pick_first_declaring_node() {
    let nodes = vec![node(0, Some(0)), node(1, Some(0)), node(2, None)];
    let roles = MeshRoles::new(&nodes, 1, &[]);
    assert_eq!(roles.mesh_node(0), Some(0), "同一网格取首个声明者");
    assert_eq!(roles.mesh_node(1), None, "没有节点引用的网格");
    assert_eq!(roles.role(0), BodyRole::Representative { animated: false });
    assert_eq!(
        roles.role(1),
        BodyRole::Shared,
        "共享网格的第二个节点不单独装配"
    );
    assert_eq!(roles.role(2), BodyRole::NoMesh, "没挂网格 = 本仓不可寻址");
}

#[test]
fn mesh_roles_read_animation_tracks() {
    let clip = r3e_core::anim::AnimClip {
        name: "Move".to_string(),
        duration: 1.0,
        tracks: vec![r3e_core::anim::AnimTrack {
            node_path: "n0".to_string(),
            node_index: 0,
            keys: Vec::new(),
            step: false,
        }],
    };
    let nodes = vec![node(0, Some(0)), node(1, Some(1))];
    let roles = MeshRoles::new(&nodes, 2, std::slice::from_ref(&clip));
    assert!(roles.is_animated(0));
    assert!(!roles.is_animated(1));
    assert_eq!(roles.role(0), BodyRole::Representative { animated: true });
}

#[test]
fn coverage_separates_shared_unmatched_and_dropped() {
    let nodes = vec![
        node(0, Some(0)),
        node(1, Some(0)),
        node(2, None),
        node(3, Some(1)),
    ];
    let roles = MeshRoles::new(&nodes, 2, &[]);
    let physics = PhysicsScene {
        bodies: vec![
            RigidBodySpec {
                node: 0,
                collider: Some(Collider {
                    geometry: shape(0),
                    material: None,
                    filter: None,
                }),
                ..Default::default()
            },
            // 与 node 0 共享网格 → 不单独装配，也不算漏
            RigidBodySpec {
                node: 1,
                collider: Some(Collider {
                    geometry: shape(0),
                    material: None,
                    filter: None,
                }),
                ..Default::default()
            },
            // 没挂网格
            RigidBodySpec {
                node: 2,
                collider: Some(Collider {
                    geometry: shape(0),
                    material: None,
                    filter: None,
                }),
                ..Default::default()
            },
            // 只有触发器 → 丢弃
            RigidBodySpec {
                node: 3,
                trigger: Some(Trigger {
                    geometry: Some(shape(0)),
                    nodes: Vec::new(),
                    filter: None,
                }),
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    let mapped = coverage(&physics, &shapes(), |n| roles.role(n));
    assert_eq!(mapped.bodies, 1);
    assert_eq!(mapped.unmatched, 1);
    assert_eq!(mapped.dropped, 1);
    assert_eq!(mapped.drops, vec![(DropReason::TriggerOnly, 1)]);
    assert!(!mapped.is_empty());
    let line = mapped.summary();
    assert!(line.contains("跳过 1"), "日志实得：{line}");
    assert!(line.contains("没有挂网格"), "日志实得：{line}");
}

#[test]
fn empty_physics_reports_nothing() {
    let nodes = [node(0, Some(0))];
    let roles = MeshRoles::new(&nodes, 1, &[]);
    let mapped = coverage(&PhysicsScene::default(), &shapes(), |n| roles.role(n));
    assert!(mapped.is_empty(), "没有刚体声明时不该有任何记账");
}
