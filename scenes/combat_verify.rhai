// H3 攻击受击判定（Hitbox / Hurtbox）人眼验证脚本 · GreatSword 控制器测试样例
//
// 运行（窗口人眼测试）：
//   cargo run -p r3e-app -- scenes/combat_verify.r3e.json scenes/combat_verify.rhai
// 无窗口冒烟：
//   cargo run -p r3e-app -- scenes/combat_verify.r3e.json scenes/combat_verify.rhai --headless-frames 120
//
// 结构：
//   - `import "greatsword_controller" as gsc;` 复用现有控制器（同目录 greatsword_controller.rhai），
//     小人 = AIR 资产根节点 `WeaponMaster_GreatSword`，由控制器驱动移动/动作/动画/相机；
//   - 战斗模板 `assets/combat/greatsword_hero.json` 的 hitbox 已绑定控制器真实动作时间窗：
//       combo_01 -> slash_1（连招第 1 段）、combo_02 -> slash_2、combo_03 -> slash_3：
//       三者均为 `attach: "bone:ik_hand_r"` 的刀刃盒（沿武器骨骼实时跟随刀身，窗口对齐真实挥砍接触帧，
//       sweep=false 避免扫掠体提前命中）。无需手动激活，按控制器攻击键即可观察窗口内亮起；
//       剑气 actor `qi_root` 的 qi_wave 为贴合视觉椭圆波的盒体；角色侧已无 root 空间固定 hitbox；
//   - 本脚本在控制器之后同帧显式 `combat_resolve(dt)`，用高亮自发光体积绘制全部 hitbox/hurtbox：
//       hitbox：生效 = 亮橙红（高发光）；未生效/阶段不符/禁用 = 暗红；
//       hurtbox：生效 = 亮青绿（高发光）；阶段不符或已破坏 = 暗青；
//       球体用 sphere，盒体用 cube，胶囊用沿 a→b 对齐的 cylinder（Y 轴映射）；盒/胶囊按 DTO 世界
//       四元数摆真实朝向；剑气飞行/爆裂期间调试体积也照常显示（L 只控制总开关）。
//
// 控制器键位（WASD 移动 / Shift 跑 / U 或鼠标左键 连招 / Z 剑气斩 / J 跳 / K 闪 / C 滑铲 / V 冲刺 /
//           I 或鼠标右键 防御 / F 锁定 / 1 旋风 / 0 复位 / 9 开关 IK 等）。
// 战斗验证键位：
//   B   循环切换目标木桩：dummy_default -> dummy_red(红盾) -> dummy_blue -> dummy_guard -> dummy_phase
//   Q   循环 hero 战斗频道覆盖 default -> red -> blue（场景节点 sys_ch_red/sys_ch_blue 声明红/蓝频道位；
//       同频道才会命中，如 hero=red 打 dummy_red / qi=red 穿红木桩盾）
//   E   重置当前目标（重绑定模板）并清 hero 计数/台账/武器耐久
//   G   目标为 dummy_guard 时开关防御（观察 block / 防御条 / 破防）
//   P   目标为 dummy_phase 时切换 p1 / p2 阶段（观察体积高亮切换）
//   T   目标开关无敌帧（观察命中被完全抑制）
//   M   目标为 dummy_phase 时发动当前阶段 Boss hitbox（p1 球 / p2 胶囊）打 hero
//   Z   GreatSword 远程剑气斩：**由控制器 SwordQi 状态（53，keymap sword_qi）驱动**——
//       控制器播放 Whirlwind_Start 起手，收招由 AIR `sword_qi_end` notify 结束；
//       本脚本监听 hero_state 状态 53 与 AIR `qi_release` notify 释放紫白剑气波
//       （qi_root + qi_halo + qi_core，1.15×2.2m 椭圆波 + 尾迹粒子），
//       沿目标方向飞行；绑定 `assets/combat/sword_qi.json` 的 qi_wave 命中判定（冰属性，可格挡/破防/克制），
//       命中/格挡/克制/破防自动触发 sword_qi 模板 fx_profiles 的爆裂粒子/音效/强震屏/手柄震动。
//   X   手动命中表现演示：在目标胸口同时触发火花粒子 + 音效 + 镜头震动 + 手柄震动
//   Y   开关全部命中特效（H4 `fx_set_enabled`；通道过滤由 `fx_set_channel` 控制）
//   L   显示/隐藏 hitbox/hurtbox 调试体积（默认隐藏，避免小人与木桩被自发光体积遮挡；
//       剑气飞行/命中爆裂期间也照常显示，只有 L 总开关控制）
//   8   武器刀光剑影总开关（默认开）：每帧从 `attach: "bone:ik_hand_r"` 的刀刃盒读取真实刀身位姿，
//       按刀刃实际位移速度起手/收尾并记录刀尖/刀身中段轨迹，刀光紧密跟随武器挥动（不再用固定 notify 帧提前起手）
//   -   能量环绕开关（默认开）：8 颗紫/青自发光光球沿椭圆轨道环绕小人，notify（aura_pulse/aura_on/aura_off/aura_toggle）
//       可触发脉冲增强或开关
//   命中/格挡/克制/破防时由模板 `fx_profiles` 自动触发火花粒子、3D 音效、
//   镜头震屏与手柄震动（无需脚本干预）；HUD 底部 `FX` 行显示探针统计。
//   开场第 1 帧自动演示一次手动表现，第 24 帧通过 hero_skill 向控制器请求一次剑气斩（走完整状态机）。
//
// 隐藏节点（Rhai 函数内读不到顶层变量，用隐藏节点 position 存 3 个 f64/节点）：
//   sys_state  = [channel_idx, target_idx, guard_flag]
//   sys_timer  = [phase_idx, boss_timer, 0]
//   sys_fx     = [last_event_code(1 hit/2 block/4 notice), last_value, last_guard]
//   sys_aux    = [last_broken, invuln_flag, fx_demo_done]
//   sys_qi     = [qi_phase(0待机/1控制器蓄力/2飞行/3命中爆裂), qi_timer, auto_demo_done]
//   sys_qi_aux = [dir_x, dir_z, trail_timer]
//   sys_view   = [hide_debug_volumes, trail_enabled, aura_enabled]
//   sys_trail  = [trail_phase(0待机/1跟随刀刃/2收尾), fade_t, history_count]
//   sys_blade  = [上一帧刀尖世界 x,y,z]（y<-40 表示尚无有效上一帧；用于算刀刃实际位移速度）
//   sys_aura   = [orbit_phi, pulse_timer, parked_flag(-1已收起/0在绘)]
//   hero_skill = [request_sword_qi(1=请求控制器 SwordQi), 0, 0]（控制器 collect_input 消费并清零）

import "greatsword_controller" as gsc;

// 按当前 hero_cam 节点立即刷新一次相机（与控制器 update_camera 的轨道公式一致：
// 目标点 = 小人位置 + 高度 1.15m；yaw/pitch 为角度制；dist 为距离）。
// 这样编辑器只改 hero_cam 一行数值即可同时驱动首帧相机，无需再手写 camera(...) 坐标。
fn apply_hero_cam_now(root) {
    let c = get_pos("hero_cam");
    let yaw = c[0];
    let pitch = c[1];
    let dist = c[2];
    let p = get_pos(root);
    let rad = yaw * 0.017453292519943295;
    let prad = pitch * 0.017453292519943295;
    let cp = cos(prad) * dist;
    let tx = p[0];
    let ty = p[1] + 1.15;
    let tz = p[2];
    camera(
        tx + sin(rad) * cp,
        ty + sin(prad) * dist,
        tz + cos(rad) * cp,
        tx,
        ty,
        tz,
    );
}

fn channel_list() {
    ["default", "red", "blue"]
}

fn target_templates() {
    ["dummy_default", "dummy_red", "dummy_blue", "dummy_guard", "dummy_phase"]
}

fn target_names() {
    [
        "默认木桩",
        "红木桩(盾60 / 红频道)",
        "蓝木桩(蓝频道)",
        "防御木桩(guard_bar)",
        "阶段Boss(p1/p2)",
    ]
}

fn target_color(idx) {
    if idx == 1 {
        return [0.9, 0.25, 0.2];
    }
    if idx == 2 {
        return [0.2, 0.45, 0.9];
    }
    if idx == 3 {
        return [0.9, 0.72, 0.2];
    }
    if idx == 4 {
        return [0.66, 0.32, 0.88];
    }
    [0.75, 0.75, 0.82]
}

fn arr_text(a) {
    let s = "";
    let i = 0;
    while i < a.len() {
        if i > 0 {
            s += ",";
        }
        s += a[i].to_string();
        i += 1;
    }
    if s == "" {
        s = "-";
    }
    s
}

fn absf(v) {
    if v < 0.0 {
        return -v;
    }
    v
}

// AIR 资产实例前缀（= 视觉根节点名 = 战斗 actor 名 = 运动模板绑定名）。
fn hero_actor() {
    let list = anims();
    if list.len() == 0 {
        return "";
    }
    let inst = list[0];
    let i = inst.index_of("/");
    if i < 0 {
        return inst;
    }
    inst.sub_string(0, i)
}

fn create_helper(name, mesh) {
    let json = "{\"name\":\"" + name + "\",\"mesh\":\"" + mesh + "\",\"position\":[0.0,-50.0,0.0],\"visible\":false,\"color\":[1.0,0.2,0.1,1.0],\"material\":{\"metallic\":0.0,\"roughness\":0.35,\"emissive\":[0.0,0.0,0.0]},\"hoverable\":false,\"selectable\":false,\"tags\":[\"combat_debug\"]}";
    create_node_json(json);
}

fn set_hl(name, r, g, b, er, eg, eb) {
    set_color4(name, r, g, b, 1.0);
    set_emissive(name, er, eg, eb);
}

fn event_text(e) {
    if e.kind == "hit" {
        let s = "hit " + e.attacker + "->" + e.target;
        s += " [" + e.hitbox_id + "->" + e.hurtbox_id + "]";
        s += " dmg=" + e.damage.to_string();
        s += " (base=" + e.base_damage.to_string();
        s += " x肉" + e.hurtbox_multiplier.to_string();
        s += " x部" + e.hitzone_multiplier.to_string();
        s += " x克" + e.affinity_multiplier.to_string();
        s += " x出" + e.outgoing_scale.to_string() + ")";
        s += " stun=" + e.hitstun.to_string();
        s += " stop=" + e.hitstop.to_string();
        s += " 连段=" + e.target_combo_hits.to_string();
        s += " 伤害修正=" + e.combo_damage_scale.to_string();
        s += " sweep=" + e.swept.to_string();
        return s;
    }
    if e.kind == "block" {
        let s = "block " + e.attacker + "->" + e.target;
        s += " [" + e.hitbox_id + "->" + e.hurtbox_id + "]";
        s += " chip=" + e.chip_damage.to_string();
        s += " guard=" + e.guard_before.to_string() + "->" + e.guard_after.to_string();
        s += " 破防=" + e.guard_broken.to_string();
        s += " blockstun=" + e.blockstun.to_string();
        s += " hitstop=" + e.hitstop.to_string();
        s += " after=" + e.target_defense_after;
        return s;
    }
    if e.kind == "resource" {
        let s = "resource " + e.actor + "." + e.resource;
        s += " " + e.before.to_string() + "->" + e.after.to_string();
        s += " (" + e.source + ")";
        s += " depleted=" + e.depleted.to_string();
        return s;
    }
    if e.kind == "notice" {
        let s = "notice " + e.notice_kind;
        s += " " + e.actor + "/" + e.notice_id;
        s += " active=" + e.notice_active.to_string();
        return s;
    }
    e.kind
}

fn apply_channel(root, idx) {
    if root != "" {
        combat_channel(root, [channel_list()[idx]]);
    }
}

fn apply_qi_channel(idx) {
    if exists("qi_root") {
        let name = channel_list()[idx];
        combat_channel("qi_root", [name]);
    }
}

fn apply_target(idx) {
    let ok = combat_create("target", target_templates()[idx]);
    let c = target_color(idx);
    set_color("target_body", c[0], c[1], c[2]);
    combat_guard("target", false);
    combat_invulnerable("target", false, 0.0);
    combat_reset_hits("target");
    combat_reset_counters("target");
    let guard_flag = 0;
    let phase_idx = 0;
    if idx == 3 {
        if combat_guard("target", true) {
            guard_flag = 1;
        }
    }
    if idx == 4 {
        combat_phase("target", "p1");
    }
    log("[CV] 切换目标 -> " + target_names()[idx] + " (bind=" + ok.to_string() + ", guard=" + guard_flag.to_string() + ")");
    [guard_flag, phase_idx]
}

fn paint_volume(name, kind, active) {
    if kind == "hitbox" {
        if active {
            // hitbox 生效：高饱和橙红 + 强自发光。
            set_hl(name, 1.0, 0.18, 0.05, 1.4, 0.22, 0.04);
            return;
        }
        // hitbox 未生效/阶段不符/禁用：暗红细看可见。
        set_hl(name, 0.36, 0.12, 0.10, 0.05, 0.01, 0.01);
        return;
    }
    if active {
        // hurtbox 生效：亮青绿 + 强自发光。
        set_hl(name, 0.05, 1.0, 0.85, 0.05, 1.0, 0.75);
        return;
    }
    // hurtbox 阶段不符或被破坏：暗青。
    set_hl(name, 0.12, 0.28, 0.30, 0.01, 0.09, 0.10);
}

// 四元数 [x,y,z,w] → 欧拉角 [x,y,z]（度，XYZ 顺序，与 set_rot / Transform::set_euler_deg 一致）。
fn quat_to_euler_deg(q) {
    let x = q[0];
    let y = q[1];
    let z = q[2];
    let w = q[3];
    let sinp = 2.0 * (w * y - z * x);
    // 俯仰 ±90° 万向锁：roll 与 yaw 耦合，固定 yaw=0、把合成角写进 roll。
    if sinp >= 0.99999 {
        let roll = 2.0 * atan(x, w) * 57.29577951308232;
        return [roll, 90.0, 0.0];
    }
    if sinp <= -0.99999 {
        let roll = 2.0 * atan(x, w) * 57.29577951308232;
        return [roll, -90.0, 0.0];
    }
    let sinr = 2.0 * (w * x + y * z);
    let cosr = 1.0 - 2.0 * (x * x + y * y);
    let roll = atan(sinr, cosr) * 57.29577951308232;
    let pitch = atan(sinp, sqrt(1.0 - sinp * sinp)) * 57.29577951308232;
    let siny = 2.0 * (w * z + x * y);
    let cosy = 1.0 - 2.0 * (y * y + z * z);
    let yaw = atan(siny, cosy) * 57.29577951308232;
    [roll, pitch, yaw]
}

fn draw_capsule(name, v, cx, cy, cz) {
    let pa = v.a;
    let pb = v.b;
    let dx = pb[0] - pa[0];
    let dy = pb[1] - pa[1];
    let dz = pb[2] - pa[2];
    let len = sqrt(dx * dx + dy * dy + dz * dz);
    let r = v.radius;
    let d = r + r;
    // DTO 的 rotation 已把圆柱 Y 轴对齐到 a→b；用真实朝向取代轴对齐近似。
    let e = quat_to_euler_deg(v.rotation);
    set_pos(name, cx, cy, cz);
    set_rot(name, e[0], e[1], e[2]);
    set_scale(name, d, len + d, d);
}

fn draw_volumes() {
    // 先隐藏全部调试体积池。
    let k = 0;
    while k < 12 {
        set_visible("dbg_s" + k.to_string(), false);
        k += 1;
    }
    k = 0;
    while k < 12 {
        set_visible("dbg_c" + k.to_string(), false);
        set_visible("dbg_y" + k.to_string(), false);
        k += 1;
    }
    // 只由 L 键总开关控制；剑气斩蓄力/飞行/爆裂期间不再自动隐藏，随时可查看 qi_wave 与目标 hurtbox。
    let sv = get_pos("sys_view");
    if sv[0].to_int() == 1 {
        return;
    }
    let vols = combat_debug_boxes();

    let si = 0;
    let ci = 0;
    let yi = 0;
    for v in vols {
        let kind = v.kind;
        let active = v.active;
        let shape = v.shape;
        let c = v.center;
        let cx = c[0];
        let cy = c[1];
        let cz = c[2];
        let r = v.radius;
        let d = r + r;

        if shape == "sphere" {
            if si >= 12 {
                continue;
            }
            let name = "dbg_s" + si.to_string();
            si += 1;
            set_pos(name, cx, cy, cz);
            set_rot(name, 0.0, 0.0, 0.0);
            set_scale(name, d, d, d);
            set_visible(name, true);
            paint_volume(name, kind, active);
            continue;
        }
        if shape == "box" {
            if ci >= 12 {
                continue;
            }
            let name = "dbg_c" + ci.to_string();
            ci += 1;
            let he = v.half_extents;
            let hx = he[0];
            let hy = he[1];
            let hz = he[2];
            let e = quat_to_euler_deg(v.rotation);
            set_pos(name, cx, cy, cz);
            set_rot(name, e[0], e[1], e[2]);
            set_scale(name, hx + hx, hy + hy, hz + hz);
            set_visible(name, true);
            paint_volume(name, kind, active);
            continue;
        }
        if yi >= 12 {
            continue;
        }
        let name = "dbg_y" + yi.to_string();
        yi += 1;
        draw_capsule(name, v, cx, cy, cz);
        set_visible(name, true);
        paint_volume(name, kind, active);
    }
}

fn hero_line(root, weapon) {
    if root == "" {
        return "HERO 未找到 AIR 资产根（请检查 scenes/combat_verify.r3e.json 的 assets 段）";
    }
    let hs = combat_state(root);
    let s = "HERO root=`" + root + "` 控制器片段=" + anim_clip("");
    s += "  战斗频道=[" + arr_text(hs.combat_channels) + "]";
    s += "  显式=[" + arr_text(hs.explicit_active) + "]";
    s += "  武器耐久=" + weapon.to_string();
    s += "  | U/左键=连招(combo_01..03)  1=旋风动作(whirl_start)";
    s
}

fn target_line(idx, ts, phase_txt, invuln, shield, guard_bar) {
    let s = "TARGET=" + target_names()[idx] + "  防御状态=" + ts.defense;
    s += "  阶段=" + phase_txt;
    s += "  无敌=" + (invuln == 1).to_string();
    s += "  shield=" + shield.to_string() + "  guard_bar=" + guard_bar.to_string();
    s += "  hitstun=" + ts.hitstun_remaining.to_string();
    s += "  blockstun=" + ts.blockstun_remaining.to_string();
    s += "  hitstop=" + ts.hitstop_remaining.to_string();
    s += "  破防剩余=" + ts.guard_break_remaining.to_string();
    s
}

fn last_event_line(ev_str, code, value, guard, broken) {
    if ev_str != "" {
        return "本帧事件: " + ev_str;
    }
    if code == 1 {
        return "最近事件: hit damage=" + value.to_string() + " outgoing_scale=" + guard.to_string();
    }
    if code == 2 {
        let s = "最近事件: block guard=" + guard.to_string() + "->" + value.to_string();
        s += " broken=" + (broken == 1).to_string();
        return s;
    }
    if code == 4 {
        return "最近事件: notice(阶段切换/破防/部位破坏/耐久耗尽)";
    }
    "最近事件: - （控制器 U/左键连招会驱动刀刃 hitbox 时间窗）"
}

fn fmt2(a, b) {
    let sa = a.to_string();
    let sb = b.to_string();
    "(" + sa + "," + sb + ")"
}

fn fmt3(a, b, c) {
    let sa = a.to_string();
    let sb = b.to_string();
    let sc = c.to_string();
    "(" + sa + "," + sb + "," + sc + ")"
}

fn qi_begin(root) {
    let hp = get_pos(root);
    let tp = get_pos("target");
    let ddx = tp[0] - hp[0];
    let ddz = tp[2] - hp[2];
    let dlen = sqrt(ddx * ddx + ddz * ddz);
    if dlen < 0.05 {
        return [1.0, 0.0];
    }
    [ddx / dlen, ddz / dlen]
}

fn qi_spawn_wave(root, dx, dz) {
    let hp = get_pos(root);
    let sx = hp[0] + dx * 0.30;
    let sy = 1.05;
    let sz = hp[2] + dz * 0.30;
    let yaw = atan(dx, dz) * 57.29577951308232;
    set_pos("qi_root", sx, sy, sz);
    set_rot("qi_root", 0.0, yaw, 0.0);
    set_scale("qi_root", 1.15, 2.2, 0.2);
    set_visible("qi_root", true);
    set_visible("qi_halo", true);
    set_visible("qi_core", true);
    let pos_txt = fmt3(sx, sy, sz);
    log("[CV] 剑气波释放 pos=" + pos_txt + "（飞行 0.14s 后开启命中判定）");
    fx_particle_ex("assets/combat/fx/sword_qi_trail.ron", sx, sy, sz, "cpu", 1.15);
    fx_sound_ex("assets/audio/blip.wav", sx, sy, sz, 0.5, 1.0, 18.0);
    fx_shake(0.14, 0.1);
}

// 飞行 0.14s（离英雄 0.69m，> 英雄 hurtbox 0.42 + 剑气盒后沿半厚 0.16）后才开启 qi_wave 判定，
// 避免刚出手就命中小人自己（qi_root 是独立 actor，不受同 actor 自伤抑制）。
fn qi_arm_wave(channel_idx) {
    let act_txt = "false";
    if exists("qi_root") {
        apply_qi_channel(channel_idx);
        combat_reset_hits("qi_root");
        let ok = combat_activate("qi_root", "qi_wave", "qi_wave_shot");
        if ok {
            act_txt = "true";
        }
    }
    log("[CV] 剑气命中判定开启 activate=" + act_txt);
}

fn qi_tick_fly(dx, dz, dt, t, trail) {
    let nt = t + dt;
    let ntrail = trail + dt;
    let qp = get_pos("qi_root");
    let nx = qp[0] + dx * 2.8 * dt;
    let nz = qp[2] + dz * 2.8 * dt;
    let pulse = 0.5 + 0.5 * sin(nt * 26.0);
    let remain = 1.15 - nt;
    let fade = 1.0;
    if remain < 0.3 {
        fade = remain / 0.3;
    }
    if fade < 0.0 {
        fade = 0.0;
    }
    let s = 0.4 + 0.6 * fade;
    let w = (1.15 + pulse * 0.12) * s;
    let h = (2.2 + pulse * 0.14) * s;
    let th = (0.2 + pulse * 0.05) * s;
    set_pos("qi_root", nx, 1.05, nz);
    set_scale("qi_root", w, h, th);
    set_emissive("qi_root", 1.0 + pulse * 0.5, 0.45 + pulse * 0.3, 2.3 + pulse * 0.7);
    let out_trail = ntrail;
    if ntrail >= 0.06 {
        out_trail = 0.0;
        let tx = nx - dx * 0.22;
        let tz = nz - dz * 0.22;
        fx_particle_ex("assets/combat/fx/sword_qi_trail.ron", tx, 1.05, tz, "cpu", 0.9);
    }
    [nt, out_trail]
}

fn qi_hide_mesh() {
    set_visible("qi_root", false);
    set_visible("qi_halo", false);
    set_visible("qi_core", false);
    set_pos("qi_root", 0.0, -50.0, 0.0);
}

// 命中/格挡：收起剑气波网格与判定，转入 0.42s 命中爆裂展示态（展示用计时，不是动画时长；调试体积仍按 L 总开关显示）。
fn qi_hit_burst() {
    qi_hide_mesh();
    combat_deactivate("qi_root", "qi_wave");
    log("[CV] 剑气命中爆裂（收起剑气波网格，展示命中粒子/震屏/手柄震动）");
}

fn qi_end_wave() {
    qi_hide_mesh();
    combat_deactivate("qi_root", "qi_wave");
    log("[CV] 剑气波消散");
}

fn qi_phase_name(phase) {
    if phase == 1 {
        return "控制器蓄力(SwordQi)";
    }
    if phase == 2 {
        return "飞行";
    }
    if phase == 3 {
        return "命中爆裂";
    }
    "待机"
}

fn qi_line(phase, timer, dx, dz) {
    let s = "剑气: 状态=" + qi_phase_name(phase);
    if phase == 1 {
        s += " (" + timer.to_string() + "s)";
    }
    if phase == 2 {
        let p = get_pos("qi_root");
        s += " t=" + timer.to_string() + "s 位置=(" + p[0].to_string() + "," + p[2].to_string() + ")";
        s += " 方向=(" + dx.to_string() + "," + dz.to_string() + ")";
    }
    if phase == 3 {
        s += " t=" + timer.to_string() + "s";
    }
    s += "  | Z=远程剑气斩（冰属性，sword_qi/qi_wave → qi_hit / qi_crit / qi_block / qi_guard_break 表现）";
    s
}

fn fx_status_line(fs) {
    let s = "FX enabled=" + fs.enabled.to_string();
    s += " [vfx=" + fs.vfx_enabled.to_string() + " sfx=" + fs.sfx_enabled.to_string();
    s += " shake=" + fs.shake_enabled.to_string() + " rumble=" + fs.rumble_enabled.to_string() + "]";
    s += " cues=" + fs.cues.to_string();
    s += " vfx=" + fs.vfx_spawned.to_string() + "/抑制" + fs.vfx_suppressed.to_string();
    s += " sfx=" + fs.sfx_played.to_string() + "/抑制" + fs.sfx_suppressed.to_string();
    s += " shake=" + fs.shake_triggered.to_string() + "(active=" + fs.shake_active.to_string() + ")";
    s += " rumble=" + fs.rumble_triggered.to_string();
    s += " | 粒子存活=" + fs.active_particles.to_string() + " 音频槽=" + fs.audio_keys.to_string();
    s += " 最近=" + fs.last_trigger + " " + fs.last_attacker + "->" + fs.last_target;
    s += " (X手动演示 / Y开关特效)";
    s
}

fn stats_line(stats, hc, tc) {
    let s = "STATS frames=" + stats.frames.to_string();
    s += " hits=" + stats.hits.to_string() + " blocks=" + stats.blocks.to_string();
    s += " 破防=" + stats.guard_breaks.to_string();
    s += " 抑制(台账/无敌/频道/禁用)=" + stats.suppressed_ledger.to_string();
    s += "/" + stats.suppressed_invulnerable.to_string();
    s += "/" + stats.suppressed_channel.to_string();
    s += "/" + stats.suppressed_disabled.to_string();
    s += "  missing_attach=" + stats.missing_attach.to_string();
    s += " | 目标被击=" + tc.received_total.to_string() + " 格挡=" + tc.blocked_total.to_string();
    s += " 连段=" + tc.combo_hits.to_string() + " 破防计数=" + tc.guard_breaks.to_string();
    s += " hero造成=" + hc.dealt_total.to_string();
    s
}

// ---------------- 武器刀光剑影 / 能量环绕（真实刀刃跟随 + notify 光环脉冲 + 按键开关） ----------------
// 刀光完全跟随真实武器骨骼：每帧从 combat_debug_boxes() 取 attach=bone:ik_hand_r 的刀刃盒
// （世界中心 + 四元数朝向），把刀尖/刀身中段写入历史缓冲（trail 节点的位置即历史存储），
// 由刀尖实际位移速度触发/收尾——不再用固定 notify 帧时间，因此不会早于挥砍，弧线就是刀的真实路径。

fn trail_pool() {
    48
}

fn trail_half() {
    24
}

fn aura_pool() {
    8
}

// 特效节点全部运行时创建（与 dbg_* 池同口径）：32 个刀光球 + 8 个环绕光球 + 3 个隐藏状态节点。
fn create_fx_nodes() {
    let i = 0;
    while i < trail_pool() {
        let nm = "trail_" + i.to_string();
        let js = "{\"name\":\"" + nm + "\",\"mesh\":\"sphere\",\"position\":[0.0,-50.0,0.0],\"visible\":false,\"color\":[0.55,0.9,1.0,1.0],\"material\":{\"metallic\":0.0,\"roughness\":0.2,\"emissive\":[0.0,0.0,0.0]},\"hoverable\":false,\"selectable\":false,\"tags\":[\"combat_fx\",\"weapon_trail\"]}";
        create_node_json(js);
        i += 1;
    }
    i = 0;
    while i < aura_pool() {
        let nm = "aura_" + i.to_string();
        let js = "{\"name\":\"" + nm + "\",\"mesh\":\"sphere\",\"position\":[0.0,-50.0,0.0],\"visible\":false,\"color\":[0.66,0.4,1.0,1.0],\"material\":{\"metallic\":0.0,\"roughness\":0.25,\"emissive\":[0.0,0.0,0.0]},\"hoverable\":false,\"selectable\":false,\"tags\":[\"combat_fx\",\"energy_aura\"]}";
        create_node_json(js);
        i += 1;
    }
    create_helper("sys_trail", "sphere");
    create_helper("sys_aura", "sphere");
    create_helper("sys_blade", "sphere");
    create_helper("hero_skill", "sphere");
    set_pos("sys_trail", 0.0, 0.0, -1.0);
    set_pos("sys_aura", 0.0, 0.0, -1.0);
    set_pos("sys_blade", 0.0, -50.0, 0.0);
    set_pos("hero_skill", 0.0, 0.0, 0.0);
}

fn trail_park_all() {
    let i = 0;
    while i < trail_pool() {
        set_visible("trail_" + i.to_string(), false);
        i += 1;
    }
}

fn quat_x_axis(q) {
    let x = q[0];
    let y = q[1];
    let z = q[2];
    let w = q[3];
    [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y + w * z),
        2.0 * (x * z - w * y),
    ]
}

// 从 hero 的刀刃盒（attach bone:ik_hand_r）取世界中心与朝向，返回刀尖 + 刀身中段世界坐标。
// 刀刃盒中心在骨骼局部 x=1.10、half_extents.x=0.95：中心 + 轴*0.95 即刀尖，中心 + 轴*0.24 即中段。
fn blade_tip_mid(root) {
    if root == "" {
        return [];
    }
    let vols = combat_debug_boxes(root);
    for v in vols {
        if v.attach == "bone:ik_hand_r" && v.shape == "box" {
            return blade_points(v);
        }
    }
    []
}

fn blade_points(v) {
    let c = v.center;
    let he = v.half_extents;
    let h = he[0];
    let ax = quat_x_axis(v.rotation);
    let mh = h * 0.25;
    let tx = c[0] + ax[0] * h;
    let ty = c[1] + ax[1] * h;
    let tz = c[2] + ax[2] * h;
    let mx = c[0] + ax[0] * mh;
    let my = c[1] + ax[1] * mh;
    let mz = c[2] + ax[2] * mh;
    [tx, ty, tz, mx, my, mz]
}

// 历史缓冲后移一格（tip 行 0..h-1，mid 行 h..2h-1）。
fn trail_shift(h) {
    let i = h - 1;
    while i > 0 {
        let p = get_pos("trail_" + (i - 1).to_string());
        set_pos("trail_" + i.to_string(), p[0], p[1], p[2]);
        let q = get_pos("trail_" + (h + i - 1).to_string());
        set_pos("trail_" + (h + i).to_string(), q[0], q[1], q[2]);
        i -= 1;
    }
}

fn trail_paint(idx, sz, fade, tip_row) {
    let nm = "trail_" + idx.to_string();
    set_visible(nm, true);
    if tip_row {
        set_color4(nm, 0.55, 0.88, 1.0, 1.0);
        set_emissive(nm, 0.5 + 1.3 * fade, 1.1 + 1.0 * fade, 1.4 + 1.4 * fade);
    } else {
        set_color4(nm, 0.38, 0.56, 1.0, 1.0);
        set_emissive(nm, 0.3 + 0.7 * fade, 0.7 + 0.55 * fade, 0.9 + 0.8 * fade);
    }
    set_scale(nm, sz, sz * 0.72, sz);
}

fn trail_render(count, fade, h) {
    let i = 0;
    while i < h {
        let show = i < count;
        let nm1 = "trail_" + i.to_string();
        let nm2 = "trail_" + (h + i).to_string();
        if !show {
            set_visible(nm1, false);
            set_visible(nm2, false);
        } else {
            let k = 1.0 - i.to_float() / h.to_float();
            let f = k * k * fade;
            let sz = (0.06 + 0.16 * k) * (0.45 + 0.55 * fade);
            trail_paint(i, sz, f, true);
            trail_paint(h + i, sz * 0.62, f * 0.8, false);
        }
        i += 1;
    }
}

// 刀光主步进：返回 [phase, fade_t, history_count]。
// 刀刃速度来自相邻两帧刀尖位移（sys_blade 记录上一帧）；只在实际挥动时起手，停下后 0.16s 渐隐。
fn trail_step(root, phase, t, count, enabled, allowed, dt) {
    let h = trail_half();
    let bm = blade_tip_mid(root);
    if bm.len() < 6 {
        if phase != 0 {
            trail_park_all();
        }
        return [0, 0.0, 0];
    }
    let tx = bm[0];
    let ty = bm[1];
    let tz = bm[2];
    let mx = bm[3];
    let my = bm[4];
    let mz = bm[5];
    let prev = get_pos("sys_blade");
    let speed = 0.0;
    if prev[1] > -40.0 {
        let sx = tx - prev[0];
        let sy = ty - prev[1];
        let sz = tz - prev[2];
        speed = sqrt(sx * sx + sy * sy + sz * sz);
    }
    set_pos("sys_blade", tx, ty, tz);
    if enabled == 0 || !allowed {
        if phase != 0 {
            trail_park_all();
        }
        return [0, 0.0, 0];
    }
    let moving = speed > 0.06;
    let np = phase;
    let nt = t;
    let nc = count;
    if moving {
        np = 1;
        nt = 0.0;
    } else if phase == 1 {
        np = 2;
        nt = 0.0;
    }
    if np == 1 {
        trail_shift(h);
        set_pos("trail_0", tx, ty, tz);
        set_pos("trail_" + h.to_string(), mx, my, mz);
        nc = count + 1;
        if nc > h {
            nc = h;
        }
    } else if np == 2 {
        nt += dt;
        if nt >= 0.16 {
            np = 0;
            nt = 0.0;
            nc = 0;
        }
    }
    if np == 0 {
        if phase != 0 {
            trail_park_all();
        }
        return [0, 0.0, 0];
    }
    let fade = 1.0;
    if np == 2 {
        fade = 1.0 - nt / 0.16;
        if fade < 0.0 {
            fade = 0.0;
        }
    }
    trail_render(nc, fade, h);
    [np, nt, nc]
}

fn aura_park_all() {
    let i = 0;
    while i < aura_pool() {
        set_visible("aura_" + i.to_string(), false);
        i += 1;
    }
}

// 能量环绕：8 颗紫/青交替的自发光球沿椭圆双轨绕小人旋转，上下起伏 + 呼吸缩放；pulse 期间外扩增亮。
fn draw_aura(root, on, phi, pulse_t, parked) {
    if !on {
        if parked != -1 {
            aura_park_all();
        }
        return -1;
    }
    let p = pulse_t / 0.45;
    if p < 0.0 {
        p = 0.0;
    }
    if p > 1.0 {
        p = 1.0;
    }
    let hp = get_pos(root);
    let n = aura_pool();
    let i = 0;
    while i < n {
        let ang = phi + i.to_float() * 0.7853981633974483;
        let rx = 0.95 + p * 0.25;
        let rz = 0.62 + p * 0.16;
        let x = hp[0] + sin(ang) * rx;
        let z = hp[2] + cos(ang) * rz;
        let y = hp[1] + 1.0 + 0.36 * sin(phi * 1.35 + i.to_float() * 0.8);
        let pulse = 0.5 + 0.5 * sin(phi * 3.2 + i.to_float() * 1.7);
        let sz = 0.13 + 0.04 * pulse + 0.06 * p;
        let r = 0.66;
        let gg = 0.38;
        let er = 1.0 + p * 0.9;
        let eg = 0.45 + p * 0.4;
        let eb = 2.0 + p * 1.0;
        if i % 2 == 1 {
            r = 0.3;
            gg = 0.86;
            er = 0.35 + p * 0.5;
            eg = 1.8 + p * 1.0;
            eb = 1.6 + p * 0.8;
        }
        let nm = "aura_" + i.to_string();
        set_pos(nm, x, y, z);
        set_scale(nm, sz, sz, sz);
        set_visible(nm, true);
        set_color4(nm, r, gg, 1.0, 1.0);
        set_emissive(nm, er, eg, eb);
        i += 1;
    }
    0
}

// 当前帧是否收到指定 AIR notify 事件（anim_events 为上一帧 update_animations 的只读快照）。
fn anim_has_event(want) {
    for e in anim_events() {
        if e["name"] == want {
            return true;
        }
    }
    false
}

// 动画 notify 事件（AIR animations[].notifies 进事件表，经 anim_events() 读取）：
//   aura_pulse 脉冲增强；aura_on / aura_off / aura_toggle 切换环绕。
//   （刀光不再由 trail_on/trail_off 固定帧驱动，而是每帧按真实刀刃位移跟随，见 trail_step）
// 返回 [aura_enabled, aura_pulse]。
fn fx_notify(au_enabled, au_pulse) {
    let ae = au_enabled;
    let ap = au_pulse;
    let evs = anim_events();
    for e in evs {
        let nm = e["name"];
        if nm == "aura_pulse" {
            ap = 0.45;
            log("[CV] notify aura_pulse -> 能量环绕脉冲");
        }
        if nm == "aura_on" {
            ae = 1;
        }
        if nm == "aura_off" {
            ae = 0;
        }
        if nm == "aura_toggle" {
            ae = 1 - ae;
            log("[CV] notify aura_toggle");
        }
    }
    [ae, ap]
}

fn skill_line(trail_enabled, aura_enabled, trail_phase, trail_count, aura_pulse) {
    let ts = "关";
    if trail_enabled == 1 {
        ts = "开";
    }
    let as_on = "关";
    if aura_enabled == 1 {
        as_on = "开";
    }
    let st = "待机";
    if trail_phase == 1 {
        st = "跟随刀刃";
    } else if trail_phase == 2 {
        st = "渐隐";
    }
    let s = "刀光剑影: " + ts + " 状态=" + st + " 采样=" + trail_count.to_string();
    s += " [blade:ik_hand_r 实时跟随]";
    s += "  |  能量环绕: " + as_on + " 脉冲=" + aura_pulse.to_string();
    s += "  [8=刀光开关  -=环绕开关]";
    s
}

fn on_start() {
    // 1) 先启动 GreatSword 控制器（AIR 资产根 + motion_create + 动画/相机/控制器 HUD）。
    gsc::on_start();
    // 1a) 3/4 侧后方相机：让小人在画面左侧、目标木桩 (0.1,0,0.25) 偏右错开，避免木桩被小人挡住。
    //     控制器 update_camera 每帧读取 hero_cam 节点，这里覆盖默认正后方 yaw=-90。
    set_pos("hero_cam", -58.0, 17.0, 5.8);
    let root = hero_actor();
    // 1a2) 初始朝向对准目标木桩（控制器默认 facing=0 朝 +Z；本场景目标在 +X 侧，正对后可原地出招验证）。
    if root != "" {
        let hp0 = get_pos(root);
        let tp0 = get_pos("target");
        let fdx = tp0[0] - hp0[0];
        let fdz = tp0[2] - hp0[2];
        if absf(fdx) + absf(fdz) > 0.001 {
            motion_teleport(root, hp0[0], hp0[1], hp0[2], atan(fdx, fdz) * 57.29577951308232);
        }
    }
    apply_hero_cam_now(root);

    // 1b) 运行时创建刀光/环绕特效节点与隐藏状态节点。
    create_fx_nodes();

    // 2) 创建调试体积池（全部隐藏，材质自带 emissive 槽位）。
    let i = 0;
    while i < 12 {
        create_helper("dbg_s" + i.to_string(), "sphere");
        i += 1;
    }
    i = 0;
    while i < 12 {
        create_helper("dbg_c" + i.to_string(), "cube");
        create_helper("dbg_y" + i.to_string(), "cylinder");
        i += 1;
    }

    // 3) 绑定战斗模板：actor 名 = AIR 视觉根节点名（motion 快照以它查动作时间窗）。
    let hero_ok = false;
    if root != "" {
        hero_ok = combat_create(root, "greatsword_hero");
        apply_channel(root, 0);
    }
    // 3b) 远程剑气 actor：qi_root 绑定 sword_qi 模板（qi_wave 贴合视觉椭圆波的盒体命中判定 + 表现档）。
    let qi_ok = false;
    if exists("qi_root") {
        qi_ok = combat_create("qi_root", "sword_qi");
        apply_qi_channel(0);
        set_visible("qi_root", false);
        set_visible("qi_halo", false);
        set_visible("qi_core", false);
    }
    let tf = apply_target(0);
    set_pos("sys_state", 0.0, 0.0, tf[0].to_float());
    set_pos("sys_timer", 0.0, 0.0, 0.0);
    set_pos("sys_fx", 0.0, 0.0, 0.0);
    set_pos("sys_aux", 0.0, 0.0, 0.0);
    set_pos("sys_qi", 0.0, 0.0, 0.0);
    set_pos("sys_qi_aux", 1.0, 0.0, 0.0);
    set_pos("sys_view", 1.0, 1.0, 1.0);
    set_pos("sys_trail", 0.0, 0.0, -1.0);
    set_pos("sys_aura", 0.0, 0.0, -1.0);

    // 4) 战斗 HUD 排在控制器 HUD 下方。
    text_add("cv_title", "Combat 验证 · GreatSword 控制器驱动（控制器动作 → hitbox 时间窗）", 20.0, 154.0, 16.0, 1.0, 0.94, 0.72);
    text_add("cv_legend", "hitbox 亮橙红=生效 / 暗红=未生效    hurtbox 亮青绿=生效 / 暗青=阶段不符或破坏    体积默认隐藏·L 显示（剑气飞行/爆裂期间也可查看）", 20.0, 178.0, 13.0, 0.68, 0.82, 1.0);
    text_add("cv_keys1", "控制器: WASD移动 Shift跑 U/左键连招 J跳 K闪 C滑 V冲刺 I/右键防御 F锁定 1旋风 0复位 9 IK", 20.0, 202.0, 13.0, 0.62, 0.72, 0.86);
    text_add("cv_keys2", "战斗: B切木桩 Q频道 E重置 G防御 P阶段 T无敌 M出招 Z剑气斩(控制器SwordQi) X手动特效 Y特效总开关 L判定体积 8刀光 -=环绕", 20.0, 222.0, 13.0, 0.62, 0.72, 0.86);
    text_add("cv_hero", "", 20.0, 246.0, 14.0, 0.55, 0.95, 1.0);
    text_add("cv_target", "", 20.0, 270.0, 14.0, 1.0, 0.82, 0.52);
    text_add("cv_event", "", 20.0, 294.0, 13.0, 1.0, 0.95, 0.75);
    text_add("cv_stats", "", 20.0, 318.0, 12.0, 0.72, 0.80, 0.90);
    text_add("cv_fx", "", 20.0, 342.0, 12.0, 0.95, 0.78, 0.55);
    text_add("cv_qi", "", 20.0, 364.0, 12.0, 0.55, 0.92, 1.0);
    text_add("cv_skill", "", 20.0, 386.0, 12.0, 0.72, 0.95, 0.78);

    log("[CV] GreatSword 控制器样例就绪：root=`" + root + "` hero bind=" + hero_ok.to_string()
        + " 剑气演员 bind=" + qi_ok.to_string());
}

fn on_update(dt) {
    // 1) 控制器：读输入 → 状态机 → motion_step → 写回根位姿/朝向 → 动画/相机/控制器 HUD。
    gsc::on_update(dt);
    let root = hero_actor();

    let st = get_pos("sys_state");
    let tm = get_pos("sys_timer");
    let fx = get_pos("sys_fx");
    let ax = get_pos("sys_aux");
    let qs = get_pos("sys_qi");
    let qa = get_pos("sys_qi_aux");
    let vw = get_pos("sys_view");
    let tr = get_pos("sys_trail");
    let au = get_pos("sys_aura");
    let hs = get_pos("hero_state");
    let channel_idx = st[0].to_int();
    let target_idx = st[1].to_int();
    let guard_flag = st[2].to_int();
    let phase_idx = tm[0].to_int();
    let boss_timer = tm[1];
    let last_code = fx[0].to_int();
    let last_value = fx[1];
    let last_guard = fx[2];
    let last_broken = ax[0].to_int();
    let invuln_flag = ax[1].to_int();
    let fx_demo_done = ax[2];
    let qi_phase = qs[0].to_int();
    let qi_t = qs[1];
    let qi_auto = qs[2];
    let qi_dx = qa[0];
    let qi_dz = qa[1];
    let qi_trail = qa[2];
    let hero_sid = hs[0].to_int();
    let hero_t = hs[1];
    let hide_dbg = vw[0].to_int();
    let trail_enabled = vw[1].to_int();
    let aura_enabled = vw[2].to_int();
    let trail_phase = tr[0].to_int();
    let trail_t = tr[1];
    let trail_count = tr[2].to_int();
    let aura_phi = au[0];
    let aura_pulse = au[1];
    let aura_parked = au[2].to_int();

    let boss_t = 0.0;
    if boss_timer > 0.0 {
        boss_t = boss_timer - dt;
        if boss_t <= 0.0 {
            boss_t = 0.0;
            if phase_idx == 0 {
                combat_deactivate("target", "swing_p1");
            } else {
                combat_deactivate("target", "swing_p2");
            }
        }
    }

    // ---------- 目标切换 / 重置 ----------
    let need_rebind = false;
    let new_target = target_idx;
    if key_pressed("b") {
        new_target = (target_idx + 1) % 5;
    }
    if new_target != target_idx {
        target_idx = new_target;
        need_rebind = true;
    }
    if key_pressed("e") {
        need_rebind = true;
        if root != "" {
            combat_reset_hits(root);
            combat_reset_counters(root);
            combat_reset_resource(root, "weapon");
        }
    }
    if need_rebind {
        boss_t = 0.0;
        let tf = apply_target(target_idx);
        guard_flag = tf[0].to_int();
        phase_idx = tf[1].to_int();
        invuln_flag = 0;
        last_code = 0;
        last_value = 0.0;
        last_guard = 0.0;
        last_broken = 0;
    }

    // ---------- 频道 / 防御 / 阶段 / 无敌 ----------
    if root != "" && key_pressed("q") {
        channel_idx = (channel_idx + 1) % 3;
        apply_channel(root, channel_idx);
        apply_qi_channel(channel_idx);
        let ch_label = channel_list()[channel_idx];
        log("[CV] hero 战斗频道覆盖 -> " + ch_label);
    }
    if key_pressed("g") && target_idx == 3 {
        if guard_flag == 0 {
            if combat_guard("target", true) {
                guard_flag = 1;
                log("[CV] target 开启防御");
            }
        } else if combat_guard("target", false) {
            guard_flag = 0;
            log("[CV] target 关闭防御");
        }
    }
    if key_pressed("p") && target_idx == 4 {
        phase_idx = (phase_idx + 1) % 2;
        if phase_idx == 0 {
            combat_phase("target", "p1");
            log("[CV] target 阶段 -> p1");
        } else {
            combat_phase("target", "p2");
            log("[CV] target 阶段 -> p2");
        }
    }
    if key_pressed("t") {
        invuln_flag = (invuln_flag + 1) % 2;
        if invuln_flag == 1 {
            combat_invulnerable("target", true, 0.0);
            log("[CV] target 开启无敌");
        } else {
            combat_invulnerable("target", false, 0.0);
            log("[CV] target 关闭无敌");
        }
    }

    // ---------- 命中特效手动演示 / 总开关（H4） ----------
    // 开场自动演示一次：直接启动窗口即可看到接触点火花 + 音效 + 镜头震动 + 手柄震动。
    if fx_demo_done < 0.5 {
        let dp = get_pos("target");
        // 火花放在目标胸口朝相机一侧（相机在 -X/+Z 方向：x-0.15 / z+0.7），避免被木桩本体遮住。
        fx_particle_ex("assets/combat/fx/hit_spark.ron", dp[0] - 0.15, dp[1] + 1.05, dp[2] + 0.7, "cpu", 1.6);
        fx_sound("assets/audio/blip.wav", dp[0] - 0.15, dp[1] + 1.05, dp[2] + 0.7);
        fx_shake(0.45, 0.22);
        fx_rumble(0.65, 0.35, 110);
        fx_demo_done = 1.0;
        log("[CV] FX 开场自动演示：粒子 + 音效 + 震屏 + 手柄震动（X 可再次手动触发）");
    }
    if key_pressed("x") {
        let p = get_pos("target");
        let ok1 = fx_particle_ex("assets/combat/fx/hit_spark.ron", p[0] - 0.15, p[1] + 1.05, p[2] + 0.7, "cpu", 1.6);
        let ok2 = fx_sound("assets/audio/blip.wav", p[0] - 0.15, p[1] + 1.05, p[2] + 0.7);
        let ok3 = fx_shake(0.45, 0.22);
        let ok4 = fx_rumble(0.65, 0.35, 110);
        log("[CV] FX 手动命中演示 particle=" + ok1.to_string() + " sound=" + ok2.to_string()
            + " shake=" + ok3.to_string() + " rumble=" + ok4.to_string());
    }
    if key_pressed("y") {
        let next_on = !fx_enabled();
        fx_set_enabled(next_on);
        log("[CV] FX 总开关 -> " + next_on.to_string());
    }
    if key_pressed("l") {
        let tag = "隐藏";
        if hide_dbg == 0 {
            hide_dbg = 1;
        } else {
            hide_dbg = 0;
            tag = "显示";
        }
        log("[CV] 判定体积 -> " + tag);
    }
    // 武器刀光剑影 / 能量环绕开关（默认都开）。
    if key_pressed("8") {
        if trail_enabled == 0 {
            trail_enabled = 1;
        } else {
            trail_enabled = 0;
        }
        let msg = "[CV] 武器刀光剑影 -> ";
        if trail_enabled == 1 {
            msg += "开";
        } else {
            msg += "关";
        }
        log(msg);
    }
    if key_pressed("minus") {
        if aura_enabled == 0 {
            aura_enabled = 1;
        } else {
            aura_enabled = 0;
        }
        let msg = "[CV] 能量环绕 -> ";
        if aura_enabled == 1 {
            msg += "开";
        } else {
            msg += "关";
        }
        log(msg);
    }

    // ---------- GreatSword 远程剑气斩（控制器 SwordQi 状态驱动） ----------
    // 自动演示：开场第 24 帧（处于 Idle）向控制器写 hero_skill 请求，等价按下 Z；
    // 手动按 Z 由控制器 keymap(sword_qi) 直接触发状态 53。本脚本监听状态与 AIR qi_release notify。
    if root != "" && qi_phase == 0 && qi_auto < 0.5 && frame() >= 24 && hero_sid == 0 {
        set_pos("hero_skill", 1.0, 0.0, 0.0);
        qi_auto = 1.0;
        log("[CV] 剑气斩自动演示：向控制器请求 SwordQi（状态 53）");
    }
    if root != "" && qi_phase == 0 && hero_sid == 53 {
        let d = qi_begin(root);
        qi_dx = d[0];
        qi_dz = d[1];
        qi_phase = 1;
        qi_t = 0.0;
        qi_auto = 1.0;
        qi_trail = 0.0;
        let dir_txt = fmt2(qi_dx, qi_dz);
        log("[CV] 控制器进入 SwordQi（状态 53），等待 AIR notify qi_release 释放剑气波 方向=" + dir_txt);
    }
    if qi_phase == 1 {
        qi_t = hero_t;
        if hero_sid != 53 {
            qi_phase = 0;
            qi_t = 0.0;
            log("[CV] SwordQi 被打断，取消剑气释放");
        } else if anim_has_event("qi_release") {
            qi_spawn_wave(root, qi_dx, qi_dz);
            qi_phase = 2;
            qi_t = 0.0;
            qi_trail = 0.0;
        }
    } else if qi_phase == 2 {
        let prev_qi_t = qi_t;
        let upd = qi_tick_fly(qi_dx, qi_dz, dt, qi_t, qi_trail);
        qi_t = upd[0];
        qi_trail = upd[1];
        if prev_qi_t < 0.14 && qi_t >= 0.14 {
            qi_arm_wave(channel_idx);
        }
        if qi_t >= 1.15 {
            qi_end_wave();
            qi_phase = 0;
            qi_t = 0.0;
            qi_trail = 0.0;
        }
    } else if qi_phase == 3 {
        qi_t += dt;
        if qi_t >= 0.42 {
            qi_phase = 0;
            qi_t = 0.0;
        }
    }

    // ---------- 动画 notify → 能量环绕脉冲/开关（刀光改由真实刀刃位移驱动） ----------
    let nf = fx_notify(aura_enabled, aura_pulse);
    aura_enabled = nf[0].to_int();
    aura_pulse = nf[1];
    if aura_pulse > 0.0 {
        aura_pulse -= dt;
        if aura_pulse < 0.0 {
            aura_pulse = 0.0;
        }
    }

    // ---------- Boss 阶段 hitbox（显式激活，验证打 hero） ----------
    if key_pressed("m") && target_idx == 4 {
        combat_reset_hits("target");
        if phase_idx == 0 {
            if combat_activate("target", "swing_p1", "boss_swing") {
                boss_t = 0.25;
                log("[CV] boss 显式 swing_p1 窗口开启");
            }
        } else if combat_activate("target", "swing_p2", "boss_swing") {
            boss_t = 0.35;
            log("[CV] boss 显式 swing_p2 窗口开启");
        }
    }

    // ---------- 同帧显式结算（控制器 motion_step 已更新动作 elapsed/facing；帧末自动结算去重） ----------
    let evs = combat_resolve(dt);
    let ev_str = "";
    for e in evs {
        let line = event_text(e);
        log("[CV] event " + line);
        if ev_str != "" {
            ev_str += " | ";
        }
        ev_str += line;
        if e.attacker == "qi_root" && (e.kind == "hit" || e.kind == "block") {
            // 剑气命中一次即爆裂：收起剑气波网格与判定（避免遮挡目标/爆裂粒子，也避免误伤追赶上来的小人）。
            qi_hit_burst();
            qi_phase = 3;
            qi_t = 0.0;
            qi_trail = 0.0;
        }
        if e.kind == "hit" {
            last_code = 1;
            last_value = e.damage;
            last_guard = e.outgoing_scale;
            last_broken = 0;
        } else if e.kind == "block" {
            last_code = 2;
            last_value = e.guard_after;
            last_guard = e.guard_before;
            if e.guard_broken {
                last_broken = 1;
            } else {
                last_broken = 0;
            }
        } else if e.kind == "notice" {
            last_code = 4;
            last_value = 0.0;
            last_guard = 0.0;
            last_broken = 0;
        }
    }

    // ---------- 绘制刀光 / 能量环绕与 hitbox / hurtbox ----------
    if root != "" {
        let swing_sid = hero_sid == 15 || hero_sid == 16 || hero_sid == 17;
        swing_sid = swing_sid || hero_sid == 45 || hero_sid == 46 || hero_sid == 47;
        swing_sid = swing_sid || hero_sid == 53;
        let ts2 = trail_step(root, trail_phase, trail_t, trail_count, trail_enabled, swing_sid, dt);
        let np = ts2[0].to_int();
        if trail_phase == 0 && np == 1 {
            log("[CV] 刀光跟随刀刃起手");
        }
        if trail_phase == 1 && np == 2 {
            log("[CV] 刀光随武器停摆收尾");
        }
        trail_phase = np;
        trail_t = ts2[1];
        trail_count = ts2[2].to_int();
        aura_phi += dt * 1.9;
        aura_parked = draw_aura(root, aura_enabled == 1, aura_phi, aura_pulse, aura_parked);
    }
    draw_volumes();

    // ---------- HUD ----------
    let weapon = 0.0;
    let h_line = hero_line(root, weapon);
    let ts = combat_state("target");
    let stats = combat_stats();
    let hc = combat_counters(root);
    let tc = combat_counters("target");
    let shield = combat_resource("target", "shield");
    let guard_bar = combat_resource("target", "guard_bar");
    if root != "" {
        weapon = combat_resource(root, "weapon");
        h_line = hero_line(root, weapon);
    }

    let phase_txt = "-";
    if target_idx == 4 {
        if phase_idx == 0 {
            phase_txt = "p1";
        } else {
            phase_txt = "p2";
        }
    }

    let t_line = target_line(target_idx, ts, phase_txt, invuln_flag, shield, guard_bar);
    let e_line = last_event_line(ev_str, last_code, last_value, last_guard, last_broken);
    let all_line = stats_line(stats, hc, tc);
    let f_line = fx_status_line(fx_stats());
    let q_line = qi_line(qi_phase, qi_t, qi_dx, qi_dz);
    let s_line = skill_line(trail_enabled, aura_enabled, trail_phase, trail_count, aura_pulse);

    text_set("cv_hero", h_line);
    text_set("cv_target", t_line);
    text_set("cv_event", e_line);
    text_set("cv_stats", all_line);
    text_set("cv_fx", f_line);
    text_set("cv_qi", q_line);
    text_set("cv_skill", s_line);

    // ---------- 回写隐藏状态 ----------
    set_pos("sys_state", channel_idx.to_float(), target_idx.to_float(), guard_flag.to_float());
    set_pos("sys_timer", phase_idx.to_float(), boss_t, 0.0);
    set_pos("sys_fx", last_code.to_float(), last_value, last_guard);
    set_pos("sys_aux", last_broken.to_float(), invuln_flag.to_float(), fx_demo_done);
    set_pos("sys_qi", qi_phase.to_float(), qi_t, qi_auto);
    set_pos("sys_qi_aux", qi_dx, qi_dz, qi_trail);
    set_pos("sys_view", hide_dbg.to_float(), trail_enabled.to_float(), aura_enabled.to_float());
    set_pos("sys_trail", trail_phase.to_float(), trail_t, trail_count.to_float());
    set_pos("sys_aura", aura_phi, aura_pulse, aura_parked.to_float());
}
