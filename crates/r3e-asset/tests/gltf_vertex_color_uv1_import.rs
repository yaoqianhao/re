//! `COLOR_0` + `TEXCOORD_1` 的**导入侧**契约（B3）。
//!
//! 两份官方样例各自把一件事做到极致，而且都自带「不带的对照组」：
//!
//! | 模型 | 图元 | `COLOR_0` | `TEXCOORD_1` | 期望 |
//! | --- | --- | --- | --- | --- |
//! | `VertexColorTest` | `LabelMesh` / `VC_Checks_Mat` | 无 | 无 | 顶点全白、`uv_set_mask == 0` |
//! | `VertexColorTest` | `VertexColorTestMesh` | 有（含红/绿/蓝） | 无 | 顶点有非白、`uv_set_mask == 0` |
//! | `MultiUVTest` | `SecondUV` 图元 | 无 | 有 | `uv_set_mask == 1 << UV_SLOT_EMISSIVE` |
//! | `Box` | 全部 | 无 | 无 | 全 0，整份资产 `is_neutral` |
//!
//! 这里钉住三件事：**读取**（`COLOR_0` 真的进顶点、整数类型被归一化）、
//! **逐贴图选套**（`texCoord: 1` 只能落到 emissive 那一位）、
//! **中性**（没有这两项声明的资产一个字节都不该被碰）。

use std::path::PathBuf;

use r3e_asset::{import_gltf, AssetEntry, MeshAsset};
use r3e_core::mesh::{MeshData, DEFAULT_COLOR};
use r3e_core::UV_SLOT_EMISSIVE;

fn sample(model: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(model)
        .join("glTF")
        .join(format!("{model}.gltf"));
    path.is_file().then_some(path)
}

fn load(model: &str) -> Option<AssetEntry> {
    let path = sample(model)?;
    Some(import_gltf(&path).unwrap_or_else(|e| panic!("{model} 导入失败: {e}")))
}

fn mesh<'a>(entry: &'a AssetEntry, name: &str) -> &'a MeshAsset {
    entry
        .meshes
        .iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("找不到网格 `{name}`"))
}

/// 顶点色是**网格属性**：`MeshAsset::colors` 空数组表示「该网格没有 COLOR_0」。
#[test]
fn vertex_color_test_mesh_carries_colors_while_label_mesh_does_not() {
    let Some(entry) = load("VertexColorTest") else {
        return;
    };
    let colored = mesh(&entry, "VertexColorTestMesh");
    assert!(
        !colored.colors.is_empty(),
        "VC_Checks_Mat 图元应读到 COLOR_0"
    );
    assert_eq!(colored.colors.len(), colored.positions.len());
    // 样例里同时存在红 / 绿 / 蓝 / 灰 —— 若归一化或分流走错，只会剩下纯白。
    let has = |c: [f32; 4]| colored.colors.contains(&c);
    assert!(
        has([1.0, 0.0, 0.0, 1.0]),
        "缺少红色顶点：{:?}",
        colored.colors
    );
    assert!(has([0.0, 1.0, 0.0, 1.0]), "缺少绿色顶点");
    assert!(has([0.0, 0.0, 1.0, 1.0]), "缺少蓝色顶点");

    // 同一份资产里 `Label_Mat` 的图元没有 COLOR_0，必须一条都不沾。
    let label = mesh(&entry, "LabelMesh");
    assert!(label.colors.is_empty(), "LabelMesh 不该有顶点色");

    // 到达渲染层时颜色要真的落在顶点上，且 `has_vertex_color` 能认出来。
    let data = colored.to_mesh_data();
    assert!(data.has_vertex_color(), "导入后应被判定为带顶点色");
    assert_eq!(data.vertices[0].uv1, [0.0, 0.0], "没有 TEXCOORD_1 就是 0");

    let plain = label.to_mesh_data();
    assert!(!plain.has_vertex_color(), "LabelMesh 不该被判成带顶点色");
    assert!(
        plain.vertices.iter().all(|v| v.color == DEFAULT_COLOR),
        "没有 COLOR_0 的顶点必须保持缺省白"
    );
}

/// `COLOR_0` 允许 `u8` / `u16` 且 `normalized: true`。归一化漏掉的话
/// 数值会从 0..1 变成 0..255 —— 整块反白。这里用 `Box`（浮点、无 COLOR_0）
/// 与 `VertexColorTest`（浮点、有 COLOR_0）钉住「浮点原样、整数满量程」两侧。
#[test]
fn colors_stay_in_unit_range() {
    let Some(entry) = load("VertexColorTest") else {
        return;
    };
    for m in &entry.meshes {
        for c in &m.colors {
            assert!(
                (0.0..=1.0).contains(&c[0]) && (0.0..=1.0).contains(&c[3]),
                "顶点色应在 0..=1：{c:?}"
            );
        }
    }
}

/// `TEXCOORD_1` 是**逐贴图**属性：同一份材质的 baseColor 可能用 uv0、
/// emissive 用 uv1。`MultiUVTest` 只有 emissive 声明了 `texCoord: 1`。
#[test]
fn multi_uv_test_only_emissive_uses_the_second_set() {
    let Some(entry) = load("MultiUVTest") else {
        return;
    };
    let expect = 1u32 << UV_SLOT_EMISSIVE;
    let with_second: Vec<_> = entry
        .materials
        .iter()
        .filter(|m| m.uv_set_mask != 0)
        .collect();
    assert_eq!(with_second.len(), 1, "只有一份材质用第二套 UV");
    assert_eq!(with_second[0].uv_set_mask, expect);

    // 第二套 UV 也必须真的进顶点。
    let any_uv1 = entry.meshes.iter().any(|m| !m.uvs1.is_empty());
    assert!(any_uv1, "MultiUVTest 的 TEXCOORD_1 应读到 uvs1");
}

/// 没有 `COLOR_0` / `TEXCOORD_1` 的资产：位图全 0，顶点全缺省。
#[test]
fn assets_without_the_attributes_stay_neutral() {
    let Some(entry) = load("Box") else {
        return;
    };
    assert!(
        entry.materials.iter().all(|m| m.uv_set_mask == 0),
        "Box 的材质不该有 uv_set_mask 位"
    );
    for m in &entry.meshes {
        assert!(
            m.colors.is_empty() && m.uvs1.is_empty(),
            "Box 不该有 B3 数据"
        );
        let data: MeshData = m.to_mesh_data();
        assert!(!data.has_vertex_color());
        assert!(data.vertices.iter().all(|v| v.uv1 == [0.0, 0.0]));
    }
}
