//! 眼球贴图回写：把虹膜换色 / 花纹 / 瞳孔形状真正画进贴图像素。
//!
//! # 为什么光写 `extras` 不够
//!
//! [`crate::eye_apply`] 把三层颜色写成 `baseColorFactor`、把花纹与瞳孔形状写进
//! `extras.neohuman.eye.pattern` —— 这两样只有**认识这份契约的宿主**才会读。
//! Blender / UE / 任何通用 glTF 查看器看到的只是 `baseColorFactor × 贴图`：
//! 虹膜是一块纯色、瞳孔还是贴图里那个圆、花纹根本不存在。
//!
//! 所以导出再加一步"贴图回写"：把视口用的同一个
//! [`nh_customize::EyePaint::shade_iris`] 在**贴图 UV 空间**跑一遍，得到一张
//! 已经画好花纹与瞳孔形状的新图，挂回眼球三槽。哪怕宿主完全不认 extras，
//! 看到的就是面板里的样子。
//!
//! # 为什么不是"换几何"
//!
//! 瞳孔形状（竖缝 / 星形 / 菱形）用几何做，每个形状都要备一份网格，换形状就得
//! 换 mesh 与蒙皮权重；用贴图做只是一次像素运算，切形状只改参数、不动几何。
//!
//! # 与视口的一致性靠什么保证
//!
//! * 着色函数：视口 `MaterialSet::albedo_with` 与这里调的是**同一个**
//!   `shade_iris` / `shade_sclera`（`nh-customize` 里的纯函数）；
//! * 几何：`EyeFrame`（虹膜圆心 / 半径 / 瞳孔比 / 基准亮度）由载入期从顶点 UV
//!   反算后传进来，两边都不硬编码坐标，换资产自动跟着走；
//! * 色彩空间：贴图是 sRGB 8 位，与视口 `sample_linear` 一样先转线性算、再转回
//!   8 位，否则暗部会整体偏一档。

use glam::{Vec2, Vec3};
use nh_core::{Error, Result};
use nh_customize::{linear_to_srgb, srgb_to_linear, EyeFrame, EyePaint};
use serde_json::{json, Value};

use crate::eye_apply::{EyeSlotRole, EyeTintSpec, EYE_SCHEMA};
use crate::glb::GlbFile;
use crate::lash_write::{arr, push_blob_view};

/// 回写产物的贴图名。第二次回写靠它识别"这已经是我画的图"，避免二次上色。
pub const PAINTED_IMAGE_NAME: &str = "nh_eye_painted";

/// 虹膜圆的采样余量。
///
/// `shade_iris` 在 `r > 1.35` 处恒等返回 base，所以超出 1.35 倍半径的像素
/// 重绘与否结果相同 —— 包围盒按 1.4 取（留一点浮点余量），圆外像素直接跳过，
/// 只有圆内才做超采样。2048² 的眼贴上圆内像素不到 15%，这一条把耗时砍掉一个量级。
const BOX_PAD: f32 = 1.40;

/// 回写产物的编码格式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EyeBakeFormat {
    /// 无损。虹膜花纹是很细的高频结构，JPEG 会把它糊成一片雾。
    Png,
    /// 有损，体积小。给"只看整体观感"的场合用。
    Jpeg,
}

impl EyeBakeFormat {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
        }
    }
}

/// 回写参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EyeBakeOptions {
    /// 每轴子采样数（1 = 关抗锯齿）。视口用 4，导出默认 2：
    /// 贴图分辨率远高于屏幕上的眼球像素，2 已经看不出锯齿，4 只是多花四倍时间。
    pub supersample: u32,
    pub format: EyeBakeFormat,
    /// 仅 `Jpeg` 用。
    pub quality: u8,
}

impl Default for EyeBakeOptions {
    fn default() -> Self {
        Self {
            supersample: 2,
            format: EyeBakeFormat::Png,
            quality: 95,
        }
    }
}

/// 一次回写的落地记录（进 `extras` 与配方回执）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EyeBakeReport {
    /// 新追加的 images / textures 下标。
    pub image: usize,
    pub texture: usize,
    /// 重绘用的源图下标（原图保留在 BIN 里，别的材质可能还在用）。
    pub source_image: usize,
    /// 切到新贴图的材质。
    pub materials: Vec<usize>,
    pub width: u32,
    pub height: u32,
    /// 虹膜包围盒内的像素数（含 1.0–1.35 倍半径那段渐变边缘：那里的像素
    /// 也被着色函数碰过，只是多数仍等于底色）。用它判断"画没画上圆"，
    /// 不要当成"颜色变了的像素数"。
    pub repainted: u32,
    /// 编码后的字节数。
    pub bytes: usize,
    pub format: &'static str,
    pub samples: u32,
}

impl EyeBakeReport {
    pub fn to_json(&self) -> Value {
        json!({
            "schema": EYE_SCHEMA,
            "baked": true,
            "image": self.image,
            "texture": self.texture,
            "source_image": self.source_image,
            "materials": &self.materials,
            "size": [self.width, self.height],
            "repainted": self.repainted,
            "bytes": self.bytes,
            "format": self.format,
            "samples": self.samples,
        })
    }

    /// 一行回执（命令行与导出报告共用）。
    pub fn summary(&self) -> String {
        format!(
            "眼球贴图回写：{}×{} {}（{} 字节），重绘 {} px，{} 个材质换图",
            self.width,
            self.height,
            self.format,
            self.bytes,
            self.repainted,
            self.materials.len()
        )
    }
}

/// 把眼球贴图按 `spec` + `frame` 重绘，并把眼球槽材质切到新图。
///
/// 成功后返回新文件与报告；原文件不动（GLB 是不可变语义，写盘由调用方决定）。
///
/// # 不改的东西
///
/// * 原 image / texture 一律保留：同一张眼贴图可能还被非眼球材质（或别的槽）
///   引用着，删了就是"顺手改坏别人的图"；
/// * 没有 `baseColorTexture` 的槽不动：纯色材质没有可重绘的像素；
/// * `baseColorFactor` 置白 —— 颜色已经烘进像素，再乘一次就是二次上色。
pub fn bake_eye_texture(
    file: &GlbFile,
    spec: &EyeTintSpec,
    frame: &EyeFrame,
    options: &EyeBakeOptions,
) -> Result<(GlbFile, EyeBakeReport)> {
    if !frame.is_valid() {
        return Err(Error::Gltf(
            "眼球贴图回写：虹膜几何无效（EyeFrame 没有圆心），不知道圆该画在哪".to_string(),
        ));
    }
    if spec.slots.is_empty() {
        return Err(Error::Gltf(
            "眼球贴图回写：配方里没有眼球槽（slots 为空），没有可回写的材质".to_string(),
        ));
    }

    let mut json = file.json.clone();
    let mut bin = file.bin.clone();

    let (source_image, source_texture) = source_slot_image(&json, spec)?;
    // 打包基座的原图被覆写成自指的 `nh_eye_painted`（extras.source_image == 自身）时，
    // 贴图里仍是可归一化换色的虹膜纹理，允许以它为底重绘；只有「已经是另一次回写的
    // 产物」（source_image 指向别处）才拒绝，避免在产物上再压一遍花纹。
    let self_painted = json["images"][source_image]["extras"]["source_image"].as_u64()
        == Some(source_image as u64);
    if json["images"][source_image]["name"].as_str() == Some(PAINTED_IMAGE_NAME) && !self_painted {
        return Err(Error::Gltf(format!(
            "眼球贴图回写：image {source_image} 已经是回写产物（{PAINTED_IMAGE_NAME}），\
             再回写一次会把花纹压第二遍；请从原始资产导出"
        )));
    }

    let blob = image_blob(&json, &bin, source_image)?;
    let decoded = image::load_from_memory(&blob).map_err(|e| {
        Error::Gltf(format!(
            "眼球贴图回写：贴图解码失败（image {source_image}，{} 字节）：{e}",
            blob.len()
        ))
    })?;
    let rgba = decoded.to_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    if width < 32 || height < 32 {
        return Err(Error::Gltf(format!(
            "眼球贴图回写：贴图尺寸异常 {width}×{height}，画不出虹膜圆"
        )));
    }

    let paint = spec.paint();
    let supersample = options.supersample.clamp(1, 4);
    // 带 alpha 的眼贴（半透明角膜、睫毛遮罩）必须原样带走：回写产物一旦退化成 3 通道，
    // 材质的 alphaMode 还在，宿主会把整张图当不透明 —— 睫毛变一圈实心色块。
    let channels = if decoded.color().has_alpha() { 4 } else { 3 };
    let (pixels, repainted) = paint_eye_pixels(
        rgba.as_raw(),
        width,
        height,
        frame,
        &paint,
        supersample,
        channels,
    );

    let bytes = encode_image(&pixels, width, height, channels, options)?;
    let view = push_blob_view(&mut json, &mut bin, &bytes);
    let image = arr(&mut json, "images").len();
    arr(&mut json, "images").push(json!({
        "name": PAINTED_IMAGE_NAME,
        "mimeType": options.format.mime(),
        "bufferView": view,
        "extras": {
            "generator": "neohuman::nh-io eye_bake",
            "source_image": source_image,
            "pattern": spec.pattern_json(),
        },
    }));
    // sampler 跟着旧纹理走：wrap / filter 是资产作者的设定，新建一个默认 sampler
    // 会让 REPEAT 变 CLAMP，眼球边缘出现一圈硬边。
    let sampler = json["textures"][source_texture].get("sampler").cloned();
    let texture = arr(&mut json, "textures").len();
    let mut texture_entry = json!({ "source": image });
    if let Some(sampler) = sampler {
        texture_entry["sampler"] = sampler;
    }
    arr(&mut json, "textures").push(texture_entry);

    // 只切"真的用着这张眼图"的眼球槽材质。
    let mut materials = Vec::new();
    for target in &spec.slots {
        let material = target.material;
        if json["materials"].get(material).is_none() {
            continue;
        }
        let current = json["materials"][material]["pbrMetallicRoughness"]["baseColorTexture"]
            ["index"]
            .as_u64()
            .map(|v| v as usize);
        let Some(current) = current else {
            continue;
        };
        if texture_source(&json, current) != Some(source_image) {
            continue;
        }
        json["materials"][material]["pbrMetallicRoughness"]["baseColorTexture"]["index"] =
            json!(texture);
        // 颜色已经烘进像素：因子必须回白，否则宿主再乘一次就是"导出比面板深两档"。
        json["materials"][material]["pbrMetallicRoughness"]["baseColorFactor"] =
            json!([1.0, 1.0, 1.0, 1.0]);
        materials.push(material);
    }
    if materials.is_empty() {
        return Err(Error::Gltf(format!(
            "眼球贴图回写：没有眼球槽材质的 baseColorTexture 指向 image {source_image}，\
             无处挂回写结果"
        )));
    }

    let report = EyeBakeReport {
        image,
        texture,
        source_image,
        materials,
        width,
        height,
        repainted,
        bytes: bytes.len(),
        format: options.format.as_str(),
        samples: supersample,
    };
    let mut baked = report.to_json();
    // 花纹参数一并留在落地记录里：宿主只读 `baked` 也能知道这张图是按什么参数画的。
    baked["pattern"] = spec.pattern_json();
    for material in &report.materials {
        let eye = &mut json["materials"][*material]["extras"]["neohuman"]["eye"];
        eye["schema"] = json!(EYE_SCHEMA);
        eye["baked"] = baked.clone();
        // 花纹参数挂在每个回写过的材质上：宿主即便不懂 `pattern`，也能从这里
        // 看出"这张贴图是按什么参数画的"，便于回查。
        if eye.get("pattern").is_none() {
            eye["pattern"] = spec.pattern_json();
        }
    }

    Ok((
        GlbFile {
            json,
            bin,
            version: file.version,
        },
        report,
    ))
}

/// 逐像素重绘。返回 RGB8 与新图尺寸，外加包围盒内像素数。
fn paint_eye_pixels(
    src: &[u8],
    width: u32,
    height: u32,
    frame: &EyeFrame,
    paint: &EyePaint,
    supersample: u32,
    channels: usize,
) -> (Vec<u8>, u32) {
    debug_assert!(channels == 3 || channels == 4);
    let wf = width as f32;
    let hf = height as f32;
    let ss = supersample.max(1);
    let inv = 1.0 / ss as f32;
    let samples = (ss * ss) as f32;

    // 每只眼的包围盒（像素坐标）。圆心按 REPEAT 折回 0-1：贴图里 u 不会出现 5.748
    // 这种值，折回后才是"这张图上哪块是虹膜"。
    let mut boxes: Vec<(f32, f32, f32, f32)> = Vec::with_capacity(frame.count as usize);
    for i in 0..frame.count as usize {
        let cx = frame.centers[i][0].rem_euclid(1.0) * wf;
        let cy = frame.centers[i][1].rem_euclid(1.0) * hf;
        let rx = frame.radius * wf * BOX_PAD;
        let ry = frame.radius * hf * BOX_PAD;
        boxes.push((
            (cx - rx).max(0.0),
            (cy - ry).max(0.0),
            (cx + rx).min(wf),
            (cy + ry).min(hf),
        ));
    }

    let mut out = vec![0u8; (width as usize) * (height as usize) * channels];
    let mut repainted = 0u32;
    for y in 0..height {
        let py = y as f32 + 0.5;
        for x in 0..width {
            let px = x as f32 + 0.5;
            let i = ((y * width + x) * 4) as usize;
            let base = Vec3::new(
                srgb_to_linear(src[i]),
                srgb_to_linear(src[i + 1]),
                srgb_to_linear(src[i + 2]),
            );
            // 眼白先算：虹膜圆外的像素到此为止（`shade_iris` 在 r>1.35 处恒等）。
            let sclera = paint.shade_sclera(base);
            let in_box = boxes
                .iter()
                .any(|b| px >= b.0 && px <= b.2 && py >= b.1 && py <= b.3);
            let lin = if in_box {
                let mut acc = Vec3::ZERO;
                for sy in 0..ss {
                    let v = (y as f32 + (sy as f32 + 0.5) * inv) / hf;
                    for sx in 0..ss {
                        let u = (x as f32 + (sx as f32 + 0.5) * inv) / wf;
                        acc += paint.shade_iris(frame, Vec2::new(u, v), sclera);
                    }
                }
                repainted += 1;
                acc / samples
            } else {
                sclera
            };
            let o = ((y * width + x) as usize) * channels;
            out[o] = linear_to_srgb(lin.x);
            out[o + 1] = linear_to_srgb(lin.y);
            out[o + 2] = linear_to_srgb(lin.z);
            if channels == 4 {
                // alpha 不参与着色：它描述的是"这块像素存不存在"，染色不该改它。
                out[o + 3] = src[i + 3];
            }
        }
    }
    (out, repainted)
}

fn encode_image(
    pixels: &[u8],
    width: u32,
    height: u32,
    channels: usize,
    options: &EyeBakeOptions,
) -> Result<Vec<u8>> {
    let color = if channels == 4 {
        image::ExtendedColorType::Rgba8
    } else {
        image::ExtendedColorType::Rgb8
    };
    let mut buf = Vec::new();
    match options.format {
        EyeBakeFormat::Png => {
            use image::ImageEncoder;
            image::codecs::png::PngEncoder::new(&mut buf)
                .write_image(pixels, width, height, color)
                .map_err(|e| Error::Gltf(format!("眼球贴图回写：PNG 编码失败：{e}")))?;
        }
        EyeBakeFormat::Jpeg => {
            // JPEG 没有 alpha 通道，4 通道直接喂进去编码器会报尺寸不符：先剥成 3 通道。
            // 透明信息在这条路上本来就保不住，这是格式限制，不是回写的取舍。
            let stripped = (channels == 4).then(|| strip_alpha(pixels));
            let data = stripped.as_deref().unwrap_or(pixels);
            let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
                &mut buf,
                options.quality.clamp(1, 100),
            );
            encoder
                .encode(data, width, height, image::ExtendedColorType::Rgb8)
                .map_err(|e| Error::Gltf(format!("眼球贴图回写：JPEG 编码失败：{e}")))?;
        }
    }
    Ok(buf)
}

/// RGBA → RGB：只丢 alpha，颜色逐字节不变。
fn strip_alpha(pixels: &[u8]) -> Vec<u8> {
    pixels
        .chunks_exact(4)
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect()
}

/// 选源图：优先虹膜槽（花纹画在它上面），没有就退眼白槽，再退瞳孔槽。
fn source_slot_image(json: &Value, spec: &EyeTintSpec) -> Result<(usize, usize)> {
    for role in [EyeSlotRole::Iris, EyeSlotRole::Sclera, EyeSlotRole::Pupil] {
        for target in spec.slots.iter().filter(|t| t.role == role) {
            let texture = json["materials"]
                .get(target.material)
                .and_then(|m| m["pbrMetallicRoughness"]["baseColorTexture"]["index"].as_u64())
                .map(|v| v as usize);
            let Some(texture) = texture else {
                continue;
            };
            if let Some(image) = texture_source(json, texture) {
                return Ok((image, texture));
            }
        }
    }
    Err(Error::Gltf(
        "眼球贴图回写：眼球槽材质都没有可用的 baseColorTexture，没有贴图可重绘".to_string(),
    ))
}

pub(crate) fn texture_source(json: &Value, texture: usize) -> Option<usize> {
    json["textures"]
        .get(texture)?
        .get("source")?
        .as_u64()
        .map(|v| v as usize)
}

pub(crate) fn image_blob(json: &Value, bin: &[u8], image: usize) -> Result<Vec<u8>> {
    let view = json["images"]
        .get(image)
        .and_then(|i| i.get("bufferView"))
        .and_then(|v| v.as_u64())
        .ok_or_else(|| {
            Error::Gltf(format!(
                "眼球贴图回写：image {image} 没有 bufferView（外部 URI 贴图不支持回写）"
            ))
        })? as usize;
    let entry = json["bufferViews"].get(view).ok_or_else(|| {
        Error::Gltf(format!(
            "眼球贴图回写：image {image} 引用的 bufferView {view} 不存在"
        ))
    })?;
    let offset = entry
        .get("byteOffset")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;
    let length = entry
        .get("byteLength")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| Error::Gltf(format!("眼球贴图回写：bufferView {view} 缺 byteLength")))?
        as usize;
    let end = offset
        .checked_add(length)
        .ok_or_else(|| Error::Gltf("眼球贴图回写：bufferView 长度溢出".to_string()))?;
    if end > bin.len() {
        return Err(Error::Gltf(format!(
            "眼球贴图回写：bufferView {view} 越界（{}..{end}，BIN 只有 {} 字节）",
            offset,
            bin.len()
        )));
    }
    Ok(bin[offset..end].to_vec())
}

#[cfg(test)]
#[path = "eye_bake_tests.rs"]
mod eye_bake_tests;
