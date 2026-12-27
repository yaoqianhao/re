// M2 动作运动模板人眼验证样例脚本（键鼠 + 手柄通用）
//
// 目标：只用 `motion_*` API 驱动一个最小可见角色，配合 `assets/motion/motion_verify_hero.json`
// 在固定俯视镜头下逐项肉眼验证：
//   - 移动分档（walk / run / sprint）、加减速、朝向追踪；
//   - 跳跃（起跳/落地、空中控制）、外力推挤（external）；
//   - 动作：闪避（Velocity+freeze 定时取消）、滑铲、三段连招
//     （strike_a 曲线驱动 / strike_b 距离驱动 / spin 曲线驱动；complete/freeze 取消策略）；
//   - notify cue 冲量（`Clip|shove`，经 motion_step.notifies 注入）；
//   - 碰撞门类：Solid 方块/台阶/墙、频道闸门（红/蓝）、Sensor 踏板；
//   - 频道/光学可见性：切频道时对应颜色闸门显现并可碰撞，切走即隐藏且可穿过；
//   - 属性模型：切换 mass/strength 预设，HUD 显示 accel/knockback/outgoing 缩放；
//   - C15 骨骼姿态端口 + 骨骼级接触：手臂上的 `hand_r` 骨骼探针碰到实体墙时 HUD/日志上报接触。
//
// 约定：隐藏节点 `sys_state = [频道序号, 属性预设序号, 连招步]`，
//       `sys_timer = [动作剩余秒, 连招窗口秒, 是否持续型动作(1/0)]`（Rhai 函数内无法读顶层变量）。

fn channel_list() {
    ["default", "red", "blue"]
}

fn channel_desc(idx) {
    if idx == 1 {
        return "红(red)";
    }
    if idx == 2 {
        return "蓝(blue)";
    }
    "默认(default)"
}

fn attr_presets() {
    [
        #{ name: "均衡", mass: 1.0, strength: 1.0 },
        #{ name: "重装", mass: 2.0, strength: 2.0 },
        #{ name: "敏捷", mass: 0.5, strength: 2.0 },
    ]
}

fn apply_channel(idx) {
    let ch = channel_list()[idx];
    motion_set_channels("hero", [ch]);
    motion_set_view_channels("hero", [ch]);
}

fn apply_attrs(idx) {
    let p = attr_presets()[idx];
    motion_set_attributes("hero", p.mass, p.strength);
}

fn clampf(v, lo, hi) {
    if v < lo {
        return lo;
    }
    if v > hi {
        return hi;
    }
    v
}

fn axis_value(neg_key, pos_key, neg_pad, pos_pad, pad_name) {
    let v = 0.0;
    if key_down(neg_key) || pad_down(neg_pad) {
        v -= 1.0;
    }
    if key_down(pos_key) || pad_down(pos_pad) {
        v += 1.0;
    }
    if pad_name != "" {
        v += pad_axis(pad_name);
    }
    v = clampf(v, -1.0, 1.0);
    if v > -0.15 && v < 0.15 {
        v = 0.0;
    }
    v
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

fn action_text(o) {
    if type_of(o.action) != "map" {
        return "无";
    }
    let a = o.action;
    let s = a.id + " " + a.elapsed.to_string() + "s";
    if a.duration > 1000.0 {
        s += " (持续/由脚本定时取消)";
    } else {
        s += "/" + a.duration.to_string() + "s";
    }
    if a.finished {
        s += " [完成]";
    }
    if a.cancelled {
        s += " [取消]";
    }
    s
}

fn skeletal_text(o) {
    if o.skeletal_contacts.len() == 0 {
        return "无";
    }
    let s = "";
    for c in o.skeletal_contacts {
        if s != "" {
            s += " ; ";
        }
        s += c.bone + "/" + c.kind + " pen=" + c.penetration.to_string();
    }
    s
}

fn event_line(e) {
    let line = "[MV] event " + e.kind;
    if e.kind == "bone_contact" || e.kind == "bone_contact_end" {
        line += " bone=" + e.bone + " node=" + e.node.to_string() + " body=" + e.body.to_string();
    }
    if e.kind == "sensor_enter" || e.kind == "sensor_exit" {
        line += " node=" + e.node.to_string();
    }
    if e.kind == "depenetrated" {
        line += " dist=" + e.distance.to_string();
    }
    if e.kind == "channel_changed" {
        line += " channels=" + arr_text(e.channels);
    }
    line
}

fn on_start() {
    let ok = motion_create("hero", "motion_verify_hero");
    log("[MV] motion_create => " + ok.to_string());
    motion_teleport("hero", 0.0, 0.0, -4.5, 0.0);
    set_pos("sys_state", 0.0, 0.0, 0.0);
    set_pos("sys_timer", 0.0, 0.0, 0.0);
    set_rot("hero", 0.0, 0.0, 0.0);
    apply_channel(0);
    apply_attrs(0);
    // 预热一帧稳态（零位移），随后每帧正常推进。
    motion_step("hero", #{ dt: 0.001, tier: "none" });

    camera(0.0, 10.0, -15.5, 0.5, 0.8, 0.5);

    text_add(
        "mv_title",
        "M2 动作运动模板验证场 · 手柄/键盘操控（固定镜头）",
        20.0,
        14.0,
        16.0,
        1.0,
        0.92,
        0.68,
    );
    text_add(
        "mv_keys",
        "移动 WASD/左摇杆 · 跑 Shift/RB · 冲刺 V/LS · 跳 J/A · 闪 K/B · 滑铲 C/LB · 连招 U/X/鼠标左 · 冲量 R/Y · 外力 G/Back · 切频道 Q/Z 或十字键→/← · 属性 T/十字键↓ · 复位 0",
        20.0,
        38.0,
        13.0,
        0.62,
        0.70,
        0.82,
    );
    text_add("mv_state", "", 20.0, 64.0, 15.0, 0.72, 0.95, 0.80);
    text_add("mv_action", "", 20.0, 88.0, 15.0, 0.70, 0.88, 1.0);
    text_add("mv_channel", "", 20.0, 112.0, 15.0, 0.95, 0.78, 0.55);
    text_add("mv_skel", "", 20.0, 136.0, 15.0, 1.0, 0.72, 0.45);
    text_add("mv_attr", "", 20.0, 160.0, 14.0, 0.76, 0.85, 0.98);
    text_add("mv_events", "", 20.0, 184.0, 14.0, 0.62, 0.70, 0.82);
    log("[MV] 就绪：移动 / 跑 / 冲刺 / 跳 / 闪 / 滑铲 / 连招 / 冲量 / 外力 / 频道 / 属性 / 骨骼接触");
}

fn on_update(dt) {
    let st = get_pos("sys_state");
    let tm = get_pos("sys_timer");
    let chan_idx = st[0].to_int();
    let attr_idx = st[1].to_int();
    let combo_step = st[2].to_int();
    if chan_idx < 0 || chan_idx > 2 {
        chan_idx = 0;
    }
    if attr_idx < 0 || attr_idx > 2 {
        attr_idx = 0;
    }
    if combo_step < 0 || combo_step > 2 {
        combo_step = 0;
    }
    let act_timer = tm[0];
    let combo_timer = tm[1];
    let endless = tm[2].to_int();

    // ---------- 输入（键盘 + 手柄）----------
    // 固定镜头在 -Z 看向 +Z：屏幕右 = 世界 -X、屏幕前 = 世界 +Z
    // （D/右摇杆正向 -> 世界 -X；W/前 -> 世界 +Z）。
    let screen_x = axis_value("a", "d", "left", "right", "left_x");
    let screen_y = axis_value("s", "w", "down", "up", "left_y");
    let ix = -screen_x;
    let iy = screen_y;
    let moving = ix != 0.0 || iy != 0.0;
    if moving {
        let len = sqrt(ix * ix + iy * iy);
        if len > 1.0 {
            ix /= len;
            iy /= len;
        }
    }

    let sprint = key_down("v") || pad_down("ls");
    let run = key_down("left_shift") || pad_down("rb");
    let tier = "none";
    if moving {
        tier = "walk";
        if run {
            tier = "run";
        }
        if sprint {
            tier = "sprint";
        }
    }

    let jump_p = key_pressed("j") || pad_pressed("a");
    let dodge_p = key_pressed("k") || pad_pressed("b");
    let slide_p = key_pressed("c") || pad_pressed("lb");
    let attack_p = key_pressed("u") || mouse_pressed("left") || pad_pressed("x");
    let shove_p = key_pressed("r") || pad_pressed("y");
    let push_p = key_pressed("g") || pad_pressed("back");
    let chan_next = key_pressed("q") || pad_pressed("right");
    let chan_prev = key_pressed("z") || pad_pressed("left");
    let attr_next = key_pressed("t") || pad_pressed("down");
    let reset_p = key_pressed("0");

    // ---------- 频道 / 属性 / 复位 ----------
    if chan_next || chan_prev {
        if chan_next {
            chan_idx = (chan_idx + 1) % 3;
        } else {
            chan_idx = (chan_idx + 2) % 3;
        }
        apply_channel(chan_idx);
        log("[MV] 频道 -> " + channel_desc(chan_idx));
    }
    if attr_next {
        attr_idx = (attr_idx + 1) % 3;
        apply_attrs(attr_idx);
        let p = attr_presets()[attr_idx];
        log("[MV] 属性 -> " + p.name + " (mass=" + p.mass.to_string() + ", strength=" + p.strength.to_string() + ")");
    }
    if reset_p {
        motion_teleport("hero", 0.0, 0.0, -4.5, 0.0);
        act_timer = 0.0;
        combo_timer = 0.0;
        combo_step = 0;
        endless = 0;
        log("[MV] 复位到起点");
    }

    // ---------- 计时器与连招窗口 ----------
    combo_timer -= dt;
    if combo_timer <= 0.0 {
        combo_timer = 0.0;
        combo_step = 0;
    }

    let do_cancel = false;
    if act_timer > 0.0 {
        let was_endless = endless == 1;
        act_timer -= dt;
        if act_timer <= 0.0 {
            act_timer = 0.0;
            if was_endless {
                do_cancel = true;
            }
            endless = 0;
        }
    }

    // ---------- 朝向与动作请求 ----------
    let ms = motion_state("hero");
    let facing = ms.facing_deg;
    let rad = facing * 0.0174532925199433;
    let fx = sin(rad);
    let fz = cos(rad);
    let adx = fx;
    let adz = fz;
    if moving {
        adx = ix;
        adz = iy;
    }

    let req_action = "";
    let req_timer = 0.0;
    let req_endless = 0;
    if dodge_p {
        req_action = "dodge";
        req_timer = 0.28;
        req_endless = 1;
    } else if slide_p {
        req_action = "slide";
        req_timer = 0.55;
        req_endless = 1;
    } else if attack_p {
        if combo_step == 0 {
            req_action = "strike_a";
            req_timer = 0.45;
        } else if combo_step == 1 {
            req_action = "strike_b";
            req_timer = 0.35;
        } else {
            req_action = "spin";
            req_timer = 0.70;
        }
        combo_step = (combo_step + 1) % 3;
        combo_timer = 1.5;
        req_endless = 0;
    }
    if req_action != "" {
        do_cancel = false;
        act_timer = req_timer;
        endless = req_endless;
    }

    // ---------- 外力（G / 手柄 Back）----------
    if push_p {
        motion_push_external("hero", fx * 3.0, 0.0, fz * 3.0);
        log("[MV] 外力推送 -> 前方 3.0 m/s");
    }

    // ---------- 组装命令 ----------
    let cmd = #{ dt: dt, wish_x: ix, wish_z: iy, tier: tier };
    if jump_p {
        cmd.jump = true;
    }
    if req_action != "" {
        cmd.action = req_action;
        cmd.action_dir_x = adx;
        cmd.action_dir_z = adz;
    }
    if do_cancel {
        cmd.cancel_action = true;
    }
    if shove_p {
        cmd.notifies = [#{ clip: "Clip", frame: frame(), name: "shove" }];
    }

    let o = motion_step("hero", cmd);

    // ---------- 写回场景根（script 模式；host 模式由装配层代写）----------
    if o.ok && o.writeback_mode == "script" {
        set_pos("hero", o.feet[0], o.feet[1], o.feet[2]);
        set_rot("hero", 0.0, o.facing_deg, 0.0);
    }

    // ---------- 隐藏节点状态回写 ----------
    set_pos("sys_state", chan_idx.to_float(), attr_idx.to_float(), combo_step.to_float());
    set_pos("sys_timer", act_timer, combo_timer, endless.to_float());

    // ---------- 事件日志 ----------
    let ev_text = "";
    for e in o.events {
        log(event_line(e));
        if ev_text != "" {
            ev_text += " | ";
        }
        ev_text += e.kind;
        if e.kind == "bone_contact" || e.kind == "bone_contact_end" {
            ev_text += "(" + e.bone + ")";
        }
    }
    if ev_text == "" && o.blocked {
        ev_text = "blocked";
    }

    // ---------- HUD ----------
    let st_all = motion_stats();
    let p = attr_presets()[attr_idx];
    let eff = o.attributes_eff;
    let feet = o.feet;

    let s1 = "位置=(" + feet[0].to_string() + ", " + feet[1].to_string() + ", " + feet[2].to_string() + ")";
    s1 += "  速度=" + o.speed.to_string() + "  竖直=" + o.vertical_speed.to_string();
    s1 += "  落地=" + o.grounded.to_string() + "  档位=" + tier;
    s1 += "  阻挡=" + o.blocked.to_string() + "  台阶=" + o.step_up.to_string();
    s1 += "  写回=" + o.writeback_mode;
    text_set("mv_state", s1);

    let s2 = "动作: " + action_text(o);
    s2 += "  连招下一段步=" + combo_step.to_string() + "  窗口=" + combo_timer.to_string() + "s";
    s2 += "  动作取消累计=" + st_all.action_cancels.to_string();
    text_set("mv_action", s2);

    let s3 = "碰撞频道=[" + arr_text(o.channels) + "]  视野频道=[" + arr_text(o.view_channels) + "]";
    s3 += "  Sensor=[" + o.sensors.len().to_string() + "]";
    s3 += "  频道切换累计=" + st_all.channel_switches.to_string();
    s3 += "  红/蓝闸门仅在同频道时显现且阻挡，切走即隐藏可穿过";
    text_set("mv_channel", s3);

    let s4 = "骨骼接触=[" + skeletal_text(o) + "]  修正=(" + o.skeletal_correction[0].to_string();
    s4 += ", " + o.skeletal_correction[1].to_string() + ", " + o.skeletal_correction[2].to_string() + ")";
    s4 += "  | 统计 contacts=" + st_all.skeletal_contacts.to_string();
    s4 += " corrections=" + st_all.skeletal_corrections.to_string();
    s4 += " missing=" + st_all.skeletal_missing_bones.to_string();
    s4 += " physics_skips=" + st_all.skeletal_physics_skips.to_string();
    text_set("mv_skel", s4);

    let s5 = "属性预设=" + p.name + "(mass=" + p.mass.to_string() + ", strength=" + p.strength.to_string() + ")";
    s5 += "  缩放 accel=" + eff.accel_scale.to_string();
    s5 += " knockback=" + eff.knockback_scale.to_string();
    s5 += " outgoing=" + eff.outgoing_scale.to_string();
    s5 += " jump=" + eff.jump_scale.to_string();
    s5 += "  | steps=" + st_all.steps.to_string();
    s5 += " blocked=" + st_all.blocked.to_string();
    s5 += " step_ups=" + st_all.step_ups.to_string();
    s5 += " jumps=" + st_all.jumps.to_string();
    s5 += " cues=" + st_all.cues_applied.to_string() + "/" + st_all.cues_rejected.to_string();
    text_set("mv_attr", s5);

    let s6 = "本帧事件: " + ev_text;
    s6 += "   | 跳跃=" + o.jump.phase + "  已跳=" + st_all.jumps.to_string();
    s6 += "   | Q/Z 切频道 · T 切属性 · 0 复位 · R 冲量 · G/Back 外力";
    text_set("mv_events", s6);
}
