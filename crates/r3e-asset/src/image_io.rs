//! 贴图字节的通用编解码辅助（供 OBJ 毛发组装与 AIR 贴图检查共用）。
//!
//! 只做「字节 ↔ RGBA8 / 尺寸」三件最小的事，不引入任何格式分支。

use std::io::Cursor;

use image::{ImageEncoder, ImageReader};

/// 只读图片头拿尺寸（不展开整张像素，适合 4K 素材的导出前探测）。
pub fn image_dimensions(bytes: &[u8]) -> Result<(u32, u32), String> {
    if bytes.is_empty() {
        return Err("图片字节为空".to_owned());
    }
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| format!("嗅探图片格式失败：{err}"))?;
    let reader = match reader.format() {
        Some(_) => reader,
        None => return Err("无法识别图片格式".to_owned()),
    };
    reader
        .into_dimensions()
        .map_err(|err| format!("读取图片尺寸失败：{err}"))
}

/// 解码成 RGBA8 像素（行优先、每像素 4 字节）。
pub fn decode_image_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if bytes.is_empty() {
        return Err("图片字节为空".to_owned());
    }
    let image = image::load_from_memory(bytes)
        .map_err(|err| format!("解码图片失败：{err}"))?
        .to_rgba8();
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return Err("图片尺寸为 0".to_owned());
    }
    Ok((width, height, image.into_raw()))
}

/// 把 RGBA8 像素编码成 PNG 字节（毛发组装合并 Alpha 通道时用）。
pub fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let expected = width as usize * height as usize * 4;
    if width == 0 || height == 0 {
        return Err(format!("PNG 尺寸不合法：{width}x{height}"));
    }
    if rgba.len() != expected {
        return Err(format!(
            "PNG 像素字节数 {} 与 {width}x{height} 不符（期望 {expected}）",
            rgba.len()
        ));
    }
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|err| format!("PNG 编码失败：{err}"))?;
    Ok(out)
}

/// 按魔数嗅探图片 MIME（写 AIR 的 `mime_type`）。
pub fn sniff_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        ""
    }
}
