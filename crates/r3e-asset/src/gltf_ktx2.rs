//! `KHR_texture_basisu`：KTX2 / Basis Universal 贴图解码（B7 后半）。
//!
//! 与 meshopt 那一批的取舍一致：**解码在入口处完成，下游一行不改**。
//! 管线里的贴图最终都是 RGBA8（[`crate::TextureImage`]），所以我们只用到
//! `basisu` 的「转成 `Rgba32`」这一条出口，不引入 GPU 侧的 BC/ETC/ASTC 路径。
//!
//! 三件事必须说清楚：
//!
//! - **纯 Rust**：`basisu` 自带 UASTC / ETC1S / BasisLZ 的解码，Zstd 侧走 `ruzstd`，
//!   没有 C/C++ 绑定（与 `draco-oxide`、`meshopt-rs` 同一口径）。
//! - **只取基准层**：KTX2 可以带完整 mip 链（60 个样本文件里 36 个只有 1 层），
//!   引擎的贴图接口不收 mip，取 level 0 是唯一自洽的选择；真要 mip 得先扩 `TextureImage`。
//! - **色彩空间不在这里转**：Basis 的码流存的是**编码后**的值，sRGB 贴图转出来就是
//!   sRGB 值，与 PNG 路径进管线时的值域一致 —— 所以不做 gamma 变换，否则会与
//!   `image` crate 解出的 PNG 差一整个 transfer function。

use std::sync::Arc;

use crate::TextureImage;

/// KTX2 文件标识（12 字节）。
const MAGIC: &[u8] = b"\xABKTX 20\xBB\r\n\x1A\n";

/// 这段字节是不是 KTX2 容器。
///
/// 判据只看**魔数**，不看扩展名：`KHR_texture_basisu` 允许把 KTX2 内嵌在
/// bufferView 里（此时没有文件名），也允许外部 `.ktx2` 文件。
pub(crate) fn is_ktx2(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

/// 解出基准层的 RGBA8。失败信息带上下文，调用方决定降级成 `warn` 还是丢弃。
pub(crate) fn decode(bytes: &[u8]) -> Result<Arc<TextureImage>, String> {
    if !is_ktx2(bytes) {
        return Err("不是 KTX2 容器".to_string());
    }
    let texture =
        basisu::Transcoder::new(bytes).map_err(|err| format!("KTX2 解析失败: {err:?}"))?;
    let (width, height) = texture.base_dimensions();
    if width == 0 || height == 0 {
        return Err(format!("KTX2 基准层尺寸异常：{width}x{height}"));
    }
    let pixels = texture
        .transcode(0, basisu::TargetFormat::Rgba32, basisu::DecodeFlags::NONE)
        .map_err(|err| {
            format!(
                "KTX2 转码失败（{}，{}x{height}）: {err:?}",
                match texture.source_format() {
                    basisu::SourceFormat::Etc1s => "ETC1S",
                    basisu::SourceFormat::UastcLdr => "UASTC",
                    other => {
                        log::debug!("KTX2: 源格式 {other:?}");
                        "未知源格式"
                    }
                },
                width
            )
        })?;
    let expected = width as usize * height as usize * 4;
    if pixels.len() < expected {
        return Err(format!(
            "KTX2 转码输出偏短：{} < {expected}（{width}x{height} RGBA8）",
            pixels.len()
        ));
    }
    Ok(Arc::new(TextureImage::new(
        width,
        height,
        pixels[..expected].to_vec(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_识别不吃普通图片() {
        assert!(is_ktx2(MAGIC));
        assert!(!is_ktx2(b"\x89PNG\r\n\x1a\n"));
        assert!(!is_ktx2(b""));
    }

    /// 两个解压路径都要能出图：ETC1S+BasisLZ 与 UASTC+Zstd。
    /// 样本里 24 个前者、36 个后者，缺任一个都会让某个变体「贴图缺失」。
    #[test]
    fn 两种码流都能解出非空像素() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("glTF-Sample-Assets/Models");
        let cases = [
            // ETC1S + BasisLZ
            "ChronographWatch/glTF-KTX-BasisU/band_occlusion.ktx2",
            // UASTC + Zstd
            "AnisotropyBarnLamp/glTF-KTX-BasisU/AnisotropyBarnLamp_basecolor.ktx2",
        ];
        for case in cases {
            let path = root.join(case);
            let Ok(bytes) = std::fs::read(&path) else {
                eprintln!("跳过：缺少 {case}");
                continue;
            };
            let image = decode(&bytes).unwrap_or_else(|err| panic!("{case} 解码失败: {err}"));
            assert!(image.width > 0 && image.height > 0, "{case} 尺寸为 0");
            assert_eq!(
                image.rgba.len(),
                image.width as usize * image.height as usize * 4,
                "{case} 像素数不符"
            );
            // 「全黑」是转码失败最常见的伪装（帧头错、码本没读对都长这样）。
            let nonzero = image
                .rgba
                .chunks_exact(4)
                .filter(|p| p[..3] != [0, 0, 0])
                .count();
            assert!(
                nonzero * 100 > image.rgba.len() / 4,
                "{case} 超过 99% 的像素是纯黑，转码没生效"
            );
        }
    }
}

#[cfg(test)]
mod png_tests {
    use super::*;

    /// 与**同模型的 PNG 原图**比对：这条判据抓的是「转成 RGBA 时通道/行序/块序错了」。
    ///
    /// 两种码流的容差不同，不是拍的 —— ETC1S 本来就是低码率有损（4×4 端点 + 选择器），
    /// 细节纹理上单点差可以上百；UASTC 是固定 128 bit/块的高质量码流，差 20 已经是上限。
    /// 平均值才是「整张图有没有解对」的判据：通道互换或块错位会让平均差直接到几十。
    #[test]
    fn ktx2_matches_sibling_png() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("glTF-Sample-Assets/Models");
        // (模型, KTX2, 同模型 PNG, 码流, 最大通道差, 平均通道差)
        let cases = [
            (
                "AnisotropyBarnLamp",
                "glTF-KTX-BasisU/AnisotropyBarnLamp_basecolor.ktx2",
                "glTF/AnisotropyBarnLamp_baseColor.png",
                "UASTC",
                24.0,
                1.0,
            ),
            (
                "ChronographWatch",
                "glTF-KTX-BasisU/band_occlusion.ktx2",
                "glTF/band_occlusion.png",
                "ETC1S",
                128.0,
                3.0,
            ),
        ];
        for (name, ktx, png, codec, max_limit, mean_limit) in cases {
            let (Ok(ktx_bytes), Ok(png_bytes)) = (
                std::fs::read(root.join(name).join(ktx)),
                std::fs::read(root.join(name).join(png)),
            ) else {
                eprintln!("跳过 {name}：缺少 {ktx} 或 {png}");
                continue;
            };
            let decoded = decode(&ktx_bytes).expect("KTX2 应能解码");
            let reference = image::load_from_memory(&png_bytes)
                .expect("PNG 应能解码")
                .to_rgba8();
            assert_eq!(
                (decoded.width, decoded.height),
                (reference.width(), reference.height()),
                "{name} 尺寸与 PNG 不一致"
            );
            let texels = (decoded.width * decoded.height) as usize;
            let mut worst = 0i32;
            let mut total = 0f64;
            for i in 0..texels {
                for c in 0..3 {
                    let delta = (decoded.rgba[i * 4 + c] as i32
                        - reference.as_raw()[i * 4 + c] as i32)
                        .abs();
                    worst = worst.max(delta);
                    total += delta as f64;
                }
            }
            let mean = total / (texels as f64 * 3.0);
            assert!(
                worst as f64 <= max_limit,
                "{name}（{codec}）最大通道差 {worst} 超过 {max_limit}：转码或通道顺序错了"
            );
            assert!(
                mean <= mean_limit,
                "{name}（{codec}）平均通道差 {mean:.2} 超过 {mean_limit}：整张图没解对"
            );
        }
    }
}
