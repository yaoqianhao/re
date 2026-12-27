// GreatSword 动作包人眼验证场脚本（键鼠 + 手柄）
//
// 在 motion_verify 的基础上：
//   - 角色使用真实 GreatSword AIR 动作包（WeaponMaster_GreatSword.air.bin），动画随运动档位/
//     动作/跳跃切换并按 `anim_rate_hint` 等价的速率动态加减速；
//   - 属性模型已接入（模板 greatsword_verify_hero.json 开启 attribute_model），
//     HUD 实时显示当前预设 mass/strength 与 accel/knockback/outgoing 缩放；
//   - 场景含多类碰撞对象（SOLID / CHANNEL 红/蓝 / SENSOR / NONE / 共享 *），
//     每个对象上方用固定相机投影的 HUD 文本显示其 channel 与视野可见状态；
//   - 碰撞频道与视野频道独立切换，可验证「同频道阻挡/异频道穿透」与「视野可见/隐藏」解耦。
//
// 固定相机约定（与 scene 的 camera 一致）：位置 (0,11,-16) 看向 (0.5,0.9,0.4)，垂直 FOV 45°。
// 该朝向屏幕右方 = 世界 -X，屏幕前方 = 世界 +Z；输入按此映射：
//   屏幕右 D/右摇杆正向 -> 世界 -X；屏幕上 W -> 世界 +Z。
//
// 隐藏节点：
//   sys_a = [碰撞频道序号 0..2, 视野频道序号 0..2, 属性预设序号 0..3]
//   sys_b = [动作剩余秒, 连招窗口秒, 是否持续型动作(1/0)]
//   sys_c = [连招步 0..2, 当前动画代码, 保留]

fn channel_list() {
    ["default", "red", "blue"]
}

fn channel_desc(idx) {
    if idx == 1 {
        return "red";
    }
    if idx == 2 {
        return "blue";
    }
    "default"
}

fn view_mask(idx) {
    if idx == 1 {
        return ["default", "red"];
    }
    if idx == 2 {
        return ["default", "blue"];
    }
    ["default"]
}

fn attr_presets() {
    [
        #{ name: "均衡", mass: 1.0, strength: 1.0, note: "基准" },
        #{ name: "重装", mass: 2.0, strength: 1.0, note: "慢/更难被推" },
        #{ name: "强力", mass: 1.0, strength: 2.0, note: "快/冲量更强" },
        #{ name: "敏捷", mass: 0.5, strength: 1.0, note: "快/易被推" },
    ]
}

fn apply_channel(root, idx) {
    motion_set_channels(root, [channel_desc(idx)]);
}

fn apply_view(root, idx) {
    motion_set_view_channels(root, view_mask(idx));
}

fn apply_attrs(root, idx) {
    let p = attr_presets()[idx];
    motion_set_attributes(root, p.mass, p.strength);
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

fn absf(v) {
    if v < 0.0 {
        return -v;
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

fn asset_prefix() {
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

// ---------------- 动画映射 ----------------

fn action_anim(id) {
    if id == "dodge_f" {
        return #{ code: 6, clip: "Dodge_F" };
    }
    if id == "dodge_b" {
        return #{ code: 7, clip: "Dodge_B" };
    }
    if id == "dodge_l" {
        return #{ code: 8, clip: "Dodge_L" };
    }
    if id == "dodge_r" {
        return #{ code: 9, clip: "Dodge_R" };
    }
    if id == "slide_f" {
        return #{ code: 10, clip: "Slide_F" };
    }
    if id == "slide_b" {
        return #{ code: 11, clip: "Slide_B" };
    }
    if id == "slide_l" {
        return #{ code: 12, clip: "Slide_L" };
    }
    if id == "slide_r" {
        return #{ code: 13, clip: "Slide_R" };
    }
    if id == "combo_01" {
        return #{ code: 14, clip: "Combo_Attack01" };
    }
    if id == "combo_02" {
        return #{ code: 15, clip: "Combo_Attack02" };
    }
    if id == "combo_03" {
        return #{ code: 16, clip: "Combo_Attack03" };
    }
    #{ code: 0, clip: "" }
}

fn loco_anim(tier, speed) {
    if tier == "sprint" {
        return #{ code: 4, clip: "Common_Sprint", looping: true, rate: clampf(speed / 10.76, 0.05, 2.5) };
    }
    if tier == "run" {
        return #{ code: 3, clip: "Common_Run_Loop", looping: true, rate: clampf(speed / 4.95, 0.05, 2.5) };
    }
    if tier == "walk" || speed > 0.35 {
        return #{ code: 2, clip: "Common_Walk_Loop", looping: true, rate: clampf(speed / 2.18, 0.05, 2.5) };
    }
    #{ code: 1, clip: "Common_Idle", looping: true, rate: 1.0 }
}

fn choose_anim(o, tier) {
    if type_of(o.action) == "map" {
        let a = action_anim(o.action.id);
        if a.code > 0 {
            return #{ code: a.code, clip: a.clip, looping: false, rate: 1.0 };
        }
    }
    if !o.grounded {
        return #{ code: 5, clip: "Common_Jump_Loop", looping: true, rate: 1.0 };
    }
    loco_anim(tier, o.speed)
}

/// 连招三段与动画剪辑时长一一对应（与 GreatSword 控制器 combo_durs 一致）。
fn combo_pick(step) {
    if step == 0 {
        return #{ id: "combo_01", timer: 0.88 };
    }
    if step == 1 {
        return #{ id: "combo_02", timer: 0.922 };
    }
    #{ id: "combo_03", timer: 2.708 }
}

fn action_text(o) {
    if type_of(o.action) != "map" {
        return "无";
    }
    let a = o.action;
    let s = a.id + " " + a.elapsed.to_string() + "s";
    if a.duration <= 0.0 {
        s += " (持续/脚本定时取消)";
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

// ---------------- 对象上方 channel 标签（固定相机投影） ----------------

fn cam_eye() {
    [0.0, 11.0, -16.0]
}

fn cam_target() {
    [0.5, 0.9, 0.4]
}

fn project_point(p) {
    let e = cam_eye();
    let t = cam_target();
    let vx = p[0] - e[0];
    let vy = p[1] - e[1];
    let vz = p[2] - e[2];
    let fx = t[0] - e[0];
    let fy = t[1] - e[1];
    let fz = t[2] - e[2];
    let fl = sqrt(fx * fx + fy * fy + fz * fz);
    fx /= fl;
    fy /= fl;
    fz /= fl;
    // right = normalize(cross(forward, up))，up=(0,1,0)
    let rx = -fz;
    let rz = fx;
    let rl = sqrt(rx * rx + rz * rz);
    rx /= rl;
    rz /= rl;
    // up2 = cross(right, forward)
    let ux = -rz * fy;
    let uy = rz * fx - rx * fz;
    let uz = rx * fy;
    let depth = vx * fx + vy * fy + vz * fz;
    if depth <= 0.05 {
        return [-1000.0, -1000.0];
    }
    let px = vx * rx + vz * rz;
    let py = vx * ux + vy * uy + vz * uz;
    let w = screen_width();
    let h = screen_height();
    if w <= 1.0 || h <= 1.0 {
        return [-1000.0, -1000.0];
    }
    let aspect = w / h;
    // fov_y = 45°：tan(22.5°)
    let th = 0.41421356237309503;
    let ndc_x = px / (depth * th * aspect);
    let ndc_y = py / (depth * th);
    let sx = (ndc_x * 0.5 + 0.5) * w;
    let sy = (0.5 - ndc_y * 0.5) * h;
    [sx, sy]
}

fn label_specs() {
    [
        #{ id: "gl_wall", base: "实体墙 SOLID | 碰撞: solid | 显示: *", pos: [0.0, 2.75, 1.5], col: [0.95, 0.95, 0.95], gate: 0 },
        #{ id: "gl_step", base: "台阶25cm SOLID | 碰撞: solid | 显示: *", pos: [0.0, 1.15, -1.8], col: [0.68, 0.92, 0.68], gate: 0 },
        #{ id: "gl_red", base: "红门 CHANNEL | 碰撞: red | 显示: red", pos: [-4.8, 2.15, 1.0], col: [1.0, 0.48, 0.48], gate: 1 },
        #{ id: "gl_blue", base: "蓝门 CHANNEL | 碰撞: blue | 显示: blue", pos: [-4.8, 2.55, -2.5], col: [0.5, 0.74, 1.0], gate: 2 },
        #{ id: "gl_sensor", base: "踏板 SENSOR | 碰撞: sensor(default) | 显示: default", pos: [3.6, 0.45, 0.6], col: [0.45, 0.95, 0.55], gate: 0 },
        #{ id: "gl_none", base: "可穿柱 NONE | 碰撞: none | 显示: default", pos: [4.7, 2.85, -1.6], col: [1.0, 0.88, 0.35], gate: 0 },
        #{ id: "gl_shared", base: "共享柱 SOLID | 碰撞: solid | 显示: *", pos: [1.8, 2.55, 2.8], col: [0.86, 0.64, 0.98], gate: 0 },
    ]
}

fn init_labels() {
    let specs = label_specs();
    for s in specs {
        let c = s.col;
        text_add(s.id, s.base, 0.0, 0.0, 13.0, c[0], c[1], c[2]);
    }
}

fn update_labels(view_idx) {
    let specs = label_specs();
    for s in specs {
        let visible = true;
        if s.gate != 0 && s.gate != view_idx {
            visible = false;
        }
        let text = s.base;
        if visible {
            text += "  [当前视野: 可见]";
        } else {
            text += "  [当前视野: 隐藏]";
        }
        text_set(s.id, text);
        let alpha = 0.32;
        if visible {
            alpha = 1.0;
        }
        text_set_alpha(s.id, alpha);
        let sp = project_point(s.pos);
        if sp[0] < -500.0 {
            text_set_visible(s.id, false);
        } else {
            text_set_visible(s.id, true);
            let w = text_width(text, 13.0);
            let h = text_height(text, 13.0);
            text_set_pos(s.id, sp[0] - w * 0.5, sp[1] - h);
        }
    }
}

// ---------------- 事件与 HUD ----------------

fn event_line(e) {
    let line = "[GV] event " + e.kind;
    if e.kind == "sensor_enter" || e.kind == "sensor_exit" {
        line += " node=" + e.node.to_string();
    }
    if e.kind == "bone_contact" || e.kind == "bone_contact_end" {
        line += " bone=" + e.bone + " node=" + e.node.to_string();
    }
    if e.kind == "depenetrated" {
        line += " dist=" + e.distance.to_string();
    }
    if e.kind == "channel_changed" {
        line += " channels=" + arr_text(e.channels);
    }
    line
}

fn update_hud(o, st_all, active_idx, view_idx, attr_idx, tier, anim_code, ev_text, ix, iy, act_timer, combo_step, combo_timer, active_prio, combo_queued) {
    let p = attr_presets()[attr_idx];
    let eff = o.attributes_eff;
    let feet = o.feet;

    let vis_red = "隐藏";
    if view_idx == 1 {
        vis_red = "可见";
    }
    let vis_blue = "隐藏";
    if view_idx == 2 {
        vis_blue = "可见";
    }
    let s_now = "当前状态 | 碰撞频道: " + channel_desc(active_idx);
    s_now += " | 视野频道: " + channel_desc(view_idx) + " (红门:" + vis_red + " 蓝门:" + vis_blue + ")";
    s_now += " | 属性预设: " + p.name + " (mass " + p.mass.to_string() + "/strength " + p.strength.to_string() + ")";
    s_now += " | 档位: " + tier;
    text_set("gv_now", s_now);

    let s_attr = "属性预设: " + p.name + " (" + p.note + ")  mass=" + p.mass.to_string();
    s_attr += " strength=" + p.strength.to_string();
    s_attr += "  =>  accel_scale=" + eff.accel_scale.to_string();
    s_attr += "  knockback_scale=" + eff.knockback_scale.to_string();
    s_attr += "  outgoing_scale=" + eff.outgoing_scale.to_string();
    s_attr += "  jump_scale=" + eff.jump_scale.to_string() + " (跳高=jump_scale²)";
    text_set("gv_attr", s_attr);

    let s_state = "位置=(" + feet[0].to_string() + ", " + feet[1].to_string() + ", " + feet[2].to_string() + ")";
    s_state += "  输入=(" + ix.to_string() + ", " + iy.to_string() + ")";
    s_state += "  速度=" + o.speed.to_string() + "  竖直=" + o.vertical_speed.to_string();
    s_state += "  落地=" + o.grounded.to_string() + "  档位=" + tier;
    s_state += "  阻挡=" + o.blocked.to_string() + "  台阶=" + o.step_up.to_string();
    s_state += "  写回=" + o.writeback_mode;
    let clip_name = anim_clip("");
    if clip_name == "" {
        clip_name = "-";
    }
    s_state += "  动画=" + clip_name;
    text_set("gv_state", s_state);

    let s_act = "动作: " + action_text(o);
    s_act += "  剩余计时=" + act_timer.to_string() + "s";
    s_act += "  优先级=" + active_prio.to_string() + "(0无/1连招/2滑铲/3闪避)";
    s_act += "  连招缓冲=" + combo_queued.to_string();
    s_act += "  连招下一段=" + combo_step.to_string() + "/3  窗口=" + combo_timer.to_string() + "s";
    s_act += "  取消累计=" + st_all.action_cancels.to_string();
    s_act += "  跳跃累计=" + st_all.jumps.to_string();
    s_act += "  cue 成功/拒绝=" + st_all.cues_applied.to_string() + "/" + st_all.cues_rejected.to_string();
    text_set("gv_action", s_act);

    let s_ch = "碰撞频道=[" + arr_text(o.channels) + "]  视野频道=[" + arr_text(o.view_channels) + "]";
    s_ch += "  频道切换累计=" + st_all.channel_switches.to_string();
    s_ch += "  | 碰撞频道决定阻挡，视野频道只决定对象是否可见";
    text_set("gv_chan", s_ch);

    let s_col = "碰撞: 阻挡次数=" + st_all.blocked.to_string();
    s_col += "  台阶次数=" + st_all.step_ups.to_string();
    s_col += "  Sensor=[" + o.sensors.len().to_string() + "]";
    s_col += "  overlap_stuck=" + st_all.overlap_stuck_frames.to_string();
    s_col += "  steps=" + st_all.steps.to_string();
    s_col += "  | 红/蓝门: 同碰撞频道阻挡；视野频道决定显现";
    text_set("gv_collision", s_col);

    let s_ev = "本帧事件: " + ev_text;
    text_set("gv_events", s_ev);
}

// ---------------- 入口 ----------------

fn on_start() {
    let root = asset_prefix();
    log("[GV] asset_root=" + root);
    if root == "" {
        log("[GV] 未找到 AIR 资产实例，脚本退出");
        return;
    }
    let ok = motion_create(root, "greatsword_verify_hero");
    log("[GV] motion_create => " + ok.to_string());
    motion_teleport(root, 0.0, 0.0, -4.5, 0.0);
    set_rot(root, 0.0, 0.0, 0.0);
    apply_channel(root, 0);
    apply_view(root, 0);
    apply_attrs(root, 0);
    set_pos("sys_a", 0.0, 0.0, 0.0);
    set_pos("sys_b", 0.0, 0.0, 0.0);
    set_pos("sys_c", 0.0, 1.0, 0.0);
    // 预热一帧 + 初始动画（Common_Idle，代码 1）
    motion_step(root, #{ dt: 0.001, tier: "none" });
    set_anim_clip_fade("", "Common_Idle", 0.0);
    set_anim_looping("", true);
    set_anim_speed("", 1.0);

    camera(0.0, 11.0, -16.0, 0.5, 0.9, 0.4);
    fov(45.0);

    text_add("gv_title", "GreatSword 动作包验证场 · 属性模型 / 碰撞频道 / 视野频道 / 对象 channel 标签", 20.0, 8.0, 16.0, 1.0, 0.92, 0.68);
    text_add("gv_now", "", 20.0, 28.0, 17.0, 1.0, 0.95, 0.52);
    text_add("gv_keys1", "移动 WASD/左摇杆 · 跑 Shift/RB · 冲刺 V/LS · 跳 J/A · 闪 K/B · 滑铲 C/LB · 连招 U/X/鼠标左 · 冲量 R/Y · 外力 G/Back", 20.0, 50.0, 13.0, 0.62, 0.70, 0.82);
    text_add("gv_keys2", "切碰撞频道 Q/Z 或十字键→/← · 切视野频道 B/N 或 RS/Start · 切属性 T 或十字键↓ · 复位 0（回起点并重置频道/属性）", 20.0, 68.0, 13.0, 0.62, 0.70, 0.82);
    text_add("gv_keys3", "连招规则：左键只做预输入，当前连招/滑铲动画播完才接续下一段；打断优先级 闪避(3) > 滑铲(2) > 连招(1)，仅更高优先级可打断；撞墙自动打断", 20.0, 86.0, 12.0, 0.95, 0.82, 0.55);
    text_add("gv_attr", "", 20.0, 108.0, 15.0, 0.76, 0.88, 1.0);
    text_add("gv_state", "", 20.0, 128.0, 14.0, 0.72, 0.95, 0.80);
    text_add("gv_action", "", 20.0, 148.0, 14.0, 0.70, 0.88, 1.0);
    text_add("gv_chan", "", 20.0, 168.0, 14.0, 0.95, 0.78, 0.55);
    text_add("gv_collision", "", 20.0, 188.0, 14.0, 0.95, 0.70, 0.55);
    text_add("gv_events", "", 20.0, 208.0, 13.0, 0.62, 0.70, 0.82);
    init_labels();
    update_labels(0);
    log("[GV] 就绪：GreatSword 动作包 + 属性模型 + 碰撞对象/频道标签 + 视野频道");
}

fn on_update(dt) {
    let root = asset_prefix();
    if root == "" {
        return;
    }
    let sa = get_pos("sys_a");
    let sb = get_pos("sys_b");
    let sc = get_pos("sys_c");
    let active_idx = sa[0].to_int();
    let view_idx = sa[1].to_int();
    let attr_idx = sa[2].to_int();
    if active_idx < 0 || active_idx > 2 {
        active_idx = 0;
    }
    if view_idx < 0 || view_idx > 2 {
        view_idx = 0;
    }
    if attr_idx < 0 || attr_idx > 3 {
        attr_idx = 0;
    }
    let act_timer = sb[0];
    let combo_timer = sb[1];
    let active_prio = sb[2].to_int();
    let combo_step = sc[0].to_int();
    let prev_anim = sc[1].to_int();
    let combo_queued = sc[2].to_int();
    if combo_step < 0 || combo_step > 2 {
        combo_step = 0;
    }
    if combo_queued < 0 || combo_queued > 1 {
        combo_queued = 0;
    }
    if active_prio < 0 || active_prio > 3 {
        active_prio = 0;
    }

    // ---------- 输入（屏幕右 = 世界 -X，屏幕前 = 世界 +Z） ----------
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
    let view_next = key_pressed("b") || pad_pressed("rs");
    let view_prev = key_pressed("n") || pad_pressed("start");
    let attr_next = key_pressed("t") || pad_pressed("down");
    let reset_p = key_pressed("0");

    // ---------- 频道 / 视野 / 属性 / 复位 ----------
    if chan_next || chan_prev {
        if chan_next {
            active_idx = (active_idx + 1) % 3;
        } else {
            active_idx = (active_idx + 2) % 3;
        }
        apply_channel(root, active_idx);
        log("[GV] 碰撞频道 -> " + channel_desc(active_idx));
    }
    if view_next || view_prev {
        if view_next {
            view_idx = (view_idx + 1) % 3;
        } else {
            view_idx = (view_idx + 2) % 3;
        }
        apply_view(root, view_idx);
        log("[GV] 视野频道 -> " + arr_text(view_mask(view_idx)));
    }
    if attr_next {
        attr_idx = (attr_idx + 1) % 4;
        apply_attrs(root, attr_idx);
        let p = attr_presets()[attr_idx];
        log("[GV] 属性 -> " + p.name + " (mass=" + p.mass.to_string() + ", strength=" + p.strength.to_string() + ")");
    }
    if reset_p {
        motion_teleport(root, 0.0, 0.0, -4.5, 0.0);
        active_idx = 0;
        view_idx = 0;
        attr_idx = 0;
        apply_channel(root, 0);
        apply_view(root, 0);
        apply_attrs(root, 0);
        act_timer = 0.0;
        combo_timer = 0.0;
        combo_step = 0;
        combo_queued = 0;
        active_prio = 0;
        log("[GV] 复位：回到起点并重置 碰撞=default / 视野=default / 属性=均衡");
    }

    // ---------- 连招窗口 / 动作计时 ----------
    // 连招窗口仅在无动作进行时倒数：上一段播完后留出接续时间。
    if act_timer <= 0.0 {
        combo_timer -= dt;
        if combo_timer <= 0.0 {
            combo_timer = 0.0;
            combo_step = 0;
            combo_queued = 0;
        }
    }

    let do_cancel = false;
    let active_ending = false;
    if act_timer > 0.0 {
        act_timer -= dt;
        if act_timer <= 0.0 {
            act_timer = 0.0;
            active_ending = true;
            active_prio = 0;
        }
    }

    // ---------- 朝向 / 方向动作选择 ----------
    let ms = motion_state(root);
    let facing = ms.facing_deg;
    let rad = facing * 0.0174532925199433;
    let fx = sin(rad);
    let fz = cos(rad);
    let rx = cos(rad);
    let rz = -sin(rad);
    // 攻击默认朝当前面向突进；闪避/滑铲无方向输入时默认后撤（动画与位移方向一致：_b = 朝向反方向）。
    let adx = fx;
    let adz = fz;
    let dir_suffix = "b";
    if moving {
        adx = ix;
        adz = iy;
        let df = adx * fx + adz * fz;
        let dr = adx * rx + adz * rz;
        if absf(dr) > absf(df) {
            if dr > 0.0 {
                dir_suffix = "r";
            } else {
                dir_suffix = "l";
            }
        } else if df >= 0.0 {
            dir_suffix = "f";
        }
    }

    let req_action = "";
    let req_timer = 0.0;
    let req_prio = 0;
    let req_dx = adx;
    let req_dz = adz;
    let started_by_input = false;

    // 动作打断优先级：闪避(3) > 滑铲(2) > 连招(1)。只有更高优先级才能打断当前动作。
    // 连招的每次攻击输入：无动作→立即出招；处于连招/滑铲中→只做预输入缓冲，
    // 等当前动画整段播完后才无缝接续下一段；处于闪避中→忽略。连招之间永不跳段。
    if dodge_p {
        if active_prio < 3 {
            req_action = "dodge_" + dir_suffix;
            req_timer = 1.25;
            req_prio = 3;
            if !moving {
                req_dx = -fx;
                req_dz = -fz;
            }
            combo_step = 0;
            combo_timer = 0.0;
            combo_queued = 0;
            started_by_input = true;
        }
    } else if slide_p {
        if active_prio < 2 {
            req_action = "slide_" + dir_suffix;
            if dir_suffix == "b" {
                req_timer = 0.90;
            } else {
                req_timer = 0.68;
            }
            req_prio = 2;
            if !moving {
                req_dx = -fx;
                req_dz = -fz;
            }
            combo_step = 0;
            combo_timer = 0.0;
            combo_queued = 0;
            started_by_input = true;
        }
    } else if attack_p {
        if active_prio == 0 {
            let pick = combo_pick(combo_step);
            req_action = pick.id;
            req_timer = pick.timer;
            req_prio = 1;
            combo_step = (combo_step + 1) % 3;
            combo_timer = 1.5;
            combo_queued = 0;
            started_by_input = true;
        } else if active_prio == 1 || active_prio == 2 {
            // 当前动画尚未播完：只缓存这次左键，不打断、不跳段。
            combo_queued = 1;
        }
        // active_prio == 3（闪避中）：忽略攻击输入。
    }

    // 当前动作自然播完：若缓冲了下一段连招则同帧接续，否则按剪辑时长正常收招。
    if !started_by_input && active_ending {
        if combo_queued == 1 {
            let pick = combo_pick(combo_step);
            req_action = pick.id;
            req_timer = pick.timer;
            req_prio = 1;
            combo_step = (combo_step + 1) % 3;
            combo_timer = 1.5;
            combo_queued = 0;
        } else {
            do_cancel = true;
        }
    }

    if req_action != "" {
        do_cancel = false;
        act_timer = req_timer;
        active_prio = req_prio;
    }

    if push_p {
        motion_push_external(root, fx * 3.0, 0.0, fz * 3.0);
        log("[GV] 外力推送 -> 前方 3.0 m/s（受 knockback_scale 缩放）");
    }

    // ---------- 组装命令并推进 ----------
    let cmd = #{ dt: dt, wish_x: ix, wish_z: iy, tier: tier };
    if jump_p {
        cmd.jump = true;
    }
    if req_action != "" {
        cmd.action = req_action;
        cmd.action_dir_x = req_dx;
        cmd.action_dir_z = req_dz;
    }
    if do_cancel {
        cmd.cancel_action = true;
    }
    if shove_p {
        cmd.notifies = [#{ clip: "Clip", frame: frame(), name: "shove" }];
        log("[GV] notify 冲量 shove（受 outgoing_scale 缩放）");
    }
    let o = motion_step(root, cmd);

    // 动作若被外因打断（撞墙等，计时尚未到期）：清空脚本侧计时并中断连招链。
    if type_of(o.action) != "map" {
        if act_timer > 0.0 {
            act_timer = 0.0;
            active_prio = 0;
            combo_queued = 0;
            combo_step = 0;
            combo_timer = 0.0;
        }
    }

    // ---------- 写回视觉根 ----------
    if o.ok && o.writeback_mode == "script" {
        set_pos(root, o.feet[0], o.feet[1], o.feet[2]);
        set_rot(root, 0.0, o.facing_deg, 0.0);
    }

    // ---------- 动画推进（按需切换片段 + 动态速率） ----------
    let anim = choose_anim(o, tier);
    let anim_code = anim.code;
    if type_of(o.action) == "map" {
        let a = action_anim(o.action.id);
        if a.code > 0 {
            anim_code = a.code;
        }
    }
    if anim_code != prev_anim {
        set_anim_clip_fade("", anim.clip, 0.12);
        set_anim_looping("", anim.looping);
    }
    set_anim_speed("", anim.rate);

    // ---------- 状态回写 ----------
    set_pos("sys_a", active_idx.to_float(), view_idx.to_float(), attr_idx.to_float());
    set_pos("sys_b", act_timer, combo_timer, active_prio.to_float());
    set_pos("sys_c", combo_step.to_float(), anim_code.to_float(), combo_queued.to_float());

    // ---------- 事件日志 ----------
    let ev_text = "";
    for e in o.events {
        log(event_line(e));
        if ev_text != "" {
            ev_text += " | ";
        }
        ev_text += e.kind;
        if e.kind == "sensor_enter" || e.kind == "sensor_exit" {
            ev_text += "(node=" + e.node.to_string() + ")";
        }
    }
    if ev_text == "" && o.blocked {
        ev_text = "blocked";
    }

    // ---------- 标签与 HUD ----------
    update_labels(view_idx);
    update_hud(o, motion_stats(), active_idx, view_idx, attr_idx, tier, anim_code, ev_text, ix, iy, act_timer, combo_step, combo_timer, active_prio, combo_queued);
}
