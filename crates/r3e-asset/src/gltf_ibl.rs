//! EXT_lights_image_based：只导入默认场景引用的灯，索引直接指向 images。
use crate::gltf_ext_json::root_extension;
use r3e_core::{
    envmap::{AssetIbl, Cubemap, HdrImage, PrefilteredEnv, MAX_CUBE_FACE_SIZE, MAX_SPECULAR_MIPS},
    Quat, Sh9, Vec3,
};
use serde_json::Value;
use std::{borrow::Cow, path::Path, sync::Arc};
const EXT: &str = "EXT_lights_image_based";
fn index(v: &Value) -> Option<usize> {
    usize::try_from(v.as_u64()?).ok()
}

pub(crate) fn import(doc: &Value, buffers: &[Vec<u8>], dir: &Path) -> Option<Arc<AssetIbl>> {
    let scene = doc.get("scene").map_or(Some(0), index)?;
    let reference = root_extension(doc.get("scenes")?.get(scene)?, EXT)?;
    let result = parse(doc, reference, buffers, dir);
    if result.is_none() {
        log::warn!("{EXT}: 场景 {scene} 的灯引用、SH 或镜面 mip 无效，忽略环境灯");
    }
    result.map(Arc::new)
}
fn parse(doc: &Value, reference: &Value, buffers: &[Vec<u8>], dir: &Path) -> Option<AssetIbl> {
    let light = root_extension(doc, EXT)?
        .get("lights")?
        .get(index(&reference["light"])?)?;
    let size = index(&light["specularImageSize"])?;
    let levels = light["specularImages"].as_array()?;
    if !size.is_power_of_two()
        || size > MAX_CUBE_FACE_SIZE
        || levels.is_empty()
        || levels.len() > MAX_SPECULAR_MIPS as usize
        || levels.len() > size.trailing_zeros() as usize + 1
    {
        return None;
    }
    let intensity = light.get("intensity").map_or(Some(1.0), Value::as_f64)? as f32;
    let q: [f32; 4] = match light.get("rotation") {
        Some(v) => serde_json::from_value(v.clone()).ok()?,
        None => [0., 0., 0., 1.],
    };
    let rotation = Quat::from_array(q);
    if !intensity.is_finite() || intensity < 0. || !rotation.is_normalized() {
        return None;
    }
    let sh: [[f32; 3]; 9] = serde_json::from_value(light["irradianceCoefficients"].clone()).ok()?;
    if !sh.iter().flatten().all(|c| c.is_finite()) {
        return None;
    }
    let mut mips = Vec::new();
    for (level, row) in levels.iter().enumerate() {
        let faces = row.as_array()?;
        if faces.len() != 6 {
            return None;
        }
        let mut images = Vec::new();
        for id in faces {
            let image = doc.get("images")?.get(index(id)?)?;
            let bytes = bytes(doc, image, buffers, dir)?;
            images.push(decode(&bytes, size >> level)?);
        }
        mips.push(Cubemap::new(size >> level, images)?);
    }
    Some(AssetIbl {
        map: PrefilteredEnv::from_mips(mips)?,
        irradiance: Sh9 {
            coeffs: sh.map(Vec3::from_array),
        },
        rotation: rotation.normalize(),
        intensity,
    })
}
fn bytes<'a>(
    doc: &Value,
    image: &Value,
    buffers: &'a [Vec<u8>],
    dir: &Path,
) -> Option<Cow<'a, [u8]>> {
    if let Some(uri) = image["uri"].as_str() {
        if uri.starts_with("data:") {
            return crate::gltf_data_uri::decode_data_uri(uri).map(Cow::Owned);
        }
        let root = dir.canonicalize().ok()?;
        let path = root
            .join(crate::gltf_data_uri::percent_decode_uri(uri))
            .canonicalize()
            .ok()?;
        if !path.starts_with(root) {
            return None;
        }
        return std::fs::read(path).ok().map(Cow::Owned);
    }
    let view = doc.get("bufferViews")?.get(index(&image["bufferView"])?)?;
    let offset = view.get("byteOffset").map_or(Some(0), index)?;
    let end = offset.checked_add(index(&view["byteLength"])?)?;
    buffers
        .get(index(&view["buffer"])?)?
        .get(offset..end)
        .map(Cow::Borrowed)
}
fn decode(data: &[u8], size: usize) -> Option<HdrImage> {
    let format = image::guess_format(data).ok()?;
    if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg) {
        return None;
    }
    let dims = image::ImageReader::with_format(std::io::Cursor::new(data), format)
        .into_dimensions()
        .ok()?;
    if dims != (size as u32, size as u32) {
        return None;
    }
    let img = image::load_from_memory_with_format(data, format).ok()?;
    let rgbd = format == image::ImageFormat::Png && img.color().channel_count() == 4;
    let rgba = img.to_rgba8();
    let mut pixels = Vec::with_capacity(size * size);
    // glTF 保存的面绕竖轴翻转；RGB 先线性化，再除以线性 D。
    for row in rgba.rows() {
        for p in row.rev() {
            let d = if rgbd { p[3].max(1) as f32 / 255. } else { 1. };
            pixels.push([p[0], p[1], p[2]].map(|c| {
                let x = c as f32 / 255.;
                let linear = if x <= 0.04045 {
                    x / 12.92
                } else {
                    ((x + 0.055) / 1.055).powf(2.4)
                };
                linear / d
            }));
        }
    }
    HdrImage::new(size, size, pixels)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_faces_and_orientation() {
        for alpha in [true, false] {
            let mut img = image::RgbaImage::new(2, 2);
            img.put_pixel(0, 0, image::Rgba([255, 0, 0, 64]));
            let mut buf = std::io::Cursor::new(Vec::new());
            let mut image = image::DynamicImage::ImageRgba8(img);
            if !alpha {
                image = image::DynamicImage::ImageRgb8(image.to_rgb8());
            }
            image.write_to(&mut buf, image::ImageFormat::Png).unwrap();
            let face = decode(buf.get_ref(), 2).unwrap();
            assert_eq!(face.pixel(0, 0), [0.; 3]);
            assert!((face.pixel(1, 0)[0] - if alpha { 255. / 64. } else { 1. }).abs() < 1e-5);
            assert!(decode(buf.get_ref(), 4).is_none());
        }
    }
}
