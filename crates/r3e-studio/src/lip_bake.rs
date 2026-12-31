//! 唇色贴图烘焙 + 实时唇色贴图生成（对齐 neohuman 的 `LipPaint` UV 遮罩混色）。
//!
//! 男基座的脸皮贴图是纯肤色（唇部根本没画在贴图上），女基座则自带粉唇；neohuman
//! 工作台靠 `nh_customize::LipPaint` 在材质阶段按 UV 遮罩混色，导出不烘贴图。r3e 引擎
//! 的 PBR 材质没有这条实时混色通路，于是在这里把同一套 `LipPaint` 计算落到两处：
//!
//! * 烘焙：`bake_lip_texture` 把混色结果编码成 PNG 追加进 GLB 并改写 face-skin 贴图；
//! * 预览：`paint_lips` 产出 RGBA，由 `StudioApp::apply_lip_live` 交给视口替换贴图。
//!
//! 两处共用 [`paint_lips`]，保证「看到的」与「烘出来的」逐像素同源。

use std::io::Cursor;

use glam::Vec2;
use nh_customize::{LipFrame, LipPaint};
use nh_io::glb::GlbFile;
use serde_json::json;

/// 与 neohuman `lip_paint.rs` 同一套脸皮材质判别（`lambert12` 是打包男基座的脸）。
pub(crate) fn is_face_skin_material(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let skin = lower.contains("face") || lower.contains("skin") || lower == "lambert12";
    let part = [
        "lash", "brow", "eye", "teeth", "mouth", "tear", "tongue", "hair",
    ]
    .iter()
    .any(|keyword| lower.contains(keyword));
    skin && !part
}

/// 抽出来的一张脸皮贴图（sRGB 8 位 RGB 原图 + 引用它的脸皮材质名）。
#[derive(Debug, Clone)]
pub struct LipTextureSource {
    pub image_index: usize,
    pub material_names: Vec<String>,
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// 一次 `paint_lips` 的结果。
pub struct PaintedLips {
    pub rgba: Vec<u8>,
    pub changed_pixels: usize,
}

/// 按配方与捏脸求值结果构造唇色绘制参数；强度为 0 时返回 `None`。
pub fn lip_paint_for(
    recipe: &crate::recipe::StudioRecipe,
    face_values: &std::collections::BTreeMap<String, f32>,
) -> Option<LipPaint> {
    let strength = face_values
        .get("lip_color")
        .copied()
        .unwrap_or(0.5)
        .clamp(0.0, 1.0);
    if strength <= 1e-4 {
        return None;
    }
    let get = |id: &str| face_values.get(id).copied().unwrap_or(1.0);
    let frame = lip_frame_scaled(
        get("mouth_width").clamp(0.5, 1.6),
        get("lip_upper_thick").clamp(0.5, 1.6),
        get("lip_lower_thick").clamp(0.5, 1.6),
        get("lip_cupid_bow").clamp(0.5, 1.6),
    );
    let paint = LipPaint::from_srgb(frame, recipe.lip.srgb, strength);
    (!paint.is_identity()).then_some(paint)
}

/// 当前唇形对应的 UV 遮罩（唇纹等面部细节层复用同一套唇形基准）。
pub(crate) fn lip_frame_for(face_values: &std::collections::BTreeMap<String, f32>) -> LipFrame {
    let get = |id: &str| face_values.get(id).copied().unwrap_or(1.0);
    lip_frame_scaled(
        get("mouth_width").clamp(0.5, 1.6),
        get("lip_upper_thick").clamp(0.5, 1.6),
        get("lip_lower_thick").clamp(0.5, 1.6),
        get("lip_cupid_bow").clamp(0.5, 1.6),
    )
}

fn lip_frame_scaled(mouth_width: f32, upper: f32, lower: f32, bow: f32) -> LipFrame {
    LipFrame::base().scaled(mouth_width, upper, lower, bow)
}

struct MaterialSlot {
    name: String,
    image: Option<usize>,
    hidden: bool,
}

fn material_slots(file: &GlbFile) -> Vec<MaterialSlot> {
    let textures = file.array("textures");
    file.array("materials")
        .iter()
        .map(|material| {
            let name = material
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned();
            let pbr = material.get("pbrMetallicRoughness");
            let image = pbr
                .and_then(|p| p.get("baseColorTexture"))
                .and_then(|t| t.get("index"))
                .and_then(|v| v.as_u64())
                .and_then(|tex| textures.get(tex as usize))
                .and_then(|t| t.get("source"))
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let alpha = pbr
                .and_then(|p| p.get("baseColorFactor"))
                .and_then(|f| f.as_array())
                .and_then(|arr| arr.get(3))
                .and_then(|v| v.as_f64())
                .unwrap_or(1.0);
            MaterialSlot {
                name,
                image,
                hidden: alpha <= 0.001,
            }
        })
        .collect()
}

/// 从 GLB 找出要染唇的脸皮贴图；共享该图的其它材质必须全是脸皮或隐藏材质，
/// 否则不染（避免身体/手臂贴图落在同一 UV 盒里被一起染红）。
pub fn extract_lip_source(file: &GlbFile) -> Option<LipTextureSource> {
    let slots = material_slots(file);
    let mut candidates: Vec<(usize, Vec<String>)> = Vec::new();
    for slot in &slots {
        if !is_face_skin_material(&slot.name) {
            continue;
        }
        let Some(image) = slot.image else {
            continue;
        };
        if let Some((_, names)) = candidates.iter_mut().find(|(img, _)| *img == image) {
            names.push(slot.name.clone());
        } else {
            candidates.push((image, vec![slot.name.clone()]));
        }
    }
    // 脸皮贴图通常只有一张；取第一张。
    let (image_index, material_names) = candidates.into_iter().next()?;
    let shared_ok = slots
        .iter()
        .filter(|slot| slot.image == Some(image_index))
        .all(|slot| is_face_skin_material(&slot.name) || slot.hidden);
    if !shared_ok {
        return None;
    }
    let decoded = crate::eye_detect::decode_image(file, image_index).ok()?;
    let mut rgb = Vec::with_capacity(decoded.width * decoded.height * 3);
    for px in &decoded.pixels {
        rgb.extend_from_slice(px);
    }
    Some(LipTextureSource {
        image_index,
        material_names,
        width: decoded.width as u32,
        height: decoded.height as u32,
        rgb,
    })
}

/// RGB8 → 不透明 RGBA8；大图按行分块并行（4096² 实时预览每次拖动都要转一遍底板）。
pub(crate) fn rgb_to_rgba_parallel(rgb: &[u8]) -> Vec<u8> {
    let pixels = rgb.len() / 3;
    let mut rgba = vec![255u8; pixels * 4];
    // 小图（或单核）直接单线程，省去起线程开销。
    let workers = if pixels < (1 << 18) {
        1
    } else {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .clamp(1, 16)
    };
    if workers <= 1 {
        for (dst, src) in rgba.chunks_exact_mut(4).zip(rgb.chunks_exact(3)) {
            dst[0] = src[0];
            dst[1] = src[1];
            dst[2] = src[2];
        }
        return rgba;
    }
    let chunk_pixels = pixels.div_ceil(workers);
    std::thread::scope(|scope| {
        for (index, dst_chunk) in rgba.chunks_mut(chunk_pixels * 4).enumerate() {
            let start = index * chunk_pixels * 3;
            let src_chunk = &rgb[start..start + dst_chunk.len() / 4 * 3];
            scope.spawn(move || {
                for (dst, src) in dst_chunk.chunks_exact_mut(4).zip(src_chunk.chunks_exact(3)) {
                    dst[0] = src[0];
                    dst[1] = src[1];
                    dst[2] = src[2];
                }
            });
        }
    });
    rgba
}

/// 按 `LipPaint` 把 sRGB 原图染成 RGBA（只遍历唇形 UV 包围盒内的像素）。
///
/// 返回的 RGBA 已在不透明底板之外逐像素复制原图（alpha 恒 255），可直接交给视口
/// 或编码 PNG；`changed_pixels` 用于判断是否真的动了贴图。
pub fn paint_lips(source: &LipTextureSource, paint: &LipPaint) -> PaintedLips {
    paint_lips_rgb(source.width, source.height, &source.rgb, paint)
}

/// 同 [`paint_lips`]，但底板 RGB 由调用方提供（实时预览可先叠加肤色染色，免克隆整图）。
pub fn paint_lips_rgb(width: u32, height: u32, rgb: &[u8], paint: &LipPaint) -> PaintedLips {
    let w = width as usize;
    let h = height as usize;
    let mut rgba = rgb_to_rgba_parallel(rgb);
    if paint.is_identity() || w == 0 || h == 0 {
        return PaintedLips {
            rgba,
            changed_pixels: 0,
        };
    }
    let frame = paint.frame;
    let margin = 1.0 + frame.feather.max(0.05) * 2.0;
    let x0 = (((frame.center.x - frame.half_width * margin) * w as f32).floor() as i64)
        .clamp(0, w as i64 - 1) as usize;
    let x1 = (((frame.center.x + frame.half_width * margin) * w as f32).ceil() as i64)
        .clamp(0, w as i64 - 1) as usize;
    let y0 = (((frame.center.y - frame.upper * margin) * h as f32).floor() as i64)
        .clamp(0, h as i64 - 1) as usize;
    let y1 = (((frame.center.y + frame.lower * margin) * h as f32).ceil() as i64)
        .clamp(0, h as i64 - 1) as usize;
    let mut changed = 0usize;
    for y in y0..=y1 {
        let v = (y as f32 + 0.5) / h as f32;
        for x in x0..=x1 {
            let u = (x as f32 + 0.5) / w as f32;
            let idx = (y * w + x) * 4;
            let before = [rgba[idx], rgba[idx + 1], rgba[idx + 2]];
            let after = paint.shade_srgb8(before, Vec2::new(u, v));
            if after != before {
                rgba[idx] = after[0];
                rgba[idx + 1] = after[1];
                rgba[idx + 2] = after[2];
                changed += 1;
            }
        }
    }
    PaintedLips {
        rgba,
        changed_pixels: changed,
    }
}

/// 把染好的 RGBA 编码成 PNG 并追加进 `file.bin`，再让脸皮贴图图像指向它。
///
/// 只改 `images[image_index]` 的 `bufferView` / `mimeType`，不动旧字节，便于校验
/// 与增量写盘。返回被改写的图像张数（0 或 1）。
pub fn bake_lip_texture(
    file: &mut GlbFile,
    source: &LipTextureSource,
    paint: &LipPaint,
) -> Result<usize, String> {
    let painted = paint_lips(source, paint);
    if painted.changed_pixels == 0 {
        return Ok(0);
    }
    replace_face_image_rgba(
        file,
        source.image_index,
        source.width,
        source.height,
        &painted.rgba,
        "lip_painted",
    )?;
    Ok(1)
}

/// 把一张脸皮尺寸的 RGBA 图编码成 PNG，追加进 `file.bin` 并改写 `images\[image_index\]`。
pub(crate) fn replace_face_image_rgba(
    file: &mut GlbFile,
    image_index: usize,
    width: u32,
    height: u32,
    rgba: &[u8],
    name_suffix: &str,
) -> Result<(), String> {
    let image = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| "脸皮贴图尺寸与像素数不一致".to_owned())?;
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|error| format!("脸皮贴图 PNG 编码失败：{error}"))?;

    let bin = &mut file.bin;
    let aligned = (bin.len() + 3) & !3;
    bin.resize(aligned, 0);
    let offset = bin.len();
    bin.extend_from_slice(&png);
    let byte_length = png.len();
    let views = file
        .json
        .get("bufferViews")
        .and_then(|v| v.as_array())
        .map_or(0, |v| v.len());
    let view_entry = json!({
        "buffer": 0,
        "byteOffset": offset,
        "byteLength": byte_length,
    });
    file.json["bufferViews"]
        .as_array_mut()
        .ok_or_else(|| "GLB 缺少 bufferViews".to_owned())?
        .push(view_entry);

    let old_name = file.json["images"][image_index]
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("face_skin")
        .to_owned();
    let images = file
        .json
        .get_mut("images")
        .and_then(|v| v.as_array_mut())
        .ok_or_else(|| "GLB 缺少 images".to_owned())?;
    let target = images
        .get_mut(image_index)
        .ok_or_else(|| format!("images[{image_index}] 不存在"))?;
    target["bufferView"] = json!(views);
    target["mimeType"] = json!("image/png");
    if let Some(obj) = target.as_object_mut() {
        obj.remove("uri");
        obj.insert(
            "name".to_owned(),
            json!(format!("{old_name}_{name_suffix}")),
        );
    }
    Ok(())
}
