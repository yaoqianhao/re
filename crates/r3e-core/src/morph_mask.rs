//! 掩码整块写入（位图门面）与它被拒的理由（扩展四十 / B4 修订）。
//!
//! 单独成文件是因为 [`crate::morph`] 已经贴着行数债务上限：这里只放「越界位怎么办」
//! 这一件事 —— 静默裁掉高位会让调用方以为写成功了，与「门面只覆盖前 64 槽」是同一类
//! API 说谎。拒绝必须是**可解释的**：越界的是哪些位、这个实例有几个形状，都带回去。

use crate::morph::{shape_mask_bits, MorphInstance, ShapeSlots, MAX_MORPH_TARGETS};

/// 掩码整块写入被拒的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskSetError {
    /// 该名字没有绑定形变实例（由场景层产生）。
    NoBinding,
    /// 掩码里有超出实例形状数的位：整次拒绝，掩码保持原样。
    OutOfRange {
        /// 越界的位（非 0）
        excess: u64,
        /// 本实例的形状数，可用位是 `0..shapes`
        shapes: u32,
    },
}

impl std::fmt::Display for MaskSetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoBinding => write!(f, "没有绑定形变实例"),
            Self::OutOfRange { excess, shapes } => write!(
                f,
                "掩码越界：位 {excess:#x} 超出形状数 {shapes}（可用位 0..{shapes}）"
            ),
        }
    }
}

impl MorphInstance {
    /// 整块替换掩码（位图门面）。
    ///
    /// 超范围**整次拒绝**：`mask` 里只要出现 ≥ `target_count` 的位就返回
    /// [`MaskSetError::OutOfRange`]，掩码保持原样（B4 修订）。旧行为是静默裁掉越界位、
    /// 把裁剪结果当成功回显 —— 调用方以为写上了，渲染层实际只看到低几位。
    pub fn set_shape_mask(&mut self, mask: u64) -> Result<u64, MaskSetError> {
        let shapes = self.target_count.min(MAX_MORPH_TARGETS);
        let excess = mask & !shape_mask_bits(shapes);
        if excess != 0 {
            return Err(MaskSetError::OutOfRange {
                excess,
                shapes: shapes as u32,
            });
        }
        // 位图门面宽度是 u64：写入只覆盖前 64 槽，`64..target_count` 的槽位
        // 保持原样（默认全启用时不会被一次 `set_shape_mask(u64::MAX)` 静默关掉）。
        let mut slots = ShapeSlots::from_mask(mask, shapes);
        for &index in self.slots.indices() {
            if index >= 64 && (index as usize) < shapes {
                slots.insert(index);
            }
        }
        self.slots = slots;
        Ok(self.shape_mask())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 越界位必须显式报错，且报错不带副作用。
    ///
    /// 判据分两半：错误内容点名「哪几位 / 几个形状」（修对了），掩码读回仍是旧值
    /// （不是先写一半再报错）。旧实现这里返回 `0` 之类看起来成功的值。
    #[test]
    fn out_of_range_mask_is_rejected_without_touching_state() {
        let mut instance = MorphInstance::new(0, 3);
        assert_eq!(instance.set_shape_mask(0b101), Ok(0b101));

        let err = instance.set_shape_mask(u64::MAX).unwrap_err();
        assert_eq!(
            err,
            MaskSetError::OutOfRange {
                excess: !0b111,
                shapes: 3
            }
        );
        assert_eq!(instance.shape_mask(), 0b101, "被拒的写不改动掩码");
        let text = err.to_string();
        assert!(text.contains("0xfffffffffffffff8"), "实际 {text}");
        assert!(text.contains("形状数 3"), "实际 {text}");

        // 范围内照收：全关、全开都不该被拒
        assert_eq!(instance.set_shape_mask(0), Ok(0));
        assert_eq!(instance.set_shape_mask(0b111), Ok(0b111));
    }
}
