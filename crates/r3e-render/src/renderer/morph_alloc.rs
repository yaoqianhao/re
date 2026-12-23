//! 形变实例表的槽位分配与每帧上传范围（B3-2 / P4-2、P4-3）。
//!
//! 两件事都抽成**纯函数**：`instancing.rs` / `frame.rs` 都贴着行数债务上限，而这
//! 两条判据（溢出计数、只写本帧前缀）本来就不需要 GPU 或官方资产才能钉住。

use crate::mesh::MORPH_SLOT_ATTR_WORDS;

/// 一次名额保留的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reserved {
    /// 拿到的实例槽位（`None` = 本实例本帧不做形变）。
    pub(crate) offset: Option<u32>,
    /// 权重非零但没拿到名额 —— 进 `RenderStats::morph_instance_overflow`。
    pub(crate) overflow: bool,
}

/// 口径写死在这里：`overflow` 只数「**权重非零**但没拿到名额」的实例。
///
/// 零权重实例不占名额、也不计溢出 —— 它们本来就不产生位移，让它们占位会把后面
/// 真正要形变的实例挤掉（C-11 的 A=1 / D=0 就依赖这一条）。
pub(crate) fn reserve(used: usize, capacity: usize, has_nonzero: bool) -> Reserved {
    if !has_nonzero {
        // 零权重：不进表、不占名额、不算溢出（像素与「没绑定」逐位相同）
        return Reserved {
            offset: None,
            overflow: false,
        };
    }
    if used < capacity {
        Reserved {
            offset: Some(used as u32),
            overflow: false,
        }
    } else {
        Reserved {
            offset: None,
            overflow: true,
        }
    }
}

/// 本帧要写的 (权重 f32 个数, 序号 u32 个数)：按**实际实例数**算，不按缓冲容量。
///
/// 「只写前缀」的安全性来自调用方：本帧每个实例的 `morph_offset` 都 < 本帧实例数，
/// 所以缓冲尾部（上一帧更长时）的旧值虽然还在，但不会被任何实例引用。
pub(crate) fn upload_words(instances: usize) -> (usize, usize) {
    (
        instances * r3e_core::MORPH_SLOT_CAPACITY,
        instances * MORPH_SLOT_ATTR_WORDS,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// P4-2a：容量 2、3 个非零 → 2 个 offset、第 3 个溢出且拿到 `None`。
    #[test]
    fn third_nonzero_instance_overflows_and_gets_no_offset() {
        let mut used = 0usize;
        let first = reserve(used, 2, true);
        assert_eq!(first.offset, Some(0));
        used += 1;
        let second = reserve(used, 2, true);
        assert_eq!(second.offset, Some(1));
        used += 1;
        let third = reserve(used, 2, true);
        assert_eq!(third.offset, None);
        assert!(third.overflow, "权重非零却没名额 → 必须计数");
    }

    /// P4-2b：4096 个零权重 + 1 个非零 → 溢出 0（零权重不占名额）。
    #[test]
    fn zero_weight_instances_never_take_a_slot() {
        let mut used = 0usize;
        for _ in 0..4096 {
            let r = reserve(used, 4096, false);
            assert_eq!(r.offset, None);
            assert!(!r.overflow);
            used += usize::from(r.offset.is_some());
        }
        let last = reserve(used, 4096, true);
        assert_eq!(last.offset, Some(0), "唯一非零实例仍拿得到第 0 号名额");
        assert!(!last.overflow);
    }

    /// P4-3b：上帧 3 实例、本帧 1 实例 —— 本帧只写 1 段，旧的第 2 段不被引用。
    ///
    /// 「不被引用」的判据是偏移与写入范围的关系：本帧所有 offset 都 < 本帧实例数，
    /// 而写入量恰好是本帧实例数 × 每实例槽数。
    #[test]
    fn residual_tail_from_previous_frame_is_never_referenced() {
        let capacity = 4096;
        // 上一帧：3 个非零实例 → offset 0 / 1 / 2
        let previous: Vec<u32> = (0..3)
            .filter_map(|used| reserve(used, capacity, true).offset)
            .collect();
        assert_eq!(previous, vec![0, 1, 2]);
        // 本帧：只有 1 个非零实例（其余两个权重归零 → 不占名额）
        let current: Vec<u32> = [true, false, false]
            .iter()
            .enumerate()
            .filter_map(|(used, nonzero)| reserve(used, capacity, *nonzero).offset)
            .collect();
        assert_eq!(current, vec![0]);
        let (weight_words, slot_words) = upload_words(current.len());
        assert_eq!(
            weight_words,
            r3e_core::MORPH_SLOT_CAPACITY,
            "只写 1 个实例的权重槽"
        );
        assert_eq!(slot_words, MORPH_SLOT_ATTR_WORDS, "只写 1 个实例的序号字");
        assert_eq!(
            weight_words / r3e_core::MORPH_SLOT_CAPACITY,
            current.len(),
            "写入量 = 本帧实例数，不是上一帧的 3"
        );
        assert!(
            current
                .iter()
                .all(|offset| *offset as usize <= current.len()),
            "本帧偏移全部落在本帧前缀内，第 2 段旧值不会被任何实例引用"
        );
    }

    /// P4-3a：接线契约 —— `frame.rs` 必须只写前缀。
    ///
    /// GPU 内部写入范围不可直接观测，诚实的做法是「纯函数 + 文本契约」：写入长度
    /// 由 `upload_words` 推出，且切片是 `[..words]` 而不是整段 Vec。
    #[test]
    fn frame_writes_only_the_used_prefix() {
        let frame = include_str!("frame.rs");
        assert!(frame.contains("morph_alloc::upload_words("));
        assert!(frame.contains("&self.morph_instance_weights[..weight_words]"));
        assert!(frame.contains("&self.morph_instance_slots[..slot_words]"));
        assert!(
            !frame.contains("cast_slice(&self.morph_instance_weights)"),
            "不得整段上传（那会把上一帧的尾部也算进写入量）"
        );
    }
}
