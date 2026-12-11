//! `KHR_draco_mesh_compression` 端到端导入测试（阶段 D3）。
//!
//! 夹具用仓库内的 Khronos 样例：`Box` 的 Draco 变体是 `.gltf` + 外部 `.bin`，
//! 也是最小的一份（118 字节压缩流、12 三角）。样例缺失时跳过而不是失败 ——
//! 样例目录是仓库资产而非构建产物，精简镜像里可能没有。
//!
//! 断言口径：
//! - 三角数必须与未压缩版本一致（Draco 只重排点，不改拓扑）；
//! - 顶点数以 Draco 解出的点数为准（会因「每个角独立属性」而与 accessor
//!   `count` 不同，实测 16 个样例里 7 个不一致，属正常）；
//! - 位置/法线/蒙皮权重都必须解出来，且索引全部落在顶点范围内。

use std::path::PathBuf;

use r3e_asset::import_glb;

fn sample(model: &str, rel: &str) -> Option<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(model)
        .join(rel);
    root.is_file().then_some(root)
}

#[test]
fn draco_box_imports_geometry() {
    let Some(path) = sample("Box", "glTF-Draco/Box.gltf") else {
        eprintln!("跳过：样例 Box/glTF-Draco 不存在");
        return;
    };
    let entry = import_glb(&path).expect("Draco glTF 必须能导入");

    assert_eq!(entry.meshes.len(), 1, "Box 只有 1 个网格");
    let mesh = &entry.meshes[0];
    assert_eq!(
        mesh.indices.len() / 3,
        12,
        "三角数必须与未压缩版一致（Box = 12）"
    );
    assert!(
        !mesh.positions.is_empty(),
        "顶点不能为空——空顶点正是修复前「没有可用的顶点或索引」的症状"
    );
    // Box 的 24 个点是「每个角独立法线」拆出来的，不是 8。
    assert_eq!(mesh.positions.len(), 24, "Draco 解出的点数 = 24");
    assert_eq!(mesh.normals.len(), mesh.positions.len(), "法线应与顶点等长");
    for (p, n) in mesh.positions.iter().zip(mesh.normals.iter()) {
        assert!(p.iter().all(|c| c.is_finite()), "位置必须有限");
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        assert!((len - 1.0).abs() < 1e-3, "法线应为单位向量，实得长度 {len}");
    }
    assert!(
        mesh.indices
            .iter()
            .all(|i| (*i as usize) < mesh.positions.len()),
        "所有索引必须落在顶点范围内"
    );
}

#[test]
fn draco_skinned_model_keeps_joints_and_weights() {
    let Some(path) = sample("RiggedFigure", "glTF-Draco/RiggedFigure.gltf") else {
        eprintln!("跳过：样例 RiggedFigure/glTF-Draco 不存在");
        return;
    };
    let entry = import_glb(&path).expect("带蒙皮的 Draco 资产必须能导入");
    let mesh = &entry.meshes[0];
    assert_eq!(mesh.indices.len() / 3, 256);
    assert!(!entry.skins.is_empty(), "RiggedFigure 必须带 skin");
    assert_eq!(mesh.weights.len(), mesh.positions.len(), "权重要与顶点等长");
    // JOINTS_0 / WEIGHTS_0 也要从 Draco 流里解出来：全部权重为 0 说明没接上。
    let mut nonzero = 0;
    for w in &mesh.weights {
        let sum: f32 = w.iter().sum();
        assert!(
            (sum - 1.0).abs() < 1e-2 || sum <= f32::EPSILON,
            "蒙皮权重和应为 1（或全 0 的非蒙皮顶点），实得 {sum}"
        );
        if sum > 0.0 {
            nonzero += 1;
        }
    }
    assert!(nonzero > 0, "至少要有顶点带非零蒙皮权重");
}
