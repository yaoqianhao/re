//! P3 集成测试：GreatSword 角色控制器扩展动作组（115 覆盖 / 事件驱动窗口 / Strafe+Turn / 连招全链 / Focus/Whirlwind/SP/Execution/Falldown）。
//!
//! 与 `greatsword_controller.rs` 共用 `greatsword_controller_support` 夹具（真实参考脚本全文 + 合成片段表）。

#[path = "greatsword_controller_support/mod.rs"]
mod greatsword_controller_support;

use greatsword_controller_support::*;
use r3e_core::KeyCode;

const SCRIPT: &str = include_str!("../../../scenes/greatsword_controller.rhai");

// ---------------- 16. P3 事件驱动取消窗（事件优先于比例） ----------------

#[test]
fn event_cancel_window_opens_before_ratio_and_early_press_ignored() {
    // 事件前（0.2 s 前）且比例窗（0.880×0.35≈0.308 s）前按攻击：不缓存，一段播完回 Idle。
    let mut f = fixture_events(SCRIPT);
    f.press(&[KeyCode::U]);
    f.release(&[KeyCode::U]);
    assert_eq!(f.state(), 15);
    assert_eq!(f.clip(), "GreatSword_Combo_Attack01");
    f.tick(9); // 总 10 帧 ≈ 0.167 s < 0.2 s
    assert!(f.lock()[2] < 0.5, "事件尚未触发时 latch 应为 0");
    f.press(&[KeyCode::U]);
    f.release(&[KeyCode::U]);
    assert!(f.lock()[2] < 0.5, "0.2 s 事件前按攻击不应开窗");
    let waited = f.tick_until_state(0, 70);
    assert!(waited > 0);
    assert_eq!(f.demo()[0], 0.0, "早按不应推进连招");

    // 0.25 s：事件（0.2 s）已置 latch，比例窗（0.308 s）未到；按攻击应命中缓存 → Attack02。
    let mut g = fixture_events(SCRIPT);
    g.press(&[KeyCode::U]);
    g.release(&[KeyCode::U]);
    g.tick(14); // 总 15 帧 = 0.25 s
    assert!(
        g.lock()[2] >= 0.5,
        "cancel 事件应先于比例窗置 latch，实际 {}",
        g.lock()[2]
    );
    g.press(&[KeyCode::U]);
    g.release(&[KeyCode::U]);
    g.tick_until_state(16, 50);
    assert_eq!(g.clip(), "GreatSword_Combo_Attack02");
    assert!(g.lock()[2] < 0.5, "进入新攻击段应清 latch");
}

// ---------------- 17. P3 锁定侧移八向 + 跑档 + Turn ----------------

#[test]
fn strafe_lock_eight_directions_run_tier_and_turn() {
    let cases: [(&[KeyCode], &str); 8] = [
        (&[KeyCode::S], "GreatSword_Strafe_Walk_F_Start"),
        (&[KeyCode::S, KeyCode::D], "GreatSword_Strafe_Walk_FR"),
        (&[KeyCode::D], "GreatSword_Strafe_Walk_R_Start"),
        (&[KeyCode::W, KeyCode::D], "GreatSword_Strafe_Walk_BR"),
        (&[KeyCode::W], "GreatSword_Strafe_Walk_B_Start"),
        (&[KeyCode::W, KeyCode::A], "GreatSword_Strafe_Walk_BL"),
        (&[KeyCode::A], "GreatSword_Strafe_Walk_L_Start"),
        (&[KeyCode::S, KeyCode::A], "GreatSword_Strafe_Walk_FL"),
    ];
    for (keys, want) in cases {
        let mut f = fixture_full(SCRIPT);
        f.press(&[KeyCode::F]);
        f.release(&[KeyCode::F]);
        assert!(f.lock()[0] >= 0.5, "F 应开启锁定模式");
        assert_close(f.facing() as f32, -90.0, 0.01, "锁定开启时朝向对齐相机 yaw");
        f.press(keys);
        assert_eq!(f.clip(), want, "锁定侧移方向 {want}");
        f.release(keys);
    }

    // 走档 B 向起停：Start 0.283 → Loop → End 0.850 → Idle；侧移速度归模板动作 strafe_walk 1.74。
    let mut f = fixture_full(SCRIPT);
    f.press(&[KeyCode::F]);
    f.release(&[KeyCode::F]);
    f.press(&[KeyCode::W]);
    assert_eq!(f.state(), 29);
    assert_eq!(f.motion_action(), "strafe_walk");
    assert_close(
        f.motion_speed() as f32,
        1.74,
        1e-2,
        "Strafe_Walk 速度归模板 1.74",
    );
    assert_close(f.speed(), 1.0, 1e-3, "Strafe_Walk 稳态速率 1.0");
    f.tick(17); // 0.3 s > 0.283
    assert_eq!(f.state(), 30);
    assert_eq!(f.clip(), "GreatSword_Strafe_Walk_B");
    assert!(f.looping());
    f.release(&[KeyCode::W]);
    f.tick(1);
    assert_eq!(f.state(), 31);
    assert_eq!(f.clip(), "GreatSword_Strafe_Walk_B_End");
    assert!(f.motion_action().is_empty(), "进入 End 应取消侧移动作");
    f.tick(52); // 0.867 s > 0.850
    assert_eq!(f.state(), 0);
    assert_eq!(f.clip(), "GreatSword_Common_Idle");

    // 跑档 F 向：Start 0.683 → Loop；速度归模板动作 strafe_run_f 5.31、稳态速率 1.0。
    f.press(&[KeyCode::S, KeyCode::ShiftLeft]);
    assert_eq!(f.state(), 32);
    assert_eq!(f.clip(), "GreatSword_Strafe_Run_F_Start");
    assert_eq!(f.motion_action(), "strafe_run_f");
    assert_close(
        f.motion_speed() as f32,
        5.31,
        1e-2,
        "Strafe_Run_F 速度归模板",
    );
    assert_close(f.speed(), 5.31 / 5.31, 1e-3, "Strafe_Run_F 速率");
    f.tick(41); // 0.7 s > 0.683
    assert_eq!(f.state(), 33);
    assert_eq!(f.clip(), "GreatSword_Strafe_Run_F");
    // 再按 F 解锁 → 回 Idle。
    f.press(&[KeyCode::S, KeyCode::ShiftLeft, KeyCode::F]);
    assert_eq!(f.state(), 0);
    assert!(f.lock()[0] < 0.5);
    f.release(&[KeyCode::S, KeyCode::ShiftLeft, KeyCode::F]);

    // Turn：锁定站立改相机 yaw 超阈值触发四向，结束时朝向贴到相机 yaw。
    let mut t = fixture_full(SCRIPT);
    t.press(&[KeyCode::F]);
    t.release(&[KeyCode::F]);
    let turns: [(f64, &str, f64); 4] = [
        (0.0, "GreatSword_Turn_R90", 0.0),
        (-90.0, "GreatSword_Turn_L90", -90.0),
        (90.0, "GreatSword_Turn_R180", 90.0),
        (-90.0, "GreatSword_Turn_L180", -90.0),
    ];
    for (yaw, want_clip, want_face) in turns {
        let _ = t
            .host
            .eval(&format!(r#"set_pos("hero_cam", {yaw:.1}, 18.0, 5.2)"#))
            .expect("改相机 yaw");
        t.tick(1);
        assert_eq!(t.state(), 35);
        assert_eq!(t.clip(), want_clip);
        t.tick(62); // 1.033 s > 1.017
        assert_eq!(t.state(), 0);
        let diff = (t.facing() - want_face).abs() % 360.0;
        assert!(
            diff < 0.01 || diff > 359.99,
            "Turn 后朝向应贴相机 yaw，实际 {}",
            t.facing()
        );
    }
}

// ---------------- 18. P3 连招全链 13 段 ----------------

#[test]
fn combo_chain_reaches_all_thirteen_clips() {
    let clips = [
        "GreatSword_Combo_Attack01",
        "GreatSword_Combo_Attack02",
        "GreatSword_Combo_Attack03",
        "GreatSword_Combo_Attack03_1",
        "GreatSword_Combo_Attack03_2",
        "GreatSword_Combo_Attack04",
        "GreatSword_Combo_Attack05",
        "GreatSword_Combo_Attack05_1",
        "GreatSword_Combo_Attack06",
        "GreatSword_Combo_Attack06_1",
        "GreatSword_Combo_Attack07",
        "GreatSword_Combo_Attack08",
        "GreatSword_Combo_Attack12",
    ];
    let mut f = fixture_full(SCRIPT);
    f.press(&[KeyCode::U]);
    f.release(&[KeyCode::U]);
    assert_eq!(f.state(), 15);
    assert_eq!(f.clip(), clips[0]);
    for (i, want) in clips.iter().enumerate().skip(1) {
        let mut guard = 0;
        while f.clip() != *want {
            if guard % 5 == 0 {
                f.press(&[KeyCode::U]);
                f.release(&[KeyCode::U]);
            } else {
                f.tick(1);
            }
            guard += 1;
            assert!(
                guard < 300,
                "连招第 {} 段未推进，当前 {} / {}",
                i + 1,
                f.state(),
                f.clip()
            );
        }
        let want_sid = if i == 1 {
            16
        } else if i == 2 {
            17
        } else {
            41
        };
        assert_eq!(f.state(), want_sid, "第 {} 段状态 id", i + 1);
    }
    f.tick(175); // 2.917 s > Attack12 2.835
    assert_eq!(f.state(), 0);
    assert_eq!(f.clip(), "GreatSword_Common_Idle");
}

// ---------------- 19. P3 扩展动作组 ----------------

#[test]
fn extended_groups_old_jump_slide_dir_runsprint_focus_whirl_sp_falldown() {
    // 旧跳跃 Jump_*（N）。
    let mut j = fixture_full(SCRIPT);
    j.press(&[KeyCode::N]);
    j.release(&[KeyCode::N]);
    assert_eq!(j.state(), 36);
    assert_eq!(j.clip(), "GreatSword_Jump_Start");
    assert_eq!(j.jump_count(), 1);
    j.tick(19); // 0.3 s 到顶（apex 相位）切 Loop
    assert_eq!(j.state(), 37);
    assert_eq!(j.clip(), "GreatSword_Jump_Loop");
    j.tick_until_state(38, 50);
    assert_eq!(j.clip(), "GreatSword_Jump_End");
    j.tick(52); // 0.867 s > 0.850
    assert_eq!(j.state(), 0);

    // 方向滑铲 Slide_F（X 无方向）/ Slide_B（背向移动）/ Slide_L / Slide_R：位移归模板动作。
    let mut s = fixture_full(SCRIPT);
    s.press(&[KeyCode::X]);
    s.release(&[KeyCode::X]);
    assert_eq!(s.state(), 39);
    assert_eq!(s.clip(), "GreatSword_Slide_F");
    assert_eq!(s.motion_action(), "slide_f");
    assert_close(s.motion_speed() as f32, 4.48, 1e-2, "Slide_F 速度归模板");
    s.tick(42); // 0.7 s > 0.683
    assert_eq!(s.state(), 0);
    let mut sb = fixture_full(SCRIPT);
    sb.press(&[KeyCode::W]);
    sb.tick(20); // 朝向转到 +X
    sb.release(&[KeyCode::W]);
    sb.press(&[KeyCode::S, KeyCode::X]);
    sb.release(&[KeyCode::S, KeyCode::X]);
    assert_eq!(sb.state(), 39);
    assert_eq!(sb.clip(), "GreatSword_Slide_B");
    assert_eq!(sb.motion_action(), "slide_b");
    assert!(
        sb.motion_velocity_xz()[0] < -3.0,
        "Slide_B 应沿移动方向（-X）以模板速度推进"
    );
    sb.tick(56); // 0.933 s > 0.917
    assert_eq!(sb.state(), 0);
    for (key, want) in [
        (KeyCode::S, "GreatSword_Slide_L"),
        (KeyCode::W, "GreatSword_Slide_R"),
    ] {
        let mut f = fixture_full(SCRIPT);
        f.set_facing(0.0); // 朝向 +Z（模板落位，替代旧 hero_face 直写）
        f.press(&[key, KeyCode::X]);
        f.release(&[key, KeyCode::X]);
        assert_eq!(f.state(), 39);
        assert_eq!(f.clip(), want);
    }

    // Run_Sprint（7）：速度归模板动作 run_sprint 8.10（不再受旧 4.5 上限压制）。
    let mut r = fixture_full(SCRIPT);
    r.press(&[KeyCode::W, KeyCode::Digit7]);
    assert_eq!(r.state(), 40);
    assert_eq!(r.clip(), "GreatSword_Run_Sprint");
    assert!(r.looping());
    assert_eq!(r.motion_action(), "run_sprint");
    assert_close(r.motion_speed() as f32, 8.10, 1e-2, "Run_Sprint 速度归模板");
    assert_close(r.speed(), 8.10 / 8.10, 1e-3, "Run_Sprint 速率");
    r.release(&[KeyCode::Digit7]);
    r.tick(1);
    assert_eq!(r.state(), 1, "松开冲刺键回走档起步");
    r.release(&[KeyCode::W]);

    // FocusEnergy：L（Loop → Enhance → Attack01）/ R（Loop → Enhance → Attack01..03）。
    let mut fl = fixture_full(SCRIPT);
    fl.press(&[KeyCode::A, KeyCode::O]);
    assert_eq!(fl.state(), 42);
    assert_eq!(fl.clip(), "GreatSword_FocusEnergy_L_Loop");
    fl.release(&[KeyCode::A]);
    fl.tick(10);
    fl.release(&[KeyCode::O]);
    fl.tick(1);
    assert_eq!(fl.state(), 43);
    assert_eq!(fl.clip(), "GreatSword_FocusEnergy_L_Enhance");
    fl.tick(61); // 1.017 s > 1.008
    assert_eq!(fl.state(), 44);
    assert_eq!(fl.clip(), "GreatSword_FocusEnergy_L_Attack01");
    fl.tick(161); // 2.683 s > 2.675
    assert_eq!(fl.state(), 0, "L 侧仅一段攻击后回 Idle");
    let mut fr = fixture_full(SCRIPT);
    fr.press(&[KeyCode::O]);
    assert_eq!(fr.state(), 42);
    assert_eq!(fr.clip(), "GreatSword_FocusEnergy_R_Loop");
    fr.release(&[KeyCode::O]);
    fr.tick(1);
    assert_eq!(fr.clip(), "GreatSword_FocusEnergy_R_Enhance");
    fr.tick(61);
    assert_eq!(fr.clip(), "GreatSword_FocusEnergy_R_Attack01");
    fr.tick(125); // 2.083 s > 2.075
    assert_eq!(fr.state(), 44);
    assert_eq!(fr.clip(), "GreatSword_FocusEnergy_R_Attack02");
    fr.tick(161); // 2.683 s > 2.675
    assert_eq!(fr.clip(), "GreatSword_FocusEnergy_R_Attack03");
    fr.tick(219); // 3.650 s > 3.642
    assert_eq!(fr.state(), 0);

    // Whirlwind：按住 1 → Start → Loop → 松开按 Loop 时长选 End / PowerEnd1 / PowerEnd2。
    for (hold, want_end, end_ticks) in [
        (10usize, "GreatSword_Whirlwind_End", 106usize),
        (50, "GreatSword_Whirlwind_PowerEnd1", 122),
        (98, "GreatSword_Whirlwind_PowerEnd2", 148),
    ] {
        let mut w = fixture_full(SCRIPT);
        w.press(&[KeyCode::Digit1]);
        assert_eq!(w.state(), 45);
        assert_eq!(w.clip(), "GreatSword_Whirlwind_Start");
        w.tick(33); // 0.55 s > 0.542
        assert_eq!(w.state(), 46);
        assert_eq!(w.clip(), "GreatSword_Whirlwind_Loop");
        w.tick(hold);
        w.release(&[KeyCode::Digit1]);
        w.tick(1);
        assert_eq!(w.state(), 47);
        assert_eq!(w.clip(), want_end);
        w.tick(end_ticks);
        assert_eq!(w.state(), 0, "{want_end} 播完应回 Idle");
    }

    // SP：2 → SP_Combo_1 → 取消窗内再按 → SP_Combo_1_1 → 再按 → SP2。
    let mut sp = fixture_full(SCRIPT);
    sp.press(&[KeyCode::Digit2]);
    sp.release(&[KeyCode::Digit2]);
    assert_eq!(sp.state(), 48);
    assert_eq!(sp.clip(), "GreatSword_SP_Combo_1");
    sp.tick(20); // 0.333 s > 0.947×0.35
    sp.press(&[KeyCode::Digit2]);
    sp.release(&[KeyCode::Digit2]);
    sp.tick_until_state(49, 50);
    assert_eq!(sp.clip(), "GreatSword_SP_Combo_1_1");
    sp.tick(63); // 1.05 s > 2.975×0.35
    sp.press(&[KeyCode::Digit2]);
    sp.release(&[KeyCode::Digit2]);
    sp.tick_until_state(50, 140);
    assert_eq!(sp.clip(), "GreatSword_SP2");
    sp.tick(192); // 3.2 s > 3.175
    assert_eq!(sp.state(), 0);

    // Execution 八段（3 轮换；Execution2 / Executed2 结束后叠加 180°）。
    let exec: [(&str, f64); 8] = [
        ("Attack_Ambush", 2.925),
        ("Attack_Ambushed", 2.925),
        ("Attack_Execution1", 4.175),
        ("Attack_Execution2", 4.258),
        ("Attack_Execution3", 3.758),
        ("Attack_Executed1", 4.175),
        ("Attack_Executed2", 4.258),
        ("Attack_Executed3", 3.758),
    ];
    let mut ex = fixture_full(SCRIPT);
    for (i, (name, dur)) in exec.iter().enumerate() {
        ex.press(&[KeyCode::Digit3]);
        ex.release(&[KeyCode::Digit3]);
        assert_eq!(ex.state(), 52, "{name}");
        assert_eq!(ex.clip(), format!("GreatSword_{name}"));
        ex.tick((*dur * 60.0).ceil() as usize + 2);
        assert_eq!(ex.state(), 0, "{name} 播完回 Idle");
        if i == 3 {
            assert_close(
                ex.facing().abs() as f32,
                180.0,
                0.01,
                "Execution2 后翻 180°",
            );
        }
        if i == 6 {
            let norm = ((ex.facing() % 360.0) + 360.0) % 360.0;
            assert!(
                norm < 0.01 || norm > 359.99,
                "Executed2 再翻 180° 回 0，实际 {}",
                ex.facing()
            );
        }
    }

    // Falldown：5 按住 Start → Loop → 松开 End；S 同行 = B 套。
    let mut fd = fixture_full(SCRIPT);
    fd.press(&[KeyCode::Digit5]);
    assert_eq!(fd.state(), 51);
    assert_eq!(fd.clip(), "GreatSword_Falldown_F_Start");
    fd.tick(56); // 0.933 s > 0.917
    assert_eq!(fd.clip(), "GreatSword_Falldown_F_Loop");
    fd.release(&[KeyCode::Digit5]);
    fd.tick(1);
    assert_eq!(fd.clip(), "GreatSword_Falldown_F_End");
    fd.tick(88); // 1.467 s > 1.450
    assert_eq!(fd.state(), 0);
    let mut fb = fixture_full(SCRIPT);
    fb.press(&[KeyCode::Digit5, KeyCode::S]);
    assert_eq!(fb.state(), 51);
    assert_eq!(fb.clip(), "GreatSword_Falldown_B_Start");
    fb.tick(46); // 0.767 s > 0.750
    assert_eq!(fb.clip(), "GreatSword_Falldown_B_Loop");
    fb.release(&[KeyCode::Digit5, KeyCode::S]);
    fb.tick(1);
    assert_eq!(fb.clip(), "GreatSword_Falldown_B_End");
    fb.tick(92); // 1.533 s > 1.517
    assert_eq!(fb.state(), 0);
}

// ---------------- 20. P3 受击四向 / 重受击 / 死亡四段 ----------------

#[test]
fn hit_directions_large_hit_and_die_cycle() {
    let mut f = fixture_full(SCRIPT);
    let z0 = f.root_pos()[2];
    f.press(&[KeyCode::Digit4]);
    f.release(&[KeyCode::Digit4]);
    assert_eq!(f.state(), 23);
    assert_eq!(f.clip(), "GreatSword_Hit_F");
    // 受击击退：正面受击向背后（-Z）推 0.6 m（外力经 motion_push_external 交模板裁剪）。
    assert!(
        z0 - f.root_pos()[2] > 0.5,
        "Hit_F 应被向 -Z 击退 0.6 m，实际 {}",
        z0 - f.root_pos()[2]
    );
    f.tick(72); // 1.2 s > 1.183
    assert_eq!(f.state(), 0);

    // 朝向 +X 时按相对方向取 Hit_B / Hit_L / Hit_R（模板落位改朝向）。
    f.set_facing(90.0);
    for (keys, want) in [
        (&[KeyCode::S, KeyCode::Digit4][..], "GreatSword_Hit_B"),
        (&[KeyCode::D, KeyCode::Digit4][..], "GreatSword_Hit_L"),
        (&[KeyCode::A, KeyCode::Digit4][..], "GreatSword_Hit_R"),
    ] {
        f.press(keys);
        f.release(keys);
        assert_eq!(f.state(), 23);
        assert_eq!(f.clip(), want);
        f.tick(72);
        assert_eq!(f.state(), 0);
    }

    let x1 = f.root_pos()[0];
    f.press(&[KeyCode::H]);
    f.release(&[KeyCode::H]);
    assert_eq!(f.state(), 24);
    assert_eq!(f.clip(), "GreatSword_Large_Hit");
    // 重受击击退 1.2 m（朝向 +X 时向 -X 推）。
    assert!(
        x1 - f.root_pos()[0] > 1.0,
        "Large_Hit 应被向 -X 击退 1.2 m，实际 {}",
        x1 - f.root_pos()[0]
    );
    f.tick(139); // 2.317 s > 2.283
    assert_eq!(f.state(), 0);

    // Die_1..4 轮换；死亡锁定，0 复位后可再次触发。
    for i in 0..4 {
        f.press(&[KeyCode::Digit6]);
        f.release(&[KeyCode::Digit6]);
        assert_eq!(f.state(), 25);
        assert_eq!(f.clip(), format!("GreatSword_Die_{}", i + 1));
        f.press(&[KeyCode::Digit0]);
        f.release(&[KeyCode::Digit0]);
        assert_eq!(f.state(), 0);
    }
}

// ---------------- 21. P3 全量 115 调试浏览 ----------------

#[test]
fn full_115_debug_browse_lists_canonical_only() {
    let mut f = fixture_full(SCRIPT);
    f.press(&[KeyCode::Tab]);
    f.release(&[KeyCode::Tab]);
    assert_eq!(f.state(), 28);
    assert_eq!(f.clip(), "GreatSword_Attack_Ambush");
    let mut seen = std::collections::BTreeSet::new();
    seen.insert(f.clip());
    for _ in 1..115 {
        f.press(&[KeyCode::Tab]);
        f.release(&[KeyCode::Tab]);
        assert!(seen.insert(f.clip()), "调试浏览出现重复片段 {}", f.clip());
    }
    assert_eq!(seen.len(), 115, "调试浏览应覆盖 115 规范动作");
    assert!(seen.contains("GreatSword_Attack_Executed3"));
    assert!(seen.contains("GreatSword_Whirlwind_PowerEnd2"));
    assert!(seen.contains("GreatSword_Strafe_Walk_F_Start"));
    assert!(seen.contains("GreatSword_Turn_L180"));
    f.press(&[KeyCode::Tab]);
    f.release(&[KeyCode::Tab]);
    assert_eq!(f.clip(), "GreatSword_Attack_Ambush", "115 条后回绕到首条");

    // ` (2)` 副本不进浏览清单。
    let mut d = fixture_with_clips(
        SCRIPT,
        PREFIX,
        &["Combo_Attack01", "Combo_Attack01 (2)"],
        &[],
    );
    d.press(&[KeyCode::Tab]);
    d.release(&[KeyCode::Tab]);
    assert_eq!(d.state(), 28);
    assert_eq!(d.clip(), "GreatSword_Combo_Attack01");
    d.press(&[KeyCode::Tab]);
    d.release(&[KeyCode::Tab]);
    assert_eq!(
        d.clip(),
        "GreatSword_Combo_Attack01",
        "` (2)` 副本应被浏览过滤"
    );
}

// ---------------- 22. P3 模板配置 / 唯一朝向权威 / yaw-only 写回 / 双写回模式 ----------------

#[test]
fn template_config_orientation_authority_and_writeback_modes() {
    use r3e_action_motion::{MotionSpec, RuleSelector};
    // 模板数据（C3/C11/C13/C19）：几何/档位/属性 1/1；属性模型启用并把动画速率接入
    // 力量/质量指数（属性 1/1 时系数恒 1.0，行为不变）；接触旋转默认关/默认频道 default。
    let spec = MotionSpec::from_json_str(GREATSWORD_JSON).expect("greatsword_hero 模板合法");
    assert_eq!(spec.id, "greatsword_hero");
    assert_eq!(spec.tiers.walk, 2.18);
    assert_eq!(spec.tiers.run, 4.95);
    assert_eq!(spec.tiers.sprint, 10.76);
    assert_eq!(spec.move_speed_cap, 10.76);
    assert_eq!(spec.jump.height, 0.9);
    assert!(
        (spec.attributes.mass - 1.0).abs() < 1e-6 && (spec.attributes.strength - 1.0).abs() < 1e-6,
        "C11：属性默认 1/1，实际 mass={} strength={}",
        spec.attributes.mass,
        spec.attributes.strength
    );
    assert!(
        spec.attribute_model.enabled,
        "greatsword_hero 启用运动属性模型（属性 1/1 时系数恒 1.0）"
    );
    assert!(
        spec.attribute_model.anim_rate_enabled,
        "greatsword_hero 启用动画速率属性模型（独立开关）"
    );
    assert_eq!(spec.attribute_model.anim_rate_from_strength, 0.5);
    assert_eq!(spec.attribute_model.anim_rate_from_mass, 0.5);
    assert!(!spec.rotation.enabled, "C8：接触旋转默认关");
    assert_eq!(spec.base_channels, vec!["default".to_string()]);
    assert_eq!(
        spec.actions.len(),
        52,
        "动作目录 = 4 闪避 + 4 方向滑铲 + 1 滑铲位移 + 13 连招 + 9 侧移 + 1 冲刺 + 5 旋风 + 4 蓄力 + 3 SP + 8 处决"
    );
    assert!(spec.actions.contains_key("dodge_f"));
    assert!(spec.actions.contains_key("combo_13"));
    assert!(spec.actions.contains_key("slide_move"));
    // 攻击动作撞到目标/墙体时不应被打断（否则 hitbox 激活窗口会消失，贴脸攻击漏判）。
    for id in ["combo_01", "combo_13", "whirl_loop", "sp_2", "exec_08"] {
        assert!(
            spec.character_rules.iter().any(|r| {
                r.apply_to == RuleSelector::ActionId(id.to_string())
                    && r.keep_action_progress_on_block == Some(true)
            }),
            "攻击动作 {id} 应配置 keep_action_progress_on_block=true"
        );
    }

    // 脚本静态不变量（C4/C6/C13）：不再调用 legacy character_* / 旧转向 / 旧速度数学。
    for banned in [
        "character_create(",
        "character_config(",
        "character_step(",
        "character_state(",
        "character_teleport(",
        "character_stats(",
        "face_move",
        "face_toward",
        "speed_pair",
        "loco_target",
    ] {
        assert!(
            !SCRIPT.contains(banned),
            "脚本不应再包含 `{banned}`（统一入口 / 模板朝向权威 / 删旧速度数学）"
        );
    }
    assert!(SCRIPT.contains("motion_create(") && SCRIPT.contains("motion_step("));

    // 模板为唯一朝向权威：走 +X 时朝向由模板 turn_rate（720°/s）推到 90°，且视觉根只写 yaw（C7）。
    let mut f = fixture(SCRIPT);
    f.press(&[KeyCode::W]);
    f.tick(19); // 18 帧 → 0→90°（0.25 s），之后保持；速度已到 2.18
    let facing_deg = f.facing();
    assert!(
        (facing_deg - 90.0).abs() < 0.5,
        "模板转向应把朝向推到 +X（90°），实际 {facing_deg}"
    );
    let q = f
        .doc
        .borrow()
        .find(&f.root)
        .expect("根节点")
        .transform
        .rotation;
    let half = (facing_deg as f32) * std::f32::consts::PI / 360.0;
    assert!(
        q.x.abs() < 1e-6 && q.z.abs() < 1e-6,
        "yaw-only 写回：pitch/roll 恒 0（x={} z={}）",
        q.x,
        q.z
    );
    assert!(
        (q.y - half.sin()).abs() < 1e-4 && (q.w - half.cos()).abs() < 1e-4,
        "根旋转应与 MotionOutput.facing_deg 一致（y={} w={}）",
        q.y,
        q.w
    );

    // Host 写回模式：装配层把模板脚底写回视觉根，脚本跳过写根；与 Script 模式行为一致。
    let mut h = fixture_host_writeback(SCRIPT);
    let x0 = h.root_pos()[0];
    h.press(&[KeyCode::W]);
    h.tick(20);
    assert!(
        h.root_pos()[0] - x0 > 0.4,
        "host 模式应由装配层把模板脚底写回视觉根（移动 {}）",
        h.root_pos()[0] - x0
    );
    assert_eq!(h.motion_state_mode(), "host");
    // 手工把根挪开后，下一帧装配层写回会把它拉回模板脚底（证明写者在宿主而非脚本）。
    let _ = h
        .host
        .eval(r#"set_pos("WeaponMaster_GreatSword", 9.0, 0.0, 9.0)"#)
        .expect("挪开根节点");
    h.tick(1);
    let feet = h.motion_feet();
    assert!(
        (h.root_pos()[0] as f64 - feet[0]).abs() < 1e-3
            && (h.root_pos()[2] as f64 - feet[2]).abs() < 1e-3,
        "host 写回以模板脚底为准：root={:?} feet={:?}",
        h.root_pos(),
        feet
    );
}

// ---------------- 23. SwordQi 远程剑气斩（控制器状态 53：Z / 外部请求 → Whirlwind_Start → 0.42s 回 Idle） ----------------

#[test]
fn sword_qi_state_plays_whirlwind_start_then_returns_to_idle() {
    // 按 Z：keymap(sword_qi) → 状态 53，片段 GreatSword_Whirlwind_Start；0.42s 收招回 Idle。
    let mut f = fixture_full(SCRIPT);
    f.press(&[KeyCode::Z]);
    assert_eq!(f.state(), 53, "Z 应进入 SwordQi 状态");
    assert_eq!(f.clip(), "GreatSword_Whirlwind_Start");
    f.release(&[KeyCode::Z]);
    f.tick(10); // ≈0.167 s：仍处于状态 53（0.16 s 之后才由场景脚本释放剑气波）
    assert_eq!(f.state(), 53);
    f.tick(20); // 累计 ≈0.500 s > 0.42 s 收招时长
    assert_eq!(f.state(), 0, "SwordQi 收招后应回 Idle");
    assert_eq!(f.clip(), "GreatSword_Common_Idle");

    // 外部请求通道：隐藏节点 hero_skill.x > 0.5 等价按 Z，消费后清零（供 auto 演示，不连发）。
    let mut g = fixture_full(SCRIPT);
    let _ = g
        .host
        .eval(r#"create_node_json("{\"name\":\"hero_skill\",\"position\":[0.0,0.0,0.0],\"visible\":false}")"#)
        .expect("创建 hero_skill 节点");
    let _ = g
        .host
        .eval(r#"set_pos("hero_skill", 1.0, 0.0, 0.0)"#)
        .expect("写外部请求");
    g.tick(1);
    assert_eq!(g.state(), 53, "hero_skill.x 外部请求应触发 SwordQi");
    let left = g
        .doc
        .borrow()
        .find("hero_skill")
        .expect("hero_skill 节点存在")
        .transform
        .position
        .x;
    assert!(left.abs() < 1e-6, "外部请求应被消费清零，实际 {left}");
}

#[test]
fn attack_external_request_enters_combo_01_and_consumes() {
    // 外部请求通道：隐藏节点 hero_attack.x > 0.5 等价按攻击键，进入连招第 1 段并消费清零。
    let mut g = fixture_full(SCRIPT);
    let _ = g
        .host
        .eval(r#"create_node_json("{\"name\":\"hero_attack\",\"position\":[0.0,0.0,0.0],\"visible\":false}")"#)
        .expect("创建 hero_attack 节点");
    let _ = g
        .host
        .eval(r#"set_pos("hero_attack", 1.0, 0.0, 0.0)"#)
        .expect("写外部请求");
    g.tick(1);
    assert_eq!(g.state(), 15, "hero_attack.x 外部请求应进入连招第 1 段状态");
    assert_eq!(g.clip(), "GreatSword_Combo_Attack01");
    let left = g
        .doc
        .borrow()
        .find("hero_attack")
        .expect("hero_attack 节点存在")
        .transform
        .position
        .x;
    assert!(left.abs() < 1e-6, "外部请求应被消费清零，实际 {left}");
}
