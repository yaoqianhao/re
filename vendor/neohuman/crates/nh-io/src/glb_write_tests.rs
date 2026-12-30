use super::*;
use glam::Quat;
use nh_core::Transform;
use nh_skeleton::BoneBuilder;
use serde_json::json;

/// 构造一个最小可注入的 GLB：root → pelvis → spine → head 四骨 + 1 网格节点。
fn fixture() -> GlbFile {
    let bin = vec![0u8; 4 * 16 * 4];
    let json = json!({
        "asset": { "version": "2.0", "generator": "test" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [
            { "name": "root", "children": [1] },
            { "name": "pelvis", "translation": [0.0, 1.0, 0.0], "children": [2] },
            { "name": "spine", "translation": [0.0, 0.3, 0.0], "children": [3] },
            // 故意给 head 一个 180° 绕 Y 的静止旋转：UE 导出的骨骼经常带这种旋转
            { "name": "head", "translation": [0.0, 0.4, 0.0], "rotation": [0.0, 1.0, 0.0, 0.0] }
        ],
        "meshes": [{ "name": "body", "primitives": [] }],
        "skins": [{
            "name": "mannequin",
            "joints": [0, 1, 2, 3],
            "skeleton": 0,
            "inverseBindMatrices": 0
        }],
        "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": bin.len() }],
        "accessors": [{
            "bufferView": 0, "componentType": 5126, "count": 4, "type": "MAT4"
        }],
        "buffers": [{ "byteLength": bin.len() }]
    });
    GlbFile {
        json,
        bin,
        version: 2,
    }
}

fn skel_with_rotated_head() -> nh_skeleton::Skeleton {
    let mut b = BoneBuilder::new();
    b.push("root", None, Transform::IDENTITY);
    b.push(
        "pelvis",
        Some(0),
        Transform::from_translation(Vec3::new(0.0, 1.0, 0.0)),
    );
    b.push(
        "spine",
        Some(1),
        Transform::from_translation(Vec3::new(0.0, 0.3, 0.0)),
    );
    b.push(
        "head",
        Some(2),
        Transform {
            translation: Vec3::new(0.0, 0.4, 0.0),
            rotation: Quat::from_xyzw(0.0, 1.0, 0.0, 0.0),
            scale: Vec3::ONE,
        },
    );
    b.build("test").unwrap()
}

fn rig() -> FaceRig {
    let mut skel = skel_with_rotated_head();
    FaceRig::install(&mut skel, "head", 1.0).unwrap()
}

#[test]
fn inject_preserves_body_and_appends_face_bones() {
    let g = fixture();
    let r = rig();
    let out = inject_face_subtree(&g, &r).unwrap();

    assert_eq!(
        out.json["nodes"].as_array().unwrap().len(),
        4 + r.bindings.len(),
        "只允许追加面部节点"
    );
    assert_eq!(out.json["meshes"], g.json["meshes"], "网格必须原样保留");

    let joints = out.json["skins"][0]["joints"].as_array().unwrap();
    assert_eq!(joints.len(), 4 + r.bindings.len());
    assert_eq!(
        joints[0].as_u64().unwrap(),
        0,
        "原有 joint 顺序必须保持不变"
    );

    let acc = out.json["skins"][0]["inverseBindMatrices"]
        .as_u64()
        .unwrap() as usize;
    let (comps, data) = out.accessor_f32(acc).unwrap();
    assert_eq!(comps, 16, "MAT4 每元素 16 个分量");
    assert_eq!(data.len(), (4 + r.bindings.len()) * 16);
    assert_eq!(&data[..16], &[0f32; 16], "原 body IBM 必须原样保留");
}

/// 二次注入还不得再往 BIN 尾部挂第二份 IBM：91 骨 ×64B 的重复矩阵会让
/// 「重烘只补 morph」的字节增量口径虚高（实测虚增 5824 B / 23 根面骨场景）。
#[test]
fn inject_second_run_does_not_grow_bin() {
    let g = fixture();
    let r = rig();
    let once = inject_face_subtree(&g, &r).unwrap();
    let twice = inject_face_subtree(&once, &r).unwrap();

    assert_eq!(twice.bin.len(), once.bin.len(), "二次注入不得增长 BIN");
    assert_eq!(twice.bin, once.bin, "二次注入的 BIN 必须逐字节一致");
    assert_eq!(
        twice.json["bufferViews"].as_array().unwrap().len(),
        once.json["bufferViews"].as_array().unwrap().len(),
        "不得追加重复的 IBM bufferView"
    );
}

/// 二次注入必须幂等：面部骨已存在时不得重复登记进 skin.joints（曾导致 91→114 膨胀）。
#[test]
fn inject_is_idempotent_and_never_duplicates_joints() {
    let g = fixture();
    let r = rig();
    let once = inject_face_subtree(&g, &r).unwrap();
    let twice = inject_face_subtree(&once, &r).unwrap();

    let joints = twice.json["skins"][0]["joints"].as_array().unwrap().clone();
    let once_joints = once.json["skins"][0]["joints"].as_array().unwrap();
    assert_eq!(
        joints.len(),
        once_joints.len(),
        "二次注入不得改变 joints 长度"
    );

    let mut uniq = joints.clone();
    uniq.sort_by_key(|v| v.as_u64().unwrap());
    uniq.dedup();
    assert_eq!(uniq.len(), joints.len(), "skin.joints 不得出现重复索引");

    // IBM 数量必须与 joints 一一对应
    let acc = twice.json["skins"][0]["inverseBindMatrices"]
        .as_u64()
        .unwrap() as usize;
    assert_eq!(
        twice.json["accessors"][acc]["count"].as_u64().unwrap() as usize,
        joints.len(),
        "IBM count 必须等于 joints 数"
    );

    // 节点数也不能涨（不能重复 push 一份 face_* 节点）
    assert_eq!(
        twice.json["nodes"].as_array().unwrap().len(),
        once.json["nodes"].as_array().unwrap().len(),
        "二次注入不得新增节点"
    );
}

#[test]
fn injected_patch_is_glb_roundtrippable() {
    let g = fixture();
    let r = rig();
    let out = inject_face_subtree(&g, &r).unwrap();
    let bytes = to_bytes(&out.json, &out.bin).unwrap();
    let back = GlbFile::from_bytes(&bytes).unwrap();
    assert_eq!(
        back.json["skins"][0]["joints"].as_array().unwrap().len(),
        4 + r.bindings.len()
    );
    assert_eq!(back.bin.len() % 4, 0, "BIN 块必须 4 字节对齐");
    assert_eq!(back.json["buffers"][0]["byteLength"], json!(back.bin.len()));
}

#[test]
fn face_root_is_direct_child_of_head() {
    let g = fixture();
    let r = rig();
    let out = inject_face_subtree(&g, &r).unwrap();
    let nodes = out.json["nodes"].as_array().unwrap();
    let idx = |name: &str| {
        nodes
            .iter()
            .position(|n| n.get("name").and_then(|v| v.as_str()) == Some(name))
            .unwrap()
    };
    let head = idx("head");
    let face_root = idx("face_root");
    let children = nodes[head]["children"].as_array().unwrap();
    assert!(children
        .iter()
        .any(|c| c.as_u64() == Some(face_root as u64)));
}

/// head 带 180° 旋转时，面部骨骼仍必须落在模型空间的正确方位上（不能跟着父骨翻转）。
#[test]
fn face_offsets_are_model_space_not_parent_space() {
    let g = fixture();
    let r = rig();
    let out = inject_face_subtree(&g, &r).unwrap();
    let nodes = out.json["nodes"].as_array().unwrap().clone();
    let parent = parent_map(&nodes);
    let idx = |name: &str| {
        nodes
            .iter()
            .position(|n| n.get("name").and_then(|v| v.as_str()) == Some(name))
            .unwrap()
    };
    let head_g = global_of(&nodes, &parent, idx("head"));
    let eye_g = global_of(&nodes, &parent, idx("face_eye_l"));
    let root_g = global_of(&nodes, &parent, idx("face_root"));

    // face_root 相对 head 的模型空间偏移应为 (0, 0.08, 0)
    let d_root = root_g.translation - head_g.translation;
    assert!(
        (d_root.x).abs() < 1e-4,
        "face_root.x 被错误旋转: {d_root:?}"
    );
    assert!(
        (d_root.y - 0.08).abs() < 1e-4,
        "face_root.y 偏差: {d_root:?}"
    );
    assert!(
        (d_root.z).abs() < 1e-4,
        "face_root.z 被错误旋转: {d_root:?}"
    );

    // face_eye_l 相对 face_root 的偏移应为 (-0.032, 0.032, +0.1033)
    // （z 取正 = 脸部在头部 +Z 侧；旧值 -0.043 是面骨朝后脑时期的错向标定）
    let d_eye = eye_g.translation - root_g.translation;
    assert!((d_eye.x + 0.032).abs() < 1e-4, "eye.x 偏差: {d_eye:?}");
    assert!((d_eye.y - 0.032).abs() < 1e-4, "eye.y 偏差: {d_eye:?}");
    assert!((d_eye.z - 0.1033).abs() < 1e-4, "eye.z 偏差: {d_eye:?}");
}

// ---- morph target 注入

/// 两个 primitive（3 + 2 顶点）的网格，用于验证「按 primitive 顶点数切段」。
fn morph_fixture() -> GlbFile {
    let bin = vec![0u8; 4 * 16 * 4];
    let json = json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "name": "body", "mesh": 0 }],
        "meshes": [{
            "name": "body",
            "primitives": [
                { "attributes": { "POSITION": 1 }, "material": 0 },
                { "attributes": { "POSITION": 2 }, "material": 1 }
            ]
        }],
        "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": bin.len() }],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 4, "type": "MAT4" },
            { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
              "min": [0.0, 0.0, 0.0], "max": [0.0, 0.0, 0.0] },
            { "bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3",
              "min": [0.0, 0.0, 0.0], "max": [0.0, 0.0, 0.0] }
        ],
        "buffers": [{ "byteLength": bin.len() }]
    });
    GlbFile {
        json,
        bin,
        version: 2,
    }
}

fn dummy_targets(count: usize) -> Vec<nh_mesh::MorphTarget> {
    let names = ["jawOpen", "mouthSmileLeft"];
    names
        .iter()
        .enumerate()
        .map(|(k, n)| {
            let mut t = nh_mesh::MorphTarget::new(*n, count);
            for (i, d) in t.deltas.iter_mut().enumerate() {
                d.position = Vec3::new(0.001 * (i as f32 + 1.0), 0.002 * k as f32, 0.0);
            }
            t
        })
        .collect()
}

#[test]
fn morph_injection_splits_by_primitive_vertex_count() {
    let file = morph_fixture();
    let targets = dummy_targets(5);
    let out = inject_morph_targets(&file, &targets).unwrap();

    let prims = out.json["meshes"][0]["primitives"].as_array().unwrap();
    assert_eq!(prims.len(), 2);
    for p in prims {
        assert_eq!(p["targets"].as_array().unwrap().len(), 2);
    }
    let acc0 = prims[0]["targets"][0]["POSITION"].as_u64().unwrap() as usize;
    let acc1 = prims[1]["targets"][0]["POSITION"].as_u64().unwrap() as usize;
    assert_eq!(out.json["accessors"][acc0]["count"], 3);
    assert_eq!(out.json["accessors"][acc1]["count"], 2);

    // 切片必须连续：prim0 拿前 3 个顶点，prim1 拿后 2 个
    let l0 = out.json["accessors"][acc0]["max"][0].as_f64().unwrap();
    let l1 = out.json["accessors"][acc1]["min"][0].as_f64().unwrap();
    assert!(
        (l0 - 0.003).abs() < 1e-6,
        "prim0 最大 x 应为第 3 个顶点 0.003"
    );
    assert!(
        (l1 - 0.004).abs() < 1e-6,
        "prim1 最小 x 应为第 4 个顶点 0.004"
    );
}

#[test]
fn morph_injection_writes_default_weights_and_metadata() {
    let out = inject_morph_targets(&morph_fixture(), &dummy_targets(5)).unwrap();
    let w = out.json["meshes"][0]["weights"].as_array().unwrap();
    assert_eq!(w.len(), 2);
    assert!(
        w.iter().all(|v| v.as_f64() == Some(0.0)),
        "默认权重必须全 0"
    );
    assert_eq!(
        out.json["nodes"][0]["weights"].as_array().unwrap().len(),
        2,
        "节点级 weights 也要补齐"
    );
    assert_eq!(out.json["extras"]["neohuman"]["morph_targets"], 2);
    assert_eq!(out.json["extras"]["neohuman"]["morph_schema"], "nh-morph/1");
}

#[test]
fn morph_injection_keeps_buffer_sizes_consistent() {
    let out = inject_morph_targets(&morph_fixture(), &dummy_targets(5)).unwrap();
    let declared = out.json["buffers"][0]["byteLength"].as_u64().unwrap() as usize;
    assert_eq!(
        declared,
        out.bin.len(),
        "buffer byteLength 必须与实际 BIN 一致"
    );
    let bytes = to_bytes(&out.json, &out.bin).unwrap();
    assert_eq!(&bytes[0..4], &MAGIC_GLTF.to_le_bytes());
}

#[test]
fn morph_injection_rejects_length_mismatch() {
    let file = morph_fixture();
    let err = inject_morph_targets(&file, &dummy_targets(4));
    assert!(err.is_err(), "长度不一致必须报错而不是静默写坏文件");
}

#[test]
fn morph_injection_is_noop_without_targets() {
    let file = morph_fixture();
    let out = inject_morph_targets(&file, &[]).unwrap();
    assert!(out.json["meshes"][0]["primitives"][0]
        .get("targets")
        .is_none());
    assert_eq!(out.bin.len(), file.bin.len());
}

#[test]
fn morph_injection_writes_target_names_for_engine_side_mapping() {
    // glTF 的 morph target 没有名字字段，只在 mesh.extras.targetNames 里约定俗成。
    // 缺了它：UE 与 three.js 都只能拿到 MorphTarget_0..N，表情蓝图无法按 ARKit 通道名绑定。
    let out = inject_morph_targets(&morph_fixture(), &dummy_targets(5)).unwrap();

    let names = out.json["meshes"][0]["extras"]["targetNames"]
        .as_array()
        .expect("必须写出 targetNames");
    assert_eq!(names.len(), 2, "两个 target 就应有两个名字");
    assert_eq!(names[0], "jawOpen");
    assert_eq!(names[1], "mouthSmileLeft");
    // 顺序必须与 primitives[].targets 一致，否则权重会整体错位
    let targets = out.json["meshes"][0]["primitives"][0]["targets"]
        .as_array()
        .unwrap();
    assert_eq!(targets.len(), names.len());
    // 根 extras 里的通道表也要同步，UE 侧核对以它为准
    assert_eq!(
        out.json["extras"]["neohuman"]["morph_names"],
        out.json["meshes"][0]["extras"]["targetNames"]
    );
}

#[test]
fn morph_injection_names_absent_for_meshes_without_weights() {
    let mut file = morph_fixture();
    // 再造一个不带 morph 的网格，不应被写入 targetNames
    file.json["meshes"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({ "name": "extra", "primitives": [] }));
    let out = inject_morph_targets(&file, &dummy_targets(5)).unwrap();
    assert!(
        out.json["meshes"][1].get("extras").is_none(),
        "无关网格不应被污染"
    );
}

// ---- 动作兼容回归（P1）

/// 构造「已经烘过 morph，并且动作里带 weights 通道」的资产：
/// 2 个既有 target（jawOpen / mouthSmileLeft）、mesh 与节点都带非零默认权重、
/// 1 个动画通道 `path: "weights"`，output 是「3 帧 × 2 target」共 6 个 SCALAR。
fn baked_anim_fixture() -> GlbFile {
    let mut bin = vec![0u8; 4 * 16 * 4];
    // weights 通道 output 的 6 个已知采样值：3 帧 × 2 既有 target
    // 帧0: 0.10 / 0.90   帧1: 0.20 / 0.80   帧2: 0.30 / 0.70
    let samples = [0.10f32, 0.90, 0.20, 0.80, 0.30, 0.70];
    for (i, v) in samples.iter().enumerate() {
        bin[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    let json = json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "name": "body", "mesh": 0, "weights": [0.25, 0.5] }],
        "meshes": [{
            "name": "body",
            "primitives": [{
                "attributes": { "POSITION": 0 },
                "targets": [{ "POSITION": 1 }, { "POSITION": 2 }],
                "material": 0
            }],
            "weights": [0.25, 0.5],
            "extras": { "targetNames": ["jawOpen", "mouthSmileLeft"] }
        }],
        "animations": [{
            "name": "Bow_Attack_Seq_face",
            "channels": [{ "sampler": 0, "target": { "node": 0, "path": "weights" } }],
            "samplers": [{ "input": 3, "output": 4 }]
        }],
        "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": bin.len() }],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 5, "type": "VEC3",
              "min": [0.0, 0.0, 0.0], "max": [0.0, 0.0, 0.0] },
            { "bufferView": 0, "componentType": 5126, "count": 5, "type": "VEC3",
              "min": [0.0, 0.0, 0.0], "max": [0.0, 0.0, 0.0] },
            { "bufferView": 0, "componentType": 5126, "count": 5, "type": "VEC3",
              "min": [0.0, 0.0, 0.0], "max": [0.0, 0.0, 0.0] },
            { "bufferView": 0, "componentType": 5126, "count": 3, "type": "SCALAR" },
            { "bufferView": 0, "componentType": 5126, "count": 6, "type": "SCALAR" }
        ],
        "buffers": [{ "byteLength": bin.len() }]
    });
    GlbFile {
        json,
        bin,
        version: 2,
    }
}

/// 在已烘过 morph 的资产上重烘，morph 索引空间（target 数 / 顺序 / weights 通道 arity）
/// 必须保持不变：存量动作包是按 `morphTargetIndex` 驱动表情的，索引一错位，
/// 整段 weights 动画就会打到别的通道上（表情全乱且不报错）。
#[test]
fn morph_injection_preserves_existing_weight_animation_channels() {
    let file = baked_anim_fixture();
    let old_output = file.accessor_f32(4).unwrap();

    let mut targets = Vec::new();
    for name in ["jawOpen", "mouthSmileLeft", "browInnerUp"] {
        let mut t = nh_mesh::MorphTarget::new(name, 5);
        for (i, d) in t.deltas.iter_mut().enumerate() {
            d.position = Vec3::new(0.01 * (i as f32 + 1.0), 0.0, 0.0);
        }
        targets.push(t);
    }

    let out = inject_morph_targets(&file, &targets).unwrap();

    // 1) 原槽位不挪：前两个名字原位保留，新名只能追加在尾部
    let names = out.json["meshes"][0]["extras"]["targetNames"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(names.len(), 3);
    assert_eq!(names[0], "jawOpen", "既有 morph 索引不得重排");
    assert_eq!(names[1], "mouthSmileLeft", "既有 morph 索引不得重排");
    assert_eq!(names[2], "browInnerUp", "新 target 只能追加在尾部");

    // 2) mesh / 节点 weights：既有值原样保留（不得清零），只在尾部补 0
    for path in [
        &out.json["meshes"][0]["weights"],
        &out.json["nodes"][0]["weights"],
    ] {
        let w = path.as_array().unwrap();
        assert_eq!(w.len(), 3, "weights 长度必须等于新的 target 数");
        assert_eq!(w[0].as_f64(), Some(0.25), "既有默认权重不得被清零");
        assert_eq!(w[1].as_f64(), Some(0.5), "既有默认权重不得被清零");
        assert_eq!(w[2].as_f64(), Some(0.0), "新增 target 默认权重为 0");
    }

    // 3) 原 weights 动画通道：通道与 sampler 结构不变，既有采样值逐帧逐值保留，
    //    但 output arity 必须扩到「3 帧 × 3 target」，否则导入端判 arity 不匹配
    let anim = &out.json["animations"][0];
    assert_eq!(
        anim["channels"].as_array().unwrap().len(),
        1,
        "通道数量不得变化"
    );
    assert_eq!(
        anim["channels"][0]["target"]["path"],
        json!("weights"),
        "通道语义不得变化"
    );
    let si = anim["channels"][0]["sampler"].as_u64().unwrap() as usize;
    assert_eq!(
        anim["samplers"][si]["input"],
        json!(3),
        "input（时间轴）访问器不得被换掉"
    );
    assert_eq!(
        out.json["accessors"][4]["count"], 6,
        "原 output accessor 不得被就地改写（可能被其他通道共享）"
    );
    let new_out = anim["samplers"][si]["output"].as_u64().unwrap() as usize;
    assert_ne!(new_out, 4, "arity 变了必须改指向新的 output accessor");
    assert_eq!(
        out.json["accessors"][new_out]["count"], 9,
        "output arity = 3 帧 × 3 target"
    );
    assert_eq!(
        out.json["bufferViews"][out.json["accessors"][new_out]["bufferView"]
            .as_u64()
            .unwrap() as usize]["byteLength"],
        json!(36),
        "新 output bufferView 长度 = 9 个 f32"
    );
    let (comps, data) = out.accessor_f32(new_out).unwrap();
    assert_eq!(comps, 1, "weights output 必须是 SCALAR");
    assert_eq!(data.len(), 9);
    let expected = [
        0.10f32, 0.90, 0.0, // 帧 0
        0.20, 0.80, 0.0, // 帧 1
        0.30, 0.70, 0.0, // 帧 2
    ];
    for (i, (got, want)) in data.iter().zip(expected.iter()).enumerate() {
        assert!(
            (got - want).abs() < 1e-6,
            "第 {i} 个采样值应为 {want}，实际 {got}（既有 target 逐值保留、新增 target 补 0）"
        );
    }
    assert_eq!(
        out.accessor_f32(4).unwrap(),
        old_output,
        "原 output accessor 的原始数据不得被改动"
    );

    // 4) 根 extras 的通道口径要与 mesh 侧完全一致
    assert_eq!(out.json["extras"]["neohuman"]["morph_targets"], 3);
    assert_eq!(
        out.json["extras"]["neohuman"]["morph_names"],
        out.json["meshes"][0]["extras"]["targetNames"]
    );
}

/// 既有索引空间本身不自洽（名表长度与 target 数对不上）时必须报错，
/// 不允许「猜一个」然后静默重建索引空间。
#[test]
fn morph_injection_rejects_inconsistent_existing_index_space() {
    let mut file = baked_anim_fixture();
    file.json["meshes"][0]["extras"]["targetNames"] = json!(["jawOpen"]);
    let err = inject_morph_targets(&file, &dummy_targets(5));
    assert!(err.is_err(), "既有名表与 target 数不一致时必须报错");

    let mut file = baked_anim_fixture();
    file.json["meshes"][0]["weights"] = json!([0.5]);
    let err = inject_morph_targets(&file, &dummy_targets(5));
    assert!(err.is_err(), "既有 weights 与 target 数不一致时必须报错");
}

/// P3-0 ①：落盘改流式后，产物必须与内存打包逐字节一致。
///
/// 这条测试是「防误用约束」的一半：任何人把 `save()` 退回 `to_bytes()`、或改坏
/// 流式实现的块头/对齐/补零，都会在这里立刻炸出来，而不是等到 24 MB 资产 OOM。
#[test]
fn stream_save_matches_to_bytes_byte_for_byte() {
    let cases: Vec<GlbFile> = {
        let aligned = fixture(); // BIN 长度 4 字节对齐
        let mut padded = fixture(); // BIN 长度 4 字节对齐以外，走补零路径
        padded.bin.truncate(258);
        padded.json["buffers"][0]["byteLength"] = json!(258);
        vec![aligned, padded]
    };
    let dir = std::env::temp_dir().join("nh_io_stream_save_test");
    std::fs::create_dir_all(&dir).unwrap();
    for (i, file) in cases.iter().enumerate() {
        let expected = to_bytes(&file.json, &file.bin).unwrap();
        let path = dir.join(format!("case{i}.glb"));
        save(file, &path).unwrap();
        let got = std::fs::read(&path).unwrap();
        assert_eq!(
            got, expected,
            "流式落盘与 to_bytes 必须逐字节相同（case {i}）"
        );
        let _ = std::fs::remove_file(&path);
    }
    // 落盘产物必须能被重新解析（块头/长度字段自洽）
    let path = dir.join("roundtrip.glb");
    save(&cases[0], &path).unwrap();
    let back = GlbFile::from_bytes(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(back.bin.len(), cases[0].bin.len());
    assert_eq!(back.json["asset"]["version"], json!("2.0"));
    let _ = std::fs::remove_file(&path);
}

/// P3-0 ②：口径标记必须能落盘再读回，且不破坏已有 `extras`。
#[test]
fn morph_calibration_stamp_roundtrip_keeps_existing_extras() {
    let mut file = fixture();
    file.json["extras"] = json!({ "keep": 1 });
    assert!(read_morph_calibration(&file).is_none(), "未打标时应为空");

    stamp_morph_calibration(&mut file, 47, 5, 52);
    let cal = read_morph_calibration(&file).expect("打标后必须能读到");
    assert_eq!(cal["basis"], json!("asset_morph_targets"));
    assert_eq!(cal["aligned"], json!(47));
    assert_eq!(cal["floored"], json!(5));
    assert_eq!(cal["channels"], json!(52));
    assert_eq!(
        file.json["extras"]["keep"],
        json!(1),
        "已有 extras 不得被覆盖"
    );

    // 再打一次以本次为准，不叠加历史值
    stamp_morph_calibration(&mut file, 50, 2, 52);
    assert_eq!(read_morph_calibration(&file).unwrap()["aligned"], json!(50));

    // P3-0 ②：改成「原样搬自美术资产」的标记后，不得残留上一轮的 aligned 计数
    stamp_art_morphs(&mut file, 52);
    let art = read_morph_calibration(&file).expect("打标后必须能读到");
    assert_eq!(art["basis"], json!("art_authored"));
    assert_eq!(art["aligned"], json!(0));
    assert_eq!(art["order"], json!(["as_is"]));
    assert_eq!(
        file.json["extras"]["keep"],
        json!(1),
        "已有 extras 仍不得被覆盖"
    );

    // 过一遍二进制往返：标记必须真的写进磁盘产物（当前是 art_authored 口径）
    let bytes = to_bytes(&file.json, &file.bin).unwrap();
    let back = GlbFile::from_bytes(&bytes).unwrap();
    assert_eq!(
        read_morph_calibration(&back).map(|c| c["basis"].clone()),
        Some(json!("art_authored"))
    );
}

// ---------------------------------------------------------------------------
// 多 mesh 资产的全资产顶点域切段注入
//
// mote3 这类资产把 body / 眼球 / 牙齿拆成多个 mesh，导入侧合并成一条 LOD 域
// （66114 顶点），而 morph delta 也按全域生成；写盘侧单个 mesh 只有自己的
// 顶点数（body 15916），直接注入会报「primitive 顶点合计与 morph 长度不一致」。
// ---------------------------------------------------------------------------

/// 三网格资产，共用一条 8 顶点的合并域：body(3+2) + eye_l(2) + teeth(1)。
fn multi_mesh_fixture() -> GlbFile {
    let bin = vec![0u8; 4 * 16 * 4];
    let json = json!({
        "asset": { "version": "2.0", "generator": "test" },
        "scene": 0,
        "scenes": [{ "nodes": [0, 1, 2] }],
        "nodes": [
            { "name": "body", "mesh": 0 },
            { "name": "eye_l", "mesh": 1 },
            { "name": "teeth", "mesh": 2 }
        ],
        "meshes": [
            { "name": "body", "primitives": [
                { "attributes": { "POSITION": 1 }, "material": 0 },
                { "attributes": { "POSITION": 2 }, "material": 1 }
            ]},
            { "name": "eye_l", "primitives": [
                { "attributes": { "POSITION": 3 }, "material": 2 }
            ]},
            { "name": "teeth", "primitives": [
                { "attributes": { "POSITION": 4 }, "material": 3 }
            ]}
        ],
        "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": bin.len() }],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 4, "type": "MAT4" },
            { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [0,0,0] },
            { "bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3", "min": [0,0,0], "max": [0,0,0] },
            { "bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3", "min": [0,0,0], "max": [0,0,0] },
            { "bufferView": 0, "componentType": 5126, "count": 1, "type": "VEC3", "min": [0,0,0], "max": [0,0,0] }
        ],
        "buffers": [{ "byteLength": bin.len() }]
    });
    GlbFile {
        json,
        bin,
        version: 2,
    }
}

/// 全域形态键：只有 `[from, to)` 段带非零位移，其余顶点保持 0。
fn domain_targets(domain: usize, from: usize, to: usize) -> Vec<nh_mesh::MorphTarget> {
    let mut t = nh_mesh::MorphTarget::new("jawOpen", domain);
    for i in from..to {
        t.deltas[i].position = Vec3::new(0.001 * (i as f32 + 1.0), 0.0, 0.0);
    }
    vec![t]
}

#[test]
fn mesh_vertex_total_and_offsets_follow_mesh_order() {
    let file = multi_mesh_fixture();
    assert_eq!(mesh_vertex_total(&file, 0), Some(5));
    assert_eq!(mesh_vertex_total(&file, 1), Some(2));
    assert_eq!(mesh_vertex_total(&file, 2), Some(1));
    assert_eq!(mesh_vertex_offsets(&file), vec![(0, 0), (1, 5), (2, 7)]);
}

#[test]
fn morph_domain_injects_only_the_body_segment() {
    let file = multi_mesh_fixture();
    let targets = domain_targets(8, 0, 5);
    let out = inject_morph_targets_for_mesh_in_domain(&file, 0, &targets, 0).unwrap();

    let prims = out.json["meshes"][0]["primitives"].as_array().unwrap();
    assert_eq!(prims[0]["targets"].as_array().unwrap().len(), 1);
    assert_eq!(prims[1]["targets"].as_array().unwrap().len(), 1);

    let acc0 = prims[0]["targets"][0]["POSITION"].as_u64().unwrap() as usize;
    let acc1 = prims[1]["targets"][0]["POSITION"].as_u64().unwrap() as usize;
    // 两个 primitive 各自只拿到自己那段，顶点数没有被撑成全资产域
    assert_eq!(out.json["accessors"][acc0]["count"], json!(3));
    assert_eq!(out.json["accessors"][acc1]["count"], json!(2));
    // 且切段位置正确：第 3 个顶点（0.003）落在 prim0，第 4 个（0.004）落在 prim1
    assert!((out.json["accessors"][acc0]["max"][0].as_f64().unwrap() - 0.003).abs() < 1e-9);
    assert!((out.json["accessors"][acc1]["min"][0].as_f64().unwrap() - 0.004).abs() < 1e-9);
    // 眼球 / 牙齿网格不得被写入形态键
    assert!(out.json["meshes"][1]["primitives"][0]
        .get("targets")
        .is_none());
    assert!(out.json["meshes"][2]["primitives"][0]
        .get("targets")
        .is_none());
}

#[test]
fn morph_domain_infers_segment_from_delta_span() {
    let file = multi_mesh_fixture();
    // 位移只落在眼球段 [5, 7)：自动推断应把这段接到 mesh1 上
    let targets = domain_targets(8, 5, 7);
    let out = inject_morph_targets_for_mesh_from_domain(&file, 1, &targets).unwrap();
    let prim = &out.json["meshes"][1]["primitives"][0];
    let acc = prim["targets"][0]["POSITION"].as_u64().unwrap() as usize;
    assert_eq!(out.json["accessors"][acc]["count"], json!(2));
    assert!((out.json["accessors"][acc]["min"][0].as_f64().unwrap() - 0.006).abs() < 1e-9);
    assert!(out.json["meshes"][0]["primitives"][0]
        .get("targets")
        .is_none());
}

#[test]
fn morph_domain_rejects_misplaced_segment() {
    let file = multi_mesh_fixture();
    let targets = domain_targets(8, 0, 5);
    // 起点给成 2：不越界，但 index 0/1 的非零位移落到段外，必须拒绝而不是错位注入
    let err = inject_morph_targets_for_mesh_in_domain(&file, 0, &targets, 2).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("之外仍有"),
        "错误信息应指出段外非零 delta：{msg}"
    );
}

#[test]
fn morph_domain_rejects_segment_out_of_bounds() {
    let file = multi_mesh_fixture();
    let targets = domain_targets(8, 0, 5);
    // body 5 顶点却给眼球段起点 5：切段一路顶到 10 > 8
    let err = inject_morph_targets_for_mesh_in_domain(&file, 0, &targets, 5).unwrap_err();
    assert!(
        err.to_string().contains("越出全资产域"),
        "越界必须报错：{err}"
    );
}

#[test]
fn morph_domain_rejects_delta_spanning_mesh_boundary() {
    let file = multi_mesh_fixture();
    // 位移横跨 body/eye 边界 [4, 6)：任何单网格段都装不下，自动推断必须报错
    let targets = domain_targets(8, 4, 6);
    let err = inject_morph_targets_for_mesh_from_domain(&file, 0, &targets).unwrap_err();
    assert!(
        err.to_string().contains("拒绝错位注入"),
        "跨界位移必须报错：{err}"
    );
}

#[test]
fn morph_domain_guards_the_tail_mesh() {
    let file = multi_mesh_fixture();
    // 末段（teeth，offset 7）拿到的是眼球段的位移：段外非零必须拦住
    let targets = domain_targets(8, 5, 7);
    let err = inject_morph_targets_for_mesh_in_domain(&file, 2, &targets, 7).unwrap_err();
    assert!(
        err.to_string().contains("之外仍有"),
        "末段错位同样必须报错：{err}"
    );
}

// ---------------------------------------------------------------------------
// 多 mesh 分段注入（inject_morph_targets_by_mesh_domain）
// 背景：mote3 这类资产 body/衣饰/眼球/牙齿共用一副 skin，导入侧 LOD 顶点域是全资产合计，
// 捏脸键只落 body 段、体型键会渗到服装/眼球段 —— 每个源网格各拿自己那段才不「段外非零」。
// ---------------------------------------------------------------------------

fn two_keys() -> Vec<nh_mesh::MorphTarget> {
    let mut jaw = nh_mesh::MorphTarget::new("jawOpen", 8);
    for i in 0..5 {
        jaw.deltas[i].position = Vec3::new(0.001 * (i as f32 + 1.0), 0.0, 0.0);
    }
    let mut eye = nh_mesh::MorphTarget::new("eyeLookDown", 8);
    for i in 5..8 {
        eye.deltas[i].position = Vec3::new(0.002, 0.0, 0.0);
    }
    vec![jaw, eye]
}

fn mesh_slot_names(file: &GlbFile, mesh: usize) -> Vec<String> {
    file.json["meshes"][mesh]["extras"]["targetNames"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|v| v.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn morph_by_mesh_domain_gives_each_mesh_its_own_segment() {
    let file = multi_mesh_fixture();
    let out =
        inject_morph_targets_by_mesh_domain(&file, &two_keys(), &[(0, 0, 5), (1, 5, 2), (2, 7, 1)])
            .unwrap();

    // body 只拿 jawOpen（eyeLookDown 在 body 段全零，跳过，不白占槽位）
    assert_eq!(mesh_slot_names(&out, 0), vec!["jawOpen"]);
    assert_eq!(mesh_slot_names(&out, 1), vec!["eyeLookDown"]);
    assert_eq!(mesh_slot_names(&out, 2), vec!["eyeLookDown"]);

    // 每个 primitive 的 morph 长度按**本网格**顶点数，而不是全资产域 8
    let prims0 = out.json["meshes"][0]["primitives"].as_array().unwrap();
    let acc0 = prims0[0]["targets"][0]["POSITION"].as_u64().unwrap() as usize;
    let acc1 = prims0[1]["targets"][0]["POSITION"].as_u64().unwrap() as usize;
    assert_eq!(out.json["accessors"][acc0]["count"], json!(3));
    assert_eq!(out.json["accessors"][acc1]["count"], json!(2));
    // 切段位置对得上：body 段第 1 个顶点 0.001、第 5 个顶点 0.005
    assert!((out.json["accessors"][acc0]["min"][0].as_f64().unwrap() - 0.001).abs() < 1e-9);
    assert!((out.json["accessors"][acc1]["max"][0].as_f64().unwrap() - 0.005).abs() < 1e-9);
    // 眼球 / 牙齿各只拿到自己那 2 / 1 个顶点
    let eye_acc = out.json["meshes"][1]["primitives"][0]["targets"][0]["POSITION"]
        .as_u64()
        .unwrap() as usize;
    assert_eq!(out.json["accessors"][eye_acc]["count"], json!(2));
    let teeth_acc = out.json["meshes"][2]["primitives"][0]["targets"][0]["POSITION"]
        .as_u64()
        .unwrap() as usize;
    assert_eq!(out.json["accessors"][teeth_acc]["count"], json!(1));
}

#[test]
fn morph_by_mesh_domain_skips_segments_without_delta() {
    let file = multi_mesh_fixture();
    // 只有 body 段非零：眼球 / 牙齿不得被写入空 target
    let targets = domain_targets(8, 0, 5);
    let out =
        inject_morph_targets_by_mesh_domain(&file, &targets, &[(0, 0, 5), (1, 5, 2), (2, 7, 1)])
            .unwrap();
    assert_eq!(mesh_slot_names(&out, 0), vec!["jawOpen"]);
    assert!(out.json["meshes"][1]["primitives"][0]
        .get("targets")
        .is_none());
    assert!(out.json["meshes"][2]["primitives"][0]
        .get("targets")
        .is_none());
    assert!(out.json["meshes"][1].get("weights").is_none());
}

#[test]
fn morph_by_mesh_domain_rejects_broken_layout() {
    let file = multi_mesh_fixture();
    // 眼球段起点给成 4（与 body 段 [0,5) 重叠）：断裂必须拒绝，不能靠猜
    let err =
        inject_morph_targets_by_mesh_domain(&file, &two_keys(), &[(0, 0, 5), (1, 4, 2), (2, 7, 1)])
            .unwrap_err();
    assert!(
        err.to_string().contains("断裂"),
        "布局重叠必须报断裂：{err}"
    );
}

#[test]
fn morph_by_mesh_domain_rejects_domain_length_mismatch() {
    let file = multi_mesh_fixture();
    // 布局合计 8，但 morph 只有 7 个顶点：口径不一致直接拒绝
    let mut targets = two_keys();
    for t in &mut targets {
        t.deltas.truncate(7);
    }
    let err =
        inject_morph_targets_by_mesh_domain(&file, &targets, &[(0, 0, 5), (1, 5, 2), (2, 7, 1)])
            .unwrap_err();
    assert!(
        err.to_string().contains("与全资产域"),
        "域长度不符必须报错：{err}"
    );
}

#[test]
fn morph_by_mesh_domain_rejects_mesh_count_mismatch() {
    let file = multi_mesh_fixture();
    // 布局说眼球段 3 个顶点，实测 2 个：切段位置一定是错的，必须拦
    let err =
        inject_morph_targets_by_mesh_domain(&file, &two_keys(), &[(0, 0, 5), (1, 5, 3), (2, 8, 0)])
            .unwrap_err();
    assert!(
        err.to_string().contains("与顶点域布局"),
        "顶点口径不符必须报错：{err}"
    );
}

#[test]
fn morph_by_mesh_domain_keeps_all_keys_when_weights_animated() {
    let mut file = multi_mesh_fixture();
    // 资产带 weights 轨时各网格必须同一套键，否则同一 arity 的重采样互相打架
    file.json["accessors"].as_array_mut().unwrap().push(json!({
        "bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR"
    }));
    file.json["accessors"].as_array_mut().unwrap().push(json!({
        "bufferView": 0, "componentType": 5126, "count": 0, "type": "SCALAR"
    }));
    file.json["animations"] = json!([{
        "samplers": [{ "input": 5, "output": 6 }],
        "channels": [{ "sampler": 0, "target": { "node": 0, "path": "weights" } }]
    }]);

    let out =
        inject_morph_targets_by_mesh_domain(&file, &two_keys(), &[(0, 0, 5), (1, 5, 2), (2, 7, 1)])
            .unwrap();

    for mi in 0..3 {
        assert_eq!(
            mesh_slot_names(&out, mi),
            vec!["jawOpen", "eyeLookDown"],
            "带 weights 轨时 mesh{mi} 必须拿到全键"
        );
    }
}
