//! `shape_apply` 单测：用最小人造 glTF 文档验证捏脸落地的语义（不依赖真实资产）。

use super::*;
use nh_customize::FaceShapeOutput;

fn doc() -> GlbFile {
    GlbFile {
        json: json!({
            "asset": { "version": "2.0" },
            "nodes": [
                { "name": "root" },
                { "name": "face_jaw", "translation": [0.0, 0.05, 0.0], "scale": [1.0, 1.0, 1.0] },
                { "name": "face_nose", "translation": [0.0, 0.06, 0.03] },
                { "name": "matrix_bone", "matrix": [1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1] },
                { "name": "body_mesh", "mesh": 0 }
            ],
            "meshes": [
                {
                    "primitives": [{ "attributes": { "POSITION": 0 } }],
                    "weights": [0.0, 0.0, 0.0],
                    "extras": { "targetNames": ["jawOpen", "shape_double_eyelid", "shape_eye_bag"] }
                }
            ],
            "accessors": [{ "count": 3 }]
        }),
        bin: vec![1, 2, 3],
        version: 2,
    }
}

fn out_with(bones: Vec<(&str, Transform)>, morphs: Vec<(&str, f32)>) -> FaceShapeOutput {
    FaceShapeOutput {
        bones: bones.into_iter().map(|(n, t)| (n.to_string(), t)).collect(),
        morphs: morphs
            .into_iter()
            .map(|(n, v)| (n.to_string(), v))
            .collect(),
        materials: vec![("mat_skin_tone".to_string(), 0.8)],
        amplitude: 1.0,
    }
}

#[test]
fn bone_offset_is_composed_onto_existing_trs() {
    let delta = Transform {
        translation: Vec3::new(0.0, 0.0, -0.006),
        rotation: Quat::IDENTITY,
        scale: Vec3::new(1.12, 1.0, 1.0),
    };
    let (patched, report) =
        apply_face_shape(&doc(), &out_with(vec![("face_jaw", delta)], vec![])).unwrap();

    assert_eq!(report.bones_applied, vec!["face_jaw".to_string()]);
    assert!(report.is_clean());

    let node = &patched.json["nodes"][1];
    let t = node["translation"].as_array().unwrap();
    assert!(
        (t[1].as_f64().unwrap() - 0.05).abs() < 1e-6,
        "父空间位移应保留"
    );
    assert!(
        (t[2].as_f64().unwrap() + 0.006).abs() < 1e-6,
        "delta 位移应叠加"
    );
    let s = node["scale"].as_array().unwrap();
    assert!(
        (s[0].as_f64().unwrap() - 1.12).abs() < 1e-6,
        "缩放应分量相乘"
    );
}

#[test]
fn unknown_bone_is_reported_not_fatal() {
    let delta = Transform {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::new(1.1, 1.0, 1.0),
    };
    let (patched, report) =
        apply_face_shape(&doc(), &out_with(vec![("face_ghost", delta)], vec![])).unwrap();
    assert_eq!(report.bones_missing, vec!["face_ghost".to_string()]);
    assert!(!report.is_clean());
    assert!(!report.changed_geometry());
    assert_eq!(patched.bin, vec![1, 2, 3], "bin 不应被改动");
}

#[test]
fn matrix_node_is_skipped_explicitly() {
    let delta = Transform {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE * 1.05,
    };
    let (_, report) =
        apply_face_shape(&doc(), &out_with(vec![("matrix_bone", delta)], vec![])).unwrap();
    assert_eq!(report.bones_skipped_matrix, vec!["matrix_bone".to_string()]);
    assert!(report.bones_applied.is_empty());
}

#[test]
fn morph_matched_by_target_names_and_pending_kept() {
    let (patched, report) = apply_face_shape(
        &doc(),
        &out_with(
            vec![],
            vec![("shape_eye_bag", 0.7), ("shape_philtrum_length", 1.0)],
        ),
    )
    .unwrap();

    assert_eq!(
        report.morphs_applied,
        vec![("shape_eye_bag".to_string(), 0.7)]
    );
    assert_eq!(
        report.morphs_pending,
        vec![("shape_philtrum_length".to_string(), 1.0)]
    );

    // 权重按名表索引写入，顺序不能靠猜
    let w = patched.json["meshes"][0]["weights"].as_array().unwrap();
    assert_eq!(w.len(), 3);
    assert!(
        (w[2].as_f64().unwrap() - 0.7).abs() < 1e-6,
        "shape_eye_bag 是第 3 个 target"
    );
    assert!(
        (w[1].as_f64().unwrap()).abs() < 1e-6,
        "未命中的 target 保持 0"
    );

    // 引用该 mesh 的节点同步权重
    let nw = patched.json["nodes"][4]["weights"].as_array().unwrap();
    assert!((nw[2].as_f64().unwrap() - 0.7).abs() < 1e-6);
}

#[test]
fn extras_audit_记录落地快照() {
    let delta = Transform {
        translation: Vec3::new(0.001, 0.0, 0.0),
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };
    let (patched, _) = apply_face_shape(
        &doc(),
        &out_with(
            vec![("face_nose", delta)],
            vec![("shape_double_eyelid", 1.0)],
        ),
    )
    .unwrap();

    let snap = &patched.json["extras"]["neohuman"]["face_shape"];
    assert_eq!(snap["schema"], "nh-shape/1");
    assert_eq!(snap["bones"][0], "face_nose");
    assert_eq!(snap["morphs"][0]["name"], "shape_double_eyelid");
    assert_eq!(snap["materials"][0]["name"], "mat_skin_tone");
    let v = snap["materials"][0]["value"].as_f64().unwrap();
    assert!((v - 0.8).abs() < 1e-6, "材质标量应原值写出，实得 {v}");
}

#[test]
fn original_file_is_not_mutated() {
    let src = doc();
    let before = src.json.clone();
    let delta = Transform {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE * 1.1,
    };
    let _ = apply_face_shape(&src, &out_with(vec![("face_jaw", delta)], vec![])).unwrap();
    assert_eq!(src.json, before, "输入文档必须保持只读语义");
}

#[test]
fn zero_output_is_noop_but_records_snapshot() {
    let (patched, report) = apply_face_shape(&doc(), &FaceShapeOutput::default()).unwrap();
    assert!(!report.changed_geometry());
    assert_eq!(patched.bin, vec![1, 2, 3]);
    assert_eq!(
        patched.json["extras"]["neohuman"]["face_shape"]["schema"],
        "nh-shape/1"
    );
}
