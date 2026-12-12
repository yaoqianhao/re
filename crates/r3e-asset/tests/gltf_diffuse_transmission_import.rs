//! `KHR_materials_diffuse_transmission` 的**导入侧**契约（B1）。
//!
//! 这个扩展只有三个字段：一个强度因子、一个颜色因子、两张贴图。看起来简单，
//! 但它有四个容易读错的点，全部用 Khronos 官方样例钉住：
//!
//! 1. 强度贴图取 **A 通道**（`material_info.glsl:366` 是 `.a`），不是常见的 `.r`
//!    —— 通道选错在灰度图上几乎是同一个数，样例里看不出来，只能靠代码契约；
//! 2. 两张贴图是**独立槽位**：`DiffuseTransmissionTest` 里 20 份材质各自只挂一张，
//!    串槽会立刻表现成「两个槽同时被填」；
//! 3. `diffuseTransmissionColorFactor` 是**线性 RGB**，缺省白 —— 不是 [0,0,0]，
//!    写黑会让透射光整体消失；
//! 4. 没声明扩展的材质必须停在 factor=0 / 两槽 None（零迁移锚点）。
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

/// 除漫透射外，其余扩展贴图槽必须保持 None —— 防止解析串槽。
fn assert_other_ext_slots_empty(mat: &MaterialInfo) {
    assert_eq!(mat.ext_transmission_texture, None, "transmission 不该被填");
    assert_eq!(mat.ext_thickness_texture, None, "thickness 不该被填");
    assert_eq!(mat.ext_anisotropy_texture, None, "anisotropy 不该被填");
    assert_eq!(mat.ext_clearcoat_texture, None, "clearcoat 不该被填");
    assert_eq!(mat.ext_specular_texture, None, "specular 不该被填");
    assert_eq!(mat.ext_sheen_color_texture, None, "sheenColor 不该被填");
    assert_eq!(mat.ext_iridescence_texture, None, "iridescence 不该被填");
}

#[test]
fn factor_and_color_factor_import_from_the_official_matrix() {
    // `DiffuseTransmissionTest` 是一张 5×4 的对照矩阵：
    //   行 = diffuseTransmissionFactor (0 / .25 / .5 / .75 / 1)
    //   列 = 颜色因子白 / 红、强度贴图、颜色贴图、无扩展
    // 这里按列各取一份，钉住三个标量字段。
    let Some(entry) = load("DiffuseTransmissionTest") else {
        eprintln!("跳过：样例 DiffuseTransmissionTest 不存在");
        return;
    };
    assert_eq!(
        entry.materials.len(),
        29,
        "这份样例有 29 份材质（20 份漫透射 + 8 份 unlit 对照 + 1 份地板）"
    );

    // 只写因子：0 → 1 两端。
    let zero = material(&entry, "Factor 0.0");
    assert_eq!(zero.pbr_extras.diffuse_transmission, 0.0);
    assert_eq!(zero.pbr_extras.diffuse_transmission_color, [1.0, 1.0, 1.0]);
    assert_eq!(zero.ext_diffuse_transmission_texture, None);
    assert_eq!(zero.ext_diffuse_transmission_color_texture, None);

    let full = material(&entry, "Factor 1.0");
    assert!((full.pbr_extras.diffuse_transmission - 1.0).abs() < 1e-6);

    // 中间档：0.25 / 0.5 / 0.75 必须原样进来（被 clamp 或取整都会露馅）。
    for (name, want) in [
        ("Factor 0.25", 0.25),
        ("Factor 0.5", 0.5),
        ("Factor 0.75", 0.75),
    ] {
        let m = material(&entry, name);
        assert!(
            (m.pbr_extras.diffuse_transmission - want).abs() < 1e-6,
            "{name} 的因子应为 {want}，实际 {}",
            m.pbr_extras.diffuse_transmission
        );
    }

    // 颜色因子：[1, 0, 0] 是纯红 —— 缺省值若写成 [0,0,0] 整列会变黑。
    let red = material(&entry, "ColorFactor 1.0");
    assert!((red.pbr_extras.diffuse_transmission - 1.0).abs() < 1e-6);
    assert_eq!(
        red.pbr_extras.diffuse_transmission_color,
        [1.0, 0.0, 0.0],
        "颜色因子必须按声明读入，不能用缺省白覆盖"
    );
}

#[test]
fn the_two_textures_are_independent_slots() {
    let Some(entry) = load("DiffuseTransmissionTest") else {
        eprintln!("跳过：样例 DiffuseTransmissionTest 不存在");
        return;
    };

    // 只挂强度图的那一列：颜色槽必须留空。
    let strength_only = material(&entry, "Texture 1.0");
    let s = strength_only
        .ext_diffuse_transmission_texture
        .expect("diffuseTransmissionTexture 必须进强度槽");
    assert_eq!(
        strength_only.ext_diffuse_transmission_color_texture, None,
        "没声明 diffuseTransmissionColorTexture 时颜色槽必须留空"
    );
    assert!(
        (s as usize) < entry.textures.len(),
        "强度槽下标 {s} 越界（共 {} 张）",
        entry.textures.len()
    );
    assert!((strength_only.pbr_extras.diffuse_transmission - 1.0).abs() < 1e-6);
    assert_eq!(
        strength_only.pbr_extras.diffuse_transmission_color,
        [1.0, 1.0, 1.0]
    );

    // 只挂颜色图的那一列：强度槽必须留空。
    let color_only = material(&entry, "ColorTexture 1.0");
    assert_eq!(
        color_only.ext_diffuse_transmission_texture, None,
        "没声明 diffuseTransmissionTexture 时强度槽必须留空"
    );
    let c = color_only
        .ext_diffuse_transmission_color_texture
        .expect("diffuseTransmissionColorTexture 必须进颜色槽");

    // 两张图在样例里指向不同 image（0 与 2），槽位下标也必须不同 ——
    // 若解析时把两张图认成同一张，这里会退化成相等。
    assert_ne!(s, c, "两张不同的图不能落到同一槽位");

    // 因子为 0 但挂了图：两个槽仍要如实记录（关闭与否由 shader 的 factor 决定，
    // 导入侧不该因为 factor=0 就把贴图丢掉 —— 那样动画/别名改因子就恢复不了）。
    let off_with_map = material(&entry, "Texture 0.0");
    assert!(off_with_map.ext_diffuse_transmission_texture.is_some());
    assert_eq!(off_with_map.pbr_extras.diffuse_transmission, 0.0);

    for m in [
        strength_only,
        color_only,
        off_with_map,
        material(&entry, "ColorFactor 0.5"),
    ] {
        assert_other_ext_slots_empty(m);
    }
}

#[test]
fn teacup_declares_both_factor_and_color_with_per_material_texture() {
    // `DiffuseTransmissionTeacup`：两份材质都是 factor=1、颜色 (0.84, 0.8, 0.74)，
    // 但各挂一张**不同**的强度图（index 2 / 5）。这是「同一套参数 + 各自贴图」的
    // 典型写法，最容易被「一份材质覆盖全场」的实现弄错。
    let Some(entry) = load("DiffuseTransmissionTeacup") else {
        eprintln!("跳过：样例 DiffuseTransmissionTeacup 不存在");
        return;
    };
    let saucer = material(&entry, "tea_saucer");
    let cup = material(&entry, "tea_cup");

    for (name, m) in [("tea_saucer", saucer), ("tea_cup", cup)] {
        assert!(
            (m.pbr_extras.diffuse_transmission - 1.0).abs() < 1e-6,
            "{name}"
        );
        assert_eq!(
            m.pbr_extras.diffuse_transmission_color,
            [0.84, 0.8, 0.74],
            "{name} 的颜色因子应原样读入（不是四舍五入到整数）"
        );
        assert!(
            m.ext_diffuse_transmission_texture.is_some(),
            "{name} 强度图丢了"
        );
        assert_eq!(
            m.ext_diffuse_transmission_color_texture, None,
            "{name} 没有颜色图"
        );
    }
    assert_ne!(
        saucer.ext_diffuse_transmission_texture, cup.ext_diffuse_transmission_texture,
        "两份材质的两张强度图是不同 image，不能共用同一个槽位下标"
    );
}

#[test]
fn plant_uses_color_texture_only() {
    // `DiffuseTransmissionPlant` 的 leaves：factor=0.1（很弱），只有颜色图。
    let Some(entry) = load("DiffuseTransmissionPlant") else {
        eprintln!("跳过：样例 DiffuseTransmissionPlant 不存在");
        return;
    };
    let leaves = material(&entry, "leaves");
    assert!((leaves.pbr_extras.diffuse_transmission - 0.1).abs() < 1e-6);
    assert_eq!(
        leaves.pbr_extras.diffuse_transmission_color,
        [1.0, 1.0, 1.0]
    );
    assert_eq!(leaves.ext_diffuse_transmission_texture, None);
    assert!(
        leaves.ext_diffuse_transmission_color_texture.is_some(),
        "leaves 的 diffuseTransmissionColorTexture 丢了"
    );

    // 同一份资产里没声明扩展的材质必须完全中性（零迁移锚点）。
    for name in ["base", "wings"] {
        let m = material(&entry, name);
        assert_eq!(m.pbr_extras.diffuse_transmission, 0.0, "{name}");
        assert_eq!(
            m.pbr_extras.diffuse_transmission_color,
            [1.0, 1.0, 1.0],
            "{name} 的颜色因子必须停在缺省白"
        );
        assert_eq!(m.ext_diffuse_transmission_texture, None);
        assert_eq!(m.ext_diffuse_transmission_color_texture, None);
    }
}

#[test]
fn assets_without_the_extension_keep_neutral_defaults() {
    // 零迁移的硬锚点：整份资产里一份 dt 材质都没有时，全部字段停在缺省。
    let Some(entry) = load("Box") else {
        eprintln!("跳过：样例 Box 不存在");
        return;
    };
    for mat in &entry.materials {
        assert_eq!(mat.pbr_extras.diffuse_transmission, 0.0, "{}", mat.name);
        assert_eq!(
            mat.pbr_extras.diffuse_transmission_color,
            [1.0, 1.0, 1.0],
            "{}",
            mat.name
        );
        assert_eq!(mat.ext_diffuse_transmission_texture, None, "{}", mat.name);
        assert_eq!(
            mat.ext_diffuse_transmission_color_texture, None,
            "{}",
            mat.name
        );
    }
}
