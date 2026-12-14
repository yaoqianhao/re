//! `KHR_physics_rigid_bodies` → 场景节点的契约测试。
//!
//! 样本里 **0 个**该扩展，所以这里既是唯一验收面，也必须在真装配路径上跑：
//! 直接用 `spawn_asset_nodes`（而不是只调映射函数），才能证明「资产声明 → 节点
//! `physics` 段 → `bind_scene` 建刚体」这条链没有断在中间某一层。

use std::sync::Arc;

use glam::Vec3;
use r3e_asset::extensions::{
    Collider, ColliderGeometry, ImplicitShape, Motion, PhysicsScene, RigidBodySpec, ShapeDef,
    Trigger,
};
use r3e_asset::{AssetEntry, AssetLibrary, NodeAsset};
use r3e_core::{NodeId, PhysicsDesc, Scene};
use r3e_physics::{BuiltinBackend, Physics};

use crate::app::AssetSpec;
use crate::asset_physics::PhysicsLookup;
use crate::asset_scene::spawn_asset_nodes;

const PATH: &str = "assets/Animation/__physics_probe__.fbx";

/// 形状表：盒（尺寸 2）与球（半径 0.5）。
fn shapes() -> Vec<ShapeDef> {
    vec![
        ShapeDef {
            name: "box".to_string(),
            shape: ImplicitShape::Box {
                size: [2.0, 2.0, 2.0],
            },
        },
        ShapeDef {
            name: "sphere".to_string(),
            shape: ImplicitShape::Sphere { radius: 0.5 },
        },
    ]
}

fn collider(shape: u32) -> Collider {
    Collider {
        geometry: ColliderGeometry::Shape { shape },
        material: None,
        filter: None,
    }
}

/// 一份合成资产：`mesh_count` 个网格，每个网格挂在一个同名节点上。
fn entry_with(path: &str, mesh_count: usize) -> AssetEntry {
    let mut entry = crate::asset_scene_tests::synthetic_quadruped(path);
    // 骨架的合成动画会指向 node 0，会让「是否被动画驱动」这条判定假阳性
    entry.animations.clear();
    entry.meshes = (0..mesh_count)
        .map(|i| crate::asset_scene_tests::empty_mesh(&format!("Body{i}")))
        .collect();
    entry.nodes = (0..mesh_count)
        .map(|i| NodeAsset {
            index: i as u32,
            name: format!("Body{i}"),
            path: format!("Body{i}"),
            parent: None,
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            mesh: Some(i as u32),
            visible: true,
        })
        .collect();
    entry
}

/// 三类刚体各一个：静态盒 / 动态球（声明质量 0.5）/ 运动学盒。
fn three_kinds() -> PhysicsScene {
    PhysicsScene {
        materials: Vec::new(),
        joints: Vec::new(),
        filters: Vec::new(),
        bodies: vec![
            RigidBodySpec {
                node: 0,
                collider: Some(collider(0)),
                ..Default::default()
            },
            RigidBodySpec {
                node: 1,
                motion: Some(Motion {
                    mass: Some(0.5),
                    ..Default::default()
                }),
                collider: Some(collider(1)),
                ..Default::default()
            },
            RigidBodySpec {
                node: 2,
                motion: Some(Motion {
                    is_kinematic: true,
                    ..Default::default()
                }),
                collider: Some(collider(0)),
                ..Default::default()
            },
        ],
        warnings: Vec::new(),
    }
}

fn spec_with(path: &str, scale: Option<[f32; 3]>, position: Option<[f32; 3]>) -> AssetSpec {
    AssetSpec {
        path: std::path::PathBuf::from(path),
        position,
        rotation: None,
        scale,
        spawn: true,
        anim: None,
    }
}

fn spawn_one(entry: AssetEntry, spec: AssetSpec) -> (Scene, Vec<NodeId>) {
    let mut library = AssetLibrary::new();
    library.insert(entry);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    spawn_asset_nodes(&mut scene, &library, &[spec], &mut out, false);
    (scene, out)
}

fn physics_of<'a>(scene: &'a Scene, name: &str) -> &'a PhysicsDesc {
    let id = scene
        .find_id(name)
        .unwrap_or_else(|| panic!("找不到节点 `{name}`"));
    scene
        .get(id)
        .and_then(|n| n.physics.as_ref())
        .unwrap_or_else(|| panic!("节点 `{name}` 上没有 physics 段"))
}

#[test]
fn three_kinds_land_on_spawned_nodes() {
    let mut entry = entry_with(PATH, 3);
    entry.extensions.shapes = shapes();
    entry.extensions.physics = Some(three_kinds());
    let (scene, out) = spawn_one(entry, spec_with(PATH, None, None));
    assert_eq!(out.len(), 3, "三个网格各装配一个节点");

    let still = physics_of(&scene, "Body0");
    assert_eq!(still.body, "static", "没有 motion 就是静态");
    assert_eq!(still.collider.as_deref(), Some("box"));
    assert_eq!(still.half_extents, Some([1.0, 1.0, 1.0]));
    assert_eq!(still.mass, 1.0);

    let ball = physics_of(&scene, "Body1");
    assert_eq!(ball.body, "dynamic");
    assert_eq!(ball.mass, 0.5);
    assert_eq!(ball.collider.as_deref(), Some("sphere"));
    assert_eq!(ball.half_extents, Some([0.5; 3]));

    let mover = physics_of(&scene, "Body2");
    assert_eq!(mover.body, "kinematic");
}

#[test]
fn instance_scale_is_baked_into_half_extents() {
    // `half_extents` 是**世界**半尺寸：`BodyDesc::from_node_with` 的显式分支不乘 scale，
    // 所以缩放必须在这里乘好。漏乘的话碰撞体只有一半大，而且看不出报错。
    let mut entry = entry_with(PATH, 1);
    entry.extensions.shapes = shapes();
    entry.extensions.physics = Some(three_kinds());
    let (scene, _) = spawn_one(entry, spec_with(PATH, Some([2.0, 2.0, 2.0]), None));
    assert_eq!(
        physics_of(&scene, "Body0").half_extents,
        Some([2.0, 2.0, 2.0])
    );
}

#[test]
fn trigger_only_node_gets_no_physics() {
    // 触发器只报事件、不产生物理响应：装配成刚体就是隐形墙，比不装配更糟。
    let mut entry = entry_with(PATH, 2);
    entry.extensions.shapes = shapes();
    entry.extensions.physics = Some(PhysicsScene {
        materials: Vec::new(),
        joints: Vec::new(),
        filters: Vec::new(),
        bodies: vec![
            RigidBodySpec {
                node: 0,
                collider: Some(collider(0)),
                ..Default::default()
            },
            RigidBodySpec {
                node: 1,
                trigger: Some(Trigger {
                    geometry: Some(ColliderGeometry::Shape { shape: 0 }),
                    nodes: Vec::new(),
                    filter: None,
                }),
                ..Default::default()
            },
        ],
        warnings: Vec::new(),
    });
    let (scene, out) = spawn_one(entry, spec_with(PATH, None, None));
    assert_eq!(out.len(), 2);
    assert!(
        scene.get(out[0]).unwrap().physics.is_some(),
        "实心体照常装配"
    );
    assert!(
        scene.get(out[1]).unwrap().physics.is_none(),
        "触发器节点不该有 physics 段"
    );
}

#[test]
fn asset_without_physics_writes_nothing() {
    // 零迁移守卫：没这个扩展的资产，场景 JSON 里不该多出 `physics` 一个字。
    let entry = entry_with(PATH, 2);
    assert!(entry.extensions.physics.is_none());
    let (scene, out) = spawn_one(entry, spec_with(PATH, None, None));
    assert_eq!(out.len(), 2);
    assert!(scene.iter().all(|n| n.physics.is_none()));
    assert!(
        !scene.to_json_string().unwrap().contains("\"physics\""),
        "旧资产不该因为接入物理而在场景文件里长出 physics 段"
    );
}

#[test]
fn animated_motion_body_is_kinematic() {
    // 规范「动画优先于物理」：本仓帧序是动画 → 物理 → 回写，动态体会覆盖动画。
    let mut entry = entry_with(PATH, 1);
    entry.extensions.shapes = shapes();
    entry.extensions.physics = Some(PhysicsScene {
        bodies: vec![RigidBodySpec {
            node: 0,
            motion: Some(Motion {
                mass: Some(2.0),
                ..Default::default()
            }),
            collider: Some(collider(0)),
            ..Default::default()
        }],
        ..Default::default()
    });
    entry.animations = vec![crate::asset_scene_tests::single_track_clip("Move", 1.0)];
    let (scene, _) = spawn_one(entry, spec_with(PATH, None, None));
    assert_eq!(
        physics_of(&scene, "Body0").body,
        "kinematic",
        "被动画驱动的刚体必须让动画赢"
    );
}

#[test]
fn unmatched_bodies_and_drops_are_reported() {
    // 无网格的刚体（隐形墙 / 空刚体）本仓不可寻址，必须计数披露而不是静默丢掉。
    let mut entry = entry_with(PATH, 3);
    entry.extensions.shapes = shapes();
    let mut physics = three_kinds();
    physics.bodies.push(RigidBodySpec {
        node: 9,
        collider: Some(collider(0)),
        ..Default::default()
    });
    entry.extensions.physics = Some(physics);

    let lookup = PhysicsLookup::new(&entry);
    let report = lookup.report();
    assert_eq!(report.bodies, 3);
    assert_eq!(report.unmatched, 1, "node 9 没有网格，只能记 unmatched");
    assert!(!report.is_empty());
    let line = lookup.log_line().expect("有内容就必须出一行日志");
    assert!(line.contains("没有挂网格"), "日志实得：{line}");
}

#[test]
fn plain_asset_has_no_log_line() {
    let entry = entry_with(PATH, 1);
    assert!(PhysicsLookup::new(&entry).log_line().is_none());
}

#[test]
fn bind_scene_turns_asset_bodies_into_registered_bodies() {
    let mut entry = entry_with(PATH, 3);
    entry.extensions.shapes = shapes();
    entry.extensions.physics = Some(three_kinds());

    let mut library = AssetLibrary::new();
    library.insert(entry);
    let library = Arc::new(library);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    spawn_asset_nodes(
        &mut scene,
        &library,
        &[spec_with(PATH, None, None)],
        &mut out,
        false,
    );

    let mut physics = Physics::with_backend(Box::new(BuiltinBackend::new(
        Vec3::new(0.0, -9.81, 0.0),
        0.0,
    )));
    let provider = crate::physics_bind::SceneMeshProvider::new(Arc::clone(&library));
    scene.update_world_transforms();
    let report = physics.bind_scene(&scene, &provider);
    assert_eq!(report.candidates, 3, "资产声明的三个刚体都该进候选");
    assert_eq!(
        report.bound(),
        3,
        "三个都应建成刚体，实得 {}",
        report.summary()
    );
    assert!(report.simulated(), "内置后端会模拟，报告不能是「只记账」");
}
