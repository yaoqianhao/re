//! glTF-Sample-Assets 对接契约：真实 Khronos 样例的扩展解析。
//! 样例库位于本地 `glTF-Sample-Assets/`（不入版本库），存在时才跑。

use r3e_asset::{import_glb, import_gltf};
use std::path::Path;

fn sample(name: &str) -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../glTF-Sample-Assets/Models")
        .join(name)
        .join("glTF-Binary")
        .join(format!("{name}.glb"));
    p.exists().then_some(p)
}
use std::path::PathBuf;

#[test]
fn gltf_samples_all_import() {
    for name in [
        "Avocado",
        "TransmissionTest",
        "AnisotropyBarnLamp",
        "ClearCoatCarPaint",
        "SheenChair",
    ] {
        let Some(path) = sample(name) else { continue };
        let entry = import_glb(&path).unwrap_or_else(|e| panic!("{name} 导入失败: {e:?}"));
        assert!(!entry.materials.is_empty(), "{name} 无材质");
    }
}

#[test]
fn gltf_samples_pbr_extras_parsed() {
    // clearcoat：ClearCoatCarPaint 的材质 clearcoat=1。
    if let Some(p) = sample("ClearCoatCarPaint") {
        let e = import_glb(&p).unwrap();
        assert!(
            e.materials.iter().any(|m| m.pbr_extras.clearcoat > 0.9),
            "ClearCoatCarPaint 未解析出 clearcoat"
        );
    }
    // sheen：SheenChair 有绒感材质。
    if let Some(p) = sample("SheenChair") {
        let e = import_glb(&p).unwrap();
        assert!(
            e.materials.iter().any(|m| m.pbr_extras.sheen > 0.9),
            "SheenChair 未解析出 sheen"
        );
    }
    // transmission：TransmissionTest 有透射材质。
    if let Some(p) = sample("TransmissionTest") {
        let e = import_glb(&p).unwrap();
        assert!(
            e.materials.iter().any(|m| m.pbr_extras.transmission > 0.9),
            "TransmissionTest 未解析出 transmission"
        );
    }
    // anisotropy：AnisotropyBarnLamp 的各向异性金属。
    if let Some(p) = sample("AnisotropyBarnLamp") {
        let e = import_glb(&p).unwrap();
        assert!(
            e.materials.iter().any(|m| m.pbr_extras.anisotropy > 0.9),
            "AnisotropyBarnLamp 未解析出 anisotropy"
        );
        // 同模型还有 clearcoat（0.25）。
        assert!(
            e.materials.iter().any(|m| m.pbr_extras.clearcoat > 0.0),
            "AnisotropyBarnLamp 未解析出 clearcoat"
        );
    }
}

#[test]
fn gltf_samples_neutral_default() {
    // 基础 PBR 样例不应凭空产生扩展参数（旧资产零迁移）。
    if let Some(p) = sample("Avocado") {
        let e = import_glb(&p).unwrap();
        for m in &e.materials {
            let x = &m.pbr_extras;
            assert_eq!(x.clearcoat, 0.0);
            assert_eq!(x.transmission, 0.0);
            assert_eq!(x.anisotropy, 0.0);
            assert_eq!(x.sheen, 0.0);
            assert_eq!(x.ior, 1.5);
        }
    }
}

/// 文本 .gltf（非 glb）也必须能导入：未知扩展回退 + 外部贴图按 gltf 所在目录解析。
#[test]
fn gltf_samples_text_format_import() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../glTF-Sample-Assets/Models");
    for (name, check) in [("ClearCoatCarPaint", "clearcoat"), ("SheenChair", "sheen")] {
        let p = root.join(name).join("glTF").join(format!("{name}.gltf"));
        if !p.exists() {
            continue;
        }
        let e = import_gltf(&p).unwrap_or_else(|e| panic!("{name} 文本 gltf 导入失败: {e:?}"));
        assert!(!e.textures.is_empty(), "{name} 文本 gltf 外部贴图未读到");
        let has = e.materials.iter().any(|m| match check {
            "clearcoat" => m.pbr_extras.clearcoat > 0.9,
            "sheen" => m.pbr_extras.sheen > 0.9,
            _ => false,
        });
        assert!(has, "{name} 文本 gltf 未解析出 {check}");
    }
}
