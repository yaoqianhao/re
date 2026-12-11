//! `KHR_materials_specular` / `sheen` / `iridescence` 的**贴图槽**导入契约。
//!
//! 这三类扩展在引擎里原本只有标量因子，贴图被整块丢掉（specular 的高光强度图、
//! sheen 的织物颜色/粗糙度图、iridescence 的薄膜厚度图）。P1-B 把它们接到
//! `MaterialInfo` / `MaterialData` 的独立槽位上，这里用 Khronos 官方样例钉住：
//!
//! - `SpecularTest`：一个材质只挂 `specularTexture`、另一个只挂 `specularColorTexture`
//!   —— 验证两张图是**独立槽位**，不是「同一张图的两个通道」；
//! - `CompareSpecular` / `SheenCloth` / `IridescenceAbalone`：两张图指向同一 image，
//!   `register_texture` 按 image 去重，两个槽位的值必须相等；
//! - `IridescenceLamp`：只有厚度图、没有强度图；顺带钉住「厚度取 Maximum 不是 Minimum」。
//!
//! 样例缺失时跳过（`glTF-Sample-Assets` 是仓库资产，精简镜像里可能没有）。

use std::path::PathBuf;

use r3e_asset::{import_gltf, AssetEntry, MaterialInfo};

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

fn material<'a>(entry: &'a AssetEntry, name: &str) -> &'a MaterialInfo {
    entry
        .materials
        .iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("找不到材质 `{name}`"))
}

/// 除被测扩展外，其余扩展贴图槽必须保持 None —— 防止解析串槽。
fn assert_other_ext_slots_empty(mat: &MaterialInfo) {
    assert_eq!(mat.ext_transmission_texture, None, "transmission 不该被填");
    assert_eq!(mat.ext_thickness_texture, None, "thickness 不该被填");
    assert_eq!(mat.ext_anisotropy_texture, None, "anisotropy 不该被填");
    assert_eq!(mat.ext_clearcoat_texture, None, "clearcoat 不该被填");
    assert_eq!(
        mat.ext_clearcoat_roughness_texture, None,
        "clearcoatRoughness 不该被填"
    );
    assert_eq!(
        mat.ext_clearcoat_normal_texture, None,
        "clearcoatNormal 不该被填"
    );
}

#[test]
fn specular_texture_and_color_texture_are_separate_slots() {
    let Some(entry) = load("SpecularTest") else {
        eprintln!("跳过：样例 SpecularTest 不存在");
        return;
    };

    // M2_SpecTex：只声明 specularTexture（A 通道 = 强度）。
    let spec_only = material(&entry, "M2_SpecTex");
    assert!(
        spec_only.ext_specular_texture.is_some(),
        "specularTexture 必须进 specular 槽"
    );
    assert_eq!(
        spec_only.ext_specular_color_texture, None,
        "没声明 specularColorTexture 时颜色槽必须留空"
    );
    assert_other_ext_slots_empty(spec_only);
    // 槽位值必须是 `AssetEntry::textures` 的合法下标。
    let idx = spec_only.ext_specular_texture.unwrap() as usize;
    assert!(
        idx < entry.textures.len(),
        "specular 槽下标 {idx} 越界（共 {} 张）",
        entry.textures.len()
    );

    // M4_whiteTex：只声明 specularColorTexture（RGB = F0 颜色）。
    let color_only = material(&entry, "M4_whiteTex");
    assert_eq!(
        color_only.ext_specular_texture, None,
        "没声明 specularTexture 时强度槽必须留空"
    );
    assert!(
        color_only.ext_specular_color_texture.is_some(),
        "specularColorTexture 必须进颜色槽"
    );
    assert_other_ext_slots_empty(color_only);
    // 两张是不同 image，槽位下标也必须不同（证明没有合并成一张）。
    assert_ne!(
        spec_only.ext_specular_texture, color_only.ext_specular_color_texture,
        "两张不同的图不能落到同一个槽位"
    );

    // M1.1_specFac：纯标量材质，两个槽都必须是 None（零迁移锚点）。
    let scalar_only = material(&entry, "M1.1_specFac");
    assert_eq!(scalar_only.ext_specular_texture, None);
    assert_eq!(scalar_only.ext_specular_color_texture, None);
}

#[test]
fn paired_textures_sharing_one_image_land_in_equal_slots() {
    // 这三份样例里成对的两张贴图指向同一个 image；register_texture 按 image 去重，
    // 所以两个槽位拿到同一个下标。共享一张图时 shader 会采两次同一张纹理，
    // 但语义正确（各读各的通道），也避免重复解码。
    for (model, name) in [
        ("CompareSpecular", "glTF Logo Specular"),
        ("SheenCloth", "SheenClothMat"),
        ("IridescenceAbalone", "IridescenceAbalone"),
    ] {
        let Some(entry) = load(model) else {
            eprintln!("跳过：样例 {model} 不存在");
            continue;
        };
        let mat = material(&entry, name);
        let (a, b) = match model {
            "CompareSpecular" => (mat.ext_specular_texture, mat.ext_specular_color_texture),
            "SheenCloth" => (mat.ext_sheen_color_texture, mat.ext_sheen_roughness_texture),
            _ => (
                mat.ext_iridescence_texture,
                mat.ext_iridescence_thickness_texture,
            ),
        };
        assert!(a.is_some(), "{model}/{name} 的第一个贴图槽没填上");
        assert_eq!(a, b, "{model}/{name} 的两张图来自同一 image，槽位应相等");
    }
}

#[test]
fn sheen_textures_fill_both_slots() {
    let Some(entry) = load("SheenCloth") else {
        eprintln!("跳过：样例 SheenCloth 不存在");
        return;
    };
    let mat = material(&entry, "SheenClothMat");
    assert!(
        mat.ext_sheen_color_texture.is_some(),
        "sheenColorTexture 丢了"
    );
    assert!(
        mat.ext_sheen_roughness_texture.is_some(),
        "sheenRoughnessTexture 丢了"
    );
    assert_other_ext_slots_empty(mat);
    // SheenChair 只声明标量（sheenColorFactor / sheenRoughnessFactor），槽位必须留空。
    if let Some(chair) = load("SheenChair") {
        let f = material(&chair, "fabric Mystere Mango Velvet");
        assert_eq!(f.ext_sheen_color_texture, None);
        assert_eq!(f.ext_sheen_roughness_texture, None);
    }
}

#[test]
fn iridescence_thickness_map_uses_maximum_not_minimum() {
    let Some(entry) = load("IridescenceLamp") else {
        eprintln!("跳过：样例 IridescenceLamp 不存在");
        return;
    };
    // 这份材质只有厚度图（index 2），没有强度图。
    let mat = material(&entry, "IridescenceLampIridescence");
    assert!(
        mat.ext_iridescence_texture.is_none(),
        "这份材质没声明 iridescenceTexture"
    );
    assert!(
        mat.ext_iridescence_thickness_texture.is_some(),
        "iridescenceThicknessTexture 必须进厚度槽"
    );
    // 规范：无强度图时厚度就是 iridescenceThicknessMaximum（这里 515，Minimum 是 485）。
    // 取错会整体偏到蓝紫端，所以这条断言同时是「别改回 Minimum」的护栏。
    assert!(
        (mat.pbr_extras.iridescence_thickness - 515.0).abs() < 1e-3,
        "厚度应取 iridescenceThicknessMaximum=515，实际 {}",
        mat.pbr_extras.iridescence_thickness
    );
    assert!((mat.pbr_extras.iridescence - 1.0).abs() < 1e-6);
    assert!((mat.pbr_extras.iridescence_ior - 1.8).abs() < 1e-6);
}

#[test]
fn materials_without_extensions_keep_all_slots_empty() {
    // 零迁移锚点：不带这些扩展的资产，十二个扩展贴图槽全 None。
    let Some(entry) = load("Box") else {
        eprintln!("跳过：样例 Box 不存在");
        return;
    };
    for mat in &entry.materials {
        assert_eq!(mat.ext_specular_texture, None, "{}", mat.name);
        assert_eq!(mat.ext_specular_color_texture, None, "{}", mat.name);
        assert_eq!(mat.ext_sheen_color_texture, None, "{}", mat.name);
        assert_eq!(mat.ext_sheen_roughness_texture, None, "{}", mat.name);
        assert_eq!(mat.ext_iridescence_texture, None, "{}", mat.name);
        assert_eq!(mat.ext_iridescence_thickness_texture, None, "{}", mat.name);
        assert_eq!(mat.ext_clearcoat_roughness_texture, None, "{}", mat.name);
        assert_eq!(mat.ext_clearcoat_normal_texture, None, "{}", mat.name);
    }
}

/// `clearcoatRoughnessTexture` 与 `clearcoatNormalTexture` 各自独占槽位。
///
/// `ClearCoatTest` 是把 clearcoat 的三张附图拆开写的官方样例：每个材质只挂其中一张，
/// 所以「串槽」在这份资产上会立刻暴露成「两个槽同时被填」。
#[test]
fn clearcoat_three_maps_land_in_their_own_slots() {
    let Some(entry) = load("ClearCoatTest") else {
        eprintln!("跳过：样例 ClearCoatTest 不存在");
        return;
    };
    let slots = |name: &str| {
        let m = material(&entry, name);
        (
            m.ext_clearcoat_texture,
            m.ext_clearcoat_roughness_texture,
            m.ext_clearcoat_normal_texture,
        )
    };

    // 三个「只挂一张」的材质：只有对应槽有值，另两个必须留空。
    let (c, r, n) = slots("Partial_Coated");
    assert!(c.is_some(), "clearcoatTexture 丢了");
    assert_eq!((r, n), (None, None), "只有 clearcoatTexture 时另两槽应留空");

    let (c, r, n) = slots("RoughVariations_Coated");
    assert_eq!(c, None, "没声明 clearcoatTexture");
    assert!(r.is_some(), "clearcoatRoughnessTexture 丢了");
    assert_eq!(n, None);

    let (c, r, n) = slots("CoatNorm_Coated");
    assert_eq!((c, r), (None, None));
    assert!(n.is_some(), "clearcoatNormalTexture 丢了");

    // 纯标量材质：三槽全空。
    for name in ["Simple_Coated", "BaseNorm_Coated"] {
        let (c, r, n) = slots(name);
        assert_eq!((c, r, n), (None, None, None), "{name} 不该有清漆贴图");
    }

    // CoatNorm 与 SharedNorm 用的是**两张不同的法线图**（index 3 / 2），
    // 槽位下标必须不同 —— 若解析时把 clearcoatNormalTexture 错认成底材法线图，
    // 两者会退化成同一个 image 而相等。
    let coat_n = slots("CoatNorm_Coated").2;
    let shared_n = slots("SharedNorm_Coated").2;
    assert!(coat_n.is_some() && shared_n.is_some());
    assert_ne!(coat_n, shared_n, "两张不同的清漆法线图不能落到同一槽位");
}

/// `anisotropyTexture` 的导入槽（此前只接了旋转角，图整块丢掉）。
#[test]
fn anisotropy_texture_lands_in_its_slot() {
    let Some(entry) = load("AnisotropyBarnLamp") else {
        eprintln!("跳过：样例 AnisotropyBarnLamp 不存在");
        return;
    };
    let mat = material(&entry, "Lamp Metal");
    assert!(
        mat.ext_anisotropy_texture.is_some(),
        "anisotropyTexture 必须进 anisotropy 槽"
    );
    // 强度是标量，与贴图各自独立。
    assert!(
        (mat.pbr_extras.anisotropy - 1.0).abs() < 1e-6,
        "anisotropyStrength 应为 1，实际 {}",
        mat.pbr_extras.anisotropy
    );
    // anisotropy 槽已占用；这份材质同时挂了 clearcoat（含清漆法线图），其余槽仍须为空。
    assert_eq!(mat.ext_transmission_texture, None);
    assert_eq!(mat.ext_thickness_texture, None);
    assert_eq!(mat.ext_clearcoat_texture, None);
    assert_eq!(mat.ext_clearcoat_roughness_texture, None);
    assert!(
        mat.ext_clearcoat_normal_texture.is_some(),
        "Lamp Metal 声明了 clearcoatNormalTexture"
    );
    assert_eq!(mat.ext_iridescence_texture, None);
    assert_eq!(
        mat.ext_iridescence_thickness_texture, None,
        "Lamp Metal 没有虹彩扩展"
    );
}
#[test]
fn iridescence_thickness_minimum_and_maximum_are_both_imported() {
    let Some(entry) = load("IridescenceLamp") else {
        eprintln!("跳过：样例 IridescenceLamp 不存在");
        return;
    };
    // 这份材质声明 Maximum=515 / Minimum=485，且挂了一张厚度图。
    let mat = material(&entry, "IridescenceLampIridescence");
    assert!((mat.pbr_extras.iridescence_thickness - 515.0).abs() < 1e-3);
    assert!(
        (mat.pbr_extras.iridescence_thickness_min - 485.0).abs() < 1e-3,
        "薄膜厚度下界应取 iridescenceThicknessMinimum=485，实际 {}",
        mat.pbr_extras.iridescence_thickness_min
    );
    // 同一份文件里的另一份材质是 405 / 385，确认不是把全局缺省当成了 min。
    let other = material(&entry, "IridescenceLampTransmissionIridescence");
    assert!((other.pbr_extras.iridescence_thickness - 405.0).abs() < 1e-3);
    assert!((other.pbr_extras.iridescence_thickness_min - 385.0).abs() < 1e-3);
    // 没声明 iridescence 的材质必须停在规范缺省（100 / 400），不能借用别人的值。
    for mat in &entry.materials {
        if mat.name.contains("Iridescence") {
            continue;
        }
        assert!(
            (mat.pbr_extras.iridescence_thickness_min - 100.0).abs() < 1e-3
                && (mat.pbr_extras.iridescence_thickness - 400.0).abs() < 1e-3,
            "{} 不该继承别的材质的厚度",
            mat.name
        );
    }
}
