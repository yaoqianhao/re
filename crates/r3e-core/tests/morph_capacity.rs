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
    assert_eq!(MORPH_WEIGHT_GROUPS, 8, "每实例权重组数（字面量）");
    assert_eq!(MAX_MORPH_TARGETS, 32, "形状上限 = 组数 × 4（字面量）");
    assert_eq!(MORPH_SLOT_CAPACITY, 32, "槽容量 = 形状上限（字面量）");
}

/// 记录尺寸的 tripwire：容量变了它先红。
#[test]
fn morph_instance_size_is_frozen_by_literal() {
    assert_eq!(
        std::mem::size_of::<MorphInstance>(),
        216,
        "B4 容量/布局变更必须显式更新这个字面量与 §15.8-B 的容量表"
    );
    assert_eq!(ShapeSlots::empty().len(), 0);
}
