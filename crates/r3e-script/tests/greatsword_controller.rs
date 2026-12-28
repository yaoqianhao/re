//! P3 集成测试：GreatSword 角色控制器（`scenes/greatsword_controller.rhai`，已迁 `motion_*`）。
//!
//! 真实脚本全文加载（`include_str!`），场景用最小夹具：隐藏数据节点 + 视觉根节点
//! `WeaponMaster_GreatSword` + 合成 AIR 片段表（原始名 `GreatSword_<canonical>`）。
//! 运动由真 `MotionHost` + `assets/motion/greatsword_hero.json` + 平地端口驱动：
//! 速度/加速度/转向/跳跃/招式位移都来自模板，脚本只下发 wish 方向、tier/动作 id 与
//! `clip_base_speed`，并以 `anim_rate_hint` 动态调速（C5）。
//!
//! 覆盖（方案 §8.1 P2 + P3 模板迁移）：
//! 1. Idle 起手 + IK 默认关；2. 走起停三段（模板 tier + accel）；3. 跑起停 + 动态速率；
//! 4. 冲刺达模板上限 10.76 + 动态速率爬升；5. 跳跃相位切 Loop + 落地 End + IK 关；
//! 6. 闪避动作驱动位移窗；7. 滑铲三段（clip_base_speed 动态速率）；8. 三连击缓存推进；
//! 9. 防御 Loop / 受击 / 破防；10. 拔收剑 + 受击 + 死亡锁定 + 复活（teleport）；
//! 11. 第二前缀换包 + 调试浏览全片段；12. 改模板 tier 速度 → 行为随之变化；
//! 13. 改模板跳跃高度 → 切 Loop 相位变化；14. 改 keymap 令牌即换键 + 冲突告警；
//! 15. IK 默认关 + 9 键开关；16. auto_pilot 内置演示。

mod greatsword_controller_support;

use greatsword_controller_support::*;
use r3e_core::KeyCode;

const SCRIPT: &str = include_str!("../../../scenes/greatsword_controller.rhai");
// ---------------- 1. Idle + IK 默认关 ----------------

#[test]
fn idle_starts_on_common_idle_with_ik_off_by_default() {
    let mut f = fixture(SCRIPT);
    assert_eq!(f.state(), 0, "on_start 后应在 Idle");
    assert_eq!(f.clip(), "GreatSword_Common_Idle");
    assert!(f.looping());
    assert_eq!(f.ik_chains(), 0, "默认关 IK：Idle 不应声明腿链");
    assert!(!f.ik_enabled(), "默认 IK 总开关应为关");
    assert!(f.face_conflicts() < 0.5, "默认 keymap 不应有冲突告警");
    f.tick(10);
    assert_eq!(f.state(), 0);
    assert_eq!(f.clip(), "GreatSword_Common_Idle");
    assert_eq!(f.jump_count(), 0, "空闲态不应下发 jump");
    assert!(f.motion_action().is_empty(), "空闲态不应有动作");
}

// ---------------- 2. 走起停三段 ----------------

#[test]
fn walk_start_loop_end_with_template_tier_and_accel() {
    let mut f = fixture(SCRIPT);
    let x0 = f.root_pos()[0];
    f.press(&[KeyCode::W]);
    assert_eq!(f.state(), 1);
    assert_eq!(f.clip(), "GreatSword_Common_Walk_Start");
    assert_close(f.last_wish_mag() as f32, 1.0, 1e-4, "wish 只给方向（满幅）");
    assert_eq!(f.last_tier(), "walk", "走档由模板 tier 决定速度");
    assert_eq!(f.last_clip_base(), Some(1.42), "Walk_Start 片段基准速度");
    // 起步加速（模板 accel=20）：首帧速度不足 2.18，动态速率随速度爬升。
    assert!(f.motion_speed() < 0.5, "首帧应由 accel 从 0 起速");
    assert_close(
        f.speed(),
        (20.0 * DT) as f32 / 1.42,
        2e-3,
        "起步首帧动画速率 = accel*dt / Walk_Start 基准 1.42",
    );
    f.tick(52); // ≈0.883 s > Walk_Start 0.817
    assert_eq!(f.state(), 2);
    assert_eq!(f.clip(), "GreatSword_Common_Walk_Loop");
    assert!(f.looping());
    assert_close(f.motion_speed() as f32, 2.18, 1e-2, "Walk 达模板 tier 2.18");
    assert_close(
        f.speed(),
        2.18 / 2.18,
        1e-3,
        "Walk_Loop 动态速率 = speed/clip_base",
    );
    let x1 = f.root_pos()[0];
    assert!(
        x1 - x0 > 1.7 && x1 - x0 < 1.9,
        "走 53 帧（含 accel 起速）约 1.81 m（相机 yaw=-90 时 W 沿 +X），实际 {}",
        x1 - x0
    );
    f.release(&[KeyCode::W]);
    f.tick(1);
    assert_eq!(f.state(), 3);
    assert_eq!(f.clip(), "GreatSword_Common_Walk_End");
    f.tick(44); // ≈0.733 s > Walk_End 0.683
    assert_eq!(f.state(), 0);
    assert_eq!(f.clip(), "GreatSword_Common_Idle");
    assert_eq!(f.ik_chains(), 0, "默认关 IK：走路全程不声明腿链（原动画）");
    assert!(!f.ik_enabled());
}

// ---------------- 3. 跑起停 + 速率匹配 ----------------

#[test]
fn run_start_loop_end_with_dynamic_anim_rate() {
    let mut f = fixture(SCRIPT);
    f.press(&[KeyCode::W, KeyCode::ShiftLeft]);
    assert_eq!(f.state(), 4);
    assert_eq!(f.clip(), "GreatSword_Common_Run_Start");
    assert_eq!(f.last_tier(), "run");
    // 事件驱动：Run_Start 结束以 AIR `end` 事件为准；动态动画速率起步较慢，
    // 因此切 Loop 的墙钟时间略晚于标称片段时长（约 0.6 s；模板 accel=20：0.2475 s 达 4.95）。
    f.tick_until_state(5, 60);
    assert_eq!(f.state(), 5);
    assert_eq!(f.clip(), "GreatSword_Common_Run_Loop");
    assert_close(f.motion_speed() as f32, 4.95, 1e-2, "Run 达模板 tier 4.95");
    assert_close(f.speed(), 1.0, 1e-3, "Run_Loop 动态速率 = 4.95/4.95");
    assert_close(f.last_wish_mag() as f32, 1.0, 1e-4, "Run wish 只给方向");
    f.release(&[KeyCode::W, KeyCode::ShiftLeft]);
    f.tick(1);
    assert_eq!(f.state(), 6);
    assert_eq!(f.clip(), "GreatSword_Common_Run_End");
    // 真实减速（模板 decel=30）：松开后速度在 ~0.165 s 内归零，不再瞬停。
    assert!(f.motion_speed() > 1.0, "松开首帧应仍有残留速度（真实减速）");
    f.tick(84); // 1.4 s > Run_End 1.383
    assert_eq!(f.state(), 0);
    assert_eq!(f.clip(), "GreatSword_Common_Idle");
}

// ---------------- 4. 冲刺速率封顶 ----------------

#[test]
fn sprint_reaches_template_cap_with_ramping_anim_rate() {
    let mut f = fixture(SCRIPT);
    f.press(&[KeyCode::W, KeyCode::V]);
    assert_eq!(f.state(), 7);
    assert_eq!(f.clip(), "GreatSword_Common_Sprint");
    assert!(f.looping());
    assert_eq!(f.last_tier(), "sprint");
    assert_close(f.last_wish_mag() as f32, 1.0, 1e-4, "Sprint wish 只给方向");
    // 起步加速（accel=20）：首帧速度 0.333 m/s，动态速率按 hint = speed/10.76 从低处爬升。
    assert_close(
        f.anim_rate_hint() as f32,
        (20.0 * DT) as f32 / 10.76,
        2e-3,
        "起步首帧 anim_rate_hint = accel*dt / clip_base",
    );
    assert_close(
        f.speed(),
        (20.0 * DT) as f32 / 10.76,
        2e-3,
        "Sprint 起步动画速率随 hint 爬升",
    );
    f.tick(34); // 共 35 帧 ≈0.583 s > 10.76/20=0.538 s 加速到位
    assert_close(
        f.motion_speed() as f32,
        10.76,
        1e-2,
        "Sprint 达模板上限 10.76",
    );
    assert_close(f.speed(), 10.76 / 10.76, 1e-3, "Sprint 稳态速率 1.0");
    let x_before = f.root_pos()[0];
    f.tick(30); // 0.5 s 满速
    let moved = f.root_pos()[0] - x_before;
    assert_close(moved, 10.76 * 0.5, 0.1, "Sprint 位移按模板上限 10.76 m/s");
}

// ---------------- 5. 跳跃：5 参重载 + 空中 Loop + 落地 End + IK 关 ----------------

#[test]
fn jump_uses_motion_jump_and_grounded_landing() {
    let mut f = fixture(SCRIPT);
    f.press(&[KeyCode::J]);
    assert_eq!(f.state(), 8);
    assert_eq!(f.clip(), "GreatSword_Common_Jump_Start");
    assert_eq!(f.jump_count(), 1, "起跳帧应走 5 参重载且 jump=true");
    assert_eq!(f.ik_chains(), 0, "跳跃期 IK 应关闭");
    assert!(f.root_pos()[1] > 0.0, "起跳后应离地");

    // 滞空 0.6 s，t=0.3 s 切 Loop；默认 loop_at = 0.3。
    f.tick(17); // 累计 18 帧 = 0.3 s → 边界前
    assert_eq!(f.state(), 8, "0.3 s 前仍是 Jump_Start");
    f.tick(2); // 0.333 s
    assert_eq!(f.state(), 9);
    assert_eq!(f.clip(), "GreatSword_Common_Jump_Loop");
    assert!(f.looping());

    // 落地：grounded 变 true 的下一帧立即切 End。
    let waited = f.tick_until_state(10, 30);
    assert!(waited > 0);
    assert_eq!(f.clip(), "GreatSword_Common_Jump_End");
    assert!(!f.looping());
    assert_eq!(f.ik_chains(), 0, "Jump_End 仍未恢复 IK");
    f.tick(30); // 0.5 s > Jump_End 0.483
    assert_eq!(f.state(), 0);
    assert_eq!(f.clip(), "GreatSword_Common_Idle");
    assert_eq!(f.ik_chains(), 0, "回 Idle 仍保持默认关 IK");
    assert_eq!(f.jump_count(), 1, "整个跳跃只应有一次 5 参起跳");
}

// ---------------- 6. 闪避：方向 + 位移窗 ----------------

#[test]
fn dodge_picks_direction_and_limits_move_window() {
    // 无方向 → Dodge_B（后撤）：位移由模板动作 dodge_b 驱动（4.15 m/s）。
    let mut f = fixture(SCRIPT);
    f.press(&[KeyCode::K]);
    assert_eq!(f.state(), 11);
    assert_eq!(f.clip(), "GreatSword_Dodge_B");
    assert_eq!(f.motion_action(), "dodge_b");
    assert_eq!(f.action_requests(), vec!["dodge_b".to_string()]);
    assert_close(f.motion_speed() as f32, 4.15, 1e-2, "Dodge_B 动作速度");
    assert_close(
        f.last_wish_mag() as f32,
        0.0,
        1e-6,
        "闪避位移归模板动作，不再给 wish",
    );
    f.tick(23); // 0.383 s > dodge_move 0.35，位移窗结束（取消动作即清零速度）
    assert_close(
        f.motion_speed() as f32,
        0.0,
        1e-4,
        "位移窗后动作取消、速度归零",
    );
    assert!(f.motion_action().is_empty(), "位移窗后应取消模板动作");
    f.tick(60); // 总 1.4 s > Dodge 1.35
    assert_eq!(f.state(), 0);
    assert_eq!(f.clip(), "GreatSword_Common_Idle");

    // 先走一小段把朝向转到 +X，再前闪 → Dodge_F（模板动作 dodge_f）。
    let mut g = fixture(SCRIPT);
    g.press(&[KeyCode::W]);
    g.tick(14); // 朝向转向 +X（模板 turn_rate 720°/s）
    g.press(&[KeyCode::W, KeyCode::K]);
    assert_eq!(g.state(), 11);
    assert_eq!(g.clip(), "GreatSword_Dodge_F");
    assert_close(g.motion_speed() as f32, 4.07, 1e-2, "Dodge_F 动作速度");
}

// ---------------- 7. 滑铲三段 ----------------

#[test]
fn slide_start_loop_end_on_release() {
    let mut f = fixture(SCRIPT);
    f.press(&[KeyCode::W, KeyCode::ShiftLeft]);
    f.tick_until_state(5, 60); // 进入 Run_Loop（事件驱动，受起步动态速率影响）
    assert_eq!(f.state(), 5);
    f.press(&[KeyCode::W, KeyCode::ShiftLeft, KeyCode::C]);
    assert_eq!(f.state(), 12);
    assert_eq!(f.clip(), "GreatSword_Slide_Start");
    assert_eq!(f.motion_action(), "slide_move");
    assert_eq!(f.last_clip_base(), Some(6.44), "Slide_Start 片段基准速度");
    assert_close(f.motion_speed() as f32, 4.5, 1e-2, "滑铲速度归模板动作 4.5");
    assert_close(
        f.speed(),
        4.5 / 6.44,
        1e-3,
        "Slide_Start 动态速率 = 4.5/6.44",
    );
    assert_close(
        f.last_wish_mag() as f32,
        0.0,
        1e-6,
        "滑铲位移归模板动作，不再给 wish",
    );
    // 事件驱动：Slide_Start 动态速率 4.5/6.44，AIR end 事件约在 0.65 s 墙钟时触发进 Loop。
    f.tick_until_state(13, 40);
    assert_eq!(f.state(), 13);
    assert_eq!(f.clip(), "GreatSword_Slide_Loop");
    assert_eq!(f.last_clip_base(), Some(7.40), "Slide_Loop 片段基准速度");
    assert_close(
        f.speed(),
        4.5 / 7.40,
        1e-3,
        "Slide_Loop 动态速率 = 4.5/7.40",
    );
    f.release(&[KeyCode::W, KeyCode::ShiftLeft, KeyCode::C]);
    f.tick(1);
    assert_eq!(f.state(), 14);
    assert_eq!(f.clip(), "GreatSword_Slide_End");
    f.tick(40); // > Slide_End 0.65
    assert_eq!(f.state(), 0);
    assert_eq!(f.clip(), "GreatSword_Common_Idle");
}

// ---------------- 8. 三连击缓存推进 ----------------

#[test]
fn attack_combo_advances_only_when_queued() {
    let mut f = fixture(SCRIPT);
    f.press(&[KeyCode::U]);
    f.release(&[KeyCode::U]);
    assert_eq!(f.state(), 15);
    assert_eq!(f.clip(), "GreatSword_Combo_Attack01");
    assert_eq!(
        f.motion_action(),
        "combo_01",
        "连招段由模板动作 combo_NN 驱动"
    );
    assert_close(f.motion_speed() as f32, 1.528, 1e-2, "Attack01 均速归模板");
    assert_eq!(f.ik_chains(), 0, "攻击期 IK 关闭");
    // 取消窗外按一下缓存第二段（不立即切段）。
    f.tick(20); // 0.35 s（> 0.88 * 0.35）
    f.press(&[KeyCode::U]);
    f.release(&[KeyCode::U]);
    assert_eq!(f.state(), 15);
    // 第一段结束 → Attack02。
    f.tick_until_state(16, 40);
    assert_eq!(f.clip(), "GreatSword_Combo_Attack02");
    assert_eq!(f.motion_action(), "combo_02");
    // 第二段取消窗内再按，缓存第三段。
    f.tick(20);
    f.press(&[KeyCode::U]);
    f.release(&[KeyCode::U]);
    f.tick_until_state(17, 45);
    assert_eq!(f.clip(), "GreatSword_Combo_Attack03");
    assert_eq!(f.motion_action(), "combo_03");
    // 第三段不再接受缓存，播完回 Idle。
    f.tick(170);
    assert_eq!(f.state(), 0);
    assert_eq!(f.clip(), "GreatSword_Common_Idle");
    assert_eq!(f.ik_chains(), 0, "回 Idle 仍保持默认关 IK");
}

// ---------------- 9. 防御：Loop / 受击 / 破防 ----------------

#[test]
fn defense_loop_hit_and_broken() {
    let mut f = fixture(SCRIPT);
    f.press(&[KeyCode::I]);
    assert_eq!(f.state(), 18);
    assert_eq!(f.clip(), "GreatSword_Defense_Start");
    f.tick(13); // 0.233 s > 0.208
    assert_eq!(f.state(), 19);
    assert_eq!(f.clip(), "GreatSword_Defense_Loop");

    // 防御中受击 → Defense_Hit → 仍按住防御则回 Loop。
    f.press(&[KeyCode::I, KeyCode::Digit4]);
    f.release(&[KeyCode::Digit4]);
    assert_eq!(f.state(), 20);
    assert_eq!(f.clip(), "GreatSword_Defense_Hit");
    f.tick_until_state(19, 60);
    assert_eq!(f.clip(), "GreatSword_Defense_Loop");

    // 重受击 → 破防 →（松开防御后）回 Idle。
    f.press(&[KeyCode::I, KeyCode::H]);
    f.release(&[KeyCode::H, KeyCode::I]);
    assert_eq!(f.state(), 22);
    assert_eq!(f.clip(), "GreatSword_Defense_Broken");
    f.tick(93); // 1.55 s > 1.517
    assert_eq!(f.state(), 0);
    assert_eq!(f.clip(), "GreatSword_Common_Idle");
}

// ---------------- 10. 拔收剑 + 受击 + 死亡锁定 + 复活 ----------------

#[test]
fn equip_unarm_hit_die_and_reset() {
    let mut f = fixture(SCRIPT);

    // 初始已拔剑：R → Unarm。
    f.press(&[KeyCode::R]);
    f.release(&[KeyCode::R]);
    assert_eq!(f.state(), 27);
    assert_eq!(f.clip(), "GreatSword_Unarm");
    f.tick(98); // 1.633 s > 1.617
    assert_eq!(f.state(), 0);

    // 已收剑：R → Equip。
    f.press(&[KeyCode::R]);
    f.release(&[KeyCode::R]);
    assert_eq!(f.state(), 26);
    assert_eq!(f.clip(), "GreatSword_Equip");
    f.tick(92); // 1.533 s > 1.517
    assert_eq!(f.state(), 0);

    // 非防御态受击 → Hit_F。
    f.press(&[KeyCode::Digit4]);
    f.release(&[KeyCode::Digit4]);
    assert_eq!(f.state(), 23);
    assert_eq!(f.clip(), "GreatSword_Hit_F");
    f.tick(72); // 1.2 s > 1.183
    assert_eq!(f.state(), 0);

    // 死亡：Die_1 播完仍锁在 Die（移动输入无效）。
    f.press(&[KeyCode::Digit6]);
    f.release(&[KeyCode::Digit6]);
    assert_eq!(f.state(), 25);
    assert_eq!(f.clip(), "GreatSword_Die_1");
    f.press(&[KeyCode::W]);
    f.tick(110);
    assert_eq!(f.state(), 25, "死亡态应保持锁定");
    assert_eq!(f.clip(), "GreatSword_Die_1");
    f.release(&[KeyCode::W]);

    // 复位：回到 Idle、模板 teleport 回出生点、IK 仍保持默认关。
    let teleports = f.teleports();
    f.press(&[KeyCode::Digit0]);
    f.release(&[KeyCode::Digit0]);
    assert_eq!(f.state(), 0);
    assert_eq!(f.clip(), "GreatSword_Common_Idle");
    assert_eq!(f.ik_chains(), 0);
    assert!(!f.ik_enabled());
    assert!(
        f.teleports() > teleports,
        "reset 应经 motion_teleport 回出生点"
    );
    assert_close(f.root_pos()[0], -1.5, 1e-3, "复活后回到出生点 x");
    assert_close(f.facing() as f32, 0.0, 0.01, "复位后朝向归 0");
}

// ---------------- 11. 第二前缀换包 + 调试浏览 ----------------

#[test]
fn second_prefix_pack_and_debug_browse_cycles_clips() {
    let other = "WeaponMaster_LongSword";
    let mut f = fixture_with(SCRIPT, other);
    assert_eq!(f.clip(), "GreatSword_Common_Idle");

    // 第二前缀下仍能驱动：walk 一帧后资产根节点（新前缀）向 +X 动。
    let x0 = f.root_pos()[0];
    f.press(&[KeyCode::W]);
    f.tick(20);
    f.release(&[KeyCode::W]);
    assert!(f.root_pos()[0] > x0 + 0.3, "换前缀后脚本仍应同步资产根位置");

    // Tab 进浏览：clips 按原始名排序，第 1 条是 Combo_Attack01。
    f.press(&[KeyCode::Tab]);
    f.release(&[KeyCode::Tab]);
    assert_eq!(f.state(), 28);
    assert_eq!(f.clip(), "GreatSword_Combo_Attack01");
    f.press(&[KeyCode::Tab]);
    f.release(&[KeyCode::Tab]);
    assert_eq!(f.state(), 28);
    assert_eq!(f.clip(), "GreatSword_Combo_Attack02");
    f.press(&[KeyCode::Backspace]);
    f.release(&[KeyCode::Backspace]);
    assert_eq!(f.clip(), "GreatSword_Combo_Attack01");

    // 攻击键退出浏览回 Idle。
    f.press(&[KeyCode::U]);
    f.release(&[KeyCode::U]);
    assert_eq!(f.state(), 0);
    assert_eq!(f.clip(), "GreatSword_Common_Idle");
}

// ---------------- 12. 改模板 tier 速度 → 行为随之变化（C13：运动数值归模板） ----------------

#[test]
fn template_walk_tier_drives_speed_and_anim_rate() {
    // 只改模板 tiers.walk → 3.6（脚本 clip_speed Walk_Loop 仍 2.18）：
    // 速度由模板决定 = 3.6，动画速率 = anim_rate_hint = 3.6/2.18。
    let tpl = template_with(GREATSWORD_JSON, "\"walk\": 2.18", "\"walk\": 3.6");
    let mut f = fixture_template(SCRIPT, &tpl);
    f.press(&[KeyCode::W]);
    f.tick(55); // 进 Walk_Loop，加速已到位
    assert_eq!(f.state(), 2);
    assert_eq!(f.clip(), "GreatSword_Common_Walk_Loop");
    assert_close(f.last_wish_mag() as f32, 1.0, 1e-4, "wish 仍只是满幅方向");
    assert_close(f.motion_speed() as f32, 3.6, 1e-2, "改模板后速度 = 3.6");
    assert_close(
        f.anim_rate_hint() as f32,
        3.6 / 2.18,
        1e-3,
        "anim_rate_hint = speed/clip_base",
    );
    assert_close(f.speed(), 3.6 / 2.18, 1e-3, "改模板后动画速率 = 3.6/2.18");
}

// ---------------- 13. 改模板跳跃高度 → 切 Loop 相位变化 ----------------

#[test]
fn template_jump_height_drives_loop_switch_window() {
    // 默认 height 0.9 / gravity -20 → 起跳速度 6.0、滞空 0.6 s、0.3 s 到顶（apex 切 Loop）。
    let mut def = fixture(SCRIPT);
    def.press(&[KeyCode::J]);
    def.tick(13); // 总 14 帧 ≈ 0.233 s < 0.3
    assert_eq!(def.state(), 8, "默认模板 0.233 s 仍在 Jump_Start");

    // 改 height 0.9 → 0.4 → 起跳速度 √(2·20·0.4)=4.0、0.2 s 到顶：同一时刻应已进 Loop。
    let tpl = template_with(GREATSWORD_JSON, "\"height\": 0.9", "\"height\": 0.4");
    let mut f = fixture_template(SCRIPT, &tpl);
    f.press(&[KeyCode::J]);
    f.tick(13); // 总 14 帧 ≈ 0.233 s > 0.2
    assert_eq!(
        f.state(),
        9,
        "改模板 jump.height 后 0.233 s 应已进 Jump_Loop"
    );
    assert_eq!(f.clip(), "GreatSword_Common_Jump_Loop");
}

// ---------------- 14. keymap 改令牌即换键 + 冲突告警 ----------------

#[test]
fn keymap_rebind_takes_effect_and_conflicts_warn_on_start() {
    // 把 jump 的键盘键从 j 换成 q：旧键失效、新键生效。
    let rebound = SCRIPT.replace(r#""key:j""#, r#""key:q""#);
    assert_ne!(rebound, SCRIPT, "keymap 替换应命中");
    let mut f = fixture(&rebound);
    f.press(&[KeyCode::J]);
    f.release(&[KeyCode::J]);
    assert_eq!(f.state(), 0, "旧键 j 不应再触发跳跃");
    assert_eq!(f.jump_count(), 0);
    f.press(&[KeyCode::Q]);
    assert_eq!(f.state(), 8, "新键 q 应触发跳跃");
    assert_eq!(f.jump_count(), 1);

    // 让 dodge 与 jump 共用 key:j（不同动作组）→ on_start 检出冲突并写 hero_face[2]。
    let dup = SCRIPT.replace(
        r#"dodge: ["key:k", "pad:b"]"#,
        r#"dodge: ["key:j", "pad:k"]"#,
    );
    assert_ne!(dup, SCRIPT, "冲突替换应命中");
    let g = fixture(&dup);
    assert!(
        g.face_conflicts() >= 1.0,
        "重复绑定应在 on_start 告警并计入 hero_face[2]，实际 {}",
        g.face_conflicts()
    );
}

// ---------------- 15. auto_pilot 内置演示序列可驱动 ----------------

#[test]
fn ik_switch_off_by_default_and_toggles_with_digit9() {
    let mut f = fixture(SCRIPT);
    assert!(!f.ik_enabled(), "默认关 IK");
    assert_eq!(f.ik_chains(), 0, "默认不声明腿链");

    // 按 9 打开：总开关为开且声明双腿链；走路期间保持开启。
    f.press(&[KeyCode::Digit9]);
    f.release(&[KeyCode::Digit9]);
    assert!(f.ik_enabled(), "按 9 后 IK 总开关应为开");
    assert_eq!(f.ik_chains(), 2, "开启后应声明双腿 IK 链");
    f.press(&[KeyCode::W]);
    f.tick(10);
    assert!(f.ik_enabled());
    assert_eq!(f.ik_chains(), 2, "开启态走路应继续保留腿链");
    f.release(&[KeyCode::W]);
    // 再按 9 关闭：清空腿链、关掉总开关。
    f.press(&[KeyCode::Digit9]);
    f.release(&[KeyCode::Digit9]);
    f.tick(1);
    assert!(!f.ik_enabled(), "第二次按 9 应关闭 IK");
    assert_eq!(f.ik_chains(), 0, "关闭后应清空腿链");
}

#[test]
fn auto_pilot_drives_reference_sequence() {
    let mut f = fixture(SCRIPT);
    let _ = f
        .host
        .eval(r#"set_pos("auto_pilot", 1.0, 0.0, 0.0)"#)
        .expect("应能开启 auto_pilot");
    // 帧号 48 起前进：走到 60 帧时应已离开 Idle 且在走/跑系列。
    f.tick(64);
    assert_ne!(f.state(), 0, "auto_pilot 应在 1 s 后起步");
    assert!(
        f.clip().starts_with("GreatSword_"),
        "auto_pilot 应播放规范片段，实际 {}",
        f.clip()
    );
}
