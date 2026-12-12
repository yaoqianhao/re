//! `cameras`（核心规范）的导入契约（B6）。
//!
//! 相机节点在 glTF 里**没有几何**，所以像素层面上「导入成功」和「完全忽略」长得一模一样
//! —— 这正是它长期没人接的原因。这里的断言全在数据面：数量、节点下标、投影参数的单位，
//! 以及「朝向走的是与顶点 / 灯同一套世界变换」。
//!
//! 三个易错点：
//!
//! 1. **单位**：glTF 的 `yfov` 是**弧度**，引擎相机是角度制。不换算就得到 `0.7°` 的
//!    超长焦，画面「有东西但构图全错」；
//! 2. **定义表 vs 实例**：根部的 `cameras[]` 是定义表，真正的相机是「挂了 `camera` 的
//!    节点」—— 一个定义可以被多个节点引用，所以计数口径按节点走；
//! 3. **朝向**：glTF 相机沿节点本地 **-Z** 看，与灯同一约定；位置 / 朝向必须一起吃
//!    `diag(1,1,-1)` 镜像，否则相机与模型落在两个空间里。

use std::path::PathBuf;

use r3e_asset::{import_gltf, CameraKind};

fn sample(model: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(model)
        .join("glTF")
        .join(format!("{model}.gltf"));
    path.is_file().then_some(path)
}

#[test]
fn perspective_camera_imports_with_degrees_not_radians() {
    let Some(path) = sample("Cameras") else {
        eprintln!("跳过：缺少 Cameras 样例");
        return;
    };
    let entry = import_gltf(&path).expect("Cameras 应能导入");
    assert_eq!(entry.cameras.len(), 2, "两个相机节点各成一台");

    let persp = entry
        .cameras
        .iter()
        .find(|c| c.node_index == 1)
        .expect("节点 1 挂着透视相机");
    // 样例里节点与相机都没名字，最终退回节点路径 `node1` —— 名字只是给人看的，
    // 关键是别退化成空串（`Scene::register_asset_camera` 靠它去重）。
    assert_eq!(persp.name, "node1", "无名字时退回节点路径");
    let CameraKind::Perspective {
        yfov_deg,
        aspect,
        znear,
        zfar,
    } = persp.kind
    else {
        panic!("节点 1 应是透视相机");
    };
    // 样例 `yfov`: 0.7 弧度 ≈ 40.107°
    assert!(
        (yfov_deg - 0.7f32.to_degrees()).abs() < 1e-4,
        "yfov 必须从弧度换成角度，实际 {yfov_deg}"
    );
    assert_eq!(aspect, Some(1.0));
    assert!((znear - 0.01).abs() < 1e-6);
    assert_eq!(zfar, Some(100.0));

    // 朝向 / 上 / 右都必须是单位向量 —— 退化会让下游 normalize 出 NaN。
    for v in [persp.direction, persp.up, persp.right] {
        let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        assert!((len - 1.0).abs() < 1e-4, "方向向量未归一：{v:?} len={len}");
    }
    // 相机沿本地 -Z 看，但整个世界要乘 glTF → 引擎的 `diag(1,1,-1)` 镜像，
    // 所以引擎空间里这台相机的朝向是 **+Z**。这不是笔误：网格顶点、灯的方向走的是
    // 同一个镜像，三者只有一起翻，相机与模型的相对关系才保持不变。
    assert!(
        persp.direction[2] > 0.9,
        "镜像后朝向应为 +Z：{:?}",
        persp.direction
    );
}

#[test]
fn orthographic_camera_keeps_its_magnification() {
    let Some(path) = sample("Cameras") else {
        eprintln!("跳过：缺少 Cameras 样例");
        return;
    };
    let entry = import_gltf(&path).expect("Cameras 应能导入");
    let ortho = entry
        .cameras
        .iter()
        .find(|c| c.node_index == 2)
        .expect("节点 2 挂着正交相机");
    match ortho.kind {
        CameraKind::Orthographic {
            xmag,
            ymag,
            znear,
            zfar,
        } => {
            assert_eq!((xmag, ymag), (1.0, 1.0));
            assert!((znear - 0.01).abs() < 1e-6);
            assert!((zfar - 100.0).abs() < 1e-6);
        }
        other => panic!("节点 2 应是正交相机，实际 {other:?}"),
    }
}

#[test]
fn assets_without_cameras_stay_empty() {
    // 零迁移守卫：没有 `cameras` 的资产必须一条都没有，装配时一行都不碰渲染相机。
    let Some(path) = sample("Box") else {
        eprintln!("跳过：缺少 Box 样例");
        return;
    };
    let entry = import_gltf(&path).expect("Box 应能导入");
    assert!(entry.cameras.is_empty(), "Box 没有相机");
}
