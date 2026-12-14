//! 块压缩贴图的 CPU 侧形状（B-1：KTX2 的 BC7 直传）。
//!
//! 与 `texture_filter` / `texture_wrap` 同一分工：这一层只描述「块怎么排」，
//! 不认识 wgpu、不认识 KTX2、也不认识 `basisu`。资产层负责把码流转成这里的数据，
//! 渲染层负责把它交给 `write_texture`。
//!
//! 三条口径写死在类型上：
//!
//! - **块边长 4、每块 16 字节**：BC7 与 ASTC 4x4 共用这套形状，所以 `BlockFormat`
//!   只有一个变体却不需要暴露「块多大」给调用方 —— 由格式自己回答（§5 的 ASTC
//!   接进来时只多一个变体，不改这里任何一个函数）。
//! - **行按块稠密排**：`row_bytes = ceil(w/4) × 16`，与 `write_texture` 要的
//!   `bytes_per_row` 同一个数（`Queue::write_texture` 不要求 256 对齐，那是
//!   buffer→texture 的 `copy_buffer_to_texture` 才有的约束）。
//! - **层链与 RGBA8 同构**：`BlockImage::mips` 从 level 1 起、尺寸不许反弹 ——
//!   B-2 那套「自带链整条用或整条不用」的闸在这里原样复用。

/// 块边长（texel）。BC7 与 ASTC 4x4 都是 4。
pub const BLOCK_EDGE: u32 = 4;

/// 每块字节数。BC7 与 ASTC 4x4 都是 16（= 8 bpp）。
pub const BLOCK_BYTES: usize = 16;

/// 块压缩格式。
///
/// 目前只有 BC7：本机拿不到 `TEXTURE_COMPRESSION_ASTC`，接上去就是无法验收的分支
/// （见 `docs/未完成/B1_PLAN.md` §5）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlockFormat {
    /// BC7 RGBA（`basisu` 的 `Bc7Rgba`，DX12 / Vulkan / Metal / 桌面 GL 都有）。
    Bc7Rgba,
}

impl BlockFormat {
    /// 块边长（texel）。
    pub fn block_edge(self) -> u32 {
        match self {
            BlockFormat::Bc7Rgba => BLOCK_EDGE,
        }
    }

    /// 每块字节数。
    pub fn block_bytes(self) -> usize {
        match self {
            BlockFormat::Bc7Rgba => BLOCK_BYTES,
        }
    }

    /// 一条边要多少个块（**向上取整**：非 4 的倍数补边块）。
    pub fn blocks_across(self, size: u32) -> u32 {
        size.div_ceil(self.block_edge())
    }

    /// 一行（一条 texel 行对应的块行）的字节数。
    pub fn row_bytes(self, width: u32) -> usize {
        self.blocks_across(width) as usize * self.block_bytes()
    }

    /// 一层的字节数 = `row_bytes × blocks_across(height)`。
    pub fn level_bytes(self, width: u32, height: u32) -> usize {
        self.row_bytes(width) * self.blocks_across(height) as usize
    }
}

/// 块 mip 链的一层（`level ≥ 1`）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlockLevel {
    pub width: u32,
    pub height: u32,
    pub blocks: Vec<u8>,
}

impl BlockLevel {
    /// 尺寸与字节数是否自洽。
    pub fn is_valid(&self, format: BlockFormat) -> bool {
        self.width > 0
            && self.height > 0
            && self.blocks.len() >= format.level_bytes(self.width, self.height)
    }
}

/// 一张块压缩贴图：level 0 在 `blocks`，level 1 起在 `mips`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockImage {
    pub width: u32,
    pub height: u32,
    pub format: BlockFormat,
    /// level 0 的块数据（稠密行，见 [`BlockFormat::row_bytes`]）。
    pub blocks: Vec<u8>,
    /// 资产自带的块 mip 链（level 1 起）。
    pub mips: Vec<BlockLevel>,
}

impl BlockImage {
    pub fn new(format: BlockFormat, width: u32, height: u32, blocks: Vec<u8>) -> Self {
        Self {
            width,
            height,
            format,
            blocks,
            mips: Vec::new(),
        }
    }

    /// 挂上块 mip 链（构建式）。
    pub fn with_mips(mut self, mips: Vec<BlockLevel>) -> Self {
        self.mips = mips;
        self
    }

    /// level 0 是否自洽（渲染层建纹理前必须过这道闸）。
    pub fn is_valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && self.blocks.len() >= self.format.level_bytes(self.width, self.height)
    }

    /// 块链是否自洽：每层合法、尺寸不超过上一层。
    ///
    /// 与 `TextureImage::mips_are_valid` 同一口径 —— 半截链会让 `mip_level_count`
    /// 与实际内容不符，比没有 mip 更糟。**块图不能 CPU 生成 mip**（要先解码），
    /// 所以这里不自洽的一律整条放弃、退回 RGBA8 路径，不补层。
    pub fn mips_are_valid(&self) -> bool {
        let (mut w, mut h) = (self.width, self.height);
        for level in &self.mips {
            if !level.is_valid(self.format) || level.width > w.max(1) || level.height > h.max(1) {
                return false;
            }
            w = level.width;
            h = level.height;
        }
        true
    }

    /// 上传要建的层数（含 level 0）。
    pub fn level_count(&self) -> u32 {
        1 + self.mips.len() as u32
    }

    /// 逐层 `(宽, 高, 字节)` —— level 0 在前，交渲染层逐级 `write_texture`。
    pub fn levels(&self) -> Vec<(u32, u32, &[u8])> {
        let mut out = Vec::with_capacity(self.level_count() as usize);
        out.push((self.width, self.height, self.blocks.as_slice()));
        out.extend(
            self.mips
                .iter()
                .map(|level| (level.width, level.height, level.blocks.as_slice())),
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 判据 1：块网格向上取整，行字节与层字节都由它推出来。
    #[test]
    fn block_grid_rounds_up_and_rows_follow_it() {
        let format = BlockFormat::Bc7Rgba;
        assert_eq!(format.block_edge(), 4);
        assert_eq!(format.block_bytes(), 16);
        // (边长, 块数, 行字节)
        let cases = [
            (1u32, 1u32, 16usize),
            (3, 1, 16),
            (4, 1, 16),
            (5, 2, 32),
            (7, 2, 32),
            (8, 2, 32),
            (9, 3, 48),
            (127, 32, 512),
            (128, 32, 512),
            (1024, 256, 4096),
            (2048, 512, 8192),
        ];
        for (size, blocks, row) in cases {
            assert_eq!(format.blocks_across(size), blocks, "{size} 的块数");
            assert_eq!(format.row_bytes(size), row, "{size} 的行字节");
            assert_eq!(
                format.level_bytes(size, size),
                row * blocks as usize,
                "{size} 的层字节"
            );
        }
        // 非方形：行按宽、层按行×高块数
        assert_eq!(format.level_bytes(2048, 1024), 8192 * 256);
        assert_eq!(format.level_bytes(1024, 512), 4096 * 128);
    }

    /// 判据 2：数据不足 / 层尺寸反弹都要判无效 —— 这两条是上传前的唯一闸。
    #[test]
    fn block_image_rejects_short_or_rebound_data() {
        let format = BlockFormat::Bc7Rgba;
        let ok = BlockImage::new(format, 8, 8, vec![0; format.level_bytes(8, 8)]);
        assert!(ok.is_valid(), "16 块 × 16 字节应当合法");
        assert_eq!(ok.blocks.len(), 4 * 16, "8x8 = 2×2 块 = 64 字节");

        let short = BlockImage::new(format, 8, 8, vec![0; format.level_bytes(8, 8) - 1]);
        assert!(!short.is_valid(), "少一个字节必须判无效");

        let empty = BlockImage::new(format, 0, 8, vec![0; 16]);
        assert!(!empty.is_valid(), "0 宽必须判无效");

        // 尺寸反弹：子层比父层大
        let rebound = ok.clone().with_mips(vec![BlockLevel {
            width: 16,
            height: 16,
            blocks: vec![0; format.level_bytes(16, 16)],
        }]);
        assert!(!rebound.mips_are_valid(), "子层比父层大必须判无效");

        // 子层字节不足
        let short_mip = ok.clone().with_mips(vec![BlockLevel {
            width: 4,
            height: 4,
            blocks: vec![0; 15],
        }]);
        assert!(!short_mip.mips_are_valid(), "子层字节不足必须判无效");

        let good = ok.with_mips(vec![BlockLevel {
            width: 4,
            height: 4,
            blocks: vec![0; format.level_bytes(4, 4)],
        }]);
        assert!(good.mips_are_valid(), "2x2 → 1x1 块应当合法");
    }

    /// 判据 3：层数含 level 0，且 `levels()` 的顺序与 mip 级一致。
    #[test]
    fn block_level_count_includes_the_base() {
        let format = BlockFormat::Bc7Rgba;
        let base = BlockImage::new(format, 16, 16, vec![1; format.level_bytes(16, 16)]);
        assert_eq!(base.level_count(), 1);
        assert_eq!(base.levels().len(), 1);

        let chained = base.with_mips(vec![
            BlockLevel {
                width: 8,
                height: 8,
                blocks: vec![2; format.level_bytes(8, 8)],
            },
            BlockLevel {
                width: 4,
                height: 4,
                blocks: vec![3; format.level_bytes(4, 4)],
            },
        ]);
        assert_eq!(chained.level_count(), 3);
        let levels = chained.levels();
        assert_eq!(levels.len(), 3);
        assert_eq!((levels[0].0, levels[0].1), (16, 16));
        assert_eq!((levels[1].0, levels[1].1), (8, 8));
        assert_eq!((levels[2].0, levels[2].1), (4, 4));
        assert_eq!(levels[0].2[0], 1, "level 0 必须是 base 的块");
        assert_eq!(levels[2].2[0], 3, "末层必须是链尾的块");
    }
}
