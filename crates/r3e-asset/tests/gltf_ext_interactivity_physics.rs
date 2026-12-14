//! 六个「样本资产里没有」的扩展的导入契约。
//!
//! `glTF-Sample-Assets` 里 **一个都没有** `KHR_accessor_float64` /
//! `KHR_implicit_shapes` / `KHR_physics_rigid_bodies` / `KHR_interactivity` /
//! `KHR_node_hoverability` / `KHR_node_selectability`。所以这里自建夹具，
//! 每份只钉一件事，不靠「跑通了就算」：
//!
//! | 夹具 | 钉住什么 |
//! |---|---|
//! | `float64` | 5130 accessor 能读出来且窄化成 f32；不 panic |
//! | `physics` | 运动/碰撞体/触发器/关节/材质/过滤 全部落到 `AssetExtensions` |
//! | `interaction` | hoverable 的父链继承；行为图解析与坏图跳过 |
//!
//! 夹具写到临时目录（`.gltf` + `.bin` 同目录，URI 相对路径），走真实的
//! [`r3e_asset::import_gltf`] 全流程，不绕过校验 / 回退逻辑。

use std::path::{Path, PathBuf};

use r3e_asset::import_gltf;

fn temp_dir(tag: &str) -> PathBuf {
    // `CARGO_TARGET_TMPDIR` 而不是 `std::env::temp_dir()`：受限沙箱里系统临时目录
    // 会被拒绝写盘，那是环境问题、不该让契约测试红（断言本身与写盘位置无关）。
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("ext_{tag}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

fn write_asset(dir: &Path, name: &str, json: &str, bin: &[u8]) -> PathBuf {
    let gltf = dir.join(format!("{name}.gltf"));
    std::fs::write(dir.join("data.bin"), bin).expect("写 bin");
    std::fs::write(&gltf, json).expect("写 gltf");
    gltf
}

/// 三顶点三角形的 f64 POSITION + f32 NORMAL + u16 索引。
#[test]
fn float64_attributes_import_without_panic() {
    let dir = temp_dir("f64");
    // POSITION: 3 × VEC3 f64 = 72B；NORMAL: 3 × VEC3 f32 = 36B；索引: 3 × u16 = 6B（补到 8）
    let mut bin = Vec::new();
    for v in [[0.0f64, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        for c in v {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    for _ in 0..3 {
        for c in [0.0f32, 0.0, 1.0] {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    for i in [0u16, 1, 2] {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    let json = r#"{
      "asset": { "version": "2.0", "generator": "r3e-test" },
      "extensionsUsed": ["KHR_accessor_float64"],
      "extensionsRequired": ["KHR_accessor_float64"],
      "buffers": [{ "uri": "data.bin", "byteLength": 116 }],
      "bufferViews": [
        { "buffer": 0, "byteOffset": 0, "byteLength": 72 },
        { "buffer": 0, "byteOffset": 72, "byteLength": 36 },
        { "buffer": 0, "byteOffset": 108, "byteLength": 6 }
      ],
      "accessors": [
        { "componentType": 5130, "type": "VEC3", "count": 3, "bufferView": 0 },
        { "componentType": 5126, "type": "VEC3", "count": 3, "bufferView": 1 },
        { "componentType": 5123, "type": "SCALAR", "count": 3, "bufferView": 2 }
      ],
      "meshes": [{ "primitives": [{
        "attributes": { "POSITION": 0, "NORMAL": 1 }, "indices": 2
      }] }],
      "nodes": [{ "mesh": 0 }],
      "scenes": [{ "nodes": [0] }],
      "scene": 0
    }"#;
    let path = write_asset(&dir, "float64", json, &bin);
    let entry = import_gltf(&path).expect("float64 资产应能导入");

    assert_eq!(entry.meshes.len(), 1);
    let mesh = &entry.meshes[0];
    assert_eq!(mesh.positions.len(), 3, "三顶点必须全部读出");
    let p = mesh.positions[1];
    assert!((p[0] - 1.0).abs() < 1e-6 && p[1].abs() < 1e-6, "{p:?}");
    assert_eq!(entry.extensions.float64_accessors, 1);
    assert_eq!(entry.extensions.float64_max_abs, 1.0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 节点上的 motion / collider / trigger / joint + 顶层材质、过滤、关节。
#[test]
fn physics_and_shapes_land_in_asset_extensions() {
    let dir = temp_dir("phys");
    let json = r#"{
      "asset": { "version": "2.0" },
      "extensionsUsed": ["KHR_physics_rigid_bodies", "KHR_implicit_shapes"],
      "extensions": {
        "KHR_implicit_shapes": { "shapes": [
          { "type": "box", "box": { "size": [1, 1, 1] } },
          { "type": "sphere", "sphere": { "radius": 0.5 } }
        ] },
        "KHR_physics_rigid_bodies": {
          "physicsMaterials": [{ "staticFriction": 0.8, "restitution": 0.1 }],
          "collisionFilters": [{ "collisionSystems": ["player"] }],
          "physicsJoints": [{ "limits": [{ "angularAxes": [0], "min": -1, "max": 1 }] }]
        }
      },
      "nodes": [
        { "name": "floor", "extensions": { "KHR_physics_rigid_bodies": {
          "collider": { "geometry": { "shape": 0 }, "physicsMaterial": 0, "collisionFilter": 0 }
        } } },
        { "name": "ball", "extensions": { "KHR_physics_rigid_bodies": {
          "motion": { "mass": 1.5 },
          "collider": { "geometry": { "shape": 1 } },
          "trigger": { "geometry": { "shape": 1 } },
          "joint": { "connectedNode": 0, "joint": 0 }
        } } }
      ],
      "scenes": [{ "nodes": [0, 1] }],
      "scene": 0
    }"#;
    let path = write_asset(&dir, "physics", json, &[]);
    let entry = import_gltf(&path).expect("物理资产应能导入");

    let ext = &entry.extensions;
    assert_eq!(ext.shapes.len(), 2);
    let physics = ext.physics.as_ref().expect("应当解析出物理数据");
    assert_eq!(physics.bodies.len(), 2);
    assert_eq!(physics.collider_count(), 2);
    assert_eq!(physics.trigger_count(), 1);
    assert_eq!(physics.joint_count(), 1);
    assert!(physics.bodies[0].motion.is_none(), "只有 collider 就是静态");
    assert!(physics.bodies[1].is_dynamic());
    assert_eq!(physics.materials[0].static_friction, 0.8);
    assert_eq!(physics.joints[0].limits[0].angular_axes, vec![0]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// hoverable 父链继承 + 行为图解析（坏图只丢自己）。
#[test]
fn interaction_flags_and_graphs_import() {
    let dir = temp_dir("inter");
    let json = r#"{
      "asset": { "version": "2.0" },
      "extensionsUsed": ["KHR_node_hoverability", "KHR_interactivity"],
      "extensions": { "KHR_interactivity": { "graphs": [
        {
          "types": [{ "signature": "float3" }],
          "declarations": [{ "op": "event/onStart" }, { "op": "pointer/set" }],
          "nodes": [
            { "declaration": 0, "flows": { "out": { "node": 1 } } },
            { "declaration": 1,
              "configuration": { "pointer": "/nodes/0/translation" },
              "values": { "value": { "value": [0, 1, 0], "type": 0 } } }
          ]
        },
        { "declarations": [{ "op": "math/add" }], "nodes": [{ "declaration": 3 }] }
      ] } },
      "nodes": [
        { "children": [1], "extensions": { "KHR_node_hoverability": { "hoverable": false } } },
        {}
      ],
      "scenes": [{ "nodes": [0] }],
      "scene": 0
    }"#;
    let path = write_asset(&dir, "interaction", json, &[]);
    let entry = import_gltf(&path).expect("交互资产应能导入");

    let ext = &entry.extensions;
    assert_eq!(ext.graphs.len(), 1, "第二张图 declaration 越界，应被丢弃");
    assert_eq!(ext.graphs[0].node_count(), 2);
    assert!(
        ext.graph_warnings.iter().any(|w| w.contains("行为图 1")),
        "坏图原因要留下"
    );
    assert!(!ext.interaction.hoverable(0, &[None, Some(0)]));
    assert!(!ext.interaction.hoverable(1, &[None, Some(0)]));
    assert!(ext.interaction.selectable(1, &[None, Some(0)]));
    let _ = std::fs::remove_dir_all(&dir);
}

/// 普通资产不该被这些新路径影响：扩展区全空。
#[test]
fn plain_asset_has_empty_extensions() {
    let dir = temp_dir("plain");
    let json = r#"{
      "asset": { "version": "2.0" },
      "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }],
      "nodes": [{ "mesh": 0 }],
      "scenes": [{ "nodes": [0] }],
      "scene": 0,
      "buffers": [{ "uri": "data.bin", "byteLength": 12 }],
      "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 12 }],
      "accessors": [{ "componentType": 5126, "type": "VEC3", "count": 1, "bufferView": 0 }]
    }"#;
    let mut bin = Vec::new();
    for c in [0.0f32, 0.0, 0.0] {
        bin.extend_from_slice(&c.to_le_bytes());
    }
    let path = write_asset(&dir, "plain", json, &bin);
    let entry = import_gltf(&path).expect("普通资产应能导入");
    assert!(entry.extensions.is_empty(), "{:?}", entry.extensions);
    let _ = std::fs::remove_dir_all(&dir);
}
