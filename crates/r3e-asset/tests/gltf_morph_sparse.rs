//! sparse accessor × morph 的判据（方案 §4.2.6 / §13.4 第一项）。
//!
//! 两条用例分工明确，缺一条都会让「sparse 能用」退化成「没报错」：
//!
//! 1. **官方资产 `SuzanneMorphSparse`**（`glTF-Sample-Assets`，本机缺失即 panic）：
//!    target 的 POSITION / NORMAL accessor **没有 `bufferView`**、`count=1968`、
//!    `sparse.count=208`。它走的是 `gltf` crate 的 reader（全 F32），所以这条是
//!    「真实资产不回归」的锚点 —— 修前修后都该绿。
//! 2. **自建夹具 `sparse_quant_1.gltf`**（`scripts/gen_morph_fixtures.py`）：同样的
//!    sparse-only 结构，但分量是 SHORT normalized → 走**自写**的量化解码。
//!    那条路径以前对「没有 `bufferView` 的 accessor」直接返回空表，形状整片是 0；
//!    这条用例就是「修对了」与「只是没报错」的分界线。
//!
//! 期望值都按语义写死（生成器的 `EXPECTED` 表另存一份），不从实现反推。

mod common;

use std::path::PathBuf;

use r3e_core::{MeshData, MorphSet, MAX_MORPH_TARGETS};

/// 自建夹具绝对路径；缺失即 panic（清单 §1.3）。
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

/// 官方资产路径；**缺失即 panic**（`glTF-Sample-Assets` 是环境资产、不入版本库）。
///
/// 仓库里其余官方资产用例的做法是「缺失就 `eprintln` 后返回」，那条口径对 morph
/// 判据是假绿（方案 §6.3 第 2 条），这里按用户要求改成失败并给出获取方式。
fn suzanne_sparse() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
        "../../glTF-Sample-Assets/Models/SuzanneMorphSparse/glTF-Binary/SuzanneMorphSparse.glb",
    );
    assert!(
        path.is_file(),
        "缺资产 {path:?}：把 KhronosGroup/glTF-Sample-Models 的 \
         `2.0/SuzanneMorphSparse/glTF-Binary/SuzanneMorphSparse.glb`（82,568 B）\n\
         放到该路径下再跑（不入版本库，见 .gitignore 的 glTF-Sample-Assets/）"
    );
    path
}

fn weights(values: &[f32]) -> [f32; MAX_MORPH_TARGETS] {
    let mut out = [0.0; MAX_MORPH_TARGETS];
    out[..values.len()].copy_from_slice(values);
    out
}

fn nonzero_positions(set: &MorphSet) -> usize {
    set.targets[0]
        .positions
        .iter()
        .filter(|p| p.iter().any(|c| *c != 0.0))
        .count()
}

/// 自建：sparse-only + SHORT normalized 的 target 必须被自写解码读出稀疏值。
#[test]
fn sparse_only_quantized_target_is_decoded() {
    let entry = r3e_asset::import_gltf(&fixture("sparse_quant_1.gltf")).expect("导入失败");
    let mesh = entry.meshes[0].to_mesh_data();
    let morph = &mesh.morph;
    assert_eq!(morph.len(), 1, "sparse-only 的 target 不得整形状丢失");
    let target = &morph.targets[0];
    assert_eq!(target.positions.len(), 4);
    assert_eq!(target.normals.len(), 4);

    // 判据 1：稀疏覆盖的顶点拿到反量化后的值（16384 / 32767 ≈ 0.500015）。
    let half = 16384.0 / 32767.0;
    let want_x = [0.0, half, 0.0, -half];
    for (i, want) in want_x.iter().enumerate() {
        let got = target.positions[i][0];
        assert!(
            (got - want).abs() < 1e-3,
            "顶点 {i} 的 x 增量期望 {want}，实得 {got}（0 说明稀疏覆盖没读出来）"
        );
        assert!(
            target.positions[i][1].abs() < 1e-6 && target.positions[i][2].abs() < 1e-6,
            "顶点 {i} 只有 x 分量，实得 {:?}",
            target.positions[i]
        );
    }

    // 判据 2：NORMAL 的稀疏下标（只有 2）与 POSITION（1 / 3）互不串门。
    for (i, n) in target.normals.iter().enumerate() {
        if i == 2 {
            assert!(
                (n[1] - half).abs() < 1e-3,
                "顶点 2 的法线增量应是 +Y，实得 {n:?}"
            );
        } else {
            assert_eq!(*n, [0.0, 0.0, 0.0], "顶点 {i} 没有被 NORMAL 稀疏覆盖");
        }
    }

    // 判据 3：CPU 施加权重 1.0 后顶点 1 真的动了（形状接进了运行时数据）。
    let applied = morph.apply(&mesh, &weights(&[1.0]));
    assert!(
        (applied.vertices[1].position[0] - (mesh.vertices[1].position[0] + half)).abs() < 1e-3,
        "形状没有推动顶点：{:?} -> {:?}",
        mesh.vertices[1].position,
        applied.vertices[1].position
    );
    assert_eq!(entry.morph_stats.dropped(), 0);
}

/// 官方资产：SuzanneMorphSparse 的 208 个稀疏覆盖顶点必须逐个读出来。
#[test]
fn suzanne_sparse_target_is_decoded() {
    common::start_capture();
    let entry = r3e_asset::import_gltf(&suzanne_sparse()).expect("导入失败");
    assert_eq!(entry.meshes.len(), 1);
    let mesh = entry.meshes[0].to_mesh_data();
    let morph = &mesh.morph;

    // 判据 1：1 个形状、1968 个顶点。
    assert_eq!(morph.len(), 1, "sparse-only 的 target 必须导入");
    assert_eq!(mesh.vertices.len(), 1968);

    // 判据 2：稀疏覆盖是 208 条，其中位置增量非零的 132 条（其余是显式 0 覆盖）。
    assert_eq!(nonzero_positions(morph), 132, "位置增量的非零顶点数");
    assert_eq!(
        morph.targets[0]
            .normals
            .iter()
            .filter(|n| n.iter().any(|c| *c != 0.0))
            .count(),
        208,
        "法线增量的非零顶点数必须等于 sparse.count"
    );

    // 判据 3：逐值锚点（来自资产原始字节，见 sparse.indices / sparse.values）。
    let p = &morph.targets[0].positions;
    assert_eq!(p[379], [0.0, 0.0, 0.0], "379 被稀疏覆盖但值是 0");
    for (got, want) in p[381].iter().zip([0.036_796_8, 0.066_218_57, 0.013_060_51]) {
        assert!((got - want).abs() < 1e-6, "顶点 381 期望 {want} 实得 {got}");
    }
    for (got, want) in p[1464]
        .iter()
        .zip([-0.036_796_8, 0.066_218_57, 0.013_060_51])
    {
        assert!(
            (got - want).abs() < 1e-6,
            "顶点 1464 期望 {want} 实得 {got}"
        );
    }
    assert_eq!(p[0], [0.0, 0.0, 0.0], "顶点 0 不在稀疏覆盖里");

    let n = &morph.targets[0].normals;
    for (got, want) in n[379]
        .iter()
        .zip([0.266_312_2, -0.063_891_29, 0.093_150_44])
    {
        assert!((got - want).abs() < 1e-6, "法线 379 期望 {want} 实得 {got}");
    }

    // 判据 4：资产没写 `mesh.weights` / `node.weights` → 默认权重为空（全 0），
    // 与参考实现一致：不显式 `morph_set(...,1.0)` 时看不到形变。
    assert!(
        entry.meshes[0].morph_weights.is_empty(),
        "没有默认权重的资产不该被补出非零权重"
    );

    // 判据 5：形状接进了运行时数据 —— 权重 1.0 时顶点 381 位移与增量逐值相等。
    let applied = morph.apply(&mesh, &weights(&[1.0]));
    for k in 0..3 {
        assert!(
            (applied.vertices[381].position[k] - (mesh.vertices[381].position[k] + p[381][k]))
                .abs()
                < 1e-6,
            "轴 {k}：{:?} -> {:?}",
            mesh.vertices[381].position,
            applied.vertices[381].position
        );
    }

    // 判据 6：没有丢弃、也没有与 morph 有关的告警（正资产口径 §4.6）。
    // 只筛 morph 相关的行：GLB 资产每次都会打一条「meshopt 展开失败，退回未压缩解析」，
    // 那是 `gltf_meshopt::expand` 对 `.glb` 的既有口径，与本用例无关。
    assert_eq!(entry.morph_stats.dropped(), 0);
    let morph_warns: Vec<String> = common::warnings()
        .into_iter()
        .filter(|line| line.contains("morph") || line.contains("形变") || line.contains("稀疏"))
        .collect();
    assert!(morph_warns.is_empty(), "{morph_warns:?}");
}

/// 用例 1 的「形状没被丢」不能只靠非零计数判断：这里把 `MeshData` 侧的长度也锁住。
#[test]
fn sparse_target_lengths_match_vertex_count() {
    let entry = r3e_asset::import_gltf(&fixture("sparse_quant_1.gltf")).expect("导入失败");
    let data: MeshData = entry.meshes[0].to_mesh_data();
    data.morph
        .validate_against(data.vertices.len())
        .expect("sparse 形状的长度必须与顶点数一致");
}
