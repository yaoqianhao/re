// M2-F06 可玩性回归 4：动画贴地行走 lab 脚本
//
// 分工（与场景文件 anim_terrain.r3e.json 严格对齐，改一处就要同时改另一处）：
//
// * 位移：**只**由 `assets[].anim.root_motion` 提取的根位移驱动 `hero` 的位置（运行时把
//   每帧累积位移落到实体上）。本脚本因此**不**调 `set_pos("hero", ...)`、**不**调
//   `physics_raycast`、也**不**做任何「向下射线找地面再抬升」的运动学贴地：脚本再算一遍
//   位移就会与根运动叠成双位移（走一步快一倍、台阶处来回抖），这正是 F06 要守的红线。
//
// * 贴地：**只**由 `assets[].anim.ik` 的两条腿链在 `update_animations` 尾部解算（脚踝 y
//   压到「地形高度 + ground_offset」）。几何一律留在 `r3e_core::scene::anim_ik`，脚本不参与。
//
// * 声音：每帧读 `anim_events()` 快照（只读、不消费，读多少次都不会让别的消费者漏事件），
//   按 `name` 派发音效；`payload` 里带的就是音效键。事件名 → 音效键的映射是本脚本唯一的职责。
//
// 诊断口径：HUD 只陈述事实（本帧事件、累计溢出、脚踝世界高度、脚下地形采样），不改状态。
//
// 事件表（fps = 10，与资产 `events` 段一一对应）：
//   sfx.step.l / sfx.step.r —— 左 / 右脚落地帧（步态周期 0.6s，左右错开半个周期）
//   payload             —— 音效键（scripts 只做搬运，不在这里重排时序）

fn play_step_sfx(evs) {
    // 只按事件名派发：事件表改了，这里不用改。
    for e in evs {
        if e.name == "sfx.step.l" {
            audio_play("step_left", "assets/audio/blip.wav");
        }
        if e.name == "sfx.step.r" {
            audio_play("step_right", "assets/audio/blip.wav");
        }
    }
}

fn step_count(evs) {
    let n = 0;
    for e in evs {
        if e.name == "sfx.step.l" || e.name == "sfx.step.r" {
            n += 1;
        }
    }
    n
}

fn on_start() {
    let p = get_pos("hero");
    camera(p[0] - 3.0, p[1] + 2.0, p[2] + 6.0, p[0] + 1.0, p[1] + 0.7, p[2]);

    text_add("hud_title", "r3e 动画贴地行走巡检（根运动 + 脚 IK + 事件音）", 24.0, 20.0, 22.0, 1.0, 0.93, 0.75);
    text_add("hud_keys", "WASD 只平移相机 · 角色位移由根运动驱动，脚本不参与", 24.0, 52.0, 15.0, 0.78, 0.85, 0.95);
    text_add("hud_ev", "", 24.0, 84.0, 16.0, 0.92, 0.95, 1.0);
    text_add("hud_feet", "", 24.0, 108.0, 16.0, 0.92, 0.95, 1.0);
    text_add("hud_rule", "判据：脚踝 |y-(ground+offset)| < 0.02m · 悬空帧 0 · 事件帧 = 触地帧(±1)", 24.0, 140.0, 14.0, 0.62, 0.70, 0.80);

    let chains = anim_ik_chains("walk");
    log("anim-terrain 就绪：脚 IK 链 " + chains.len().to_string() + " 条（左 / 右各一）");
}

fn on_update(dt) {
    let evs = anim_events();
    play_step_sfx(evs);

    let p = get_pos("hero");
    let fl = get_pos("foot_l");
    let fr = get_pos("foot_r");

    camera(p[0] - 3.0, p[1] + 2.0, p[2] + 6.0, p[0] + 1.0, p[1] + 0.7, p[2]);

    text_set("hud_ev", "本帧事件 " + step_count(evs).to_string()
        + " 条 · 累计溢出 " + anim_event_overflow().to_string());
    text_set("hud_feet", "脚踝 y：左 " + fl[1].to_string() + " / 右 " + fr[1].to_string()
        + " · hero x " + p[0].to_string());
}
