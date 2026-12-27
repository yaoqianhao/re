//! M2 F15：`IK_FOOT_ERROR_LIMIT` 必须是活阈值（有判定消费点与峰值统计）。
//!
//! 构造一个够不着的脚部目标：解算被夹紧、残差远大于 2 cm 阈值，`IkStats` 必须
//! 同时留下峰值 `max_error` 与超限次数 `foot_error_over_limit`。

#[path = "anim_ik_rig/mod.rs"]
mod rig;

use r3e_core::anim_ik::IK_FOOT_ERROR_LIMIT;
use rig::*;

#[test]
fn ik_foot_error_limit_is_a_live_judgment() {
    // 根节点抬到 3m：脚踝目标仍在地面 0m，腿长 0.9m 够不着 → 夹紧 + 大残差。
    let mut rig = Rig::new(
        3.0,
        vec![flat("ground", 0.0)],
        Some(both_legs()),
        vec![],
        None,
    );
    rig.scene.update_world_transforms();
    for _ in 0..2 {
        rig.step();
    }
    let s = rig.ik().stats();
    assert!(s.solved > 0, "够不着的目标也应产出夹紧解，而不是直接拒绝");
    assert!(s.clamped > 0, "超出腿长必须计 clamped");
    assert!(
        s.max_error > IK_FOOT_ERROR_LIMIT,
        "残差峰值应超过阈值 {IK_FOOT_ERROR_LIMIT}，实际 {}",
        s.max_error
    );
    assert!(
        s.foot_error_over_limit > 0,
        "超过阈值必须累计 foot_error_over_limit，而不是死常量"
    );

    // 复位后峰值与超限次数一并清零。
    rig.scene
        .anim_instance_mut("stand")
        .expect("实例在")
        .ik
        .reset_counters();
    let s = rig.ik().stats();
    assert_eq!(s.max_error, 0.0);
    assert_eq!(s.foot_error_over_limit, 0);
}
