//! morph 形状面的自建夹具判据（清单 C-3 / C-3q / C-4，P1）。
//!
//! 夹具由 `scripts/gen_morph_fixtures.py` 生成，落在 `tests/fixtures/morph/`；
//! 读不到**直接 panic**（清单 §1.3）——精简镜像里静默跳过等于所有判据假绿。
//!
//! 期望值表在生成器与本文件各写一份（清单 §1.2）：两边都从语义出发，禁止从实现反推。

mod common;

use std::path::PathBuf;

use r3e_core::{MeshData, MorphSet, MAX_MORPH_TARGETS};

const EPS: f32 = 1e-5;

/// 夹具绝对路径；缺失即 panic（不 `eprintln` 后返回）。
fn fixture(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/morph")
        .join(name);
    assert!(
        path.is_file(),
        "缺夹具 {path:?}：请先跑 `python scripts/gen_morph_fixtures.py`"
    );
    path
}

fn weights(values: &[f32]) -> [f32; MAX_MORPH_TARGETS] {
    let mut out = [0.0; MAX_MORPH_TARGETS];
    out[..values.len()].copy_from_slice(values);
    out
}

fn apply(mesh: &MeshData, morph: &MorphSet, w: &[f32]) -> MeshData {
    morph.apply(mesh, &weights(w))
}

fn assert_vec3(actual: [f32; 3], expected: [f32; 3], what: &str) {
    for k in 0..3 {
        assert!(
            (actual[k] - expected[k]).abs() < EPS,
            "{what}：期望 {expected:?} 实得 {actual:?}"
        );
    }
}

/// C-3：缺通道的 target 对该通道贡献 0，且不「借」别的 target 的通道。
#[test]
fn partial_target_channels_stay_zero() {
    let entry = r3e_asset::import_gltf(&fixture("partial_channels_3.gltf")).expect("导入失败");
    let mesh = entry.meshes[0].to_mesh_data();
    let morph = &mesh.morph;

    // 判据 1：三个 target，名字沿用 target0..2（顺序即下标）。
    assert_eq!(morph.len(), 3, "三个 target 必须逐个保留");
    assert_eq!(
        morph
            .targets
            .iter()
            .map(|t| t.name.as_str())
            .collect::<Vec<_>>(),
        ["target0", "target1", "target2"]
    );

    // 判据 2：t0 仅 NORMAL。
    let t0 = &morph.targets[0];
    assert!(
        t0.positions.iter().all(|d| *d == [0.0; 3]),
        "t0 只带法线，位置增量必须全 0"
    );
    assert_eq!(t0.normals.len(), 4);
    assert!(t0.tangents.is_empty(), "t0 不得凭空长出切线增量");
    for n in &t0.normals {
        assert_vec3(*n, [0.0, 0.5, 0.0], "t0 法线增量");
    }

    // 判据 3：t1 仅 POSITION。
    let t1 = &morph.targets[1];
    for p in &t1.positions {
        assert_vec3(*p, [1.0, 0.0, 0.0], "t1 位置增量");
    }
    assert!(t1.normals.is_empty(), "t1 不得借 t0 的法线");
    assert!(t1.tangents.is_empty(), "t1 不得借 t2 的切线");

    // 判据 4：t2 仅 TANGENT（VEC3，基形是 VEC4 —— 类型差本身就是判据）。
    let t2 = &morph.targets[2];
    for t in &t2.tangents {
        assert_vec3(*t, [0.0, 0.0, 0.75], "t2 切线增量");
    }
    assert!(
        t2.positions.iter().all(|d| *d == [0.0; 3]),
        "t2 只带切线，位置增量必须全 0"
    );
    assert!(t2.normals.is_empty(), "t2 不得凭空长出法线增量");

    // 判据 5：CPU 施加单目标权重，逐值验证「不借通道」。
    let base = &mesh.vertices[0];
    assert_vec3(base.position, [0.0, 0.0, 0.0], "基形顶点 0");

    let only_t0 = apply(&mesh, morph, &[1.0, 0.0, 0.0]);
    for (v, b) in only_t0.vertices.iter().zip(&mesh.vertices) {
        assert_eq!(v.position, b.position, "只给 t0：位置逐位等于基形");
    }
    // 法线 = (0,0,1) + (0,0.5,0)，**不归一**（方案 §4.1 的口径）。
    assert_vec3(
        only_t0.vertices[0].normal,
        [0.0, 0.5, 1.0],
        "只给 t0 的法线",
    );

    let only_t1 = apply(&mesh, morph, &[0.0, 1.0, 0.0]);
    for (v, b) in only_t1.vertices.iter().zip(&mesh.vertices) {
        assert_vec3(
            v.position,
            [b.position[0] + 1.0, b.position[1], b.position[2]],
            "只给 t1 的位置",
        );
        // 出现 0.7071 就说明借了 t0 的法线（(0,0.5,1) 归一后正是它）。
        assert_vec3(v.normal, [0.0, 0.0, 1.0], "只给 t1 的法线必须原样");
    }

    let only_t2 = apply(&mesh, morph, &[0.0, 0.0, 1.0]);
    let v = &only_t2.vertices[0];
    for k in 0..3 {
        assert!(
            (v.tangent[k] - [1.0, 0.0, 0.75][k]).abs() < EPS,
            "只给 t2 的切线 xyz 期望 (1,0,0.75) 实得 {v:?}"
        );
    }
    assert_eq!(v.tangent[3], 1.0, "形变不改变切线手性 w");
    assert_vec3(v.normal, [0.0, 0.0, 1.0], "只给 t2 的法线必须原样");
}

/// C-3q：基形 POSITION 是 f32、target POSITION 是 SHORT normalized 的混合类型。
///
/// `gltf_primitive.rs:306-310` 只看**基形** POSITION 的类型决定走不走自写量化解码，
/// 这里是 f32 → 落回 gltf crate reader；实测 reader 对带 `KHR_mesh_quantization`
/// 的 target accessor **反量化正确**，所以本条已转正（不再 `#[ignore]`）。
/// G-14 剩下的风险面是「基形本身量化 + target 另有一种类型」等组合，属 P2 的逐通道
/// 类型判定，届时再补夹具。
#[test]
fn quantized_target_position_is_dequantized() {
    let entry =
        r3e_asset::import_gltf(&fixture("partial_channels_3_quant.gltf")).expect("导入失败");
    let mesh = entry.meshes[0].to_mesh_data();
    let morph = &mesh.morph;
    assert_eq!(morph.len(), 3, "混合类型不得整形状丢弃");
    let xs: Vec<f32> = morph.targets[1].positions.iter().map(|p| p[0]).collect();
    let want = [
        16384.0 / 32767.0,
        -16384.0 / 32767.0,
        16384.0 / 32767.0,
        -16384.0 / 32767.0,
    ];
    for (got, want) in xs.iter().zip(want) {
        assert!(
            (got - want).abs() < 1e-3,
            "t1 的量化位置必须反量化到 ±0.5 量级，实得 {got}（原始 16384 说明没反量化）"
        );
    }
    // t0 / t2 的通道判定与 C-3 完全一致。
    assert_eq!(morph.targets[0].normals.len(), 4);
    assert_eq!(morph.targets[2].tangents.len(), 4);
}

/// G-14 判别夹具：基形是 f32，target 的 NORMAL / TANGENT 是量化类型。
///
/// 判别力：`read_morph_targets` 以前只按 target 的 **POSITION** 类型分流，这里
/// POSITION 是 f32 → 落回 `gltf` crate 的 reader；reader 对 VEC3 SHORT 仍按 12 字节
/// 元素迭代，`accessor::util::Iter::new` 的 `assert_eq!` 直接 panic（修前这条用例
/// 连断言都走不到）。修后三通道任一非 F32 即整形状走自写解码，逐值可对。
#[test]
fn mixed_channel_types_route_to_raw_decode() {
    let entry = r3e_asset::import_gltf(&fixture("mixed_types_1.gltf")).expect("导入失败");
    let mesh = entry.meshes[0].to_mesh_data();
    let morph = &mesh.morph;
    assert_eq!(morph.len(), 2, "两个 target 都要保留");

    // 判据 1：target0 的 POSITION 是 f32（0.5），NORMAL 是 SHORT normalized（+Y）。
    let half = 16384.0 / 32767.0;
    let t0 = &morph.targets[0];
    for (i, p) in t0.positions.iter().enumerate() {
        assert!(
            (p[1] - 0.5).abs() < 1e-6 && p[0].abs() < 1e-6,
            "t0 顶点 {i} 位置增量期望 (0,0.5,0)，实得 {p:?}"
        );
    }
    assert_eq!(t0.normals.len(), 4);
    for n in &t0.normals {
        assert!(
            (n[1] - half).abs() < 1e-3 && n[0].abs() < 1e-6,
            "t0 法线增量必须反量化到 +Y 半量级，实得 {n:?}（16384 说明没反量化）"
        );
    }
    assert!(t0.tangents.is_empty(), "t0 没有 TANGENT 通道");

    // 判据 2：target1 的 POSITION 是 f32（z 0.25），TANGENT 是 SHORT normalized（+X）。
    let t1 = &morph.targets[1];
    for (i, p) in t1.positions.iter().enumerate() {
        assert!(
            (p[2] - 0.25).abs() < 1e-6 && p[1].abs() < 1e-6,
            "t1 顶点 {i} 位置增量期望 (0,0,0.25)，实得 {p:?}"
        );
    }
    assert_eq!(t1.tangents.len(), 4);
    for t in &t1.tangents {
        assert!(
            (t[0] - half).abs() < 1e-3 && t[2].abs() < 1e-6,
            "t1 切线增量必须反量化到 +X 半量级，实得 {t:?}"
        );
    }
    assert!(t1.normals.is_empty(), "t1 没有 NORMAL 通道");

    // 判据 3：计数出口照旧（没有截断 / 补齐 / 通道丢弃）。
    assert_eq!(entry.morph_stats.targets_seen, 2);
    assert_eq!(entry.morph_stats.targets_kept, 2);
    assert_eq!(entry.morph_stats.dropped(), 0);
}

/// C-4：同 mesh 各 primitive 目标数不一致 → 告警 + 补 0 + 计数，形状下标不前移。
#[test]
fn primitive_target_mismatch_pads_and_counts() {
    common::start_capture();
    let entry = r3e_asset::import_gltf(&fixture("prim_pad_1x2.gltf")).expect("导入失败");
    let mesh = entry.meshes[0].to_mesh_data();
    let morph = &mesh.morph;

    // 判据 1：按 max 取 2，不是按 min 取 1。
    assert_eq!(morph.len(), 2, "目标数必须按 max 补齐而不是按 min 截断");
    // 判据 2：两个 primitive 共 6 个顶点。
    assert_eq!(mesh.vertices.len(), 6);

    // 判据 2：target0 的位移落在两个 primitive 的 v0（下标 0 / 3）。
    let t0 = &morph.targets[0];
    assert_vec3(t0.positions[0], [0.0, 0.5, 0.0], "t0 顶点 0");
    assert_vec3(t0.positions[3], [0.0, 0.5, 0.0], "t0 顶点 3");
    for i in [1usize, 2, 4, 5] {
        assert_eq!(t0.positions[i], [0.0; 3], "t0 顶点 {i} 必须为 0");
    }

    // 判据 3：prim0 没有 target1 → 前三个顶点补 0；prim1 的 target1 落在 3..6。
    let t1 = &morph.targets[1];
    for (i, d) in t1.positions[..3].iter().enumerate() {
        assert_eq!(*d, [0.0; 3], "t1 顶点 {i} 属于缺 target 的 prim0，必须补 0");
    }
    for (i, d) in t1.positions[3..6].iter().enumerate() {
        assert_vec3(*d, [0.0, 0.0, 0.25], &format!("t1 顶点 {}", i + 3));
    }

    // 判据 4：计数出口逐字段（禁止只断言总和）。
    let stats = &entry.morph_stats;
    assert_eq!(stats.primitives_padded, 1);
    assert_eq!(stats.targets_seen, 2);
    assert_eq!(stats.targets_truncated, 0);
    assert_eq!(stats.targets_kept, 2);
    assert_eq!(stats.dropped(), 1, "只有「补齐的那一个 primitive」算丢弃");

    // 判据 5：告警恰好一条，含 primitive 数、目标数与 mesh 名。
    let warns = common::warnings();
    assert_eq!(warns.len(), 1, "补 0 必须恰好一条告警：{warns:?}");
    for needle in ["P", "primitives=2", "targets=1/2"] {
        assert!(warns[0].contains(needle), "告警缺 `{needle}`：{}", warns[0]);
    }
}
