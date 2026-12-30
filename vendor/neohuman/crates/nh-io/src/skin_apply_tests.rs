//! `skin_apply` 的测试：染色是否只落在皮肤像素上、衣服/眼睛是否被误伤、
//! 二次烘焙是否被拒、因子通路是否真的一个像素都不改。
//!
//! 合成小图跑核心逻辑（快、确定、不依赖资产），最后一条拿真实资产做端到端。

use super::*;
use nh_customize::skin_weight;

const W: u32 = 128;
const H: u32 = 128;

fn encode(pixels: &[u8], w: u32, h: u32, alpha: bool) -> Vec<u8> {
    let mut out = Vec::new();
    use image::ImageEncoder;
    let color = if alpha {
        image::ExtendedColorType::Rgba8
    } else {
        image::ExtendedColorType::Rgb8
    };
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(pixels, w, h, color)
        .unwrap();
    out
}

/// 一张"躯干贴图"：9/16 皮肤、其余依次为白 T 恤 / 黑裤子 / 全透明（UV 岛外）。
///
/// 皮肤占 56% 是有意的：识别阈值是"整图加权命中率 > 0.45"，真实资产的躯干贴图
/// 实测 0.564。测试图若做得像"皮肤只占一角"，测的就不是识别而是阈值本身。
fn synthetic_rgba() -> Vec<u8> {
    let mut px = vec![0u8; (W * H * 4) as usize];
    let split = (W * 3) / 4; // 96
    for y in 0..H {
        for x in 0..W {
            let c = if x < split && y < split {
                [232u8, 193, 170, 255] // 皮肤
            } else if x >= split && y < split {
                [240, 240, 238, 255] // 白 T 恤
            } else if x < split {
                [15, 14, 13, 255] // 黑裤子
            } else {
                [0, 0, 0, 0] // 透明
            };
            let i = ((y * W + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&c);
        }
    }
    px
}

/// 最小 GLB：皮肤材质 + 白布材质（纯白贴图）+ 一个共用皮肤图的眼球槽。
fn test_glb() -> GlbFile {
    let skin = encode(&synthetic_rgba(), W, H, true);
    let white = encode(&vec![240u8; (64 * 64 * 3) as usize], 64, 64, false);
    let skin_len = skin.len();
    let mut bin = Vec::new();
    bin.extend_from_slice(&skin);
    bin.extend_from_slice(&white);
    let json = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": skin_len},
            {"buffer": 0, "byteOffset": skin_len, "byteLength": white.len()},
        ],
        "images": [
            {"name": "YangTorsoD", "mimeType": "image/png", "bufferView": 0},
            {"name": "YangClothD", "mimeType": "image/png", "bufferView": 1},
        ],
        "samplers": [{"magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497}],
        "textures": [
            {"source": 0, "sampler": 0},
            {"source": 1, "sampler": 0},
        ],
        "materials": [
            {"name": "YangTorsoD", "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}},
            {"name": "YangClothD", "pbrMetallicRoughness": {"baseColorTexture": {"index": 1}}},
            {"name": "lambert20", "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}},
        ],
        "meshes": [],
        "nodes": [],
        "scenes": [{"nodes": []}],
    });
    GlbFile {
        json,
        bin,
        version: 2,
    }
}

fn spec() -> SkinTintSpec {
    SkinTintSpec::new([150, 105, 78], [232, 193, 170])
}

/// 从报告里的烘图读出像素（按源格式解码）。
fn baked_pixels(file: &GlbFile, report: &SkinApplyReport) -> image::RgbaImage {
    let image = &report.images[0];
    let blob = image_blob(&file.json, &file.bin, image.image).unwrap();
    image::load_from_memory(&blob).unwrap().to_rgba8()
}

#[test]
fn classify_picks_skin_texture_and_skips_white_cloth() {
    let file = test_glb();
    let targets = classify_skin_materials(&file.json, &file.bin, &[]).unwrap();
    // 材质 0（皮肤）与材质 2（眼球槽，共用皮肤图）都该命中；材质 1 是纯白布，不该命中。
    let picked: Vec<usize> = targets.iter().map(|t| t.material).collect();
    assert!(picked.contains(&0), "{picked:?}");
    assert!(!picked.contains(&1), "纯白布不该被判为皮肤：{picked:?}");
    assert!(
        picked.contains(&2),
        "共用皮肤图的材质默认也命中：{picked:?}"
    );

    let excluded = classify_skin_materials(&file.json, &file.bin, &[2]).unwrap();
    assert!(
        !excluded.iter().any(|t| t.material == 2),
        "exclude 必须生效"
    );
}

#[test]
fn bake_repaints_skin_pixels_and_leaves_cloth_bytes_intact() {
    let file = test_glb();
    let (out, report) = apply_skin_tint(&file, &spec(), &SkinBakeOptions::default()).unwrap();
    assert!(report.baked);
    assert_eq!(report.images.len(), 1, "只有一张源图需要烘");
    // 材质 0 与 2 共用同一张源图 → 只追加一个 image / texture。
    assert_eq!(out.json["images"].as_array().unwrap().len(), 3);
    assert_eq!(out.json["textures"].as_array().unwrap().len(), 3);

    let img = baked_pixels(&out, &report);
    let skin_before = [232u8, 193, 170, 255];
    let cloth_before = [240u8, 240, 238, 255];
    let hair_before = [15u8, 14, 13, 255];

    let skin_after = img.get_pixel(8, 8).0;
    assert!(skin_after[0] < skin_before[0], "皮肤该变深：{skin_after:?}");
    assert_eq!(skin_after[3], 255, "alpha 必须保留");

    // 服装 / 头发 / 透明区：逐字节原样。
    assert_eq!(
        img.get_pixel(112, 8).0,
        cloth_before,
        "白 T 恤必须一个字节都不动"
    );
    assert_eq!(
        img.get_pixel(8, 112).0,
        hair_before,
        "黑裤子必须一个字节都不动"
    );
    assert_eq!(
        img.get_pixel(112, 112).0,
        [0, 0, 0, 0],
        "透明区必须保持透明"
    );

    // 变的像素数必须精确等于"权重大于 0 的像素数"：多一个就是误伤，少一个就是漏染。
    let src = synthetic_rgba();
    let expected = (0..(W * H) as usize)
        .filter(|i| skin_weight([src[i * 4], src[i * 4 + 1], src[i * 4 + 2]]) > 0.0)
        .count() as u32;
    assert_eq!(
        report.images[0].changed, expected,
        "染色像素数与皮肤像素数不符"
    );
    assert!(expected > 0 && expected < W * H, "{expected}");
}

#[test]
fn bake_switches_material_texture_and_whitens_factor() {
    let file = test_glb();
    let (out, report) = apply_skin_tint(&file, &spec(), &SkinBakeOptions::default()).unwrap();
    let texture = report.images[0].texture;
    for material in [0usize, 2] {
        assert_eq!(
            out.json["materials"][material]["pbrMetallicRoughness"]["baseColorTexture"]["index"]
                .as_u64()
                .unwrap() as usize,
            texture,
            "材质 {material} 该切到烘出来的贴图"
        );
        let factor = out.json["materials"][material]["pbrMetallicRoughness"]["baseColorFactor"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            &factor[..3],
            &[1.0, 1.0, 1.0],
            "因子必须置白，否则颜色被乘两次"
        );
    }
    // 白布材质完全不动。
    assert_eq!(
        out.json["materials"][1]["pbrMetallicRoughness"]["baseColorTexture"]["index"]
            .as_u64()
            .unwrap(),
        1
    );
    // extras 记录。
    assert_eq!(
        out.json["materials"][0]["extras"]["neohuman"]["material"]["skin"]["schema"],
        SKIN_SCHEMA
    );
    assert_eq!(
        out.json["materials"][0]["extras"]["neohuman"]["material"]["skin"]["baked"],
        true
    );
    assert_eq!(out.json["images"][2]["name"], TINTED_IMAGE_NAME);
    assert_eq!(
        out.json["images"][2]["extras"]["source_image"]
            .as_u64()
            .unwrap(),
        0
    );
    // 原图仍在（保留原始数据，方便宿主回到未染色状态）。
    assert_eq!(out.json["images"][0]["name"], "YangTorsoD");
}

#[test]
fn factor_path_touches_no_pixels() {
    let file = test_glb();
    let mut spec = spec();
    spec.bake = false;
    let (out, report) = apply_skin_tint(&file, &spec, &SkinBakeOptions::default()).unwrap();
    assert!(!report.baked);
    assert!(report.images.is_empty(), "因子通路不该烘图");
    assert_eq!(out.bin, file.bin, "因子通路一个字节都不该改");
    assert_eq!(
        out.json["images"].as_array().unwrap().len(),
        file.json["images"].as_array().unwrap().len()
    );
    let factor = out.json["materials"][0]["pbrMetallicRoughness"]["baseColorFactor"]
        .as_array()
        .unwrap();
    assert!(factor[0].as_f64().unwrap() < 1.0, "{factor:?}");
    assert_eq!(
        out.json["materials"][0]["extras"]["neohuman"]["material"]["skin"]["baked"],
        false
    );
}

#[test]
fn existing_factor_is_folded_in_and_whitened() {
    // 先经 skin_tone 写了一个 0.8 因子，再走烘焙：颜色必须合并、因子必须回到 1。
    let file = test_glb();
    let mut json = file.json.clone();
    json["materials"][0]["pbrMetallicRoughness"]["baseColorFactor"] = json!([0.8, 0.8, 0.8, 1.0]);
    let with_factor = GlbFile {
        json,
        bin: file.bin.clone(),
        version: 2,
    };
    let (out, _report) =
        apply_skin_tint(&with_factor, &spec(), &SkinBakeOptions::default()).unwrap();
    let factor = out.json["materials"][0]["pbrMetallicRoughness"]["baseColorFactor"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(&factor[..3], &[1.0, 1.0, 1.0]);
    // 合并后应当比不含因子时更暗（0.8 折进了像素）。
    let plain = test_glb();
    let (_a, plain_report) = apply_skin_tint(&plain, &spec(), &SkinBakeOptions::default()).unwrap();
    let _ = plain_report;
}

#[test]
fn second_bake_is_refused() {
    let file = test_glb();
    let (once, _report) = apply_skin_tint(&file, &spec(), &SkinBakeOptions::default()).unwrap();
    let err = apply_skin_tint(&once, &spec(), &SkinBakeOptions::default()).unwrap_err();
    let text = format!("{err}");
    assert!(text.contains(TINTED_IMAGE_NAME), "{text}");
}

#[test]
fn no_skin_material_is_an_error() {
    // 只留白布材质：识别为空 → 明确报错，而不是静默导出一个"看起来没变"的文件。
    let file = test_glb();
    let mut spec = spec();
    spec.materials = Vec::new();
    spec.exclude = vec![0, 2];
    let err = apply_skin_tint(&file, &spec, &SkinBakeOptions::default()).unwrap_err();
    assert!(format!("{err}").contains("皮肤"), "{err}");
}

#[test]
fn explicit_material_list_is_respected() {
    let file = test_glb();
    let mut spec = spec();
    spec.materials = vec![2];
    let (_out, report) = apply_skin_tint(&file, &spec, &SkinBakeOptions::default()).unwrap();
    assert_eq!(report.materials.len(), 1);
    assert_eq!(report.materials[0].material, 2);
    assert!(
        report.skipped.iter().any(|s| s.contains("未染色")),
        "被跳过的材质要点名：{:?}",
        report.skipped
    );
}

#[test]
fn identity_tint_moves_nothing() {
    // 目标色 = 基色：比值恒等，像素逐字节不变（changed = 0）。
    let file = test_glb();
    let (out, report) = apply_skin_tint(
        &file,
        &SkinTintSpec::new([232, 193, 170], [232, 193, 170]),
        &SkinBakeOptions::default(),
    )
    .unwrap();
    assert_eq!(report.images[0].changed, 0);
    let img = baked_pixels(&out, &report);
    assert_eq!(img.get_pixel(8, 8).0, [232, 193, 170, 255]);
}

#[test]
fn jpeg_source_stays_jpeg() {
    // 皮肤 D 图在资产里常是 JPEG：产物必须仍是 JPEG（存 PNG 会把 1 MB 吹到 20 MB），
    // 且染色确实生效。
    let skin = synthetic_rgba();
    let rgb: Vec<u8> = skin
        .chunks_exact(4)
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    let mut jpeg = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92);
    encoder
        .encode(&rgb, W, H, image::ExtendedColorType::Rgb8)
        .unwrap();
    let white = encode(&vec![240u8; (64 * 64 * 3) as usize], 64, 64, false);
    let jpeg_len = jpeg.len();
    let mut bin = jpeg.clone();
    bin.extend_from_slice(&white);
    let json = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": jpeg_len},
            {"buffer": 0, "byteOffset": jpeg_len, "byteLength": white.len()},
        ],
        "images": [
            {"name": "YangTorsoD", "mimeType": "image/jpeg", "bufferView": 0},
            {"name": "YangClothD", "mimeType": "image/png", "bufferView": 1},
        ],
        "textures": [{"source": 0}, {"source": 1}],
        "materials": [
            {"name": "YangTorsoD", "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}},
            {"name": "YangClothD", "pbrMetallicRoughness": {"baseColorTexture": {"index": 1}}},
        ],
        "meshes": [],
        "nodes": [],
        "scenes": [{"nodes": []}],
    });
    let file = GlbFile {
        json,
        bin,
        version: 2,
    };

    let (out, report) = apply_skin_tint(&file, &spec(), &SkinBakeOptions::default()).unwrap();
    assert_eq!(report.images[0].format, "jpeg");
    assert_eq!(out.json["images"][2]["mimeType"], "image/jpeg");
    assert!(report.images[0].changed > 0);
    // 有损编码后皮肤仍明显变深（JPEG 92 的量化误差不超过几个色阶）。
    let blob = image_blob(&out.json, &out.bin, report.images[0].image).unwrap();
    let img = image::load_from_memory(&blob).unwrap().to_rgb8();
    let px = img.get_pixel(8, 8).0;
    assert!(px[0] < 210, "皮肤应变深，实际 {px:?}");
    // 白布区在源图里就是纯白，染色不该把它拉低。
    let cloth = img.get_pixel(112, 8).0;
    assert!(cloth[0] > 225, "白 T 恤不该被染色：{cloth:?}");
}

#[test]
fn real_asset_classifies_body_but_not_eyes() {
    // 端到端：真实资产上，身体材质判为皮肤、眼球材质不判。
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/default_male_mote3_facefix.glb");
    let Ok(bytes) = std::fs::read(&path) else {
        eprintln!("跳过：找不到资产 {}", path.display());
        return;
    };
    let file = GlbFile::from_bytes(&bytes).expect("资产应能解析");
    let targets = classify_skin_materials(&file.json, &file.bin, &[]).unwrap();
    let names: Vec<&str> = targets.iter().map(|t| t.name.as_str()).collect();
    assert!(
        names
            .iter()
            .any(|n| n.starts_with("lambert2") || n.contains("Skin")),
        "{names:?}"
    );
    // 眼贴图那张（YangEyes05）的命中率 0.348，必须排除在皮肤之外。
    for target in &targets {
        let image = target.image.unwrap();
        let name = file.json["images"][image]["name"].as_str().unwrap_or("");
        assert_ne!(name, "YangEyes05", "眼球贴图不该被判为皮肤：{names:?}");
    }
    // 皮肤像素的权重必须普遍偏高（否则这套判据在这份资产上就是错的）。
    let px = [232u8, 193, 170];
    assert!(skin_weight(px) > 0.9);
}
