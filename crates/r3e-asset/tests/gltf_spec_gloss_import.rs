//! `KHR_materials_pbrSpecularGlossiness` 的**导入期转换**契约（B2）。
//!
//! 这个扩展的价值在于 `SpecGlossVsMetalRough` 自带对照组：同一个瓶子的左右
//! 两半分别用 specular-glossiness 与 metallic-roughness 描述，标签也有 SG / MR
//! 两版。于是「转换对不对」不必靠肉眼看像素，可以逐字段比对 —— 转出来的
//! SG 材质必须与美术手工配的 MR 材质**字段级相等**。
//!
//! 四条钉住的行为：
//!
//! 1. `Label Material SpecGloss`（specularFactor=[0,0,0]、glossinessFactor=0）
//!    转完必须与 `Label Material MetalRough` 完全一致；
//! 2. `BottleMat_SpecGloss` 的两张图必须合成成 baseColor + metallicRoughness
//!    两条合成贴图，而不是把原图直接塞给 metal-rough 槽位；
//! 3. 粗糙度来自 specularGlossiness 贴图的 **A 通道**（`1 - A`），不是 RGB；
//! 4. 没声明该扩展的资产必须停在原来的 metal-rough 值（零迁移锚点）。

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

#[test]
fn spec_gloss_label_matches_its_metal_rough_twin() {
    let Some(entry) = load("SpecGlossVsMetalRough") else {
        return;
    };
    let sg = material(&entry, "Label Material SpecGloss");
    let mr = material(&entry, "Label Material MetalRough");

    // 这就是「转换等价性」的核心：美术手工配的 MR 版，与 SG 版转出来的结果，
    // 在渲染层看到的每一项都必须相同。
    assert_eq!(
        sg.base_color, mr.base_color,
        "baseColor 必须与 MR 对照组一致"
    );
    assert_eq!(sg.metallic, mr.metallic, "metallic 必须与 MR 对照组一致");
    assert_eq!(sg.roughness, mr.roughness, "roughness 必须与 MR 对照组一致");
    assert_eq!(
        sg.base_color_texture, mr.base_color_texture,
        "两张材质引用同一张 label 图，下标必须相同"
    );
    assert_eq!(
        sg.roughness_texture, mr.roughness_texture,
        "SG 版没有 specularGlossinessTexture，不该凭空造出粗糙度图"
    );

    // 具体数值：specularFactor=[0,0,0] → 漫反射一分不扣；glossinessFactor=0
    // → roughness=1；metallic 恒 0。
    assert_eq!(sg.base_color, [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(sg.metallic, 0.0);
    assert_eq!(sg.roughness, 1.0);
}

#[test]
fn bottle_textures_are_synthesized_into_two_new_images() {
    let Some(entry) = load("SpecGlossVsMetalRough") else {
        return;
    };
    let sg = material(&entry, "BottleMat_SpecGloss");
    let (Some(base_idx), Some(rough_idx)) = (sg.base_color_texture, sg.roughness_texture) else {
        panic!("挂了两张源图的 SG 材质必须产出 baseColor 与 metallicRoughness 两张合成图");
    };
    assert_ne!(base_idx, rough_idx, "两张合成图必须是独立条目");
    assert!(sg.roughness_is_packed, "粗糙度在合成图的 G 通道");

    for idx in [base_idx, rough_idx] {
        let tex = entry
            .textures
            .get(idx as usize)
            .unwrap_or_else(|| panic!("贴图表里没有下标 {idx}"));
        let image = tex.image.as_ref().expect("合成图必须带像素");
        assert_eq!(
            (image.width, image.height),
            (2048, 2048),
            "尺寸随 diffuse 源图"
        );
        assert!(!tex.has_file, "合成图不是从文件读的");
        assert!(
            tex.filename.starts_with("<synthesized"),
            "合成图要能一眼认出来，实际是 `{}`",
            tex.filename
        );
    }

    // 合成之后 factor 必须回到 1.0，否则会乘两次（glTF 规定
    // `metallic = factor * tex.b`、`roughness = factor * tex.g`）。
    assert_eq!(sg.roughness, 1.0);
    assert_eq!(sg.metallic, 1.0);
    assert_eq!(sg.base_color, [1.0, 1.0, 1.0, 1.0]);
}

#[test]
fn roughness_comes_from_the_alpha_channel_of_the_spec_gloss_texture() {
    let Some(entry) = load("SpecGlossVsMetalRough") else {
        return;
    };
    let sg = material(&entry, "BottleMat_SpecGloss");
    let rough_idx = sg
        .roughness_texture
        .expect("应有合成的 metallicRoughness 图");
    let mr = entry.textures[rough_idx as usize]
        .image
        .as_ref()
        .expect("合成图必须带像素");

    // 源 specularGlossiness 图：RGB=specular（sRGB 编码）、A=glossiness（线性）。
    // 找一张挂它的材质拿不到原图下标（已被合成替换），故直接从源文件读。
    let src = sample("SpecGlossVsMetalRough").expect("样例存在");
    let dir = src.parent().expect("有父目录");
    let bytes =
        std::fs::read(dir.join("WaterBottle_specularGlossiness.png")).expect("源图应能读到");
    let src_img = image::load_from_memory(&bytes)
        .expect("源图应能解码")
        .to_rgba8();

    let mut checked = 0;
    for y in (0..mr.height).step_by(97) {
        for x in (0..mr.width).step_by(97) {
            let i = ((y as usize) * (mr.width as usize) + x as usize) * 4;
            let gloss = src_img
                .get_pixel(x.min(src_img.width() - 1), y.min(src_img.height() - 1))
                .0[3];
            // `roughness = clamp(1 - glossiness, 0.04, 1.0)`：0.04 下限来自
            // Khronos 示例的 `clamp(1.0 - glossinessFactor, 0.04, 1.0)`。
            let want = 255.0 * (1.0 - gloss as f32 / 255.0).clamp(0.04, 1.0);
            let got = mr.rgba[i + 1] as f32;
            assert!(
                (got - want).abs() <= 1.5,
                "({x},{y}) 粗糙度应来自 A 通道：A={gloss} → 期望 {want}，实际 {got}"
            );
            // B 通道是金属度：specular 高（>0.04）的像素必须真的变成金属，
            // 否则「specular=1 的纯金属」会被转成纯黑（diffuse 本来就是 0）。
            let spec = src_img
                .get_pixel(x.min(src_img.width() - 1), y.min(src_img.height() - 1))
                .0;
            let lin = |c: u8| {
                let v = c as f32 / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            let spec_max = lin(spec[0]).max(lin(spec[1])).max(lin(spec[2]));
            let want_m = if spec_max <= 0.04 {
                0.0
            } else {
                ((spec_max - 0.04) / 0.96).clamp(0.0, 1.0)
            };
            let got_m = mr.rgba[i + 2] as f32 / 255.0;
            assert!(
                (got_m - want_m).abs() <= 0.01,
                "({x},{y}) 金属度应由 max3(specular) 映射：spec_max={spec_max:.4} → 期望 {want_m:.4}，实际 {got_m:.4}"
            );
            checked += 1;
        }
    }
    assert!(checked > 100, "采样点太少，断言没有说服力");
}

#[test]
fn assets_without_the_extension_keep_their_metal_rough_values() {
    let Some(entry) = load("Box") else {
        return;
    };
    let mat = &entry.materials[0];
    // `Box` 是纯 metal-rough（材质名 `Red`，文件里写死 baseColorFactor=[0.8,0,0,1]、
    // metallicFactor=0、roughness 缺省 1）——转换器一行都不该碰它，
    // 所以这里的期望值就是 glTF 原文件声明的值，不是「中性缺省」。
    assert_eq!(
        mat.base_color,
        [0.8, 0.0, 0.0, 1.0],
        "不得被 specGloss 转换覆盖"
    );
    assert_eq!(mat.metallic, 0.0);
    assert_eq!(mat.roughness, 1.0);
    assert!(!mat.roughness_is_packed);
    assert_eq!(mat.roughness_texture, None);
}
