//! KTX2 的块压缩直传（B-1）：BC7 纹理的建立、逐级上传与回退判定。
//!
//! 设计口径（详见 `docs/未完成/B1_PLAN.md`）：
//!
//! - **收益是显存与上传带宽**：BC7 每 4×4 块 16 字节 = 1 B/texel，是 RGBA8 的 1/4。
//!   实测 60 张 KTX2 含 mip 链合计 540.6 MB → 135.2 MB（−75.0%）。
//! - **不省 CPU**：`basisu` 的 `Bc7Rgba` 输出是逐块重编码，比转 `Rgba32` 贵约 35%，
//!   所以这条路径是「拿 CPU 换显存」，一次性地发生在首帧首次绑定。
//! - **三条同时成立才走**：资产能给块（`MeshProvider::texture_blocks`）+
//!   设备支持 `TEXTURE_COMPRESSION_BC` + 开关没关。任何一条不成立就原样退回
//!   `upload_texture` 的 RGBA8 路径 —— 回退是**正常路径**，不是异常。
//! - **块图不能 CPU 生成 mip**：所以只收自带链完整的贴图；资产层已经用 `Err`
//!   挡掉「只带 level 0」的资产（两条路的层结构必须逐层一致）。

use std::sync::Arc;

use r3e_core::mesh::MeshProvider;
use r3e_core::texture_blocks::{BlockFormat, BlockImage};

use super::buffers::{upload_texture, TextureColorSpace};

/// 开关环境变量。缺省开；`0` / `rgba8` / `off` 关（大小写与前后空白无关）。
pub(crate) const SWITCH_ENV: &str = "R3E_KTX2_BC7";

/// 这次上传走哪条路。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextureTransport {
    /// 块压缩直传（BC7）。
    Blocks,
    /// 历史路径：RGBA8 + CPU 生成 mip。
    Rgba8,
}

/// 设备是否支持某个块格式。
///
/// 只认特性位：格式的可用性由 `TEXTURE_COMPRESSION_BC` 保证
/// （`wgpu-types` 对它的说明里写死了 `COPY_SRC | COPY_DST | TEXTURE_BINDING`）。
pub(crate) fn supports_with(features: wgpu::Features, format: BlockFormat) -> bool {
    match format {
        BlockFormat::Bc7Rgba => features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
    }
}

/// 开关文本 → 是否启用。纯函数，便于把「缺省开」这条口径钉死。
pub(crate) fn parse_switch(value: Option<&str>) -> bool {
    match value {
        None => true,
        Some(text) => !matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off" | "no" | "rgba8" | "rgba"
        ),
    }
}

/// 读环境变量（热路径上每张贴图一次，`env::var` 的锁开销可忽略）。
pub(crate) fn switch_enabled_from_env() -> bool {
    parse_switch(std::env::var(SWITCH_ENV).ok().as_deref())
}

/// 三条件判定：开关 × 设备特性 × 资产有没有块。
pub(crate) fn choose_transport(
    features: wgpu::Features,
    switch_on: bool,
    format: BlockFormat,
    has_blocks: bool,
) -> TextureTransport {
    if switch_on && has_blocks && supports_with(features, format) {
        TextureTransport::Blocks
    } else {
        TextureTransport::Rgba8
    }
}

/// 块格式 × 色彩域 → wgpu 纹理格式。
///
/// 与 RGBA8 路径同一分工：颜色图走 sRGB（采样时硬件线性化），
/// 数据图（法线 / 粗糙度 / AO）走 Unorm（原值直读）。混了就会让法线图
/// 多一次 decode，画面偏暗。
pub(crate) fn gpu_format(format: BlockFormat, space: TextureColorSpace) -> wgpu::TextureFormat {
    match (format, space) {
        (BlockFormat::Bc7Rgba, TextureColorSpace::Srgb) => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
        (BlockFormat::Bc7Rgba, TextureColorSpace::Linear | TextureColorSpace::Normal) => {
            wgpu::TextureFormat::Bc7RgbaUnorm
        }
    }
}

/// 能不能建纹理：块链自洽 + 尺寸对齐块边 + 不超过设备上限。
///
/// 三条都是 `create_texture` / `write_texture` 会当场拒绝的硬约束，
/// 提前判掉才能给出「哪张图、为什么」的日志，而不是驱动层的一句 panic。
pub(crate) fn uploadable(image: &BlockImage, max_dim: u32) -> bool {
    let edge = image.format.block_edge();
    // 层尺寸要么是块边的整数倍，要么**整层不足一个块**（2×2 / 1×1 是完整 mip 链的尾巴，
    // 物理上仍是「一块」，只是有效 texel 更少）。6×6 这种「大于一块又没对齐」的
    // 才是真错位，必须拒。
    let aligned = |size: u32| size % edge == 0 || size < edge;
    image.is_valid()
        && image.mips_are_valid()
        && aligned(image.width)
        && aligned(image.height)
        && image
            .mips
            .iter()
            .all(|level| aligned(level.width) && aligned(level.height))
        && image.width <= max_dim
        && image.height <= max_dim
}

/// 建一张 BC7 纹理并逐级上传块数据。失败返回 `None`（调用方退回 RGBA8）。
pub(crate) fn upload_blocks(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    image: &BlockImage,
    max_dim: u32,
    space: TextureColorSpace,
) -> Option<wgpu::TextureView> {
    if !uploadable(image, max_dim) {
        log::warn!(
            "块贴图不可上传（{}x{}，{} 层，上限 {max_dim}），退回 RGBA8",
            image.width,
            image.height,
            image.level_count()
        );
        return None;
    }
    let format = image.format;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("r3e-asset-texture-blocks"),
        size: wgpu::Extent3d {
            width: image.width,
            height: image.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: image.level_count(),
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: gpu_format(format, space),
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    for (level, (width, height, blocks)) in image.levels().into_iter().enumerate() {
        let row_bytes = format.row_bytes(width);
        let rows = format.blocks_across(height);
        let len = row_bytes * rows as usize;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &blocks[..len],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes as u32),
                rows_per_image: Some(rows),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }
    Some(texture.create_view(&wgpu::TextureViewDescriptor::default()))
}

/// 材质取图的总入口：**块路径优先，任何一环不成立就退回 RGBA8**。
///
/// 日志口径与改造前一致（`贴图已上传 GPU: …`），只在走块路径时多一句
/// 「BC7 直传」，方便真机验收时直接看这一行判断走的是哪条路。
pub(crate) fn material_texture_view(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    asset: r3e_core::AssetId,
    index: u32,
    library: &Arc<dyn MeshProvider>,
    max_dim: u32,
    space: TextureColorSpace,
) -> Option<wgpu::TextureView> {
    let format = BlockFormat::Bc7Rgba;
    let switch_on = switch_enabled_from_env();
    let features = device.features();
    if switch_on && supports_with(features, format) {
        let blocks = library.texture_blocks(asset, index, format);
        let has_blocks = blocks.is_some();
        if choose_transport(features, switch_on, format, has_blocks) == TextureTransport::Blocks {
            let blocks = blocks.expect("has_blocks 与 Some 同源");
            if let Some(view) = upload_blocks(device, queue, &blocks, max_dim, space) {
                log::info!(
                    "贴图已上传 GPU（BC7 直传）: asset {asset} tex {index} — {}x{}，{} 层，{:.1} MB",
                    blocks.width,
                    blocks.height,
                    blocks.level_count(),
                    blocks.blocks.len() as f64 / (1024.0 * 1024.0)
                );
                return Some(view);
            }
        }
    }
    let image = library.texture(asset, index)?;
    let view = upload_texture(device, queue, &image, max_dim, space)?;
    log::info!(
        "贴图已上传 GPU: asset {asset} tex {index} — {}x{} ({:?})",
        image.width,
        image.height,
        space
    );
    Some(view)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(width: u32, height: u32, levels: &[(u32, u32)]) -> BlockImage {
        let format = BlockFormat::Bc7Rgba;
        let image = BlockImage::new(
            format,
            width,
            height,
            vec![0; format.level_bytes(width, height)],
        );
        image.with_mips(
            levels
                .iter()
                .map(|&(w, h)| r3e_core::texture_blocks::BlockLevel {
                    width: w,
                    height: h,
                    blocks: vec![0; format.level_bytes(w, h)],
                })
                .collect(),
        )
    }

    /// 判据 9：三条同时成立才走块路径，缺任何一条都退回 RGBA8。
    #[test]
    fn transport_needs_feature_switch_and_blocks() {
        let bc = wgpu::Features::TEXTURE_COMPRESSION_BC;
        let none = wgpu::Features::empty();
        let f = BlockFormat::Bc7Rgba;
        use TextureTransport::{Blocks, Rgba8};
        assert_eq!(choose_transport(bc, true, f, true), Blocks, "三条齐了");
        assert_eq!(choose_transport(bc, true, f, false), Rgba8, "没块");
        assert_eq!(choose_transport(bc, false, f, true), Rgba8, "开关关了");
        assert_eq!(choose_transport(none, true, f, true), Rgba8, "设备不支持");
        assert_eq!(choose_transport(none, false, f, false), Rgba8, "全不满足");
    }

    /// 判据 10：特性位是唯一判据（BC7 只认 `TEXTURE_COMPRESSION_BC`）。
    #[test]
    fn bc7_needs_the_compression_feature() {
        let f = BlockFormat::Bc7Rgba;
        assert!(!supports_with(wgpu::Features::empty(), f));
        assert!(supports_with(wgpu::Features::TEXTURE_COMPRESSION_BC, f));
        // 别的压缩特性（ASTC / ETC2）不能冒充 BC
        assert!(!supports_with(wgpu::Features::TEXTURE_COMPRESSION_ASTC, f));
        assert!(!supports_with(wgpu::Features::TEXTURE_COMPRESSION_ETC2, f));
    }

    /// 判据 11：颜色图 sRGB、数据图 Unorm（与 RGBA8 路径同一分工）。
    #[test]
    fn block_format_follows_color_space() {
        let f = BlockFormat::Bc7Rgba;
        assert_eq!(
            gpu_format(f, TextureColorSpace::Srgb),
            wgpu::TextureFormat::Bc7RgbaUnormSrgb
        );
        assert_eq!(
            gpu_format(f, TextureColorSpace::Linear),
            wgpu::TextureFormat::Bc7RgbaUnorm
        );
        assert_eq!(
            gpu_format(f, TextureColorSpace::Normal),
            wgpu::TextureFormat::Bc7RgbaUnorm
        );
    }

    /// 判据 12：上传参数由块链推出 —— 层数 = 1 + mips，行字节 = 块数 × 16。
    #[test]
    fn upload_layout_follows_the_block_chain() {
        let image = blocks(16, 8, &[(8, 4), (4, 2)]);
        assert_eq!(image.level_count(), 3);
        let format = image.format;
        let expected: Vec<(u32, u32)> = vec![(16, 8), (8, 4), (4, 2)];
        for ((w, h, data), (ew, eh)) in image.levels().into_iter().zip(expected) {
            assert_eq!((w, h), (ew, eh));
            assert_eq!(data.len(), format.level_bytes(w, h));
            assert_eq!(
                format.row_bytes(w) as u32,
                format.blocks_across(w) * format.block_bytes() as u32,
                "行字节必须等于块数 × 16（稠密行，不加 256 对齐）"
            );
            assert!(
                format.row_bytes(w) % format.block_bytes() == 0,
                "行字节必须是整块"
            );
        }
    }

    /// 判据 13：数据不足 / 尺寸不对齐块边 / 超设备上限都判「不可上传」。
    #[test]
    fn oversized_or_unaligned_block_image_is_rejected() {
        let ok = blocks(16, 16, &[(8, 8)]);
        assert!(uploadable(&ok, 8192));

        // 超上限
        assert!(!uploadable(&ok, 8), "超过 max_dim 必须拒绝");

        // 尺寸不是块边的整数倍：`write_texture` 会报 UnalignedCopyWidth
        let unaligned = blocks(10, 10, &[]);
        assert!(!uploadable(&unaligned, 8192), "10 不是 4 的倍数");

        // 末层 6x6 同样要拒：它不是「小于一个块」的退化层，是真的没对齐
        let bad_chain = blocks(16, 16, &[(6, 6)]);
        assert!(!uploadable(&bad_chain, 8192), "子层 6 不是 4 的倍数");

        // 字节不足
        let mut short = blocks(16, 16, &[]);
        short.blocks.truncate(short.blocks.len() - 1);
        assert!(!uploadable(&short, 8192), "字节不足必须拒绝");

        // 子层尺寸反弹
        let rebound = blocks(16, 16, &[(32, 32)]);
        assert!(!uploadable(&rebound, 8192), "子层比父层大必须拒绝");
    }

    /// 判据 14：开关缺省开，`0` / `rgba8` / `off` 关，大小写与空白无关。
    #[test]
    fn switch_parsing_defaults_to_on() {
        assert!(parse_switch(None), "不设变量 = 开");
        assert!(parse_switch(Some("")), "空串不该当成关");
        assert!(parse_switch(Some("1")));
        assert!(parse_switch(Some("bc7")));
        assert!(parse_switch(Some(" ON ")));
        for off in ["0", "false", "OFF", "no", "rgba8", "RGBA", " off "] {
            assert!(!parse_switch(Some(off)), "`{off}` 应当判关");
        }
    }
}
