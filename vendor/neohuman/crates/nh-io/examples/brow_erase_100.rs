//! 擦除强度 100% 的验收探针：真跑一遍写盘，量「旧眉还剩多少」。
//!
//! 用法：`cargo run --release --example brow_erase_100 -p nh-io`
//!
//! 判读口径：眉带核心区（mask=1 的像素）里，颜色偏离邻近肤色超过 `TOL` 的像素
//! 就是没擦干净的旧眉。100% 强度下这个数应当接近 0（剩下的只可能是 JPEG 振铃）。
use std::io::Cursor;

use image::RgbImage;
use nh_customize::detail::{BrowShape, BrowSpec};
use nh_io::brow_apply;
use nh_io::brow_mask::BrowMaskOptions;
use nh_io::brow_write::{self, BrowWriteOptions};
use nh_io::GlbFile;

const TOL: i32 = 40;

fn main() {
    let out_dir = std::path::Path::new("target/brow_mask_probe");
    std::fs::create_dir_all(out_dir).expect("建目录");
    let asset = std::env::var("BROW_ASSET")
        .unwrap_or_else(|_| "assets/default_male_mote3_facefix.glb".into());
    let file = GlbFile::from_path(&asset).expect("读 asset");

    let spec = BrowSpec {
        shape: BrowShape::GentleArch,
        thickness: 0.55,
        length: 0.6,
        height: 0.5,
        tilt: 0.45,
        density: 0.5,
        erase_base: 1.0,
        ..BrowSpec::default()
    };
    let options = brow_apply::options_from_spec(&spec);
    // 统计要 mask，`brows_into_asset` 内部不开 emit_mask，所以这里单独跑一次擦除拿图。
    let plan = brow_apply::plan_brows(&file, &options).expect("规划");
    let build = plan.build_geometry(&options);
    let mask_options = BrowMaskOptions {
        erase: spec.erase_base,
        emit_mask: true,
        ..BrowMaskOptions::default()
    };
    let (out, erase) =
        nh_io::brow_mask::erase_base_brows(&file, &build, &mask_options).expect("擦除");
    println!("{}", erase.summary());

    // ---- 写盘通路核对（同参数，产物应与上面这张图一致）
    let write = BrowWriteOptions {
        erase_base: spec.erase_base,
        ..Default::default()
    };
    let (written, wrep) = brow_write::brows_into_asset(&file, &options, &write).expect("写盘");
    println!("{}", wrep.summary());
    let meshes_before = file.json["meshes"].as_array().map(|m| m.len()).unwrap_or(0);
    let meshes_now = written.json["meshes"]
        .as_array()
        .map(|m| m.len())
        .unwrap_or(0);
    println!(
        "  mesh 数 {meshes_before} → {meshes_now}（眉 mesh#{}）",
        wrep.mesh_index
    );

    // ---- 取擦前原图
    let orig_index = file.json["textures"]
        .get(erase.source_texture)
        .and_then(|t| t.get("source"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;
    let orig_bytes = image_bytes_of(&file, orig_index).expect("原图字节");
    let erased_bytes = image_bytes_of(&out, erase.image_index).expect("擦除图字节");
    let orig = image::load_from_memory(&orig_bytes)
        .expect("解原图")
        .to_rgb8();
    let after = image::load_from_memory(&erased_bytes)
        .expect("解擦除图")
        .to_rgb8();
    let mask = erase
        .mask_png
        .as_ref()
        .map(|png| image::load_from_memory(png).expect("解 mask").to_rgba8());
    assert_eq!(orig.dimensions(), after.dimensions(), "擦除不该改贴图尺寸");

    // ---- 量残差（mask 与原图同尺寸；不同尺寸时按最近邻重采样读）
    let skin = erase.skin_srgb;
    let skin_lum = lum(skin);
    let (mut core, mut core_bad, mut worst) = (0usize, 0usize, 0i32);
    let (mut band, mut band_bad) = (0usize, 0usize);
    let (mut bad_mask_sum, mut bad_mask_max) = (0u64, 0u8);
    if let Some(mask) = &mask {
        for y in 0..orig.height() {
            for x in 0..orig.width() {
                let mx = mask.width() * x / orig.width();
                let my = mask.height() * y / orig.height();
                let m = mask.get_pixel(mx.min(mask.width() - 1), my.min(mask.height() - 1))[0];
                if m < 128 {
                    continue;
                }
                band += 1;
                let px = *after.get_pixel(x, y);
                let dev = max_dev(px, skin);
                if dev > TOL {
                    band_bad += 1;
                    bad_mask_sum += m as u64;
                    bad_mask_max = bad_mask_max.max(m);
                }
                if m >= 250 {
                    core += 1;
                    worst = worst.max(dev);
                    if dev > TOL {
                        core_bad += 1;
                    }
                }
            }
        }
    }

    // ---- 带的整体亮度：擦除前眉是暗条，擦后应与周围肤色齐平
    println!(
        "\n[100% 擦除] 强度 {:.0}%  肤色 rgb({},{},{}) lum {:.1}",
        erase.strength * 100.0,
        skin[0],
        skin[1],
        skin[2],
        skin_lum
    );
    println!(
        "  眉带（mask≥0.5）{band} 像素，偏离肤色 >{TOL} 的 {} 个（{:.2}%）",
        band_bad,
        ratio(band_bad, band)
    );
    println!(
        "  核心区（mask=1）{core} 像素，偏离肤色 >{TOL} 的 {} 个（{:.2}%），最大单像素偏差 {worst}",
        core_bad,
        ratio(core_bad, core)
    );
    println!(
        "  带内平均色 擦前 rgb{} → 擦后 rgb{}（目标 rgb({},{},{})）",
        band_mean(&orig, mask.as_ref()),
        band_mean(&after, mask.as_ref()),
        skin[0],
        skin[1],
        skin[2]
    );
    let dark_before = dark_count(&orig, mask.as_ref(), skin_lum);
    let dark_after = dark_count(&after, mask.as_ref(), skin_lum);
    println!("  带内暗斑（亮度低于肤色 30 以上）擦前 {dark_before} → 擦后 {dark_after}");
    if band_bad > 0 {
        println!(
            "  残留暗斑的 mask 均值 {:.2}、最大 {}（1.0=核心，越小越靠羽化边）",
            bad_mask_sum as f32 / band_bad as f32 / 255.0,
            bad_mask_max
        );
    }
    // 判据：核心区必须一点旧眉不剩；羽化边按覆盖率混色是设计需要（硬擦会出刀切边），
    // 只要求整带暗斑降一个数量级以上。
    assert_eq!(core_bad, 0, "核心区还有旧眉残留");
    assert!(
        dark_after * 20 <= dark_before.max(20),
        "带内暗斑只从 {dark_before} 降到 {dark_after}，没擦干净"
    );

    // ---- 落并排对比图，人眼复核
    let mut sheet = RgbImage::new(orig.width(), orig.height() * 2);
    for (y, row) in orig.rows().enumerate() {
        for (x, px) in row.enumerate() {
            sheet.put_pixel(x as u32, y as u32, *px);
        }
    }
    for (y, row) in after.rows().enumerate() {
        for (x, px) in row.enumerate() {
            sheet.put_pixel(x as u32, orig.height() + y as u32, *px);
        }
    }
    rotate_for_view(&mut sheet, orig.height()); // 贴图是倒挂的 V 向，转正便于看
    sheet
        .save(out_dir.join("erase_100_compare.png"))
        .expect("存对比图");
    if let Some(png) = &erase.mask_png {
        std::fs::write(out_dir.join("brow_mask_100.png"), png).expect("写 mask");
    }
    nh_io::glb_write::save(&out, out_dir.join("mote3_brow_100.glb")).expect("存 GLB");
    nh_io::glb_write::save(&written, out_dir.join("mote3_brow_100_write.glb")).expect("存 GLB");
    println!(
        "对比图 → {}",
        out_dir.join("erase_100_compare.png").display()
    );
}

fn image_bytes_of(file: &GlbFile, image: usize) -> Option<Vec<u8>> {
    let view = file.json["images"][image]["bufferView"].as_u64()? as usize;
    let bv = &file.json["bufferViews"][view];
    let off = bv["byteOffset"].as_u64().unwrap_or(0) as usize;
    let len = bv["byteLength"].as_u64()? as usize;
    Some(file.bin[off..off + len].to_vec())
}

fn lum(rgb: [u8; 3]) -> f32 {
    0.2126 * rgb[0] as f32 + 0.7152 * rgb[1] as f32 + 0.0722 * rgb[2] as f32
}

fn max_dev(px: image::Rgb<u8>, skin: [u8; 3]) -> i32 {
    (0..3)
        .map(|i| (px[i] as i32 - skin[i] as i32).abs())
        .max()
        .unwrap_or(0)
}

fn ratio(a: usize, b: usize) -> f32 {
    if b == 0 {
        0.0
    } else {
        a as f32 * 100.0 / b as f32
    }
}

fn band_pixels<'a>(
    img: &'a RgbImage,
    mask: Option<&'a image::RgbaImage>,
) -> impl Iterator<Item = image::Rgb<u8>> + 'a {
    let (w, h) = img.dimensions();
    (0..h).flat_map(move |y| {
        let mask = mask;
        (0..w).filter_map(move |x| {
            let inside = mask.is_none_or(|m| {
                let mx = m.width() * x / w;
                let my = m.height() * y / h;
                m.get_pixel(mx.min(m.width() - 1), my.min(m.height() - 1))[0] >= 128
            });
            inside.then(|| *img.get_pixel(x, y))
        })
    })
}

fn band_mean(img: &RgbImage, mask: Option<&image::RgbaImage>) -> String {
    let (mut sum, mut n) = ([0f64; 3], 0usize);
    for px in band_pixels(img, mask) {
        for i in 0..3 {
            sum[i] += px[i] as f64;
        }
        n += 1;
    }
    if n == 0 {
        return "(空)".into();
    }
    format!(
        "({},{},{})",
        (sum[0] / n as f64).round() as u32,
        (sum[1] / n as f64).round() as u32,
        (sum[2] / n as f64).round() as u32
    )
}

fn dark_count(img: &RgbImage, mask: Option<&image::RgbaImage>, skin_lum: f32) -> usize {
    band_pixels(img, mask)
        .filter(|px| lum([px[0], px[1], px[2]]) < skin_lum - 30.0)
        .count()
}

/// 贴图在 UV 里是 V 向倒挂的，翻一次更好看；上下两半分别翻。
fn rotate_for_view(sheet: &mut RgbImage, half: u32) {
    let (w, h) = sheet.dimensions();
    let copy = image::DynamicImage::ImageRgb8(sheet.clone()).to_rgb8();
    for y in 0..h {
        let src_y = if y < half {
            half - 1 - y
        } else {
            half + (h - 1 - y)
        };
        for x in 0..w {
            sheet.put_pixel(x, y, *copy.get_pixel(x, src_y.min(h - 1)));
        }
    }
    let _ = Cursor::new(Vec::<u8>::new());
}
