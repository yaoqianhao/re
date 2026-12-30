//! head 专用子域 UV（`TEXCOORD_2`）的定域 / 注入 / 契约回归测试。
//!
//! 这一路 UV 的**唯一**目的是把眼球像素从细节域（全模型包围盒）的 ~39 px 提到
//! ~148 px，所以测试不测「UV 是否好看」，只测四件能证伪的事：
//! 域是否只由 head 主导顶点决定、留白是否对称、注入是否幂等、契约是否只增量不扰主指纹。

use super::*;

/// 4 顶点最小蒙皮资产：
///
/// - 顶点 0/1 在 head 附近（`(0,0,0)`、`(0.2,0.1,-0.05)`），head 权重由参数给；
/// - 顶点 2/3 在 `(±5, ±5, ±5)`，完全属 `neck`——它们是「域是否真按 head 收窄」的探针：
///   只要实现误用全模型包围盒，域边长会直接跳到 ~10 m，测试立刻炸。
fn fixture(head_weight: f32) -> GlbFile {
    let pos: Vec<f32> = vec![
        0.0, 0.0, 0.0, //
        0.2, 0.1, -0.05, //
        5.0, 5.0, 5.0, //
        -5.0, -5.0, -5.0,
    ];
    // joints：head 在下标 0、neck 在下标 1（`skins[0].joints` 的顺序空间）。
    let joints: Vec<u32> = vec![
        0, 1, 0, 0, //
        0, 1, 0, 0, //
        1, 0, 0, 0, //
        1, 0, 0, 0,
    ];
    let mut weights: Vec<f32> = Vec::with_capacity(16);
    for _ in 0..2 {
        weights.extend_from_slice(&[head_weight, 1.0 - head_weight, 0.0, 0.0]);
    }
    for _ in 0..2 {
        // 权重按 **joints 槽位**对齐：槽 0 的 joint 是 neck(1)、槽 1 是 head(0)，
        // 所以 head 槽必须给 0.0。写成 [0.0, 1.0, ..] 就等于「顶点 2/3 全属 head」，
        // 域会被 (5,5,5) 撑到 10 m——这正是本 fixture 要抓的那类错。
        weights.extend_from_slice(&[1.0, 0.0, 0.0, 0.0]);
    }

    let mut bin = Vec::new();
    bin.extend(pos.iter().flat_map(|v| v.to_le_bytes()));
    bin.extend(joints.iter().flat_map(|v| v.to_le_bytes()));
    bin.extend(weights.iter().flat_map(|v| v.to_le_bytes()));

    let json = serde_json::json!({
        "asset": { "version": "2.0" },
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0,   "byteLength": 48 },
            { "buffer": 0, "byteOffset": 48,  "byteLength": 64 },
            { "buffer": 0, "byteOffset": 112, "byteLength": 64 }
        ],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3" },
            { "bufferView": 1, "componentType": 5125, "count": 4, "type": "VEC4" },
            { "bufferView": 2, "componentType": 5126, "count": 4, "type": "VEC4" }
        ],
        "nodes": [{ "name": "Head" }, { "name": "neck" }],
        "skins": [{ "joints": [0, 1] }],
        "meshes": [{
            "primitives": [{
                "attributes": { "POSITION": 0, "JOINTS_0": 1, "WEIGHTS_0": 2 },
                "mode": 4
            }]
        }]
    });
    GlbFile {
        json,
        bin,
        version: 2,
    }
}

/// 无 skin 的资产：头域无从定义，注入必须是「原样返回」而不是报错。
fn unskinned() -> GlbFile {
    let pos: Vec<f32> = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
    let bin: Vec<u8> = pos.iter().flat_map(|v| v.to_le_bytes()).collect();
    let json = serde_json::json!({
        "asset": { "version": "2.0" },
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 24 }],
        "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3" }],
        "nodes": [{ "name": "Head" }],
        "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }]
    });
    GlbFile {
        json,
        bin,
        version: 2,
    }
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

#[test]
fn head_domain_uses_only_head_dominant_vertices_with_symmetric_padding() {
    let (min, span) = head_uv_domain(&fixture(1.0)).unwrap().expect("应能定域");
    // head 顶点 X ∈ {0.0, 0.2} → cx = 0.1、half = 0.1；留白 6% 后 half = 0.106。
    assert!(close(min.x, 0.1 - 0.106), "min.x = {}", min.x);
    assert!(close(span.x, 0.212), "span.x = {}", span.x);
    // Y ∈ {0.0, 0.1} → cy = 0.05、half = 0.05 * 1.06 = 0.053。
    assert!(close(min.y, 0.05 - 0.053), "min.y = {}", min.y);
    assert!(close(span.y, 0.106), "span.y = {}", span.y);
}

#[test]
fn head_domain_is_none_when_no_vertex_passes_weight_threshold() {
    // 0.4 < HEAD_DOMINANT_WEIGHT：脖子过渡带上的顶点不该把域撑开。
    assert!(head_uv_domain(&fixture(0.4)).unwrap().is_none());
    assert!(head_uv_domain(&fixture(HEAD_DOMINANT_WEIGHT))
        .unwrap()
        .is_some());
}

#[test]
fn head_domain_is_none_without_skin() {
    assert!(head_uv_domain(&unskinned()).unwrap().is_none());
}

#[test]
fn inject_leaves_unskinned_asset_untouched() {
    let src = unskinned();
    let out = inject_head_uv(&src).unwrap();
    assert_eq!(out.bin.len(), src.bin.len());
    assert!(!glb_has_head_uv(&out));
    assert!(out.json["meshes"][0]["primitives"][0]["attributes"]
        .get(crate::HEAD_UV_SET)
        .is_none());
}

#[test]
fn inject_writes_uv_only_inside_head_domain_and_is_idempotent() {
    let once = inject_head_uv(&fixture(1.0)).unwrap();
    assert!(glb_has_head_uv(&once));

    let uv_idx = once.json["meshes"][0]["primitives"][0]["attributes"][crate::HEAD_UV_SET]
        .as_u64()
        .expect("应写入 TEXCOORD_2") as usize;
    let (_, uvs) = once.accessor_f32(uv_idx).unwrap();
    assert_eq!(uvs.len(), 8);
    // head 顶点必须落在**开区间**内部：`front_planar_uv` 会把域外坐标钳到 [0,1]，
    // 所以「等于 0 或 1」本身就意味着「这个顶点在域外」。
    for v in 0..2 {
        for c in 0..2 {
            let x = uvs[v * 2 + c];
            assert!(x > 0.0 && x < 1.0, "head 顶点 UV 应严格在域内: {x}");
        }
    }
    // neck 顶点在 (5,5,5)：必须被钳到边界。这一条是「域真按 head 收窄」的硬证据——
    // 若域退化成全模型包围盒，neck 顶点会落在域内的 0.95 左右而不是正好 1.0。
    for c in 0..2 {
        let x = uvs[4 + c];
        assert!(
            x == 0.0 || x == 1.0,
            "neck 顶点 UV 应被钳到边界（域外）: {x}"
        );
    }

    // 幂等：第二次注入既不改 BIN 长度，也不重复追加 accessor。
    let twice = inject_head_uv(&once).unwrap();
    assert_eq!(twice.bin.len(), once.bin.len());
    assert_eq!(
        twice.json["accessors"].as_array().unwrap().len(),
        once.json["accessors"].as_array().unwrap().len()
    );
}

#[test]
fn head_uv_is_deterministic_and_independent_of_detail_uv() {
    let a = inject_head_uv(&fixture(1.0)).unwrap();
    let b = inject_head_uv(&fixture(1.0)).unwrap();
    let get = |f: &GlbFile| -> Vec<f32> {
        let idx = f.json["meshes"][0]["primitives"][0]["attributes"][crate::HEAD_UV_SET]
            .as_u64()
            .unwrap() as usize;
        f.accessor_f32(idx).unwrap().1
    };
    assert_eq!(get(&a), get(&b), "同一输入两次注入必须逐字节一致");
}

#[test]
fn topology_tracks_head_uv_without_touching_fingerprint() {
    let before = crate::Topology::extract(&fixture(1.0)).unwrap();
    assert!(!before.has_head_uv());
    assert_eq!(before.schema(), crate::TOPOLOGY_SCHEMA_COMPAT[0]);

    let after = crate::Topology::extract(&inject_head_uv(&fixture(1.0)).unwrap()).unwrap();
    assert!(after.has_head_uv());
    // 只用了 head 子域 UV 的产物写 `/3`（`/4` 是附件几何那一版，见 OPTIONAL_MESHES）。
    assert_eq!(after.schema(), crate::TOPOLOGY_SCHEMA_COMPAT_HEAD_UV);

    // 关键不变量：加一路可选 UV **不能**换掉「同副模子」指纹，否则男女互校会误杀。
    assert_eq!(
        before.fingerprint, after.fingerprint,
        "head 子域 UV 不该进主指纹"
    );
    // 但要进自己的汇总指纹，且与明细同源。
    assert_eq!(after.head_uv_hash, after.compute_head_uv_hash());
    assert!(!after.meshes[0].head_uv_hash.is_empty());
}

#[test]
fn topology_compare_reports_head_uv_as_recipe_difference() {
    let plain = crate::Topology::extract(&fixture(1.0)).unwrap();
    let with_head = crate::Topology::extract(&inject_head_uv(&fixture(1.0)).unwrap()).unwrap();
    let issues = crate::compare_topology(&plain, &with_head);
    let hit = issues
        .iter()
        .find(|i| i.code == "TOPO_HEAD_UV_ONE_SIDE")
        .expect("单侧存在应报 Info");
    assert_eq!(hit.level, crate::Level::Info);
    // 且不许因此把「基础属性表 / UV 集」判成不一致。
    assert!(
        !issues.iter().any(|i| i.code == "TOPO_ATTRS_MISMATCH"),
        "可选 UV 集不该触发属性表不一致: {:?}",
        issues.iter().map(|i| i.code).collect::<Vec<_>>()
    );
}
