//! `eye_bake` 的测试：贴图回写是否真的改了像素、是否只动眼球槽、是否会二次上色。
//!
//! 合成小图跑核心逻辑（快、确定、不依赖资产），最后一条拿真实资产做端到端。

use super::*;
use crate::eye_apply::EyeSlotTarget;
use nh_customize::{IrisWeave, PupilForm};

const W: u32 = 128;
const H: u32 = 128;

/// 合成一张"眼贴"：眼白 240、虹膜灰 90、瞳孔 20，圆心 (0.25,0.5)/(0.75,0.5)。
fn synthetic_pixels() -> Vec<u8> {
    let frame = test_frame();
    let mut px = vec![0u8; (W * H * 3) as usize];
    for y in 0..H {
        for x in 0..W {
            let u = (x as f32 + 0.5) / W as f32;
            let v = (y as f32 + 0.5) / H as f32;
            let mut color = [240u8, 238, 236];
            if let Some(p) = frame.local(Vec2::new(u, v)) {
                let r = p.length();
                if r <= 1.0 {
                    color = [90, 88, 86];
                    if r <= frame.pupil_ratio {
                        color = [20, 20, 22];
                    }
                }
            }
            let i = ((y * W + x) * 3) as usize;
            px[i..i + 3].copy_from_slice(&color);
        }
    }
    px
}

fn test_frame() -> EyeFrame {
    EyeFrame {
        centers: [[0.25, 0.5], [0.75, 0.5], [0.0, 0.0], [0.0, 0.0]],
        count: 2,
        radius: 0.2,
        pupil_ratio: 0.16,
        ref_lum: 0.09,
        whole_eye: false,
        pupil_uv_limit: 0.0,
        iris_uv_min: 0.0,
    }
}

/// 最小 GLB：一张眼图 + 三槽材质 + 一个共用同图的非眼球材质（用来验证"不误伤"）。
fn test_glb() -> GlbFile {
    let px = synthetic_pixels();
    let mut png = Vec::new();
    {
        use image::ImageEncoder;
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&px, W, H, image::ExtendedColorType::Rgb8)
            .unwrap();
    }
    let pbr = || {
        json!({
            "baseColorTexture": {"index": 0},
            "baseColorFactor": [0.5, 0.5, 0.5, 1.0],
            "metallicFactor": 0.0,
            "roughnessFactor": 0.6,
        })
    };
    let json = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": png.len()}],
        "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": png.len()}],
        "images": [{"name": "YangEyes05", "mimeType": "image/png", "bufferView": 0}],
        "samplers": [{"magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497}],
        "textures": [{"source": 0, "sampler": 0}],
        "materials": [
            {"name": "lambert20", "pbrMetallicRoughness": pbr()},
            {"name": "lambert23", "pbrMetallicRoughness": pbr()},
            {"name": "lambert24", "pbrMetallicRoughness": pbr()},
            {"name": "YangSkin", "pbrMetallicRoughness": pbr()},
        ],
        "meshes": [],
        "nodes": [],
        "scenes": [{"nodes": []}],
    });
    GlbFile {
        json,
        bin: png,
        version: 2,
    }
}

fn spec(weave: IrisWeave, form: PupilForm) -> EyeTintSpec {
    EyeTintSpec {
        iris: [0.02, 0.10, 0.55],
        pupil: [0.01, 0.01, 0.01],
        sclera: [1.0, 1.0, 1.0],
        pupil_mix: 1.0,
        sclera_mix: 0.0,
        pupil_follow: false,
        weave,
        weave_strength: 0.7,
        form,
        pupil_scale: 1.0,
        highlight: 0.0,
        slots: vec![
            EyeSlotTarget {
                material: 0,
                role: EyeSlotRole::Iris,
            },
            EyeSlotTarget {
                material: 1,
                role: EyeSlotRole::Pupil,
            },
            EyeSlotTarget {
                material: 2,
                role: EyeSlotRole::Sclera,
            },
        ],
    }
}

fn baked_rgb(file: &GlbFile, report: &EyeBakeReport) -> (u32, u32, Vec<u8>) {
    let view = file.json["images"][report.image]["bufferView"]
        .as_u64()
        .unwrap() as usize;
    let entry = &file.json["bufferViews"][view];
    let offset = entry["byteOffset"].as_u64().unwrap_or(0) as usize;
    let length = entry["byteLength"].as_u64().unwrap() as usize;
    let img = image::load_from_memory(&file.bin[offset..offset + length])
        .expect("新图应能解码")
        .to_rgb8();
    let (w, h) = (img.width(), img.height());
    (w, h, img.into_raw())
}

fn at(rgb: &[u8], w: u32, u: f32, v: f32) -> [u8; 3] {
    let x = ((u * w as f32) as u32).min(w - 1) as usize;
    let y = ((v * w as f32) as u32).min(w - 1) as usize;
    let i = (y * w as usize + x) * 3;
    [rgb[i], rgb[i + 1], rgb[i + 2]]
}

#[test]
fn bakes_new_texture_and_retargets_eye_slots_only() {
    let (file, report) = bake_eye_texture(
        &test_glb(),
        &spec(IrisWeave::Radial, PupilForm::Round),
        &test_frame(),
        &EyeBakeOptions::default(),
    )
    .expect("回写应成功");

    // 原图保留，新图追加
    assert_eq!(file.json["images"].as_array().unwrap().len(), 2);
    assert_eq!(file.json["textures"].as_array().unwrap().len(), 2);
    assert_eq!(
        file.json["images"][report.image]["name"],
        PAINTED_IMAGE_NAME
    );
    assert_eq!(file.json["images"][0]["name"], "YangEyes05");
    // sampler 跟着走（REPEAT 不能掉成 CLAMP）
    assert_eq!(file.json["textures"][report.texture]["sampler"], json!(0));

    // 三个眼球槽换到新纹理且因子回白
    for material in [0usize, 1, 2] {
        assert_eq!(
            file.json["materials"][material]["pbrMetallicRoughness"]["baseColorTexture"]["index"],
            json!(report.texture)
        );
        assert_eq!(
            file.json["materials"][material]["pbrMetallicRoughness"]["baseColorFactor"],
            json!([1.0, 1.0, 1.0, 1.0])
        );
    }
    // 共用同一张图的皮肤材质不许动
    assert_eq!(
        file.json["materials"][3]["pbrMetallicRoughness"]["baseColorTexture"]["index"],
        json!(0)
    );
    assert_eq!(
        file.json["materials"][3]["pbrMetallicRoughness"]["baseColorFactor"],
        json!([0.5, 0.5, 0.5, 1.0])
    );
    // 实际只有三个槽被记录
    assert_eq!(report.materials, vec![0, 1, 2]);

    // extras 里留下回写凭据与花纹参数
    assert_eq!(
        file.json["materials"][0]["extras"]["neohuman"]["eye"]["baked"]["baked"],
        json!(true)
    );
    assert_eq!(
        file.json["materials"][0]["extras"]["neohuman"]["eye"]["baked"]["pattern"]["weave"],
        json!("radial")
    );
    assert_eq!(
        file.json["materials"][0]["extras"]["neohuman"]["eye"]["schema"],
        json!(EYE_SCHEMA)
    );

    // BIN 里真的多了一段像素数据，buffers[0] 长度跟着涨
    assert!(report.bytes > 100);
    assert_eq!(
        file.json["buffers"][0]["byteLength"].as_u64().unwrap() as usize,
        file.bin.len()
    );
}

#[test]
fn iris_center_gets_iris_color_and_pupil_stays_dark() {
    let (file, report) = bake_eye_texture(
        &test_glb(),
        &spec(IrisWeave::Solid, PupilForm::Round),
        &test_frame(),
        &EyeBakeOptions::default(),
    )
    .expect("回写应成功");
    let (w, h, rgb) = baked_rgb(&file, &report);
    assert_eq!((w, h), (W, H));

    // 左眼虹膜中环（0.6 倍半径处）：应是蓝色
    let frame = test_frame();
    let mid = at(&rgb, w, 0.25 + 0.6 * frame.radius, 0.5);
    assert!(
        i32::from(mid[2]) > i32::from(mid[0]) + 40,
        "虹膜应被染成蓝色，实际 {mid:?}"
    );
    // 瞳孔中心：应为 near-black 的瞳孔色，且比虹膜暗
    let pupil = at(&rgb, w, 0.25, 0.5);
    assert!(
        u8::max(u8::max(pupil[0], pupil[1]), pupil[2]) < 40,
        "瞳孔应保持深色，实际 {pupil:?}"
    );
    // 远离两个圆的位置（两圆中点距圆心只有 1.25R，仍落在 1.35R 的渐变边缘里，
    // 不能当"眼白"用）：sclera_mix = 0，颜色必须与原图逐字节相同
    let gap = at(&rgb, w, 0.5, 0.15);
    assert_eq!(gap, [240, 238, 236]);

    // 重绘范围 ≈ 两个圆的包围盒，不该是全图
    let expect = 2.0 * std::f32::consts::PI * (frame.radius * W as f32 * BOX_PAD).powi(2);
    assert!(
        (report.repainted as f32) < expect * 1.2,
        "重绘像素 {} 超出圆面积估计 {expect}",
        report.repainted
    );
}

#[test]
fn weave_actually_changes_pixels() {
    let frame = test_frame();
    let opts = EyeBakeOptions::default();
    let (solid, r1) = bake_eye_texture(
        &test_glb(),
        &spec(IrisWeave::Solid, PupilForm::Round),
        &frame,
        &opts,
    )
    .unwrap();
    let (radial, r2) = bake_eye_texture(
        &test_glb(),
        &spec(IrisWeave::Radial, PupilForm::Round),
        &frame,
        &opts,
    )
    .unwrap();
    let (_w, _, a) = baked_rgb(&solid, &r1);
    let (_, _, b) = baked_rgb(&radial, &r2);
    let diff = a.iter().zip(b.iter()).filter(|(x, y)| x != y).count();
    assert!(
        diff > 100,
        "radial 与 solid 的像素只差 {diff} 个，花纹没画上去"
    );
}

#[test]
fn pupil_form_changes_shape() {
    let frame = test_frame();
    let opts = EyeBakeOptions::default();
    let (round, r1) = bake_eye_texture(
        &test_glb(),
        &spec(IrisWeave::Solid, PupilForm::Round),
        &frame,
        &opts,
    )
    .unwrap();
    let (slit, r2) = bake_eye_texture(
        &test_glb(),
        &spec(IrisWeave::Solid, PupilForm::Slit),
        &frame,
        &opts,
    )
    .unwrap();
    let (w, _, a) = baked_rgb(&round, &r1);
    let (_, _, b) = baked_rgb(&slit, &r2);
    // 竖直方向离圆心 0.2R：竖缝（纵向 1.7 倍）仍盖着、圆形瞳孔已经让开，
    // 所以 slit 那里应更暗。
    let lum = |c: [u8; 3]| c.iter().map(|v| *v as u32).sum::<u32>();
    let (u, v) = (0.25, 0.5 - 0.2 * test_frame().radius);
    let pa = at(&a, w, u, v);
    let pb = at(&b, w, u, v);
    assert!(
        lum(pb) < lum(pa),
        "竖缝应在圆顶处仍为瞳孔（更暗）：round {pa:?} vs slit {pb:?}"
    );
    // 水平方向同理反过来：圆形瞳孔窄、竖缝更窄，同一半径处 slit 已让开
    let (u, v) = (0.25 + 0.2 * test_frame().radius, 0.5);
    let ha = at(&a, w, u, v);
    let hb = at(&b, w, u, v);
    assert!(
        lum(hb) >= lum(ha),
        "水平方向 slit 应比 round 早让开：round {ha:?} vs slit {hb:?}"
    );
}

#[test]
fn sclera_mix_tints_whole_ball() {
    let mut s = spec(IrisWeave::Solid, PupilForm::Round);
    s.sclera = [0.6, 0.05, 0.05];
    s.sclera_mix = 1.0;
    let (file, report) =
        bake_eye_texture(&test_glb(), &s, &test_frame(), &EyeBakeOptions::default()).unwrap();
    let (w, _, rgb) = baked_rgb(&file, &report);
    let gap = at(&rgb, w, 0.5, 0.15);
    assert!(
        i32::from(gap[0]) > i32::from(gap[2]) + 40,
        "sclera_mix=1 时远离虹膜处也该被染红，实际 {gap:?}"
    );
}

#[test]
fn second_bake_is_rejected() {
    let first = bake_eye_texture(
        &test_glb(),
        &spec(IrisWeave::Solid, PupilForm::Round),
        &test_frame(),
        &EyeBakeOptions::default(),
    )
    .unwrap();
    // 产物上再回写一次：源图已经是 nh_eye_painted，必须拒绝而不是压两遍花纹
    let err = bake_eye_texture(
        &first.0,
        &spec(IrisWeave::Radial, PupilForm::Round),
        &test_frame(),
        &EyeBakeOptions::default(),
    )
    .expect_err("二次回写应被拒绝");
    assert!(format!("{err}").contains(PAINTED_IMAGE_NAME));
}

#[test]
fn invalid_frame_is_rejected() {
    let err = bake_eye_texture(
        &test_glb(),
        &spec(IrisWeave::Solid, PupilForm::Round),
        &EyeFrame::default(),
        &EyeBakeOptions::default(),
    )
    .expect_err("没有圆心应报错");
    assert!(format!("{err}").contains("EyeFrame"));
}

#[test]
fn jpeg_format_is_honored() {
    let opts = EyeBakeOptions {
        supersample: 1,
        format: EyeBakeFormat::Jpeg,
        quality: 92,
    };
    let (file, report) = bake_eye_texture(
        &test_glb(),
        &spec(IrisWeave::Solid, PupilForm::Round),
        &test_frame(),
        &opts,
    )
    .unwrap();
    assert_eq!(file.json["images"][report.image]["mimeType"], "image/jpeg");
    assert_eq!(report.format, "jpeg");
    // JPEG 允许有损，只验证能解回来且尺寸一致
    let (w, h, _) = baked_rgb(&file, &report);
    assert_eq!((w, h), (W, H));
}

/// 真实资产端到端：默认基座的 YangEyes05 是 2048² JPEG，三槽共用。
///
/// 圆心 / 半径是该资产反算出来的常量（左眼 u≈0.307、右眼 u≈0.754、v≈0.746、
/// R≈0.196，与工作台一致 —— 左右并不对称，别照着"0.25/0.75"想当然）；
/// 这里只用来验证"真图上画得出来"，不参与生产逻辑。
#[test]
fn real_asset_bakes() {
    const SRC: &str = "E:/neohuman/assets/default_male_mote3_facefix.glb";
    if !std::path::Path::new(SRC).exists() {
        eprintln!("跳过：{SRC} 不存在");
        return;
    }
    let file = GlbFile::from_path(SRC).expect("读资产");
    let frame = EyeFrame {
        centers: [[0.307, 0.746], [0.754, 0.746], [0.0, 0.0], [0.0, 0.0]],
        count: 2,
        radius: 0.196,
        pupil_ratio: 0.16,
        ref_lum: 0.01,
        whole_eye: false,
        pupil_uv_limit: 0.0,
        iris_uv_min: 0.0,
    };
    let mut s = spec(IrisWeave::Starburst, PupilForm::Slit);
    s.slots = vec![
        EyeSlotTarget {
            material: 12,
            role: EyeSlotRole::Iris,
        },
        EyeSlotTarget {
            material: 13,
            role: EyeSlotRole::Pupil,
        },
        EyeSlotTarget {
            material: 14,
            role: EyeSlotRole::Sclera,
        },
    ];
    let opts = EyeBakeOptions {
        supersample: 1,
        format: EyeBakeFormat::Png,
        quality: 95,
    };
    let (out, report) = bake_eye_texture(&file, &s, &frame, &opts).expect("真实资产回写");
    assert_eq!((report.width, report.height), (2048, 2048));
    assert!(report.repainted > 100_000, "重绘像素 {}", report.repainted);
    assert!(!report.materials.is_empty());

    let (w, _, rgb) = baked_rgb(&out, &report);
    let mid = at(&rgb, w, 0.307 + 0.6 * frame.radius, 0.746);
    assert!(mid[2] > mid[0] + 30, "真实资产虹膜未变蓝：{mid:?}");
    // 竖缝：竖直方向仍压在缝里（深），水平方向已回到虹膜本体（偏蓝）。
    // 中心那一点不能当判据 —— 原图虹膜正中有一块白色高光，`mix` 留的 6% 底色
    // 会把它抬到灰度 70 上下，看着仍然"深"，但不该用数值卡死。
    let in_slit = at(&rgb, w, 0.307, 0.746 - 0.05);
    let out_slit = at(&rgb, w, 0.307 + 0.05, 0.746);
    let lum = |c: [u8; 3]| c[0] as i32 + c[1] as i32 + c[2] as i32;
    assert!(
        lum(in_slit) < lum(out_slit) - 30,
        "竖缝没画出来：缝内 {in_slit:?} / 缝外 {out_slit:?}"
    );
    assert!(out_slit[2] > out_slit[0], "缝外应为虹膜蓝：{out_slit:?}");
}

/// 带 alpha 的眼贴：回写必须把 alpha 逐像素带过去。
///
/// 资产里确有 RGBA 贴图（睫毛、半透明角膜走的就是这条路），一旦退化成 3 通道，
/// 材质的 `alphaMode: BLEND` 还在，宿主会把整张图当不透明 —— 睫毛糊成一圈色块。
#[test]
fn alpha_channel_survives_the_bake() {
    let file = test_glb_rgba();
    let (out, report) = bake_eye_texture(
        &file,
        &spec(IrisWeave::Solid, PupilForm::Round),
        &test_frame(),
        &EyeBakeOptions::default(),
    )
    .expect("RGBA 源图回写应成功");

    let view = out.json["images"][report.image]["bufferView"]
        .as_u64()
        .unwrap() as usize;
    let entry = &out.json["bufferViews"][view];
    let offset = entry["byteOffset"].as_u64().unwrap_or(0) as usize;
    let length = entry["byteLength"].as_u64().unwrap() as usize;
    let img = image::load_from_memory(&out.bin[offset..offset + length])
        .expect("新图应能解码")
        .to_rgba8();
    assert_eq!((img.width(), img.height()), (W, H));
    // 四角 alpha 原样（源图四角写的是 0，中间虹膜区 255）
    for (x, y) in [(0u32, 0u32), (W - 1, H - 1)] {
        assert_eq!(img.get_pixel(x, y)[3], 0, "角落 alpha 应保持透明");
    }
    let iris_alpha = img.get_pixel((0.25 * W as f32) as u32, (0.5 * H as f32) as u32)[3];
    assert_eq!(iris_alpha, 255, "虹膜区 alpha 应保持不透明");
}

/// JPEG 没有 alpha：RGBA 源图走 JPEG 时必须先剥通道，而不是报编码错误。
#[test]
fn jpeg_bake_strips_alpha_instead_of_failing() {
    let opts = EyeBakeOptions {
        supersample: 1,
        format: EyeBakeFormat::Jpeg,
        quality: 90,
    };
    let (out, report) = bake_eye_texture(
        &test_glb_rgba(),
        &spec(IrisWeave::Solid, PupilForm::Round),
        &test_frame(),
        &opts,
    )
    .expect("RGBA 源图走 JPEG 应成功");
    assert_eq!(out.json["images"][report.image]["mimeType"], "image/jpeg");
    let (w, h, _) = baked_rgb(&out, &report);
    assert_eq!((w, h), (W, H));
}

/// 与 [`test_glb`] 相同，但源图是 RGBA（四角 alpha=0）。
fn test_glb_rgba() -> GlbFile {
    let rgb = synthetic_pixels();
    let mut rgba = Vec::with_capacity((W * H * 4) as usize);
    for (idx, px) in rgb.chunks_exact(3).enumerate() {
        let x = (idx as u32) % W;
        let y = (idx as u32) / W;
        let corner = (x < 4 || x + 4 >= W) && (y < 4 || y + 4 >= H);
        rgba.extend_from_slice(&[px[0], px[1], px[2], if corner { 0 } else { 255 }]);
    }
    let mut png = Vec::new();
    {
        use image::ImageEncoder;
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&rgba, W, H, image::ExtendedColorType::Rgba8)
            .unwrap();
    }
    let mut file = test_glb();
    file.json["bufferViews"][0]["byteLength"] = json!(png.len());
    file.json["buffers"][0]["byteLength"] = json!(png.len());
    file.bin = png;
    file
}
