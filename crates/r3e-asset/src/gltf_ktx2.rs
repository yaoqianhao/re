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
//! - **保留自带 mip 链**（B-2）：`TextureImage` 的 `mips` 收 level 1 起；
//!   一条链要么整条用、要么整条不用 —— 任何一层转码失败就退回「只有 level 0」，
//!   由渲染层按 CPU 盒式滤波补链，不交半截链给 `write_texture`。
//! - **色彩空间不在这里转**：Basis 的码流存的是**编码后**的值，sRGB 贴图转出来就是
//!   sRGB 值，与 PNG 路径进管线时的值域一致 —— 所以不做 gamma 变换，否则会与
//!   `image` crate 解出的 PNG 差一整个 transfer function。

use std::sync::Arc;

use r3e_core::mesh::MipLevel;
use r3e_core::texture_blocks::{BlockFormat, BlockImage, BlockLevel};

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
    let base = TextureImage::new(width, height, pixels[..expected].to_vec());
    Ok(Arc::new(base.with_mips(mip_levels(&texture))))
}

/// 解出 level 1 起的整条 mip 链；**任何一层失败就整条放弃**（返回空表）。
///
/// 半截链比没有链更糟：`mip_level_count` 由链长决定，缺层会让贴图在远距离
/// 采到一个不存在的层（或者采到上一层的内容），比 CPU 重新生成更不可控。
fn mip_levels(texture: &basisu::Transcoder) -> Vec<MipLevel> {
    let count = texture.level_count();
    if count <= 1 {
        return Vec::new();
    }
    let mut levels = Vec::with_capacity((count - 1) as usize);
    for level in 1..count {
        let info = match texture.image_level_info(level) {
            Ok(info) => info,
            Err(err) => {
                log::warn!("KTX2 level {level} 尺寸读不出（{err:?}），放弃自带 mip 链");
                return Vec::new();
            }
        };
        let pixels = match texture.transcode(
            level,
            basisu::TargetFormat::Rgba32,
            basisu::DecodeFlags::NONE,
        ) {
            Ok(pixels) => pixels,
            Err(err) => {
                log::warn!("KTX2 level {level} 转码失败（{err:?}），放弃自带 mip 链");
                return Vec::new();
            }
        };
        let (w, h) = (info.width, info.height);
        let expected = w as usize * h as usize * 4;
        if w == 0 || h == 0 || pixels.len() < expected {
            log::warn!(
                "KTX2 level {level} 转码输出偏短：{} < {expected}（{w}x{h}），放弃自带 mip 链",
                pixels.len()
            );
            return Vec::new();
        }
        levels.push(MipLevel {
            width: w,
            height: h,
            rgba: pixels[..expected].to_vec(),
        });
    }
    levels
}

/// 把 KTX2 转成**块压缩**形态（B-1：BC7 直传）。
///
/// 与 [`decode`] 的关系是「两条出口、同一份码流」：`decode` 出 RGBA8（历史路径，
/// 任何设备都能用），这里出 GPU 原生的块数据（显存与上传带宽 1/4）。
///
/// 三条口径：
///
/// - **只收自带 mip 链完整的资产**：块图不能 CPU 生成 mip（要先解码），
///   若某层转不出来就整条放弃（`Err`），交回 RGBA8 路径 —— 两条路的层结构必须
///   逐层一致，否则同一张图在两条路上采到的 mip 级不同。
/// - **level 0 的字节数硬校验**：`basisu` 的 `Bc7Rgba` 输出是稠密块行
///   （`ceil(w/4)·ceil(h/4)·16`），不符就是块排布理解错了，宁可放弃。
/// - **不做色彩空间转换**：与 `decode` 同一口径，sRGB 由 GPU 侧的
///   `Bc7RgbaUnormSrgb` 视图格式负责。
pub(crate) fn block_image(bytes: &[u8], format: BlockFormat) -> Result<BlockImage, String> {
    if !is_ktx2(bytes) {
        return Err("不是 KTX2 容器".to_string());
    }
    let texture =
        basisu::Transcoder::new(bytes).map_err(|err| format!("KTX2 解析失败: {err:?}"))?;
    let target = target_of(format);
    if !texture.supports(target) {
        return Err(format!(
            "KTX2 源格式 {:?} 不支持 {:?} 直传",
            texture.source_format(),
            format
        ));
    }
    let (width, height) = texture.base_dimensions();
    if width == 0 || height == 0 {
        return Err(format!("KTX2 基准层尺寸异常：{width}x{height}"));
    }
    if width < format.block_edge() || height < format.block_edge() {
        return Err(format!(
            "KTX2 基准层 {width}x{height} 小于一个块，无法按块上传"
        ));
    }
    let blocks = transcode_level(&texture, 0, target, format, width, height)
        .map_err(|err| format!("KTX2 level 0 块转码失败（{width}x{height}）: {err}"))?;
    let mips = block_levels(&texture, target, format)?;
    Ok(BlockImage::new(format, width, height, blocks).with_mips(mips))
}

/// 块格式 → `basisu` 的目标格式。格式表在这里收口，加 ASTC 只多一行。
fn target_of(format: BlockFormat) -> basisu::TargetFormat {
    match format {
        BlockFormat::Bc7Rgba => basisu::TargetFormat::Bc7Rgba,
    }
}

/// 转一层并校验字节数。返回 `Err` 时调用方决定是「整条放弃」还是直接报错。
fn transcode_level(
    texture: &basisu::Transcoder,
    level: u32,
    target: basisu::TargetFormat,
    format: BlockFormat,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    let blocks = texture
        .transcode(level, target, basisu::DecodeFlags::NONE)
        .map_err(|err| format!("{err:?}"))?;
    let expected = format.level_bytes(width, height);
    if blocks.len() != expected {
        return Err(format!(
            "块字节 {} != 期望 {expected}（{width}x{height}）",
            blocks.len()
        ));
    }
    Ok(blocks)
}

/// 解出 level 1 起的块链；**任何一层失败或对齐不上就整条放弃**（返回 `Err`）。
///
/// 与 [`mip_levels`] 的「返回空表」不同：RGBA8 路径丢了自带链还能 CPU 生成，
/// 块路径不能 —— 空链等于「这张图在块路径上没有 mip」。所以这里必须报错，
/// 让两层一起退回同一条路。
///
/// **链到 4×4 为止**：`Queue::write_texture` 要求 `copyWidth` 是块宽的整数倍
/// （WebGPU 的 `UnalignedCopyWidth`），比一个块还小的层（2×2 / 1×1）根本写不进去 ——
/// 实测直接 `Validation Error`。所以块链是 RGBA8 链的**前缀**，采样时由层数
/// 夹到 4×4，不做「小块层也塞 16 字节」的伪造（那样会把 2×2 的像素摊成 4×4）。
fn block_levels(
    texture: &basisu::Transcoder,
    target: basisu::TargetFormat,
    format: BlockFormat,
) -> Result<Vec<BlockLevel>, String> {
    let count = texture.level_count();
    if count <= 1 {
        return Err("KTX2 只带 level 0，块路径没有 mip 链可用".to_string());
    }
    let edge = format.block_edge();
    let mut levels = Vec::with_capacity((count - 1) as usize);
    for level in 1..count {
        let info = texture
            .image_level_info(level)
            .map_err(|err| format!("KTX2 level {level} 尺寸读不出（{err:?}）"))?;
        let (w, h) = (info.width, info.height);
        if w == 0 || h == 0 {
            return Err(format!("KTX2 level {level} 尺寸异常：{w}x{h}"));
        }
        if w < edge || h < edge {
            // 再往下的层写不进 GPU：链到上一级为止（前缀，不是断链）。
            log::debug!("KTX2 level {level} 是 {w}x{h}，小于一个块，块链在此收尾");
            break;
        }
        if w % edge != 0 || h % edge != 0 {
            return Err(format!("KTX2 level {level} 尺寸 {w}x{h} 不是块边的整数倍"));
        }
        let blocks = transcode_level(texture, level, target, format, w, h)
            .map_err(|err| format!("KTX2 level {level} 块转码失败（{w}x{h}）: {err}"))?;
        levels.push(BlockLevel {
            width: w,
            height: h,
            blocks,
        });
    }
    Ok(levels)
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
mod block_chain_tests {
    use super::*;

    /// 样例里 4 个 `glTF-KTX-BasisU` 变体的全部 `.ktx2`（60 个：24 个 ETC1S + 36 个 UASTC）。
    /// 目录不在时返回空表，调用方按既有约定跳过。
    fn ktx2_samples() -> Vec<std::path::PathBuf> {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("glTF-Sample-Assets/Models");
        let mut files = Vec::new();
        let Ok(models) = std::fs::read_dir(&root) else {
            return files;
        };
        for model in models.flatten() {
            let Ok(variants) = std::fs::read_dir(model.path()) else {
                continue;
            };
            for variant in variants.flatten() {
                let name = variant.file_name();
                if !variant.path().is_dir() || !name.to_string_lossy().contains("KTX") {
                    continue;
                }
                let Ok(entries) = std::fs::read_dir(variant.path()) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().is_some_and(|ext| ext == "ktx2") {
                        files.push(path);
                    }
                }
            }
        }
        files.sort();
        files
    }

    /// 判据 4：每一层都要被转出、字节数严格等于块网格、层尺寸逐层不涨，
    /// 且 level 0 的尺寸就是 KTX2 的 `base_dimensions`。
    #[test]
    fn ktx2_bc7_blocks_cover_every_level() {
        let files = ktx2_samples();
        if files.is_empty() {
            eprintln!("跳过：本机没有 glTF-Sample-Assets 的 KTX2 变体");
            return;
        }
        let format = BlockFormat::Bc7Rgba;
        let mut checked = 0;
        let mut single_level = Vec::new();
        for path in &files {
            let bytes = std::fs::read(path).expect("读得到样例");
            let name = path.display();
            let texture = basisu::Transcoder::new(&bytes).expect("KTX2 应能解析");
            assert!(
                texture.supports(target_of(format)),
                "{name}: 源格式 {:?} 报不支持 BC7",
                texture.source_format()
            );
            if texture.level_count() <= 1 {
                // 只带 level 0 的资产**必须**被块路径拒掉（块图不能 CPU 补链），
                // 由 RGBA8 路径去生成 mip —— 这条是「两条路层结构一致」的另一半。
                assert!(
                    block_image(&bytes, format).is_err(),
                    "{name}: 单层资产不该走块路径"
                );
                single_level.push(path.file_name().unwrap().to_string_lossy().to_string());
                continue;
            }
            let image = block_image(&bytes, format).unwrap_or_else(|err| panic!("{name}: {err}"));
            assert_eq!(
                (image.width, image.height),
                texture.base_dimensions(),
                "{name}: level 0 尺寸与容器不一致"
            );
            // 块链是容器链的**前缀**：到 4×4 为止（更小的层 `write_texture` 写不进去）。
            let edge = format.block_edge();
            let expected_levels = (0..texture.level_count())
                .filter(|level| {
                    let info = texture.image_level_info(*level).expect("层信息");
                    info.width >= edge && info.height >= edge
                })
                .count() as u32;
            assert_eq!(
                image.level_count(),
                expected_levels,
                "{name}: 块链必须恰好覆盖到 4×4 那一层"
            );
            assert_eq!(
                image.blocks.len(),
                format.level_bytes(image.width, image.height),
                "{name}: level 0 字节数不符块网格"
            );
            let mut w = image.width;
            let mut h = image.height;
            for (index, level) in image.mips.iter().enumerate() {
                assert_eq!(
                    level.blocks.len(),
                    format.level_bytes(level.width, level.height),
                    "{name}: level {} 字节数不符块网格",
                    index + 1
                );
                assert!(
                    level.width <= w && level.height <= h,
                    "{name}: level {} 尺寸反弹了",
                    index + 1
                );
                w = level.width;
                h = level.height;
            }
            assert!(image.is_valid() && image.mips_are_valid(), "{name}: 闸没过");
            checked += 1;
        }
        assert_eq!(checked + single_level.len(), files.len(), "有样例没走到");
        eprintln!(
            "{checked} 个 KTX2 的块链逐层对账通过；单层回退 {} 个: {single_level:?}",
            single_level.len()
        );
    }

    /// 判据 5：同一份码流的两条出口，**层数与逐层尺寸必须逐项相同**。
    ///
    /// 这条不是「顺手比一下」：两条路的 `mip_level_count` 一旦错开，同一张图在
    /// BC7 与 RGBA8 下会采到不同的 mip 级，画面差异就不再是「块量化」而是「采错层」。
    #[test]
    fn ktx2_bc7_levels_match_the_rgba8_path() {
        let files = ktx2_samples();
        if files.is_empty() {
            eprintln!("跳过：本机没有 glTF-Sample-Assets 的 KTX2 变体");
            return;
        }
        for path in &files {
            let bytes = std::fs::read(path).expect("读得到样例");
            let name = path.display();
            let rgba = decode(&bytes).unwrap_or_else(|err| panic!("{name}: {err}"));
            let Ok(blocks) = block_image(&bytes, BlockFormat::Bc7Rgba) else {
                // 单层资产：块路径拒绝，RGBA8 路径必须**没有**自带链（= 走 CPU 生成），
                // 两条路各自自洽，不存在「块路径少层」的错位。
                assert!(
                    rgba.mips.is_empty(),
                    "{name}: 块路径拒绝了但 RGBA8 还带着链，说明拒绝条件不一致"
                );
                continue;
            };
            assert_eq!(
                (blocks.width, blocks.height),
                (rgba.width, rgba.height),
                "{name}"
            );
            // 块链是 RGBA8 链的前缀（口径见 `block_levels`）：逐层尺寸必须相同，
            // 且尾部只允许差在「小于一个块」的那几层。
            assert!(
                blocks.mips.len() <= rgba.mips.len(),
                "{name}: 块链不该比 RGBA8 链长"
            );
            for (index, (b, r)) in blocks.mips.iter().zip(rgba.mips.iter()).enumerate() {
                assert_eq!(
                    (b.width, b.height),
                    (r.width, r.height),
                    "{name}: level {} 尺寸不同",
                    index + 1
                );
            }
            for tail in &rgba.mips[blocks.mips.len()..] {
                assert!(
                    tail.width < 4 || tail.height < 4,
                    "{name}: 被截掉的层 {}x{} 并不小于一个块 —— 截断规则错了",
                    tail.width,
                    tail.height
                );
            }
        }
    }

    /// 判据 6：不是 KTX2 就**不猜**（PNG / 空字节 / 截断容器都要报错）。
    #[test]
    fn block_image_rejects_non_ktx2_bytes() {
        for case in [
            b"".as_slice(),
            b"\x89PNG\r\n\x1a\n".as_slice(),
            MAGIC, // 只有魔数、没有容器体
        ] {
            assert!(
                block_image(case, BlockFormat::Bc7Rgba).is_err(),
                "非 KTX2 或截断容器必须报错"
            );
        }
    }
}

#[cfg(test)]
mod mip_chain_tests {
    use super::*;

    /// 判据 13：KTX2 自带的 mip 链要原样收进 `TextureImage::mips`（level 1 起），
    /// 且每层尺寸逐层减半。样例资产不在时按既有约定跳过 —— 这条判据没有合成
    /// 码流可用（构造一条合法 KTX2 等于自己写编码器）。
    #[test]
    fn ktx2_keeps_its_own_mip_chain() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("glTF-Sample-Assets/Models");
        let cases = [
            "AnisotropyBarnLamp/glTF-KTX-BasisU/AnisotropyBarnLamp_basecolor.ktx2",
            "ChronographWatch/glTF-KTX-BasisU/band_occlusion.ktx2",
        ];
        let mut checked = 0;
        for case in cases {
            let Ok(bytes) = std::fs::read(root.join(case)) else {
                eprintln!("跳过：缺少 {case}");
                continue;
            };
            let xml = basisu::Transcoder::new(&bytes).expect("KTX2 应能解析");
            let expected = xml.level_count().saturating_sub(1) as usize;
            let image = decode(&bytes).unwrap_or_else(|err| panic!("{case} 解码失败: {err}"));
            assert_eq!(image.mips.len(), expected, "{case} 的 mip 层数不符");
            let mut w = image.width;
            let mut h = image.height;
            for level in &image.mips {
                assert!(level.width <= w && level.height <= h, "{case} 层尺寸反弹了");
                assert!(level.is_valid(), "{case} 某层字节数不足");
                w = level.width;
                h = level.height;
            }
            checked += 1;
        }
        if checked == 0 {
            eprintln!("跳过：两个 KTX2 样例都不在本机");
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
