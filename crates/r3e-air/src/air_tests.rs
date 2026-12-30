use super::*;

/// 造一个顶点数正常、但索引/属性可单独调坏的网格。
fn mesh_with(index_max: u32, normals: usize, uvs: usize) -> AirMesh {
    AirMesh {
        name: "probe".to_string(),
        positions: vec![[0.0, 0.0, 0.0]; 4],
        normals: vec![[0.0, 1.0, 0.0]; normals],
        uvs: vec![[0.0, 0.0]; uvs],
        indices: vec![0, 1, index_max],
        ..Default::default()
    }
}

fn validated(mesh: AirMesh) -> AirDoc {
    let mut doc = AirDoc::new("cube.gltf", "cube.gltf");
    doc.meshes.push(mesh);
    doc.validate();
    doc
}

#[test]
fn out_of_range_index_is_blocking_error() {
    let doc = validated(mesh_with(9, 4, 4));
    assert!(doc.has_errors(), "索引越界必须是 error 级");
    assert!(doc.error_report().contains("索引越界"));
}

#[test]
fn attribute_count_mismatch_is_blocking_error() {
    // 法线少一条、UV 多一条：都不是「能画只是可疑」，必须阻断导出。
    let doc = validated(mesh_with(2, 3, 5));
    let report = doc.error_report();
    assert!(doc.has_errors());
    assert!(report.contains("法线数 3 ≠ 顶点数 4"), "{report}");
    assert!(report.contains("UV 数 5 ≠ 顶点数 4"), "{report}");
}

#[test]
fn unnormalized_weights_are_blocking_error() {
    let mut mesh = mesh_with(2, 4, 4);
    mesh.joints = vec![[0, 1, 0, 0]; 4];
    mesh.weights = vec![[0.5, 0.4, 0.0, 0.0]; 4];
    let doc = validated(mesh);
    assert!(doc.has_errors());
    assert!(doc.error_report().contains("权重和不为 1"));
}

#[test]
fn ragged_index_count_stays_issue_not_error() {
    // 索引数不是 3 的倍数只影响末尾几个索引，仍可渲染，属 issue 级。
    let mut mesh = mesh_with(2, 4, 4);
    mesh.indices = vec![0, 1, 2, 0];
    let doc = validated(mesh);
    assert!(!doc.has_errors(), "不该升级为阻断");
    assert!(doc
        .issues
        .iter()
        .any(|issue| issue.contains("不是 3 的倍数")));
}

// -----------------------------------------------------------------------
// 动画采样（M-UI-4 第一刀）
// -----------------------------------------------------------------------

fn track(property: &str, times: Vec<f32>, values: Vec<[f32; 4]>) -> AirTrack {
    AirTrack {
        node: 0,
        property: property.to_string(),
        interpolation: INTERPOLATION_LINEAR.to_string(),
        times,
        values,
        ..Default::default()
    }
}

/// 0→10 沿 X，1s 到 2s 保持：三段各测一处的经典轨道。
fn ramp_track() -> AirTrack {
    track(
        "translation",
        vec![0.0, 1.0, 2.0],
        vec![
            [0.0, 0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0, 0.0],
        ],
    )
}

#[test]
fn linear_sample_lerps_and_holds_endpoints() {
    let t = ramp_track();
    assert_eq!(t.sample_at(0.0).unwrap(), [0.0, 0.0, 0.0, 0.0]);
    assert_eq!(t.sample_at(1.0).unwrap(), [10.0, 0.0, 0.0, 0.0]);
    let mid = t.sample_at(0.5).unwrap();
    assert!((mid[0] - 5.0).abs() < 1e-5, "{mid:?}");
    // 越界不循环：两端保持，循环交给 wrap_time。
    assert_eq!(t.sample_at(-99.0).unwrap(), [0.0, 0.0, 0.0, 0.0]);
    assert_eq!(t.sample_at(99.0).unwrap(), [10.0, 0.0, 0.0, 0.0]);
    // 落在两段之间的保持段里：不许外推回 20。
    let held = t.sample_at(1.5).unwrap();
    assert!((held[0] - 10.0).abs() < 1e-5, "{held:?}");
}

#[test]
fn nan_time_falls_back_to_first_keyframe() {
    let t = ramp_track();
    assert_eq!(t.sample_at(f32::NAN).unwrap(), [0.0, 0.0, 0.0, 0.0]);
    assert_eq!(t.sample_at(f32::INFINITY).unwrap(), [10.0, 0.0, 0.0, 0.0]);
}

#[test]
fn step_track_holds_previous_keyframe() {
    let mut t = ramp_track();
    t.interpolation = INTERPOLATION_STEP.to_string();
    assert!(t.is_step());
    assert_eq!(t.sample_at(0.999).unwrap(), [0.0, 0.0, 0.0, 0.0]);
    assert_eq!(t.sample_at(1.0).unwrap(), [10.0, 0.0, 0.0, 0.0]);
}

#[test]
fn cubic_track_uses_in_and_out_tangents() {
    // 端点为 0 / 10、切线全 0：中点应是 Hermite 的 smoothstep 5，
    // 而不是线性 5 以外还带切线外推的其它值。再用非零切线确认真的用了它。
    let mut t = track(
        "translation",
        vec![0.0, 1.0],
        vec![[0.0, 0.0, 0.0, 0.0], [10.0, 0.0, 0.0, 0.0]],
    );
    t.interpolation = INTERPOLATION_CUBIC.to_string();
    t.in_tangents = vec![[0.0; 4]; 2];
    t.out_tangents = vec![[0.0; 4]; 2];
    let mid = t.sample_at(0.5).unwrap();
    assert!((mid[0] - 5.0).abs() < 1e-5, "{mid:?}");
    let quarter = t.sample_at(0.25).unwrap();
    assert!((quarter[0] - 1.5625).abs() < 1e-5, "{quarter:?}");

    // 出切线 10/s：前段被抬高。0.25 处 h10 = 0.25³-2*0.25²+0.25 = 0.140625，
    // 增量 = h10 * dt * 10 = 1.40625，基础 1.5625 → 2.96875。
    t.out_tangents[0] = [10.0, 0.0, 0.0, 0.0];
    let pushed = t.sample_at(0.25).unwrap();
    assert!((pushed[0] - 2.96875).abs() < 1e-4, "{pushed:?}");
}

#[test]
fn single_keyframe_track_is_a_constant_pose() {
    let t = track("scale", vec![0.0], vec![[2.0, 2.0, 2.0, 0.0]]);
    assert_eq!(t.sample_at(123.0).unwrap(), [2.0, 2.0, 2.0, 0.0]);
    let empty = track("scale", vec![], vec![]);
    assert!(empty.sample_at(0.0).is_none());
}

#[test]
fn rotation_sample_uses_slerp_and_shortest_arc() {
    let quarter = std::f32::consts::FRAC_PI_4;
    let a = [0.0, 0.0, 0.0, 1.0];
    // 绕 Y 轴 90°
    let b = [0.0, quarter.sin(), 0.0, quarter.cos()];
    let t = track("rotation", vec![0.0, 1.0], vec![a, b]);
    let mid = t.sample_at(0.5).unwrap();
    // 45° 对应 (0, sin22.5°, 0, cos22.5°) ≈ (0, 0.38268, 0, 0.92388)
    assert!((mid[1] - 0.38268).abs() < 1e-3, "中点不是 45°：{mid:?}");
    assert!((mid[3] - 0.92388).abs() < 1e-3, "{mid:?}");

    // q 与 -q 是同一旋转：取反后必须走同一段弧，而不是绕远路。
    let neg = track(
        "rotation",
        vec![0.0, 1.0],
        vec![a, [-b[0], -b[1], -b[2], -b[3]]],
    );
    let mid_neg = neg.sample_at(0.5).unwrap();
    assert!(
        (mid_neg[1] - mid[1]).abs() < 1e-3 && (mid_neg[3] - mid[3]).abs() < 1e-3,
        "{mid_neg:?}"
    );
}

#[test]
fn duplicated_timestamps_do_not_divide_by_zero() {
    let t = track(
        "translation",
        vec![0.0, 1.0, 1.0, 2.0],
        vec![
            [0.0, 0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0, 0.0],
            [3.0, 0.0, 0.0, 0.0],
        ],
    );
    let value = t.sample_at(1.0).unwrap();
    assert!(value[0].is_finite(), "{value:?}");
}

#[test]
fn effective_duration_falls_back_to_track_tail() {
    let clip = AirAnimation {
        name: "walk".to_string(),
        duration: 0.0,
        tracks: vec![ramp_track()],
        notifies: Vec::new(),
        root_motion: None,
    };
    assert!((clip.effective_duration() - 2.0).abs() < 1e-6);
    // duration 写得比轨道短时按末端兜底；写得长则以 duration 为准。
    let short = AirAnimation {
        duration: 0.5,
        ..clip.clone()
    };
    assert!((short.effective_duration() - 2.0).abs() < 1e-6);
    let long = AirAnimation {
        duration: 5.0,
        ..clip.clone()
    };
    assert!((long.effective_duration() - 5.0).abs() < 1e-6);
}

#[test]
fn wrap_time_is_periodic_including_negative_time() {
    let clip = AirAnimation {
        name: "walk".to_string(),
        duration: 2.0,
        tracks: vec![ramp_track()],
        notifies: Vec::new(),
        root_motion: None,
    };
    assert!((clip.wrap_time(2.5) - 0.5).abs() < 1e-6);
    assert!((clip.wrap_time(-0.5) - 1.5).abs() < 1e-6);
    assert!((clip.wrap_time(0.0)).abs() < 1e-6);
    // 零时长不该出现 NaN/负值。
    let still = AirAnimation::default();
    assert_eq!(still.wrap_time(3.0), 0.0);
}

#[test]
fn apply_at_writes_all_three_trs_channels() {
    let clip = AirAnimation {
        name: "pose".to_string(),
        duration: 1.0,
        tracks: vec![
            track(
                "translation",
                vec![0.0, 1.0],
                vec![[0.0, 0.0, 0.0, 0.0], [2.0, 4.0, 6.0, 0.0]],
            ),
            track(
                "scale",
                vec![0.0, 1.0],
                vec![[1.0, 1.0, 1.0, 0.0], [3.0, 3.0, 3.0, 0.0]],
            ),
            track(
                "rotation",
                vec![0.0, 1.0],
                vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 3.0]],
            ),
        ],
        notifies: Vec::new(),
        root_motion: None,
    };
    let mut nodes = vec![AirNode::default()];
    assert_eq!(clip.apply_at(0.5, &mut nodes), 3);
    assert!((nodes[0].position[1] - 2.0).abs() < 1e-5);
    assert!((nodes[0].scale[2] - 2.0).abs() < 1e-5);
    // 未归一化的旋转关键帧写回时必须归一化，否则后续矩阵会带缩放。
    let len2: f32 = nodes[0].rotation.iter().map(|c| c * c).sum();
    assert!((len2.sqrt() - 1.0).abs() < 1e-5, "{:?}", nodes[0].rotation);
    // 越界节点被跳过，不 panic。
    let mut empty = Vec::new();
    assert_eq!(clip.apply_at(0.5, &mut empty), 0);
}

#[test]
fn animation_validation_separates_errors_from_issues() {
    let mut doc = AirDoc::new("a.air", "a.air");
    doc.nodes.push(AirNode::default());
    doc.animations.push(AirAnimation {
        name: "bad".to_string(),
        duration: 0.0,
        tracks: vec![
            // 节点越界 + 属性不认识：两条都是阻断级。
            track("bogus", vec![0.0, 1.0], vec![[0.0; 4], [1.0; 4]]),
            // 时间点比关键值多：配对不上，阻断。
            track("translation", vec![0.0, 0.5, 1.0], vec![[0.0; 4], [1.0; 4]]),
            // 时间轴回退：采样会往回跳，阻断。
            track(
                "translation",
                vec![0.0, 2.0, 1.0],
                vec![[0.0; 4], [1.0; 4], [2.0; 4]],
            ),
        ],
        notifies: Vec::new(),
        root_motion: None,
    });
    doc.animations[0].tracks[0].node = 7;
    doc.validate();
    let report = doc.error_report();
    assert!(report.contains("越界"), "{report}");
    assert!(report.contains("无法应用"), "{report}");
    assert!(report.contains("时间点数 3 ≠ 关键值数 2"), "{report}");
    assert!(report.contains("时间轴非单调"), "{report}");
    // duration 没填只提示，不阻断。
    assert!(
        doc.issues.iter().any(|issue| issue.contains("兜底")),
        "{:?}",
        doc.issues
    );
}

#[test]
fn linear_tracks_do_not_serialize_interpolation_field() {
    let value = serde_json::to_value(ramp_track()).expect("serialize");
    assert!(value.get("interpolation").is_none(), "{value}");
    let mut step = ramp_track();
    step.interpolation = INTERPOLATION_STEP.to_string();
    let value = serde_json::to_value(step).expect("serialize");
    assert_eq!(value["interpolation"], "step");
    // 反序列化时缺字段按 linear 补齐：老 AIR 文件不会因此报错。
    let raw = serde_json::json!({
        "node": 0,
        "property": "translation",
        "times": [0.0, 1.0],
        "values": [[0.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]]
    });
    let parsed: AirTrack = serde_json::from_value(raw).expect("deserialize");
    assert_eq!(parsed.interpolation, INTERPOLATION_LINEAR);
    assert!(!parsed.is_step());
}

#[test]
fn air_v2_morph_and_expression_survive_json_roundtrip() {
    let mut doc = AirDoc::new("glb", "face.glb");
    doc.morph_sets.push(AirMorphSet {
        mesh: 0,
        targets: vec![AirMorphTarget {
            name: "eyeBlinkLeft".to_string(),
            positions: vec![[0.0, 0.0, 0.001], [0.0, 0.0, 0.002]],
            ..Default::default()
        }],
        default_weights: vec![0.0],
    });
    doc.expressions.push(AirExpression {
        name: "eyeBlinkLeft".to_string(),
        kind: "arkit".to_string(),
        exclusive_group: Some("eyeBlink".to_string()),
        targets: vec![AirExpressionTarget {
            mesh: 0,
            target: 0,
            weight: 1.0,
        }],
        default_weight: 0.0,
        min: 0.0,
        max: 1.0,
    });
    doc.finalize();

    let text = serde_json::to_string(&doc).expect("serialize");
    assert!(text.contains("morph_sets"), "{text}");
    assert!(text.contains("expressions"), "{text}");
    let back: AirDoc = serde_json::from_str(&text).expect("deserialize");
    assert_eq!(back.morph_sets.len(), 1);
    assert_eq!(back.morph_sets[0].targets[0].name, "eyeBlinkLeft");
    assert_eq!(
        back.expressions[0].exclusive_group.as_deref(),
        Some("eyeBlink")
    );
}

#[test]
fn v1_json_without_v2_fields_still_parses() {
    let mut doc = AirDoc::new("glb", "old.glb");
    let mut value = serde_json::to_value(&doc).expect("serialize");
    for key in [
        "morph_sets",
        "expressions",
        "expression_presets",
        "morph_animations",
        "soft_chains",
        "colliders",
        "garment_groups",
        "meta",
    ] {
        if let Some(obj) = value.as_object_mut() {
            obj.remove(key);
        }
    }
    let back: AirDoc = serde_json::from_value(value).expect("v1 json must parse");
    assert!(back.morph_sets.is_empty());
    assert!(back.meta.is_none());
    doc.finalize();
}
