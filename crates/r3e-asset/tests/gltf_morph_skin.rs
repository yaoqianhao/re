//! C-7：morph × skin 的**导入面**——形变取景盒 + 蒙皮绑定（方案 §4.2.7 / §13.4 第三项）。
//!
//! 场景侧的「morph → skin」顺序由 `shader.wgsl` 的 `vs_main` 决定，判据是
//! `crates/r3e-render/tests/morph_shader_parity.rs` 里的静态断言（文本顺序 + 蒙皮用的是
//! 形变后的切线）。这里只管导入期能断言的数字：
//!
//! 1. 蒙皮确实被导入（1 个 skin / 2 关节 / 每顶点单骨骼权重 1）；
//! 2. `morph_frame_aabb` 等于**手算**的形变后包围盒（`(0,0,0)-(1,2,0)`），
//!    且严格大于静止盒的 y 上限 —— 两个都断，才分得清「算对了」与「只是没报错」；
//! 3. 同一份盒与 CPU 侧 `MorphSet::apply` 重算的结果逐轴一致（第二实现口径）；
//! 4. dump 报告里有取景盒行（R1 的 `parse_aabb` 按这个前缀取数）。

mod common;

use std::path::PathBuf;

use r3e_core::{MeshData, MAX_MORPH_TARGETS};

const EPS: f32 = 1e-6;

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

/// 丢到 `-0.0` 级别的噪声，逐轴比较包围盒。
fn assert_box(actual: ([f32; 3], [f32; 3]), expected: ([f32; 3], [f32; 3]), what: &str) {
    for k in 0..3 {
        assert!(
            (actual.0[k] - expected.0[k]).abs() < EPS,
            "{what}：min[{k}] 期望 {} 实得 {}",
            expected.0[k],
            actual.0[k]
        );
        assert!(
            (actual.1[k] - expected.1[k]).abs() < EPS,
            "{what}：max[{k}] 期望 {} 实得 {}",
            expected.1[k],
            actual.1[k]
        );
    }
}

/// C-7：`morph_frame_aabb` 必须等于默认权重下的形变包围盒，且与静止盒不同。
#[test]
fn skin_morph_frame_aabb_matches_cpu_recompute() {
    common::start_capture();
    let entry = r3e_asset::import_gltf(&fixture("skin_morph.gltf")).expect("导入失败");
    let mesh = &entry.meshes[0];

    // 判据 1：蒙皮绑定导入了（这是「morph × skin」的另一半，不能只有形状）。
    assert_eq!(entry.skins.len(), 1, "夹具带 1 个 skin");
    assert_eq!(entry.skins[0].joint_count(), 2);
    assert_eq!(mesh.skin, Some(0), "网格必须挂在 skin 上");
    assert_eq!(mesh.joints.len(), mesh.positions.len());
    assert_eq!(mesh.weights.len(), mesh.positions.len());

    // 判据 2：形状与默认权重。
    assert_eq!(mesh.morph.len(), 1);
    assert_eq!(
        mesh.morph_weights,
        vec![1.0],
        "node.weights 必须成为默认权重"
    );

    // 判据 3：静止盒 y ∈ [0,1]（手算值）。
    for k in 0..3 {
        assert!((mesh.aabb_min[k] - [0.0, 0.0, 0.0][k]).abs() < EPS);
        assert!((mesh.aabb_max[k] - [1.0, 1.0, 0.0][k]).abs() < EPS);
    }

    // 判据 4：取景盒 = 顶点 0 被抬高 1.0 之后的范围（手算值，不从实现反推）。
    let frame = mesh.morph_frame_aabb.expect("带形状的网格必须有取景盒");
    assert_box(frame, ([0.0, 0.0, 0.0], [1.0, 2.0, 0.0]), "形变取景盒");
    assert!(
        frame.1[1] > mesh.aabb_max[1] + 0.5,
        "取景盒必须比静止盒高出一个形变幅度：静止 {} / 形变 {}",
        mesh.aabb_max[1],
        frame.1[1]
    );

    // 判据 5：与 CPU 侧 `MorphSet::apply` 的重算结果逐轴一致（第二实现口径）。
    let data: MeshData = mesh.to_mesh_data();
    let deformed = data.morph.apply(&data, &weights(&mesh.morph_weights));
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in &deformed.vertices {
        for k in 0..3 {
            min[k] = min[k].min(v.position[k]);
            max[k] = max[k].max(v.position[k]);
        }
    }
    assert_box((min, max), frame, "CPU 重算 vs 导入期取景盒");

    // 判据 6：资产级计数出口同一份数字（`--dump-asset` 与 R1 取景都读它）。
    assert_eq!(entry.morph_stats.frame_aabb, Some(frame));
}

/// dump 报告里必须有取景盒行：R1 的 `parse_aabb` 按这个前缀取数，缺了就等于没接上。
#[test]
fn dump_reports_frame_aabb() {
    let entry = r3e_asset::import_gltf(&fixture("skin_morph.gltf")).expect("导入失败");
    let text = r3e_asset::render_dump(&entry);
    assert!(
        text.contains("形变取景盒 min: (0.0000, 0.0000, 0.0000)"),
        "dump 缺形变取景盒 min 行：\n{text}"
    );
    assert!(
        text.contains("形变取景盒 max: (1.0000, 2.0000, 0.0000)"),
        "dump 缺形变取景盒 max 行：\n{text}"
    );
}
