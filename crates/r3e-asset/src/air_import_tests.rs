use super::*;

const CUBE_JSON: &[u8] = include_bytes!("../tests/fixtures/air/cube.air.json");
const CUBE_BIN: &[u8] = include_bytes!("../tests/fixtures/air/cube.air.bin");
const QUAD_JSON: &[u8] = include_bytes!("../tests/fixtures/air/quad.air.json");
const QUAD_BIN: &[u8] = include_bytes!("../tests/fixtures/air/quad.air.bin");

/// 2x2 纯红 PNG（74 字节），用来验证内嵌贴图真能解出像素。
const TINY_PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEUlEQVR4nGP4z8DwH4QZYAwAR8oH+WdZbrcAAAAASUVORK5CYII=";

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/air")
        .join(name)
}

/// 最小合法 AIR 文档（单三角形、单材质、无骨骼）。
fn minimal_doc() -> serde_json::Value {
    serde_json::json!({
        "format": "air",
        "air_version": 1,
        "generator": "tests",
        "source": { "path": "tri.glb", "container": "glb", "bytes": 10 },
        "units": {
            "meters_per_unit": 1.0,
            "up_axis": "+Y",
            "front_axis": "+Z",
            "right_axis": "+X",
            "uv_origin": "top-left",
            "winding": "ccw"
        },
        "nodes": [{
            "index": 0, "name": "Tri", "path": "Tri",
            "position": [0.0, 0.0, 0.0],
            "rotation": [0.0, 0.0, 0.0, 1.0],
            "scale": [1.0, 1.0, 1.0],
            "mesh": 0
        }],
        "meshes": [{
            "name": "Tri",
            "node": "Tri",
            "positions": [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            "normals": [[0.0, 0.0, 1.0], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0]],
            "uvs": [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            "indices": [0u32, 1, 2],
            "material_parts": [{
                "material": 0, "material_name": "Mat",
                "triangle_offset": 0, "triangle_count": 1
            }],
            "aabb_min": [0.0, 0.0, 0.0],
            "aabb_max": [1.0, 1.0, 0.0],
            "source_vertex_count": 3,
            "source_face_count": 1,
            "source_triangle_count": 1
        }],
        "materials": [{
            "index": 0, "name": "Mat",
            "base_color": [1.0, 1.0, 1.0, 1.0],
            "metallic": 0.0, "roughness": 0.5
        }],
        "textures": [],
        "skins": [],
        "animations": [],
        "stats": {
            "node_count": 1, "mesh_count": 1,
            "vertex_count": 3, "triangle_count": 1,
            "material_count": 1, "texture_count": 0,
            "skin_count": 0, "joint_count": 0,
            "animation_count": 0, "geometry_bytes": 108
        },
        "issues": []
    })
}

fn doc_json_bytes(value: &serde_json::Value) -> Vec<u8> {
    serde_json::to_vec_pretty(value).expect("序列化测试文档")
}

/// 按 AIRB v1 布局打一个包；`blob` 由调用方按 6 段顺序拼好。
fn build_airb(meta_json: &str, blob: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(AIRB_HEADER_LEN + meta_json.len() + blob.len());
    out.extend_from_slice(&AIRB_MAGIC);
    out.extend_from_slice(&AIRB_VERSION.to_le_bytes());
    out.extend_from_slice(&(meta_json.len() as u32).to_le_bytes());
    out.extend_from_slice(&(blob.len() as u64).to_le_bytes());
    out.extend_from_slice(meta_json.as_bytes());
    out.extend_from_slice(blob);
    out
}

/// 把最小文档改造成 AIRB 的 meta（几何数组清空，只留 span）。
fn minimal_meta(blob_len: u64) -> serde_json::Value {
    let mut doc = minimal_doc();
    let mesh = doc["meshes"][0].as_object_mut().unwrap();
    for key in ["positions", "normals", "uvs", "indices"] {
        mesh.insert(key.to_string(), serde_json::json!([]));
    }
    serde_json::json!({
        "format": "airb",
        "airb_version": 1,
        "blob_bytes": blob_len,
        "meshes": [{
            "positions": { "offset": 0, "count": 3 },
            "normals": { "offset": 36, "count": 3 },
            "uvs": { "offset": 72, "count": 3 },
            "indices": { "offset": 96, "count": 3 },
            "joints": { "offset": 108, "count": 0 },
            "weights": { "offset": 108, "count": 0 }
        }],
        "air": doc
    })
}

/// 按 minimal_meta 的 span 布局拼 blob：positions(36) + normals(36) + uvs(24) + indices(12)。
fn minimal_blob() -> Vec<u8> {
    let mut blob = Vec::new();
    for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        for v in p {
            blob.extend_from_slice(&v.to_le_bytes());
        }
    }
    for _ in 0..3 {
        for v in [0.0f32, 0.0, 1.0] {
            blob.extend_from_slice(&v.to_le_bytes());
        }
    }
    for uv in [[0.0f32, 0.0], [1.0, 0.0], [0.0, 1.0]] {
        for v in uv {
            blob.extend_from_slice(&v.to_le_bytes());
        }
    }
    for i in [0u32, 1, 2] {
        blob.extend_from_slice(&i.to_le_bytes());
    }
    blob
}

// ---- 正向：真实样本 ----

#[test]
fn air_json_real_fixture_parses_and_converts() {
    let doc = parse_json_doc(CUBE_JSON).expect("cube.air.json 必须能解析");
    assert_eq!(doc.format, AIR_FORMAT_TAG);
    assert!(doc.air_version <= AIR_VERSION);
    assert_eq!(doc.meshes.len(), 1);
    assert_eq!(doc.nodes.len(), 2);
    assert_eq!(doc.materials.len(), 1);

    let entry = to_asset_entry(&doc, AssetId::from_path("cube"), "cube.air.json", None);
    assert_eq!(entry.meshes.len(), 1);
    let mesh = &entry.meshes[0];
    assert_eq!(mesh.vertex_count(), 8);
    assert_eq!(mesh.triangle_count(), 12);
    assert_eq!(mesh.normals.len(), mesh.positions.len());
    assert_eq!(mesh.uvs.len(), mesh.positions.len());
    assert!(mesh.positions.iter().flatten().all(|v| v.is_finite()));
    // 顶点已是世界空间：AABB 必须与文件中给出的一致。
    assert!((mesh.aabb_min[0] - doc.meshes[0].aabb_min[0]).abs() < 1e-6);
    assert!((mesh.aabb_max[1] - doc.meshes[0].aabb_max[1]).abs() < 1e-6);
    // 材质 / 贴图下标必须对齐（渲染靠 (asset, index) 取值）。
    assert_eq!(entry.materials.len(), 1);
    assert_eq!(entry.materials[0].base_color_texture, Some(0));
    assert_eq!(entry.textures.len(), 1);
    assert_eq!(entry.textures[0].index, 0);
    // 节点反向引用：mesh 0 挂在某个节点上，node_local_matrix 不应是 NaN。
    assert!(entry.meshes.iter().all(|m| m
        .node_local_matrix
        .iter()
        .flatten()
        .all(|v| v.is_finite())));
}

#[test]
fn airb_real_fixture_matches_json_fixture() {
    let from_json = parse_json_doc(CUBE_JSON).expect("解析 JSON 样本");
    let from_bin = parse_airb(CUBE_BIN).expect("解析 AIRB 样本");
    assert_eq!(from_bin.meshes.len(), from_json.meshes.len());
    let a = &from_bin.meshes[0];
    let b = &from_json.meshes[0];
    assert_eq!(
        a.positions, b.positions,
        "AIRB 的 positions 必须与 JSON 完全一致"
    );
    assert_eq!(a.normals, b.normals, "AIRB 的 normals 必须与 JSON 完全一致");
    assert_eq!(a.uvs, b.uvs, "AIRB 的 uvs 必须与 JSON 完全一致");
    assert_eq!(a.indices, b.indices, "AIRB 的 indices 必须与 JSON 完全一致");
    assert_eq!(a.material_parts.len(), b.material_parts.len());
    assert_eq!(from_bin.nodes.len(), from_json.nodes.len());
    assert_eq!(from_bin.materials.len(), from_json.materials.len());
}

#[test]
fn quad_fixtures_parse_in_both_formats() {
    let json = parse_json_doc(QUAD_JSON).expect("quad.air.json 必须能解析");
    let bin = parse_airb(QUAD_BIN).expect("quad.air.bin 必须能解析");
    assert_eq!(json.meshes[0].positions, bin.meshes[0].positions);
    assert!(json.meshes[0].indices.len() % 3 == 0);
}

#[test]
fn parse_bytes_dispatches_by_content_not_extension() {
    assert!(matches!(
        parse_bytes(CUBE_BIN).map(|d| d.meshes.len()),
        Ok(1)
    ));
    assert!(matches!(
        parse_bytes(CUBE_JSON).map(|d| d.meshes.len()),
        Ok(1)
    ));
    assert!(looks_like_airb(CUBE_BIN));
    assert!(!looks_like_airb(CUBE_JSON));
    assert!(looks_like_air_json(CUBE_JSON));
    // 前置 BOM + 空白也要认。
    let mut with_bom = b"\xEF\xBB\xBF  ".to_vec();
    with_bom.extend_from_slice(CUBE_JSON);
    assert!(looks_like_air_json(&with_bom));
}

#[test]
fn synthetic_airb_roundtrips_through_blob() {
    let blob = minimal_blob();
    let meta = minimal_meta(blob.len() as u64);
    let bytes = build_airb(&serde_json::to_string(&meta).unwrap(), &blob);
    let doc = parse_airb(&bytes).expect("合成 AIRB 必须能解析");
    assert_eq!(doc.meshes[0].positions.len(), 3);
    assert_eq!(doc.meshes[0].normals[0], [0.0, 0.0, 1.0]);
    assert_eq!(doc.meshes[0].uvs[1], [1.0, 0.0]);
    assert_eq!(doc.meshes[0].indices, vec![0, 1, 2]);
}

#[test]
fn embedded_texture_base64_decodes_to_pixels() {
    let mut doc = minimal_doc();
    doc["materials"][0]["base_color_texture"] = serde_json::json!(0);
    doc["textures"] = serde_json::json!([{
        "index": 0,
        "name": "checker.png",
        "slot": "baseColorTexture",
        "mime_type": "image/png",
        "width": 2,
        "height": 2,
        "bytes": 74,
        "embedded": true,
        "data_base64": TINY_PNG_BASE64
    }]);
    let parsed = parse_json_doc(&doc_json_bytes(&doc)).expect("带内嵌贴图的文档必须能解析");
    let entry = to_asset_entry(&parsed, AssetId::from_path("tex"), "tex.air.json", None);
    let image = entry.textures[0]
        .image
        .as_ref()
        .expect("内嵌 PNG 必须被解码成像素");
    assert_eq!((image.width, image.height), (2, 2));
    assert!(image.is_valid());
    assert_eq!(entry.textures[0].content_bytes, 74);
    assert_eq!(entry.materials[0].textures.len(), 1);
    assert_eq!(entry.materials[0].base_color_texture, Some(0));
}

#[test]
fn base64_decoder_handles_padding_and_safe_alphabet() {
    assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello".to_vec());
    assert_eq!(decode_base64("aGVsbG8").unwrap(), b"hello".to_vec());
    assert_eq!(decode_base64("_-8=").unwrap(), vec![0xFF, 0xEF]);
    assert!(decode_base64("a$b").is_err());
}

// ---- 负例：AIRB ----

#[test]
fn airb_rejects_bad_magic() {
    let mut bytes = CUBE_BIN.to_vec();
    bytes[..4].copy_from_slice(b"XXXX");
    match parse_bytes(&bytes) {
        // 改坏 magic 后不再是 AIRB，也不是 JSON —— 必须明确报 UnknownFormat。
        Err(AirLoadError::UnknownFormat) => {}
        other => panic!("坏 magic 必须报错，实际 {other:?}"),
    }
    match parse_airb(&bytes) {
        Err(AirLoadError::BadMagic { found }) => assert_eq!(&found, b"XXXX"),
        other => panic!("坏 magic 必须报 BadMagic，实际 {other:?}"),
    }
}

#[test]
fn airb_rejects_truncated_header() {
    match parse_airb(&CUBE_BIN[..10]) {
        Err(AirLoadError::Truncated { needed, available }) => {
            assert_eq!(needed, AIRB_HEADER_LEN);
            assert_eq!(available, 10);
        }
        other => panic!("头部截断必须报 Truncated，实际 {other:?}"),
    }
}

#[test]
fn airb_rejects_truncated_blob() {
    let cut = CUBE_BIN.len() - 32;
    match parse_airb(&CUBE_BIN[..cut]) {
        Err(AirLoadError::Truncated { needed, available }) => {
            assert_eq!(needed, CUBE_BIN.len());
            assert_eq!(available, cut);
        }
        other => panic!("blob 截断必须报 Truncated，实际 {other:?}"),
    }
}

#[test]
fn airb_rejects_version_mismatch() {
    let mut bytes = CUBE_BIN.to_vec();
    bytes[4..8].copy_from_slice(&99u32.to_le_bytes());
    match parse_airb(&bytes) {
        Err(AirLoadError::UnsupportedVersion {
            kind,
            found,
            supported,
        }) => {
            assert_eq!(kind, "AIRB 容器");
            assert_eq!(found, 99);
            assert_eq!(supported, AIRB_VERSION);
        }
        other => panic!("版本不符必须报错，实际 {other:?}"),
    }
}

#[test]
fn airb_rejects_span_count_mismatch() {
    let blob = minimal_blob();
    let mut meta = minimal_meta(blob.len() as u64);
    meta["meshes"] = serde_json::json!([]);
    let bytes = build_airb(&serde_json::to_string(&meta).unwrap(), &blob);
    match parse_airb(&bytes) {
        Err(AirLoadError::SpanCountMismatch { spans, meshes }) => {
            assert_eq!(spans, 0);
            assert_eq!(meshes, 1);
        }
        other => panic!("span 数量不一致必须报错，实际 {other:?}"),
    }
}

#[test]
fn airb_rejects_blob_length_mismatch() {
    let blob = minimal_blob();
    let mut meta = minimal_meta(blob.len() as u64 + 8);
    meta["blob_bytes"] = serde_json::json!(blob.len() as u64 + 8);
    let bytes = build_airb(&serde_json::to_string(&meta).unwrap(), &blob);
    // 头部 blob_len 由 build_airb 按实际长度写，与 meta 声明不一致。
    match parse_airb(&bytes) {
        Err(AirLoadError::BlobLengthMismatch { header, meta }) => {
            assert_eq!(header, blob.len() as u64);
            assert_eq!(meta, blob.len() as u64 + 8);
        }
        other => panic!("blob 长度不一致必须报错，实际 {other:?}"),
    }
}

#[test]
fn airb_rejects_span_out_of_bounds() {
    let blob = minimal_blob();
    let mut meta = minimal_meta(blob.len() as u64);
    meta["meshes"][0]["positions"] = serde_json::json!({ "offset": 4096, "count": 3 });
    let bytes = build_airb(&serde_json::to_string(&meta).unwrap(), &blob);
    match parse_airb(&bytes) {
        Err(AirLoadError::SpanOutOfBounds {
            mesh,
            section,
            needed,
            blob_len,
        }) => {
            assert_eq!(mesh, 0);
            assert_eq!(section, "positions");
            assert_eq!(needed, 4096 + 36);
            assert_eq!(blob_len, blob.len());
        }
        other => panic!("span 越界必须报错，实际 {other:?}"),
    }
}

#[test]
fn airb_rejects_wrong_meta_format_tag() {
    let blob = minimal_blob();
    let mut meta = minimal_meta(blob.len() as u64);
    meta["format"] = serde_json::json!("air");
    let bytes = build_airb(&serde_json::to_string(&meta).unwrap(), &blob);
    match parse_airb(&bytes) {
        Err(AirLoadError::Invalid(message)) => {
            assert!(message.contains("airb"), "{message}");
        }
        other => panic!("format 标记不符必须报错，实际 {other:?}"),
    }
}

#[test]
fn airb_rejects_unsupported_air_version_in_meta() {
    let blob = minimal_blob();
    let mut meta = minimal_meta(blob.len() as u64);
    meta["air"]["air_version"] = serde_json::json!(3);
    let bytes = build_airb(&serde_json::to_string(&meta).unwrap(), &blob);
    match parse_airb(&bytes) {
        Err(AirLoadError::UnsupportedVersion { kind, found, .. }) => {
            assert_eq!(kind, "AIR");
            assert_eq!(found, 3);
        }
        other => panic!("AIR 版本不符必须报错，实际 {other:?}"),
    }
}

#[test]
fn airb_rejects_missing_required_meta_field() {
    let blob = minimal_blob();
    let mut meta = minimal_meta(blob.len() as u64);
    meta.as_object_mut().unwrap().remove("blob_bytes");
    let bytes = build_airb(&serde_json::to_string(&meta).unwrap(), &blob);
    match parse_airb(&bytes) {
        Err(AirLoadError::MetaJson(message)) => {
            assert!(message.contains("blob_bytes"), "{message}");
        }
        other => panic!("缺字段必须报 MetaJson，实际 {other:?}"),
    }
}

// ---- 负例：AIR JSON ----

#[test]
fn air_json_rejects_missing_field() {
    let mut doc = minimal_doc();
    doc.as_object_mut().unwrap().remove("units");
    match parse_json_doc(&doc_json_bytes(&doc)) {
        Err(AirLoadError::MetaJson(message)) => assert!(message.contains("units"), "{message}"),
        other => panic!("缺 units 必须报字段缺失，实际 {other:?}"),
    }
}

#[test]
fn air_json_rejects_missing_mesh_field() {
    let mut doc = minimal_doc();
    doc["meshes"][0].as_object_mut().unwrap().remove("aabb_min");
    match parse_json_doc(&doc_json_bytes(&doc)) {
        Err(AirLoadError::MetaJson(message)) => {
            assert!(message.contains("aabb_min"), "{message}")
        }
        other => panic!("缺 aabb_min 必须报错，实际 {other:?}"),
    }
}

#[test]
fn air_json_rejects_unsupported_version() {
    let mut doc = minimal_doc();
    doc["air_version"] = serde_json::json!(3);
    match parse_json_doc(&doc_json_bytes(&doc)) {
        Err(AirLoadError::UnsupportedVersion { kind, found, .. }) => {
            assert_eq!(kind, "AIR");
            assert_eq!(found, 3);
        }
        other => panic!("版本不符必须报错，实际 {other:?}"),
    }
}

#[test]
fn air_json_rejects_wrong_format_tag() {
    let mut doc = minimal_doc();
    doc["format"] = serde_json::json!("gltf");
    match parse_json_doc(&doc_json_bytes(&doc)) {
        Err(AirLoadError::Invalid(message)) => assert!(message.contains("format"), "{message}"),
        other => panic!("format 不符必须报错，实际 {other:?}"),
    }
}

#[test]
fn air_json_rejects_index_out_of_range() {
    let mut doc = minimal_doc();
    doc["meshes"][0]["indices"] = serde_json::json!([0, 1, 9]);
    match parse_json_doc(&doc_json_bytes(&doc)) {
        Err(AirLoadError::Invalid(message)) => assert!(message.contains("越界"), "{message}"),
        other => panic!("索引越界必须报错，实际 {other:?}"),
    }
}

#[test]
fn air_json_rejects_bad_material_part_range() {
    let mut doc = minimal_doc();
    doc["meshes"][0]["material_parts"][0]["triangle_count"] = serde_json::json!(5);
    match parse_json_doc(&doc_json_bytes(&doc)) {
        Err(AirLoadError::Invalid(message)) => {
            assert!(message.contains("分区"), "{message}")
        }
        other => panic!("分区越界必须报错，实际 {other:?}"),
    }
}

#[test]
fn air_json_rejects_unknown_animation_property() {
    let mut doc = minimal_doc();
    doc["animations"] = serde_json::json!([{
        "name": "Walk",
        "duration": 1.0,
        "tracks": [{
            "node": 0,
            "property": "morph",
            "times": [0.0],
            "values": [[0.0, 0.0, 0.0, 0.0]]
        }]
    }]);
    match parse_json_doc(&doc_json_bytes(&doc)) {
        Err(AirLoadError::Invalid(message)) => assert!(message.contains("morph"), "{message}"),
        other => panic!("未知动画属性必须报错，实际 {other:?}"),
    }
}

#[test]
fn air_json_rejects_empty_and_garbage() {
    assert!(matches!(parse_bytes(&[]), Err(AirLoadError::Empty)));
    assert!(matches!(
        parse_bytes(b"hello world"),
        Err(AirLoadError::UnknownFormat)
    ));
    assert!(matches!(
        parse_bytes(b"{ not json"),
        Err(AirLoadError::MetaJson(_))
    ));
}

// ---- 转换：动画 / 骨骼 ----

#[test]
fn animations_become_engine_tracks_with_union_timeline() {
    let mut doc = minimal_doc();
    doc["animations"] = serde_json::json!([{
        "name": "Slide",
        "duration": 2.0,
        "tracks": [
            {
                "node": 0,
                "property": "translation",
                "times": [0.0, 2.0],
                "values": [[0.0, 0.0, 0.0, 0.0], [2.0, 0.0, 0.0, 0.0]]
            },
            {
                "node": 0,
                "property": "rotation",
                "times": [1.0, 2.0],
                // 90° 绕 Y：w = cos45° = FRAC_1_SQRT_2（写成精确常量，避开 clippy 近似值告警）
                "values": [[0.0, 0.0, 0.0, 1.0], [
                   0.0,
                   std::f64::consts::FRAC_1_SQRT_2,
                   0.0,
                   std::f64::consts::FRAC_1_SQRT_2
               ]]
            }
        ]
    }]);
    let parsed = parse_json_doc(&doc_json_bytes(&doc)).expect("动画文档必须能解析");
    let entry = to_asset_entry(&parsed, AssetId::from_path("anim"), "anim.air.json", None);
    assert_eq!(entry.animations.len(), 1);
    let clip = &entry.animations[0];
    assert_eq!(clip.name, "Slide");
    assert!((clip.duration - 2.0).abs() < 1e-6);
    assert_eq!(clip.tracks.len(), 1, "同一节点的三条轨道必须合并成一条");
    let track = &clip.tracks[0];
    assert_eq!(track.node_index, 0);
    assert_eq!(track.node_path, "Tri");
    // 时间轴取并集：0 / 1 / 2
    assert_eq!(track.keys.len(), 3);
    assert!((track.keys[1].time - 1.0).abs() < 1e-6);
    // t=1 只有平移的关键帧端点插值（0→2 的中点 = 1）
    assert!((track.keys[1].position.x - 1.0).abs() < 1e-5);
    // t=1 还没有旋转关键帧的中段值，取首帧姿态
    assert!((track.keys[1].rotation.w - 1.0).abs() < 1e-5);
    // t=2 旋转到 90°（w ≈ 0.7071）
    assert!((track.keys[2].rotation.w - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4);
}

#[test]
fn animation_notifies_absorbed_from_nested_air_schema() {
    let mut doc = minimal_doc();
    doc["animations"] = serde_json::json!([{
        "name": "Clip",
        "duration": 1.0,
        "tracks": [],
        "notifies": [
            {
                "time": 0.25,
                "name": "cancel",
                "category": "combat",
                "payload": "window",
                "once_per_loop": false
            },
            {
                "time": 0.5,
                "name": "end",
                "payload": { "a": 1 }
            }
        ]
    }]);
    let parsed = parse_json_doc(&doc_json_bytes(&doc)).expect("asset3d 嵌套 notifies 必须能解析");
    assert_eq!(parsed.notifies.len(), 2);
    assert_eq!(parsed.notifies[0].clip, "Clip");
    assert_eq!(parsed.notifies[0].name, "cancel");
    assert_eq!(parsed.notifies[0].payload.as_deref(), Some("window"));
    assert_eq!(parsed.notifies[1].name, "end");
    assert_eq!(parsed.notifies[1].payload.as_deref(), Some("{\"a\":1}"));
}

#[test]
fn nested_animation_notify_out_of_range_is_rejected() {
    let mut doc = minimal_doc();
    doc["animations"] = serde_json::json!([{
        "name": "Clip",
        "duration": 0.5,
        "tracks": [],
        "notifies": [{ "time": 0.75, "name": "end" }]
    }]);
    assert!(parse_json_doc(&doc_json_bytes(&doc)).is_err());
}

#[test]
fn skins_convert_inverse_bind_to_bind_world() {
    let mut doc = minimal_doc();
    doc["skins"] = serde_json::json!([{
        "index": 0,
        "name": "Rig",
        "joints": [0],
        // 平移 -1 的逆（列主序）：它的逆应当是平移 +1
        "inverse_bind_matrices": [[
            1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            -1.0, 0.0, 0.0, 1.0
        ]]
    }]);
    doc["meshes"][0]["skin"] = serde_json::json!(0);
    doc["meshes"][0]["joints"] = serde_json::json!([[0, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0]]);
    doc["meshes"][0]["weights"] = serde_json::json!([
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0]
    ]);

    let parsed = parse_json_doc(&doc_json_bytes(&doc)).expect("骨骼文档必须能解析");
    let entry = to_asset_entry(&parsed, AssetId::from_path("skin"), "skin.air.json", None);
    assert_eq!(entry.skins.len(), 1);
    assert_eq!(entry.skins[0].joint_count(), 1);
    assert_eq!(entry.skins[0].joints[0].path, "Tri");
    let bind = entry.skins[0].joints[0].bind_world;
    assert!((bind.w_axis.x - 1.0).abs() < 1e-6, "bind_world 应为平移 +1");
    assert!(entry.meshes[0].is_skinned());
}

// ---- 文件 / 资产库入口 ----

#[test]
fn load_air_file_accepts_both_containers() {
    let json = load_air_file(&fixture("cube.air.json")).expect("读 .air.json");
    let bin = load_air_file(&fixture("cube.air.bin")).expect("读 .air.bin");
    assert_eq!(json.vertex_total(), bin.vertex_total());
    assert_eq!(json.triangle_total(), bin.triangle_total());
    assert_eq!(
        json.source_path,
        fixture("cube.air.json").display().to_string()
    );
    assert_eq!(bin.meshes[0].positions, json.meshes[0].positions);
}

#[test]
fn bad_file_reports_path_and_reason() {
    let err = load_air_file(Path::new("C:/definitely/not/here.air.json"))
        .expect_err("不存在的文件必须报错");
    match err {
        AssetError::Load { path, message } => {
            assert!(path.contains("not/here.air.json"));
            assert!(message.contains("读取失败"), "{message}");
        }
        other => panic!("意外的错误类型: {other:?}"),
    }
}

#[test]
fn air_importer_exposes_extensions() {
    let importer = AirImporter;
    assert_eq!(importer.name(), "air");
    assert_eq!(importer.extensions(), &["air", "airb"]);
}

#[test]
fn base64_and_spans_stay_aligned_with_plugin_layout() {
    // 逐元素宽度必须与插件 air_bin.rs 的 push_* 一致，否则读出来就是错位的。
    assert_eq!(ELEM_POSITION, 12);
    assert_eq!(ELEM_NORMAL, 12);
    assert_eq!(ELEM_UV, 8);
    assert_eq!(ELEM_INDEX, 4);
    assert_eq!(ELEM_JOINT, 8);
    assert_eq!(ELEM_WEIGHT, 16);
    assert_eq!(AIRB_HEADER_LEN, 20);
    assert_eq!(AIRB_MAGIC, *b"AIRB");
}

#[test]
fn air_v2_morph_animation_is_converted_and_samples() {
    let mut doc = minimal_doc();
    doc["morph_animations"] = serde_json::json!([{
        "name": "blink",
        "duration": 1.0,
        "tracks": [{
            "mesh": 0,
            "target": 0,
            "times": [0.0, 1.0],
            "weights": [0.0, 1.0],
            "interpolation": "linear"
        }]
    }]);
    let parsed = parse_json_doc(&doc_json_bytes(&doc)).expect("AIR v2 must parse");
    let entry = to_asset_entry(&parsed, AssetId::from_path("blink"), "blink.air.json", None);
    assert_eq!(entry.morph_animations.len(), 1);
    let clip = &entry.morph_animations[0];
    assert_eq!(clip.name, "blink");
    let sampled = clip.sample_all(0.5);
    assert_eq!(sampled.len(), 1);
    assert!((sampled[0].2 - 0.5).abs() < 1e-5, "{sampled:?}");
}

#[test]
fn air_v2_soft_physics_and_garment_groups_are_converted() {
    let mut doc = minimal_doc();
    doc["soft_chains"] = serde_json::json!([{
        "wearable": "hair_long",
        "group": 0,
        "segments": 2,
        "bones": [1, 2],
        "stiffness": 0.55,
        "damping": 0.45,
        "gravity": 1.0,
        "collider_groups": [0]
    }]);
    doc["colliders"] = serde_json::json!([{
        "bone": 1,
        "shape": "capsule",
        "radius": 0.1,
        "tail": [0.0, 0.2, 0.0],
        "group": "head"
    }]);
    doc["garment_groups"] = serde_json::json!([{
        "name": "Wardrobe|Test",
        "materials": [0],
        "default_worn": true,
        "category": "wardrobe"
    }]);
    doc["meta"] = serde_json::json!({
        "generator": "neohuman",
        "notes": ["sidecar"]
    });
    let parsed = parse_json_doc(&doc_json_bytes(&doc)).expect("AIR v2 must parse");
    let entry = to_asset_entry(&parsed, AssetId::from_path("p2"), "p2.air.json", None);
    assert_eq!(entry.soft_chains.len(), 1);
    assert_eq!(entry.soft_chains[0].wearable, "hair_long");
    assert_eq!(entry.soft_chains[0].bones, vec![1, 2]);
    assert_eq!(entry.colliders.len(), 1);
    assert_eq!(entry.colliders[0].shape, "capsule");
    assert_eq!(entry.colliders[0].group, "head");
    assert_eq!(entry.garment_groups.len(), 1);
    assert_eq!(entry.garment_groups[0].name, "Wardrobe|Test");
    assert!(entry.garment_groups[0].default_worn);
    assert_eq!(
        entry.meta.as_ref().map(|m| m.generator.as_str()),
        Some("neohuman")
    );
}
