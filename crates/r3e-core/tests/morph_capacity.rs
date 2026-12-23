//! B4：容量口径的 tripwire（只写**字面量**，不跟随常量）。
//!
//! 为什么不用 `MORPH_SLOT_CAPACITY` 写断言：那会让「判据与实现一起错」。这里把
//! `size_of::<MorphInstance>()` 与槽容量都钉成数字，容量一改它们先红，逼着同批
//! 更新 §15.8-B 的容量表与 `state_hash` 口径说明。

use r3e_core::morph::{MorphInstance, ShapeSlots};
use r3e_core::{MAX_MORPH_TARGETS, MORPH_SLOT_CAPACITY, MORPH_WEIGHT_GROUPS};

/// 槽数必须是「单一可配置常量」推出来的，不是各处手抄的 64。
#[test]
fn slot_capacity_is_derived_from_one_constant() {
    assert_eq!(MORPH_WEIGHT_GROUPS, 16, "每实例权重组数（字面量）");
    assert_eq!(MAX_MORPH_TARGETS, 64, "形状上限 = 组数 × 4（字面量）");
    assert_eq!(MORPH_SLOT_CAPACITY, 64, "槽容量 = 形状上限（字面量）");
}

/// 记录尺寸的 tripwire：容量变了它先红。
#[test]
fn morph_instance_size_is_frozen_by_literal() {
    assert_eq!(
        std::mem::size_of::<MorphInstance>(),
        408,
        "B4 容量/布局变更必须显式更新这个字面量与 §15.8-B 的容量表"
    );
    assert_eq!(ShapeSlots::empty().len(), 0);
}

/// B4 的核心判据：**第 33+ 槽可以经掩码门面开关**（旧 `u32` 门面在这里会说谎）。
///
/// 三条一起钉：写入位 → 槽列表 → 折回位图逐位相等；再验证默认「全启用」覆盖 64 槽。
#[test]
fn mask_facade_addresses_slots_beyond_32() {
    let mut instance = MorphInstance::new(0, MORPH_SLOT_CAPACITY);
    assert_eq!(
        instance.shape_mask(),
        u64::MAX,
        "默认全启用 = 64 位全亮（不是 32 位）"
    );
    let high = (1u64 << 33) | (1u64 << 40) | (1u64 << 63);
    assert_eq!(instance.set_shape_mask(high), Ok(high));
    assert_eq!(instance.active_shapes(), &[33, 40, 63]);
    assert_eq!(instance.shape_mask(), high, "折回位图不丢第 33+ 槽");

    // 单形状入口同样能开关高位，且 `to_mask` 不再静默丢位
    let mut slots = ShapeSlots::all(64);
    assert!(slots.remove(45));
    assert_eq!(slots.to_mask() & (1u64 << 45), 0);
    assert!(slots.insert(45));
    assert_eq!(slots.to_mask() & (1u64 << 45), 1u64 << 45);
}
