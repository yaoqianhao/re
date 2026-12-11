//! `KHR_texture_transform` 导入契约：逐贴图槽位的 offset / scale / rotation。
//!
//! 用 Khronos 官方两个专用样例做夹具：
//! - `TextureTransformTest`：9 份材质，逐份只改一个轴（U / V / UV 偏移、旋转、缩放、
//!   三者叠加），是判定「变换有没有真的进数据」最干净的样本；
//! - `TextureTransformMultiTest`：把变换挂到 baseColor / emissive / normal /
//!   metallicRoughness / occlusion / clearcoat 六个槽位上，用来验证**槽位拆分**
//!   —— 同一份材质里不同贴图可以有不同变换，写进同一个字段就会互相污染。
//!
//! 样例缺失时跳过（`glTF-Sample-Assets` 是仓库资产，精简镜像里可能没有）。

use std::path::PathBuf;

use r3e_asset::{import_gltf, MaterialInfo};
use r3e_core::{
    UvTransform, UV_SLOT_BASE_COLOR, UV_SLOT_CLEARCOAT, UV_SLOT_CLEARCOAT_NORMAL,
    UV_SLOT_CLEARCOAT_ROUGHNESS, UV_SLOT_EMISSIVE, UV_SLOT_METALLIC_ROUGHNESS, UV_SLOT_NORMAL,
    UV_SLOT_OCCLUSION,
};

fn sample(model: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(model)
        .join("glTF")
        .join(format!("{model}.gltf"));
    path.is_file().then_some(path)
}

fn material<'a>(materials: &'a [MaterialInfo], name: &str) -> &'a MaterialInfo {
    materials
        .iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("找不到材质 `{name}`"))
}

fn assert_close(actual: UvTransform, offset: [f32; 2], scale: [f32; 2], rotation: f32) {
    for (a, e) in actual.offset.iter().zip(offset) {
        assert!(
            (a - e).abs() < 1e-6,
            "offset 应为 {offset:?}，实际 {actual:?}"
        );
    }
    for (a, e) in actual.scale.iter().zip(scale) {
        assert!(
            (a - e).abs() < 1e-6,
            "scale 应为 {scale:?}，实际 {actual:?}"
        );
    }
    assert!(
        (actual.rotation - rotation).abs() < 1e-6,
        "rotation 应为 {rotation}，实际 {actual:?}"
    );
}

#[test]
fn single_axis_transforms_land_in_base_color_slot() {
    let Some(path) = sample("TextureTransformTest") else {
        eprintln!("跳过：样例 TextureTransformTest 不存在");
        return;
    };
    let entry = import_gltf(&path).expect("TextureTransformTest 必须能导入");
    let m = &entry.materials;

    // 只改 U：offset [0.5, 0]
    let u = material(m, "Offset U");
    assert_close(u.slot_uv[UV_SLOT_BASE_COLOR], [0.5, 0.0], [1.0, 1.0], 0.0);
    // 只改 V
    let v = material(m, "Offset V");
    assert_close(v.slot_uv[UV_SLOT_BASE_COLOR], [0.0, 0.5], [1.0, 1.0], 0.0);
    // 旋转 22.5°（0.39269908 rad）
    let r = material(m, "Rotation");
    assert_close(
        r.slot_uv[UV_SLOT_BASE_COLOR],
        [0.0, 0.0],
        [1.0, 1.0],
        std::f32::consts::FRAC_PI_8,
    );
    // 缩放 1.5
    let s = material(m, "Scale");
    assert_close(s.slot_uv[UV_SLOT_BASE_COLOR], [0.0, 0.0], [1.5, 1.5], 0.0);
    // 三者叠加
    let all = material(m, "All");
    assert_close(
        all.slot_uv[UV_SLOT_BASE_COLOR],
        [-0.2, -0.1],
        [1.5, 1.5],
        0.3,
    );
    // 没有扩展的材质必须保持恒等（零迁移的锚点）
    let plain = material(m, "Correct");
    assert!(
        plain.slot_uv.iter().all(UvTransform::is_identity),
        "无扩展的材质不应带任何变换"
    );
}

#[test]
fn every_texture_slot_keeps_its_own_transform() {
    let Some(path) = sample("TextureTransformMultiTest") else {
        eprintln!("跳过：样例 TextureTransformMultiTest 不存在");
        return;
    };
    let entry = import_gltf(&path).expect("TextureTransformMultiTest 必须能导入");
    let m = &entry.materials;

    // 八个槽位挂着同一份变换（offset 0.705/0.285、rot 90°、scale 0.35），
    // 断言它们**分别**落进自己的槽位，而不是被材质级单值覆盖。
    let cases: [(&str, usize); 8] = [
        ("BaseColorTest0Mat", UV_SLOT_BASE_COLOR),
        ("EmissionTest0Mat", UV_SLOT_EMISSIVE),
        ("NormalTest0Mat", UV_SLOT_NORMAL),
        ("MetalRoughTest0Mat", UV_SLOT_METALLIC_ROUGHNESS),
        ("OcclusionTest0Mat", UV_SLOT_OCCLUSION),
        ("ClearcoatTest0Mat", UV_SLOT_CLEARCOAT),
        ("ClearcoatRoughTest0Mat", UV_SLOT_CLEARCOAT_ROUGHNESS),
        ("ClearcoatNormalTest0Mat", UV_SLOT_CLEARCOAT_NORMAL),
    ];
    let half_pi = std::f32::consts::FRAC_PI_2;
    for (name, slot) in cases {
        let mat = material(m, name);
        let t = mat.slot_uv[slot];
        assert!(
            !t.is_identity(),
            "`{name}` 的槽位 {slot} 必须带上变换，实际 {t:?}"
        );
        assert!(
            (t.rotation - half_pi).abs() < 1e-3,
            "`{name}` rotation 应为 90°"
        );
        assert!((t.offset[0] - 0.705).abs() < 1e-3, "`{name}` offset.u");
        assert!((t.offset[1] - 0.285).abs() < 1e-3, "`{name}` offset.v");
        assert!((t.scale[0] - 0.35).abs() < 1e-3, "`{name}` scale.u");
        // 只有目标槽位带变换：同一份材质的其它槽位必须仍是恒等
        // （例如 EmissionTest0Mat 的 baseColor 没有变换，只有 emissive 有）。
        for (other, transform) in mat.slot_uv.iter().enumerate() {
            if other == slot {
                continue;
            }
            assert!(
                transform.is_identity(),
                "`{name}` 的槽位 {other} 不该被别的贴图的变换污染"
            );
        }
    }

    // 对应的 `*SampleMat` 是同一套贴图但不带变换，必须保持恒等。
    let sample_mat = material(m, "BaseColorSampleMat");
    assert!(sample_mat.slot_uv.iter().all(UvTransform::is_identity));
}
