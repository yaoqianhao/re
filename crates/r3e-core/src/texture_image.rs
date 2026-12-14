//! 一张已解码的贴图与它的 mip 链（从 `mesh.rs` 拆出，B-1 起 `mesh.rs` 要加通道方法）。
//!
//! 这两个类型原先长在 `mesh.rs` 里 —— 贴图确实不是网格，只是历史上跟着
//! `MeshProvider` 一起放在那里。B-1 给 `MeshProvider` 加「块压缩直传」通道时
//! `mesh.rs` 已到 791 行（`lint-size` 上限 800），所以把这一对类型搬到独立模块，
//! 由 `mesh.rs` `pub use` 回去 —— **所有既有路径 `r3e_core::mesh::TextureImage`
//! 一字不改**，行为也不改。

/// 一张已解码的贴图：RGBA8、行优先、每像素 4 字节。
#[derive(Debug, Clone, Default)]
pub struct TextureImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// 资产自带的 mip 链（level 1 起；level 0 就是本结构自身）。
    ///
    /// 为空 = 走 CPU 生成（历史路径，零迁移）；非空 = 上传时直接用这份链。
    /// 目前唯一的来源是 KTX2（`KHR_texture_basisu`）：编码器产出的 mip 通常比
    /// CPU box filter 更贴近压缩数据，丢掉它等于每次导入都白做一遍降采样。
    pub mips: Vec<MipLevel>,
}

/// mip 链的一层（`level ≥ 1`）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MipLevel {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl MipLevel {
    /// 尺寸与字节数是否自洽。
    pub fn is_valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && self.rgba.len() >= self.width as usize * self.height as usize * 4
    }
}

impl TextureImage {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Self {
        Self {
            width,
            height,
            rgba,
            mips: Vec::new(),
        }
    }

    /// 挂上资产自带的 mip 链（构建式，避免 decode 处逐字段展开）。
    pub fn with_mips(mut self, mips: Vec<MipLevel>) -> Self {
        self.mips = mips;
        self
    }

    /// 尺寸与字节数是否自洽（渲染层上传前必须能通过这道闸）。
    pub fn is_valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && self.rgba.len() >= self.width as usize * self.height as usize * 4
    }

    /// 自带 mip 链是否自洽：每层合法、尺寸不超过上一层（逐层减半或到 1）。
    ///
    /// 上传路径按「整条链要么用、要么不用」处理，所以这条判据是链的闸：
    /// 一条半截或尺寸乱的链会让 `write_texture` 越界，比没有 mip 更糟。
    pub fn mips_are_valid(&self) -> bool {
        let (mut w, mut h) = (self.width, self.height);
        for level in &self.mips {
            if !level.is_valid() || level.width > w.max(1) || level.height > h.max(1) {
                return false;
            }
            w = level.width;
            h = level.height;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 拆分是纯搬运：这三条断言钉住「搬完之后语义没变」，防止以后在这儿
    /// 顺手加个默认值或改闸口径。
    #[test]
    fn 缺省图不带_mip_链() {
        let image = TextureImage::default();
        assert!(image.mips.is_empty());
        assert!(!image.is_valid(), "0x0 必须判不合法");
    }

    #[test]
    fn 自带链胀尺寸被拒() {
        let image = TextureImage::new(4, 4, vec![0; 4 * 4 * 4]).with_mips(vec![MipLevel {
            width: 8,
            height: 8,
            rgba: vec![0; 8 * 8 * 4],
        }]);
        assert!(!image.mips_are_valid(), "子层比父层大必须判无效");
    }

    #[test]
    fn 合法链通过() {
        let image = TextureImage::new(4, 4, vec![0; 4 * 4 * 4]).with_mips(vec![MipLevel {
            width: 2,
            height: 2,
            rgba: vec![0; 2 * 2 * 4],
        }]);
        assert!(image.is_valid());
        assert!(image.mips_are_valid());
    }
}
