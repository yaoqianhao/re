//! P1 G1：AIR 单位 / 轴向自检与校正（方案 §6.1）。

mod air_test_doc;

use air_test_doc::{already_engine_doc, baked_root_doc, parse, raw_source_doc};
use r3e_asset::air_import::{parse_json_doc, to_asset_entry};
use r3e_asset::air_normalize::{analyze, AxisFix, NormalizeMode};
use r3e_core::{AssetId, Vec3};

const CUBE_JSON: &[u8] = include_bytes!("fixtures/air/cube.air.json");
const SQRT_HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;

fn approx(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

fn approx3(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b.iter()).all(|(x, y)| approx(*x, *y))
}

fn entry_of(doc: &r3e_asset::air_import::AirDoc) -> r3e_asset::AssetEntry {
    to_asset_entry(doc, AssetId::from_path("hero"), "hero.air.json", None)
}

#[test]
fn clean_declaration_fixture_is_left_untouched() {
    let doc = parse_json_doc(CUBE_JSON).expect("cube.air.json 必须可解析");
    let plan = analyze(&doc);
    assert!(!plan.metadata_mismatch, "声明与源元数据自洽时不应判错标");
    assert!(plan.is_identity());
    assert!(!plan.unit_mismatch());
    assert!(plan.warning.is_none());

    let entry = entry_of(&doc);
    // 原始样本的顶点 / AABB 原样进入 AssetEntry
    let raw = &doc.meshes[0];
    assert_eq!(entry.meshes[0].positions, raw.positions);
    assert_eq!(entry.meshes[0].normals, raw.normals);
    assert_eq!(entry.meshes[0].aabb_min, raw.aabb_min);
    assert_eq!(entry.meshes[0].aabb_max, raw.aabb_max);
}

#[test]
fn geometry_only_corrects_vertices_normals_aabb_and_morph() {
    let mut value = baked_root_doc();
    let bump_positions = vec![[0.0f32, 0.0, 5.0]; 8];
    let bump_normals = vec![[0.0f32, 0.0, 1.0]; 8];
    value["morph_sets"] = serde_json::json!([{
        "mesh": 0,
        "targets": [{
            "name": "bump",
            "positions": bump_positions,
            "normals": bump_normals
        }]
    }]);
    let doc = parse(&value);
    let plan = analyze(&doc);
    assert!(plan.metadata_mismatch);
    assert!(plan.unit_mismatch());
    assert_eq!(
        plan.mode,
        NormalizeMode::GeometryOnly,
        "node0 已烘焙换算 → 只校正网格几何"
    );
    assert_eq!(plan.axis, AxisFix::ZUpToYUp);
    assert!(approx(plan.scale, 0.01));
    // 网格原始最长轴是 Z（源 up），骨架世界最长轴是 Y（已换算）
    assert_eq!(plan.mesh_before.unwrap().dominant_axis(), 2);
    assert_eq!(plan.skeleton.unwrap().dominant_axis(), 1);
    let after = plan.mesh_after.unwrap();
    assert!(approx3(after.min, [-0.2, 0.0, -0.1]));
    assert!(approx3(after.max, [0.2, 1.0, 0.1]));
    assert!(plan.warning.is_none());

    let entry = entry_of(&doc);
    let mesh = &entry.meshes[0];
    // 源空间 (x, y, z) cm / +Z up → 引擎 (x, z, -y) m / +Y up
    assert!(approx3(mesh.positions[0], [-0.2, 0.0, 0.1]));
    assert!(approx3(mesh.positions[7], [0.2, 1.0, -0.1]));
    assert_eq!(mesh.normals.len(), 8);
    assert!(mesh.normals.iter().all(|n| approx3(*n, [0.0, 1.0, 0.0])));
    assert!(approx3(mesh.aabb_min, [-0.2, 0.0, -0.1]));
    assert!(approx3(mesh.aabb_max, [0.2, 1.0, 0.1]));

    // morph 增量与法线随几何一起校正
    let target = &mesh.morph.targets[0];
    assert_eq!(target.name, "bump");
    assert!(approx3(target.positions[0], [0.0, 0.05, 0.0]));
    assert!(approx3(target.normals[0], [0.0, 1.0, 0.0]));

    // 骨架节点与动画局部 TRS 经节点链已是引擎空间：不得重复变换
    assert!(approx3(entry.nodes[2].position, [0.0, 0.0, 100.0]));
    assert_eq!(entry.nodes[2].rotation, [0.0, 0.0, 0.0, 1.0]);
    let clip = &entry.animations[0];
    assert_eq!(clip.name, "GreatSword_Walk");
    let track = &clip.tracks[0];
    assert!(approx3(
        [
            track.keys[1].position.x,
            track.keys[1].position.y,
            track.keys[1].position.z
        ],
        [10.0, 0.0, 100.0]
    ));
    assert!(approx(track.keys[1].rotation.w, 1.0));
}

#[test]
fn skeleton_and_geometry_corrected_when_whole_pack_is_source_space() {
    let doc = parse(&raw_source_doc());
    let plan = analyze(&doc);
    assert!(plan.metadata_mismatch);
    assert!(plan.unit_mismatch());
    assert_eq!(plan.mode, NormalizeMode::SkeletonAndGeometry);
    assert_eq!(plan.skeleton.unwrap().dominant_axis(), 2);
    assert_eq!(plan.mesh_before.unwrap().dominant_axis(), 2);
    assert!(plan.warning.is_none());

    let entry = entry_of(&doc);
    // 节点：位置按 S 缩放 + 转轴，旋转左乘 R_axis
    let pelvis = &entry.nodes[1];
    assert!(approx3(pelvis.position, [0.0, 1.0, 0.0]));
    assert!(approx(pelvis.rotation[0], -SQRT_HALF));
    assert!(approx(pelvis.rotation[3], SQRT_HALF));

    // 动画：平移 / 旋转同样变换
    let clip = &entry.animations[0];
    let track = &clip.tracks[0];
    assert!(approx3(
        [
            track.keys[1].position.x,
            track.keys[1].position.y,
            track.keys[1].position.z
        ],
        [0.1, 1.0, 0.0]
    ));
    assert!(approx(track.keys[1].rotation.x, -SQRT_HALF));
    assert!(approx(track.keys[1].rotation.w, SQRT_HALF));

    // 网格：与 GeometryOnly 同一换算
    let mesh = &entry.meshes[0];
    assert!(approx3(mesh.positions[0], [-0.2, 0.0, 0.1]));
    assert!(approx3(mesh.aabb_max, [0.2, 1.0, 0.1]));

    // 逆绑定矩阵（经 bind_world 表示）：根关节单位阵 → bind_world = scale × R_axis
    let bind = entry.skins[0].joints[0].bind_world;
    let p = bind.transform_point3(Vec3::new(0.0, 0.0, 1.0));
    assert!(approx3([p.x, p.y, p.z], [0.0, 0.01, 0.0]));

    // collider tail 按源空间偏移一并变换
    assert!(approx3(entry.colliders[0].tail, [0.0, 0.5, 0.0]));
}

#[test]
fn missing_or_unsupported_source_metadata_warns_without_guessing() {
    // 缺 source.native_up_axis
    let mut value = baked_root_doc();
    value["source"]
        .as_object_mut()
        .unwrap()
        .remove("native_up_axis");
    let doc = parse(&value);
    let plan = analyze(&doc);
    assert!(plan.metadata_mismatch, "尺度冲突已足以判声明不可信");
    assert!(plan.is_identity());
    assert!(!plan.unit_mismatch(), "未校正时不得谎报已校正");
    assert!(plan
        .warning
        .as_deref()
        .unwrap_or("")
        .contains("native_up_axis"));
    let entry = entry_of(&doc);
    assert!(approx3(entry.meshes[0].positions[0], [-20.0, -10.0, 0.0]));

    // source.native_up_axis 不受支持（"+X"）
    let mut value = baked_root_doc();
    value["source"]["native_up_axis"] = serde_json::json!("+X");
    let doc = parse(&value);
    let plan = analyze(&doc);
    assert!(plan.is_identity());
    assert!(plan.warning.is_some());
}

#[test]
fn already_engine_space_pack_with_bad_units_only_warns() {
    let doc = parse(&already_engine_doc());
    let plan = analyze(&doc);
    assert!(plan.metadata_mismatch);
    assert!(plan.is_identity(), "骨架与网格都已是 +Y 主导，不得二次缩放");
    assert!(plan.warning.as_deref().unwrap_or("").contains("+Y"));
    let entry = entry_of(&doc);
    assert!(approx3(entry.meshes[0].positions[0], [-0.2, 0.0, -0.1]));
    assert!(approx3(entry.nodes[1].position, [0.0, 1.0, 0.0]));
}
