// GreatSword 角色控制器规范工程参考脚本（P3：动作运动模板统一入口）
//
// 结构（自上而下）：
//   1. hero_data()       脚本侧事实源（片段名 / 时长 / 事件窗 / 片段基准速度 / IK / 相机）
//   2. keymap()          声明式键位表（动作名 → 绑定令牌；改键 = 改表，状态机不写物理键名）
//   3. 动作抽象层        action_down / action_pressed / action_released / action_axis
//   4. 状态存取与动画    隐藏节点存累计量（Rhai 函数内看不到顶层变量）；play() / set_ik()
//   5. 状态机            Idle / 走跑起停 / 冲刺 / 跳跃 / 闪避 / 滑铲 / 连招 /
//                        防御 / 受击 / 死亡 / 拔收剑 / 调试浏览 / P3 扩展动作组
//   6. 脚本相机          场景 input.camera = "script"（FP5-B），完全独占 camera()
//   7. on_start / on_update / auto_pilot（无头巡检内置序列）
//
// 约定（P3 动作运动模板契约）：
//   * 运动数值（几何 / tier / accel / decel / turn_rate / jump / 各动作速度）归
//     `assets/motion/greatsword_hero.json`；脚本只留动画名 / 时长 / 事件窗 / 状态机，
//     以及每片段基准速度 `clip_speed`（经 `clip_base_speed` 传给 `motion_step`）。
//   * 模板是唯一朝向权威（C6）：脚本不再手算转向；走跑由 wish 方向驱动，锁定/滑铲/
//     突进用 `face_target_*`，脚本改朝向（锁定切换 / Turn 结束 / 处决翻面 / 复位）走
//     `motion_teleport`，视觉根只写 `MotionOutput.facing_deg`（yaw-only，C7）。
//   * AIR 资产根节点名 = `anims()[0]` 的 `/` 前缀，`motion_create` 绑定该视觉根
//     （script 模式脚本写根、host 模式由装配层代写）；脚本不硬编码节点名。
//   * 隐藏节点数据：hero_state=[状态id, 状态时间, aux]、hero_face=[朝向°, 已拔剑, 键位冲突数]、
//     hero_cam=[yaw°, pitch°, 距离]、hero_ik=[不平地形冷却, 已应用 ground_offset, IK 开关]、
//     hero_prev=[上一帧脚底]；auto_pilot.x>0.5 开启自动演示。
//   * IK 默认完全关闭（hero_data.ik_enabled = false）：走路/跑步等全程播放原动画，不做两骨骼
//     IK 后处理；按 9（keymap.ik_toggle）可在运行期开关 IK（开启时才声明双腿链）。
//   * 统一运动入口 `motion_*`：`motion_create / motion_teleport / motion_state / motion_step /
//     motion_stats`；不再调用 legacy `character_*`。

// ---------------- 1. 脚本侧数据表 ----------------

fn hero_data() {
    #{
        // 连招全链 13 段：clips / 时长一一对应（速度与驱动归模板 actions.combo_01..13）
        combo_clips: [
            "Combo_Attack01",
            "Combo_Attack02",
            "Combo_Attack03",
            "Combo_Attack03_1",
            "Combo_Attack03_2",
            "Combo_Attack04",
            "Combo_Attack05",
            "Combo_Attack05_1",
            "Combo_Attack06",
            "Combo_Attack06_1",
            "Combo_Attack07",
            "Combo_Attack08",
            "Combo_Attack12",
        ],
        combo_durs: [
            0.880, 0.922, 2.708, 3.008, 1.246, 1.013, 3.275, 1.779, 2.708, 1.221, 2.275, 2.375,
            2.835,
        ],
        // 八向锁定移动（Strafe）：方向索引 0..7 = F/FR/R/BR/B/BL/L/FL
        strafe_dirs: ["F", "FR", "R", "BR", "B", "BL", "L", "FL"],
        strafe_start_dur: #{ F: 0.983, B: 0.283, L: 0.850, R: 0.517 },
        strafe_end_dur: #{ F: 0.817, B: 0.850, L: 0.717, R: 0.883 },
        // 其它组（时长 / 片段名；速度归模板 actions）
        old_jump_dur: #{ start: 0.850, cyc: 0.817, end: 0.850 },
        turn_dur: 1.017,
        slide_dir_durs: [0.683, 0.917, 0.683, 0.683],
        falldown_dur: #{ f_start: 0.917, f_end: 1.450, b_start: 0.750, b_end: 1.517 },
        focus_dur: #{ cyc: 1.008, enhance: 1.008, l_a01: 2.675, r_a01: 2.075, r_a02: 2.675, r_a03: 3.642 },
        whirl_dur: #{ start: 0.542, end: 1.742, p1: 2.008, p2: 2.442 },
        sp_dur: #{ one: 0.947, one_1: 2.975, sp2: 3.175 },
        exec_clips: [
            "Attack_Ambush",
            "Attack_Ambushed",
            "Attack_Execution1",
            "Attack_Execution2",
            "Attack_Execution3",
            "Attack_Executed1",
            "Attack_Executed2",
            "Attack_Executed3",
        ],
        exec_durs: [2.925, 2.925, 4.175, 4.258, 3.758, 4.175, 4.258, 3.758],
        die_clips: ["Die_1", "Die_2", "Die_3", "Die_4"],
        // 片段基准速度（均速 m/s，C5）：每帧作为 clip_base_speed 传入，
        // 动画速率 = 模板输出 anim_rate_hint = speed / clip_base_speed（动态调速）。
        clip_speed: #{
            "Common_Walk_Start": 1.42,
            "Common_Walk_Loop": 2.18,
            "Common_Walk_End": 0.47,
            "Common_Run_Start": 4.91,
            "Common_Run_Loop": 4.95,
            "Common_Run_End": 2.15,
            "Common_Sprint": 10.76,
            "Slide_Start": 6.44,
            "Slide_Loop": 7.40,
        },
        // 片段标称时长（P0 标定，秒）
        dur: #{
            idle: 2.017,
            walk_start: 0.817,
            walk_loop: 1.017,
            walk_end: 0.683,
            run_start: 0.483,
            run_loop: 0.817,
            run_end: 1.383,
            sprint: 0.550,
            jump_start: 0.883,
            jump_loop: 2.417,
            jump_end: 0.483,
            dodge: 1.350,
            slide_start: 0.450,
            slide_loop: 1.217,
            slide_end: 0.650,
            attack_01: 0.880,
            attack_02: 0.922,
            attack_03: 2.708,
            defense_start: 0.208,
            defense_loop: 2.017,
            defense_hit: 0.850,
            defense_end: 0.508,
            defense_broken: 1.517,
            hit: 1.183,
            large_hit: 2.283,
            die_1: 1.583,
            equip: 1.517,
            unarm: 1.617,
            strafe_run_f_start: 0.683,
            strafe_run_f_end: 0.950,
        },
        // IK 总开关：默认关闭（完全播放原动画）；运行期按 9 切换（hero_ik[2]）。
        ik_enabled: false,
        // IK ground_offset（F09 语义 = 脚掌厚度之外的微调；仅 IK 开启时生效）
        ground: #{ idle: 0.02, walk: 0.13, run: 0.31, sprint: 0.41 },
        // 交叉淡入（秒）
        fade: #{
            idle: 0.20,
            walk: 0.18,
            walk_end: 0.20,
            run: 0.15,
            run_end: 0.20,
            sprint: 0.18,
            jump: 0.10,
            dodge: 0.08,
            slide: 0.12,
            attack: 0.10,
            defense: 0.10,
            hit: 0.05,
            die: 0.08,
            equip: 0.12,
            browse: 0.05,
        },
        // 行为窗口（只保留脚本状态机自己的时间窗；加速度/转向/空中控制归模板）
        window: #{
            dodge_move: 0.35,
            slide_max: 0.68,
            attack_start_ratio: 0.35,
        },
        // 受击击退位移（米，外力输入由脚本喂给 motion_push_external；裁剪/碰撞/衰减归模板）
        knockback_dist: #{ hit: 0.6, large_hit: 1.2 },
        // 出生点（脚底）
        origin: #{ x: -1.5, y: 0.0, z: 0.0 },
        // 脚本相机（场景 input.camera = "script"；默认 yaw=-90° 使 W 沿 +X 行进）
        cam: #{
            yaw0: -90.0,
            pitch0: 18.0,
            dist0: 5.2,
            min_distance: 2.0,
            max_distance: 10.0,
            height: 1.15,
            sens: 0.18,
            pitch_min: -35.0,
            pitch_max: 65.0,
            zoom_step: 0.35,
            pad_sens: 120.0,
            trigger_speed: 2.0,
        },
    }
}

// ---------------- 2. 声明式键位表（FP3） ----------------

fn keymap() {
    #{
        move_left: ["key:a", "key:left", "pad_axis:left_x"],
        move_right: ["key:d", "key:right", "pad_axis:left_x"],
        move_up: ["key:w", "key:up", "pad_axis:left_y"],
        move_down: ["key:s", "key:down", "pad_axis:left_y"],
        // space 供触屏按钮 0 注入（引擎 Space=暂停，不绑到键盘跳跃）
        jump: ["key:j", "pad:a", "key:space"],
        jump_combat: ["key:n"],
        dodge: ["key:k", "pad:b"],
        slide: ["key:c", "pad:lb"],
        slide_dir: ["key:x", "pad:left"],
        run: ["key:left_shift", "pad:rb"],
        sprint: ["key:v", "pad:ls"],
        run_sprint: ["key:7"],
        attack: ["mouse:left", "key:u", "pad:x"],
        defense: ["mouse:right", "key:i", "pad_axis:lt"],
        lock: ["key:f", "pad:rs"],
        focus: ["key:o", "pad:y"],
        equip: ["key:r", "pad:down"],
        // P3 特殊演示键 1–6：旋风 / SP / 处决 / 受击 / 倒地 / 死亡；H = 重受击
        whirlwind: ["key:1"],
        sp: ["key:2"],
        execution: ["key:3"],
        hit: ["key:4"],
        falldown: ["key:5"],
        die: ["key:6"],
        large_hit: ["key:h"],
        reset: ["key:0"],
        browse_next: ["key:tab", "pad:up"],
        browse_prev: ["key:backspace"],
        ik_toggle: ["key:9"],
    }
}

// ---------------- 3. 动作抽象层 ----------------

fn is_known_device(dev) {
    dev == "key" || dev == "pad" || dev == "mouse" || dev == "pad_axis"
}

fn token_dev(tok) {
    let i = tok.index_of(":");
    if i <= 0 {
        return "";
    }
    tok.sub_string(0, i)
}

fn token_name(tok) {
    let i = tok.index_of(":");
    if i <= 0 {
        return "";
    }
    tok.sub_string(i + 1, tok.len() - i - 1)
}

fn token_key(tok) {
    token_dev(tok) + ":" + token_name(tok).to_lower()
}

fn tokens_of(name) {
    let km = keymap();
    if !km.contains(name) {
        return [];
    }
    km[name]
}

fn token_down(tok) {
    let dev = token_dev(tok);
    let nm = token_name(tok);
    if nm == "" {
        return false;
    }
    if dev == "key" {
        return key_down(nm);
    }
    if dev == "pad" {
        return pad_down(nm);
    }
    if dev == "mouse" {
        return mouse_down(nm);
    }
    if dev == "pad_axis" {
        return pad_axis(nm) > 0.5;
    }
    false
}

fn token_pressed(tok) {
    let dev = token_dev(tok);
    let nm = token_name(tok);
    if nm == "" {
        return false;
    }
    if dev == "key" {
        return key_pressed(nm);
    }
    if dev == "pad" {
        return pad_pressed(nm);
    }
    if dev == "mouse" {
        return mouse_pressed(nm);
    }
    false
}

fn token_released(tok) {
    let dev = token_dev(tok);
    let nm = token_name(tok);
    if nm == "" {
        return false;
    }
    if dev == "key" {
        return key_released(nm);
    }
    if dev == "pad" {
        return pad_released(nm);
    }
    if dev == "mouse" {
        return mouse_released(nm);
    }
    false
}

fn action_down(name) {
    for t in tokens_of(name) {
        if token_down(t) {
            return true;
        }
    }
    false
}

fn action_pressed(name) {
    for t in tokens_of(name) {
        if token_pressed(t) {
            return true;
        }
    }
    false
}

fn action_released(name) {
    for t in tokens_of(name) {
        if token_released(t) {
            return true;
        }
    }
    false
}

// 只看数字/按钮令牌（跳过 pad_axis），避免摇杆在左右动作里被重复计入。
fn action_digital(name) {
    for t in tokens_of(name) {
        if token_dev(t) != "pad_axis" && token_down(t) {
            return true;
        }
    }
    false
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

// 轴动作：move_x/move_y 由「数字键 -1/0/+1 + 手柄左摇杆模拟量」叠加并钳到 [-1,1]。
fn action_axis(name) {
    if name == "move_x" {
        let v = 0.0;
        if action_digital("move_right") {
            v += 1.0;
        }
        if action_digital("move_left") {
            v -= 1.0;
        }
        return clampf(v + pad_axis("left_x"), -1.0, 1.0);
    }
    if name == "move_y" {
        let v = 0.0;
        if action_digital("move_up") {
            v += 1.0;
        }
        if action_digital("move_down") {
            v -= 1.0;
        }
        return clampf(v + pad_axis("left_y"), -1.0, 1.0);
    }
    let v = 0.0;
    for t in tokens_of(name) {
        if token_dev(t) == "pad_axis" {
            v += pad_axis(token_name(t));
        }
    }
    clampf(v, -1.0, 1.0)
}

// 键位表自检：语法 / 未知设备 / 冲突绑定（同组名如 move_* 视为互补不报冲突）。
fn action_group(name) {
    let i = name.index_of("_");
    if i < 0 {
        return name;
    }
    name.sub_string(0, i)
}

fn warn_empty(name) {
    let msg = "[GSC] keymap 警告: 动作 `";
    msg += name;
    msg += "` 没有任何绑定";
    log(msg);
}

fn warn_bad_tok(name, tok) {
    let msg = "[GSC] keymap 警告: 动作 `";
    msg += name;
    msg += "` 的令牌 `";
    msg += tok;
    msg += "` 非法或设备未知";
    log(msg);
}

fn warn_conflict(name, tok) {
    let msg = "[GSC] keymap 冲突: `";
    msg += tok;
    msg += "` 同时绑定到 `";
    msg += action_group(name);
    msg += "` 组与 `";
    msg += name;
    msg += "`";
    log(msg);
}

// 把一条令牌并入 owner 表；返回 [更新后的 owner, 结果码]（-1 非法 / 0 正常 / 1 冲突）。
fn check_token(owner, name, tok) {
    let dev = token_dev(tok);
    let nm = token_name(tok);
    if !is_known_device(dev) || nm == "" {
        return [owner, -1];
    }
    let key = token_key(tok);
    if !owner.contains(key) {
        owner[key] = name;
        return [owner, 0];
    }
    let prev = owner[key];
    if action_group(prev) != action_group(name) {
        return [owner, 1];
    }
    [owner, 0]
}

fn validate_keymap() {
    let km = keymap();
    let conflicts = 0;
    let owner = #{};
    for name in km.keys() {
        let toks = km[name];
        if toks.len() == 0 {
            warn_empty(name);
        }
        for tok in toks {
            let r = check_token(owner, name, tok);
            owner = r[0];
            if r[1] < 0 {
                warn_bad_tok(name, tok);
            }
            if r[1] > 0 {
                warn_conflict(name, tok);
                conflicts += 1;
            }
        }
    }
    conflicts
}

// ---------------- 4. 场景/状态存取、动画与 IK ----------------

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

fn get_state() {
    let p = get_pos("hero_state");
    [p[0].to_int(), p[1], p[2]]
}

fn put_state(id, t, aux) {
    set_pos("hero_state", id.to_float(), t, aux);
}

fn get_face() {
    let p = get_pos("hero_face");
    [p[0], p[1], p[2]]
}

fn put_face(yaw, armed, conflicts) {
    set_pos("hero_face", yaw, armed, conflicts);
}

// hero_lock = [锁定模式 0/1, 蓄力侧 0/1, 取消事件 latch 0/1]；hero_demo = [连招段号, 死亡序号, 处决序号]。
fn set_lock_field(idx, val) {
    let lk = get_pos("hero_lock");
    if idx == 0 {
        set_pos("hero_lock", val, lk[1], lk[2]);
    }
    if idx == 1 {
        set_pos("hero_lock", lk[0], val, lk[2]);
    }
    if idx == 2 {
        set_pos("hero_lock", lk[0], lk[1], val);
    }
}

// 锁定模式切换（F / 手柄 RS）：只翻开关；开启当帧的朝向对齐相机 yaw 由 on_update 写 out.yawn
// 交给 `motion_teleport` 落位（模板是唯一朝向权威，脚本不再直接改朝向）。
fn update_lock(inp) {
    if !inp.lock {
        return;
    }
    let lk = get_pos("hero_lock");
    let n = 1.0 - lk[0];
    if n < 0.5 {
        n = 0.0;
    }
    set_pos("hero_lock", n, lk[1], lk[2]);
}

// 事件窗口（P3）：脚本每帧读上一帧 update_animations 产生的事件快照；
// cancel 事件置 latch（新攻击片段进入时清零），hit 事件写日志供巡检核对。
fn update_event_latch() {
    let evs = anim_events();
    let got_cancel = false;
    let got_hit = false;
    for e in evs {
        if e["name"] == "cancel" {
            got_cancel = true;
        }
        if e["name"] == "hit" {
            got_hit = true;
        }
    }
    if got_cancel {
        set_lock_field(2, 1.0);
        let clipv = anim_clip("");
        let msg = "[GSC] event cancel clip=";
        msg += clipv;
        log(msg);
    }
    if got_hit {
        let clipv = anim_clip("");
        let msg = "[GSC] event hit clip=";
        msg += clipv;
        log(msg);
    }
}

// 取消窗：事件 latch 优先；未标注片段退化为比例（attack_start_ratio）。
fn cancel_ready(ctx, dur, d) {
    if ctx.latch >= 0.5 {
        return true;
    }
    ctx.t >= dur * d.window.attack_start_ratio
}

// 片段规范名（去掉 AIR 原始前缀 `GreatSword_`），用于查 clip_speed 表。
fn clip_canon(raw) {
    let i = raw.index_of("GreatSword_");
    if i < 0 {
        return raw;
    }
    raw.sub_string(i + 11, raw.len() - i - 11)
}

fn clip_base_speed(d, canon) {
    if d.clip_speed.contains(canon) {
        return d.clip_speed[canon];
    }
    0.0
}

// 朝向角（度）→ 水平单位方向 [x, z]（与 M0 约定一致：+Z 为 0°，绕 +Y）。
fn facing_vec(facing) {
    let fr = facing * 0.017453292519943295;
    [sin(fr), cos(fr)]
}

// 移动态集合（C5）：这些状态每帧用模板输出 anim_rate_hint 动态调速，
// 覆盖起步加速 / 收步减速 / 滑铲片段基准速度差 / 招式均速匹配。
fn is_dyn_state(sid) {
    if sid == 1 || sid == 2 || sid == 4 || sid == 5 || sid == 7 {
        return true;
    }
    if sid == 11 || sid == 12 || sid == 13 || sid == 39 || sid == 40 || sid == 52 {
        return true;
    }
    if sid == 15 || sid == 16 || sid == 17 || sid == 41 || sid == 44 {
        return true;
    }
    if (sid >= 29 && sid <= 30) || (sid >= 32 && sid <= 33) {
        return true;
    }
    if sid >= 45 && sid <= 50 {
        return true;
    }
    false
}

// 模板动作 id（数值/驱动归 assets/motion/greatsword_hero.json）。
fn combo_act(idx) {
    let s = "combo_";
    if idx < 9 {
        s += "0";
    }
    s += (idx + 1).to_string();
    s
}

fn exec_act(idx) {
    let s = "exec_";
    if idx < 9 {
        s += "0";
    }
    s += (idx + 1).to_string();
    s
}

fn play(clip, looping, rate, fade) {
    if !set_anim_clip_fade("", clip, fade) {
        log("[GSC] 缺少片段 `" + clip + "`（资产里没有 canonical 解析结果）");
    }
    set_anim_looping("", looping);
    set_anim_speed("", rate);
}

// AIR 骨架路径：node0/<资产名>/root/pelvis/thigh_l/...；第二段即资产文件主干（= 实例前缀）。
fn leg_path(prefix, side, part) {
    let base = "node0/";
    base += prefix;
    base += "/root/pelvis/thigh_";
    base += side;
    if part == 0 {
        return base;
    }
    base += "/calf_";
    base += side;
    if part == 1 {
        return base;
    }
    base += "/foot_";
    base += side;
    base
}

fn set_ik(weight, offset) {
    if weight <= 0.0 {
        anim_ik_clear("");
        return;
    }
    let p = asset_prefix();
    if p == "" {
        return;
    }
    anim_ik_set_chain(
        "",
        leg_path(p, "l", 0),
        leg_path(p, "l", 1),
        leg_path(p, "l", 2),
        offset,
        weight,
    );
    anim_ik_set_chain(
        "",
        leg_path(p, "r", 0),
        leg_path(p, "r", 1),
        leg_path(p, "r", 2),
        offset,
        weight,
    );
}

fn ground_of(d, tier) {
    if tier == "run" {
        return d.ground.run;
    }
    if tier == "sprint" {
        return d.ground.sprint;
    }
    if tier == "walk" {
        return d.ground.walk;
    }
    d.ground.idle
}

fn wrap180(a) {
    let x = a;
    while x > 180.0 {
        x -= 360.0;
    }
    while x < -180.0 {
        x += 360.0;
    }
    x
}

// 方向 → 朝向角（度）：Rhai 的 `atan(x, y)` 重载即 atan2(x, y)。
fn yaw_of(dx, dz) {
    atan(dx, dz) * 57.29577951308232
}

fn dodge_kind(moving, dirx, dirz, facing) {
    if !moving {
        return 1; // 无方向 = 后撤 Dodge_B
    }
    let fr = facing * 0.017453292519943295;
    let ffx = sin(fr);
    let ffz = cos(fr);
    let frx = cos(fr);
    let frz = -sin(fr);
    let fdot = dirx * ffx + dirz * ffz;
    let rdot = dirx * frx + dirz * frz;
    if absf(fdot) >= absf(rdot) {
        if fdot >= 0.0 {
            return 0; // F
        }
        return 1; // B
    }
    if rdot >= 0.0 {
        return 3; // R
    }
    2 // L
}

fn dodge_clip(kind) {
    if kind == 0 {
        return "Dodge_F";
    }
    if kind == 1 {
        return "Dodge_B";
    }
    if kind == 2 {
        return "Dodge_L";
    }
    "Dodge_R"
}

fn dodge_act(kind) {
    if kind == 0 {
        return "dodge_f";
    }
    if kind == 1 {
        return "dodge_b";
    }
    if kind == 2 {
        return "dodge_l";
    }
    "dodge_r"
}

fn dodge_wish(kind, facing) {
    let fr = facing * 0.017453292519943295;
    let ffx = sin(fr);
    let ffz = cos(fr);
    let frx = cos(fr);
    let frz = -sin(fr);
    if kind == 0 {
        return [ffx, ffz];
    }
    if kind == 1 {
        return [-ffx, -ffz];
    }
    if kind == 2 {
        return [-frx, -frz];
    }
    [frx, frz]
}

fn hit_clip(moving, dirx, dirz, facing) {
    if !moving {
        return "Hit_F";
    }
    let fr = facing * 0.017453292519943295;
    let ffx = sin(fr);
    let ffz = cos(fr);
    let frx = cos(fr);
    let frz = -sin(fr);
    let fdot = dirx * ffx + dirz * ffz;
    let rdot = dirx * frx + dirz * frz;
    if absf(fdot) >= absf(rdot) {
        if fdot >= 0.0 {
            return "Hit_F";
        }
        return "Hit_B";
    }
    if rdot >= 0.0 {
        return "Hit_R";
    }
    "Hit_L"
}

fn state_label(id) {
    if id == 0 {
        return "Idle";
    }
    if id == 1 {
        return "WalkStart";
    }
    if id == 2 {
        return "WalkLoop";
    }
    if id == 3 {
        return "WalkEnd";
    }
    if id == 4 {
        return "RunStart";
    }
    if id == 5 {
        return "RunLoop";
    }
    if id == 6 {
        return "RunEnd";
    }
    if id == 7 {
        return "Sprint";
    }
    if id == 8 {
        return "JumpStart";
    }
    if id == 9 {
        return "JumpLoop";
    }
    if id == 10 {
        return "JumpEnd";
    }
    if id == 11 {
        return "Dodge";
    }
    if id == 12 {
        return "SlideStart";
    }
    if id == 13 {
        return "SlideLoop";
    }
    if id == 14 {
        return "SlideEnd";
    }
    if id == 15 {
        return "Attack01";
    }
    if id == 16 {
        return "Attack02";
    }
    if id == 17 {
        return "Attack03";
    }
    if id == 18 {
        return "DefenseStart";
    }
    if id == 19 {
        return "DefenseLoop";
    }
    if id == 20 {
        return "DefenseHit";
    }
    if id == 21 {
        return "DefenseEnd";
    }
    if id == 22 {
        return "DefenseBroken";
    }
    if id == 23 {
        return "Hit";
    }
    if id == 24 {
        return "LargeHit";
    }
    if id == 25 {
        return "Die";
    }
    if id == 26 {
        return "Equip";
    }
    if id == 27 {
        return "Unarm";
    }
    if id == 28 {
        return "DebugBrowse";
    }
    if id == 29 {
        return "StrafeWalkStart";
    }
    if id == 30 {
        return "StrafeWalkLoop";
    }
    if id == 31 {
        return "StrafeWalkEnd";
    }
    if id == 32 {
        return "StrafeRunStart";
    }
    if id == 33 {
        return "StrafeRunLoop";
    }
    if id == 34 {
        return "StrafeRunEnd";
    }
    if id == 35 {
        return "Turn";
    }
    if id == 36 {
        return "JumpOldStart";
    }
    if id == 37 {
        return "JumpOldLoop";
    }
    if id == 38 {
        return "JumpOldEnd";
    }
    if id == 39 {
        return "SlideDir";
    }
    if id == 40 {
        return "RunSprint";
    }
    if id == 41 {
        return "AttackCombo";
    }
    if id == 42 {
        return "FocusLoop";
    }
    if id == 43 {
        return "FocusEnhance";
    }
    if id == 44 {
        return "FocusAttack";
    }
    if id == 45 {
        return "WhirlStart";
    }
    if id == 46 {
        return "WhirlLoop";
    }
    if id == 47 {
        return "WhirlEnd";
    }
    if id == 48 {
        return "SP_Combo_1";
    }
    if id == 49 {
        return "SP_Combo_1_1";
    }
    if id == 50 {
        return "SP2";
    }
    if id == 51 {
        return "Falldown";
    }
    if id == 52 {
        return "Execution";
    }
    "Unknown"
}

// ---------------- 6. 脚本相机（完全独占 camera()） ----------------

fn update_camera(d, pos, dt) {
    let c = get_pos("hero_cam");
    let yaw = c[0];
    let pitch = c[1];
    let dist = c[2];

    let mx = mouse_dx();
    let my = mouse_dy();
    let rx = pad_axis("right_x");
    let ry = pad_axis("right_y");
    let sc = scroll();
    let rt = pad_axis("rt");
    let lt = pad_axis("lt");

    let nyaw = yaw + (mx + rx * d.cam.pad_sens * dt) * d.cam.sens;
    let npitch = clampf(
        pitch + (my + ry * d.cam.pad_sens * dt) * d.cam.sens,
        d.cam.pitch_min,
        d.cam.pitch_max,
    );
    let ndist = clampf(
        dist - sc * d.cam.zoom_step - (rt - lt) * d.cam.trigger_speed * dt,
        d.cam.min_distance,
        d.cam.max_distance,
    );
    set_pos("hero_cam", nyaw, npitch, ndist);

    let rad = nyaw * 0.017453292519943295;
    let prad = npitch * 0.017453292519943295;
    let tx = pos[0];
    let ty = pos[1] + d.cam.height;
    let tz = pos[2];
    let cp = cos(prad) * ndist;
    let px = tx + sin(rad) * cp;
    let py = ty + sin(prad) * ndist;
    let pz = tz + cos(rad) * cp;
    camera(px, py, pz, tx, ty, tz);
}

// ---------------- 7. 自动巡演（auto_pilot 节点 x > 0.5） ----------------

fn auto_intent(d, f) {
    // 帧号按 60 fps 编排（1800 帧 = 30 s）：边沿只给单帧，按住类给区间。
    let mx = 0.0;
    let my = 0.0;
    let run = false;
    let jump = false;
    let dodge = false;
    let slide = false;
    let attack = false;
    let defend = false;
    let equip = false;
    let hit = false;
    let large_hit = false;
    let die = false;
    let reset = false;

    if f >= 48 && f < 138 {
        my = 1.0; // 起步走 1.5 s
    }
    if f >= 138 && f < 360 {
        my = 1.0;
        run = true; // 跑 3.7 s：坡 → 台阶 → 桥 → 撞墙
    }
    if f == 420 {
        jump = true; // 原地跳跃（滞空 0.6 s）
    }
    if f == 500 {
        dodge = true; // 无方向闪避 = 后撤
    }
    if f == 600 || f == 625 || f == 680 {
        attack = true; // 三连击（取消窗内推进）
    }
    if f >= 870 && f < 930 {
        defend = true; // 防御按住
    }
    if f == 900 {
        hit = true; // 防御受击 → Defense_Hit
    }
    if f == 972 {
        reset = true; // 防御段后回出生点，避免一路推进走出平台右缘（x>24 无地形）
    }
    if f >= 980 && f < 1010 {
        my = 1.0;
        run = true; // 跑起
    }
    if f >= 995 && f < 1030 {
        slide = true;
        my = 1.0; // 滑铲
    }
    if f == 1100 {
        large_hit = true; // 重受击
    }
    if f == 1260 || f == 1380 {
        equip = true; // 收剑 / 拔剑
    }
    if f == 1500 {
        die = true; // 死亡
    }
    if f == 1600 {
        reset = true; // 复活
    }

    #{
        mx: mx,
        my: my,
        run: run,
        sprint: false,
        jump: jump,
        dodge: dodge,
        slide: slide,
        slide_pressed: slide && f == 995,
        attack: attack,
        defend: defend,
        equip: equip,
        hit: hit,
        large_hit: large_hit,
        die: die,
        reset: reset,
        browse_next: false,
        browse_prev: false,
        jump_combat: false,
        slide_dir: false,
        lock: false,
        focus: false,
        whirlwind: false,
        sp: false,
        execution: false,
        falldown: false,
        run_sprint: false,
        ik_toggle: false,
    }
}

fn collect_input(d) {
    let ap = get_pos("auto_pilot");
    if ap[0] > 0.5 {
        return auto_intent(d, frame());
    }
    let mx = action_axis("move_x");
    let my = action_axis("move_y");
    #{
        mx: mx,
        my: my,
        run: action_down("run"),
        sprint: action_down("sprint"),
        jump: action_pressed("jump"),
        dodge: action_pressed("dodge"),
        slide: action_down("slide"),
        slide_pressed: action_pressed("slide"),
        attack: action_pressed("attack"),
        defend: action_down("defense"),
        equip: action_pressed("equip"),
        hit: action_pressed("hit"),
        large_hit: action_pressed("large_hit"),
        die: action_pressed("die"),
        reset: action_pressed("reset"),
        browse_next: action_pressed("browse_next"),
        browse_prev: action_pressed("browse_prev"),
        jump_combat: action_pressed("jump_combat"),
        slide_dir: action_pressed("slide_dir"),
        lock: action_pressed("lock"),
        focus: action_down("focus"),
        whirlwind: action_down("whirlwind"),
        sp: action_pressed("sp"),
        execution: action_pressed("execution"),
        falldown: action_down("falldown"),
        run_sprint: action_down("run_sprint"),
        ik_toggle: action_pressed("ik_toggle"),
    }
}

// ---------------- 8. 生命周期 ----------------

fn on_start() {
    let d = hero_data();
    let conflicts = validate_keymap();
    let root = asset_prefix();
    put_state(0, 0.0, 0.0);
    put_face(0.0, 1.0, conflicts.to_float());
    set_pos("hero_cam", d.cam.yaw0, d.cam.pitch0, d.cam.dist0);
    set_pos("hero_lock", 0.0, 0.0, 0.0);
    set_pos("hero_demo", 0.0, 0.0, 0.0);
    set_pos("hero_prev", d.origin.x, d.origin.y, d.origin.z);

    if root != "" {
        // 统一运动入口（C4）：绑定视觉根节点 + 模板；几何/属性/动作数值全由模板给出。
        if !motion_create(root, "greatsword_hero") {
            log("[GSC] motion_create 失败：模板 greatsword_hero 或视觉根节点缺失");
        }
        motion_teleport(root, d.origin.x, d.origin.y, d.origin.z, 0.0);
        // 预热 1 小步：让落地判定生效，首帧即可起跳/闪避/滑铲（不推进动画）。
        motion_step(root, #{ dt: 0.001, tier: "none" });
        if motion_state(root).writeback_mode == "script" {
            set_pos(root, d.origin.x, d.origin.y, d.origin.z);
            set_rot(root, 0.0, 0.0, 0.0);
        }
        play("Common_Idle", true, 1.0, d.fade.idle);
        let ik0 = 0.0;
        if d.ik_enabled {
            ik0 = 1.0;
            anim_ik_set_enabled("", true);
            set_ik(1.0, d.ground.idle);
        } else {
            anim_ik_set_enabled("", false);
            anim_ik_clear("");
        }
        set_pos("hero_ik", 0.0, d.ground.idle, ik0);
    }

    text_add(
        "gsc_title",
        "GreatSword 控制器 · WASD 移动 / Shift 跑 / V 冲刺 / J 跳 / K 闪 / C 滑铲 / U 攻 / I 防 / R 拔收剑 / Tab 浏览 / 9 开关IK",
        20.0,
        14.0,
        16.0,
        1.0,
        0.92,
        0.68,
    );
    text_add("gsc_state", "", 20.0, 44.0, 16.0, 0.72, 0.95, 0.80);
    text_add("gsc_anim", "", 20.0, 68.0, 15.0, 0.70, 0.88, 1.0);
    text_add("gsc_pos", "", 20.0, 92.0, 15.0, 1.0, 0.86, 0.55);
    text_add("gsc_keys", "", 20.0, 116.0, 13.0, 0.62, 0.70, 0.82);

    let key_note = "";
    if conflicts > 0 {
        key_note = "键位冲突 " + conflicts.to_string() + " 处（见日志） · ";
    }
    key_note += "键位: 移动 WASD/方向键/左摇杆 · 跳 J/A/触屏Space · 闪 K/B · 滑铲 C/LB · 跑 Shift/RB";
    key_note += " · 冲刺 V/LS · 攻 鼠标左/U/X · 防 鼠标右/I/LT · IK 开关 9";
    text_set("gsc_keys", key_note);

    let msg = "[GSC] start root=`";
    msg += root;
    msg += "` clips=";
    msg += anim_clips(root).len().to_string();
    msg += " conflicts=";
    msg += conflicts.to_string();
    msg += " template=greatsword_hero";
    if root != "" {
        msg += " writeback=";
        msg += motion_state(root).writeback_mode;
    }
    log(msg);
    update_camera(d, [d.origin.x, d.origin.y, d.origin.z], 0.0);
}

fn update_hud(d, ns, root_pos, grounded) {
    let f = frame();
    let s1 = "状态=";
    s1 += state_label(ns);
    s1 += "  f=";
    s1 += f.to_string();
    s1 += "  grounded=";
    s1 += grounded.to_string();
    text_set("gsc_state", s1);

    let s2 = "片段=";
    s2 += anim_clip("");
    s2 += "  t=";
    s2 += anim_time("").to_string();
    s2 += "  fade=";
    s2 += anim_fade("").to_string();
    text_set("gsc_anim", s2);

    let line = "位置=(";
    line += root_pos[0].to_string();
    line += ", ";
    line += root_pos[1].to_string();
    line += ", ";
    line += root_pos[2].to_string();
    line += ")";
    let s = anim_ik_stats("");
    line += "  IK=";
    if anim_ik_enabled("") {
        line += "开";
    } else {
        line += "关";
    }
    line += " solved=";
    line += s.solved.to_string();
    line += " clamped=";
    line += s.clamped.to_string();
    line += " max_err=";
    line += s.max_error.to_string();
    line += " over=";
    line += s.foot_error_over_limit.to_string();
    let ms = motion_stats();
    line += "  motion steps=";
    line += ms.steps.to_string();
    line += " blocked=";
    line += ms.blocked.to_string();
    line += " mode=";
    line += ms.writeback_mode;
    text_set("gsc_pos", line);
}

fn log_transition(clip, ns) {
    let msg = "[GSC] -> ";
    msg += clip;
    msg += " [";
    msg += state_label(ns);
    msg += "]";
    log(msg);
}

fn log_status(d, ns, pp, grounded) {
    let s = anim_ik_stats("");
    let line = "[GSC] f=";
    line += frame().to_string();
    line += " state=";
    line += state_label(ns);
    line += " clip=";
    line += anim_clip("");
    line += " grounded=";
    line += grounded.to_string();
    line += " pos=(";
    line += pp[0].to_string();
    line += ", ";
    line += pp[1].to_string();
    line += ", ";
    line += pp[2].to_string();
    line += ") ik_solved=";
    line += s.solved.to_string();
    line += " ik_err=";
    line += s.max_error.to_string();
    log(line);
}

// ---- 帧上下文与决策输出（Map 结构降低函数内表达式嵌套深度） ----

fn build_ctx(d, root, inp, dt) {
    let st0 = get_state();
    let fc = get_face();
    let cam = get_pos("hero_cam");
    let yaw = cam[0];
    let rad = yaw * 0.017453292519943295;
    let cfx = -sin(rad);
    let cfz = -cos(rad);
    let crx = cos(rad);
    let crz = -sin(rad);
    let ix = crx * inp.mx + cfx * inp.my;
    let iz = crz * inp.mx + cfz * inp.my;
    let ilen = sqrt(ix * ix + iz * iz);
    let moving = ilen > 0.1;
    let dirx = 0.0;
    let dirz = 0.0;
    if moving {
        dirx = ix / ilen;
        dirz = iz / ilen;
    }
    // 模板运行态快照（朝向 / 落地 / 脚底 / 当前动作 / 跳跃相位以模板输出为准）。
    let ms = motion_state(root);
    let act_id = "";
    if type_of(ms.action) == "map" {
        act_id = ms.action.id;
    }
    let lk = get_pos("hero_lock");
    #{
        sid: st0[0],
        t: st0[1] + dt,
        aux: st0[2],
        facing: ms.facing_deg,
        armed: fc[1],
        conflicts: fc[2],
        dt: dt,
        moving: moving,
        dirx: dirx,
        dirz: dirz,
        grounded: ms.grounded,
        feet: ms.feet,
        jphase: ms.jump.phase,
        act_id: act_id,
        yaw: yaw,
        lock: lk[0],
        latch: lk[2],
    }
}

fn base_out(d, ctx) {
    #{
        handled: false,
        ns: ctx.sid,
        nt: ctx.t,
        naux: ctx.aux,
        do_play: false,
        nclip: "",
        nloop: false,
        nrate: 1.0,
        nfade: d.fade.idle,
        swx: 0.0,
        swz: 0.0,
        tier: "none",
        nact: "",
        actx: 0.0,
        actz: 0.0,
        keep_act: false,
        do_jump: false,
        nfdeg: 99999.0,
        fx: 0.0,
        fz: 0.0,
        yawn: 99999.0,
        kx: 0.0,
        kz: 0.0,
        narmed: ctx.armed,
        want_ik: false,
        ik_off: d.ground.idle,
        teleport: false,
        acted: false,
    }
}

fn enter_state(d, out, ns, clip, looping, rate, fade) {
    out.ns = ns;
    out.nt = 0.0;
    out.do_play = true;
    out.nclip = clip;
    out.nloop = looping;
    out.nrate = rate;
    out.nfade = fade;
    out
}

fn ik(out, d, tier) {
    out.want_ik = true;
    out.ik_off = ground_of(d, tier);
    out
}

fn to_idle(d, out) {
    out.naux = 0.0;
    set_lock_field(2, 0.0);
    out = enter_state(d, out, 0, "Common_Idle", true, 1.0, d.fade.idle);
    ik(out, d, "idle")
}

fn tier_of(inp) {
    if inp.sprint {
        return "sprint";
    }
    if inp.run {
        return "run";
    }
    "walk"
}

// 闪避：请求模板动作 + 驱动方向（动作驱动位移与朝向都在模板侧计算）。
fn dodge_act_into(d, out, kind, facing) {
    let w = dodge_wish(kind, facing);
    out.nact = dodge_act(kind);
    out.actx = w[0];
    out.actz = w[1];
    out.keep_act = true;
    out
}

// ---- 各状态分派：每个函数只做一层判断，返回更新后的 out ----

fn apply_reset(d, inp, ctx, out) {
    if !inp.reset {
        return out;
    }
    out.handled = true;
    out.teleport = true;
    to_idle(d, out)
}

fn apply_dead(ctx, out) {
    let o = out;
    if ctx.sid == 25 {
        o.handled = true;
    }
    o
}

fn log_browse(idx, total, clip) {
    let msg = "[GSC] browse ";
    msg += (idx + 1).to_string();
    msg += "/";
    msg += total.to_string();
    msg += " ";
    msg += clip;
    log(msg);
}

// 调试浏览 115 规范动作：过滤掉 ` (2)` Root 副本（P3 口径）。
fn browse_clips(root) {
    let all = anim_clips(root);
    let out = [];
    for c in all {
        if c.index_of(" (2)") < 0 {
            out.push(c);
        }
    }
    out
}

fn apply_browse(d, root, inp, ctx, out) {
    if ctx.sid != 28 {
        return out;
    }
    out.handled = true;
    let clips = browse_clips(root);
    if clips.len() == 0 {
        return to_idle(d, out);
    }
    if inp.browse_next || inp.browse_prev {
        let idx = ctx.aux.to_int();
        if inp.browse_next {
            idx += 1;
        } else {
            idx -= 1;
        }
        if idx >= clips.len() {
            idx = 0;
        }
        if idx < 0 {
            idx = clips.len() - 1;
        }
        out.naux = idx.to_float();
        out = enter_state(d, out, 28, clips[idx], false, 1.0, d.fade.browse);
        log_browse(idx, clips.len(), clips[idx]);
        return out;
    }
    if inp.attack || inp.jump || inp.jump_combat || inp.dodge || inp.reset || inp.lock || inp.execution || inp.sp || inp.slide_dir || inp.whirlwind || inp.focus || inp.falldown {
        return to_idle(d, out);
    }
    out
}

fn apply_die(d, inp, ctx, out) {
    if !inp.die {
        return out;
    }
    out.handled = true;
    out.naux = 0.0;
    // Die_1..4 循环演示（每次死亡换下一段；死亡态锁定，按 0 复位后可再次触发）。
    let dm = get_pos("hero_demo");
    let idx = dm[1].to_int();
    if idx < 0 || idx > 3 {
        idx = 0;
    }
    set_pos("hero_demo", dm[0], ((idx + 1) % 4).to_float(), dm[2]);
    enter_state(d, out, 25, d.die_clips[idx], false, 1.0, d.fade.die)
}

fn defense_hit_end(d, inp, ctx, out) {
    if ctx.t < d.dur.defense_hit {
        return out;
    }
    if inp.defend {
        return enter_state(d, out, 19, "Defense_Loop", true, 1.0, d.fade.defense);
    }
    enter_state(d, out, 21, "Defense_End", false, 1.0, d.fade.defense)
}

fn defense_end_step(d, inp, ctx, out) {
    if inp.defend && ctx.t >= d.dur.defense_end * 0.5 {
        return enter_state(d, out, 19, "Defense_Loop", true, 1.0, d.fade.defense);
    }
    if inp.defend {
        return out;
    }
    if ctx.t >= d.dur.defense_end {
        return to_idle(d, out);
    }
    out
}

fn apply_defense(d, inp, ctx, out) {
    let sid = ctx.sid;
    if sid < 18 || sid > 21 {
        return out;
    }
    out.handled = true;
    if inp.large_hit {
        out.naux = 0.0;
        return enter_state(d, out, 22, "Defense_Broken", false, 1.0, d.fade.defense);
    }
    if inp.hit && (sid == 18 || sid == 19) {
        return enter_state(d, out, 20, "Defense_Hit", false, 1.0, d.fade.defense);
    }
    if sid == 20 {
        return defense_hit_end(d, inp, ctx, out);
    }
    if sid == 21 {
        return defense_end_step(d, inp, ctx, out);
    }
    if !inp.defend {
        return enter_state(d, out, 21, "Defense_End", false, 1.0, d.fade.defense);
    }
    if sid == 18 && ctx.t >= d.dur.defense_start {
        return enter_state(d, out, 19, "Defense_Loop", true, 1.0, d.fade.defense);
    }
    out
}

// 受击方向 → 击退方向（背离来袭方向；无输入按正面受击 = 向背后推）。
fn knockback_dir(ctx) {
    if !ctx.moving {
        let f = facing_vec(ctx.facing);
        return [-f[0], -f[1]];
    }
    let kind = dodge_kind(true, ctx.dirx, ctx.dirz, ctx.facing);
    let w = dodge_wish(kind, ctx.facing);
    [-w[0], -w[1]]
}

fn apply_hurt(d, inp, ctx, out) {
    if inp.large_hit {
        out.handled = true;
        out.naux = 0.0;
        let k = knockback_dir(ctx);
        out.kx = k[0] * d.knockback_dist.large_hit;
        out.kz = k[1] * d.knockback_dist.large_hit;
        return enter_state(d, out, 24, "Large_Hit", false, 1.0, d.fade.hit);
    }
    if inp.hit {
        out.handled = true;
        out.naux = 0.0;
        let k = knockback_dir(ctx);
        out.kx = k[0] * d.knockback_dist.hit;
        out.kz = k[1] * d.knockback_dist.hit;
        let clip = hit_clip(ctx.moving, ctx.dirx, ctx.dirz, ctx.facing);
        return enter_state(d, out, 23, clip, false, 1.0, d.fade.hit);
    }
    out
}

fn apply_static_states(d, ctx, out) {
    let sid = ctx.sid;
    if sid == 22 {
        out.handled = true;
        if ctx.t >= d.dur.defense_broken {
            return to_idle(d, out);
        }
        return out;
    }
    if sid == 26 || sid == 27 {
        out.handled = true;
        let dur = d.dur.equip;
        if sid == 27 {
            dur = d.dur.unarm;
        }
        if ctx.t >= dur {
            return to_idle(d, out);
        }
        return out;
    }
    if sid == 23 || sid == 24 {
        out.handled = true;
        let dur = d.dur.hit;
        if sid == 24 {
            dur = d.dur.large_hit;
        }
        if ctx.t >= dur {
            return to_idle(d, out);
        }
        return out;
    }
    out
}

fn apply_dodge(d, ctx, out) {
    if ctx.sid != 11 {
        return out;
    }
    out.handled = true;
    // 位移窗内保持模板闪避动作；窗后取消（取消即清零动作速度，位移到此为止）。
    if ctx.t <= d.window.dodge_move {
        out.keep_act = true;
    }
    if ctx.t >= d.dur.dodge {
        return to_idle(d, out);
    }
    out
}

fn apply_slide(d, inp, ctx, out) {
    if ctx.sid < 12 || ctx.sid > 14 {
        return out;
    }
    out.handled = true;
    if ctx.sid == 14 {
        if ctx.t >= d.dur.slide_end {
            return to_idle(d, out);
        }
        return out;
    }
    // 滑铲在位移窗内由模板动作 slide_move 驱动（4.5 m/s 沿朝向）；朝向仍随输入缓转。
    out.keep_act = true;
    if ctx.moving {
        out.fx = ctx.dirx;
        out.fz = ctx.dirz;
    }
    if !inp.slide || ctx.t >= d.window.slide_max {
        return enter_state(d, out, 14, "Slide_End", false, 1.0, d.fade.slide);
    }
    if ctx.sid == 12 && ctx.t >= d.dur.slide_start {
        return enter_state(d, out, 13, "Slide_Loop", true, 1.0, d.fade.slide);
    }
    out
}

fn attack_to_dodge(d, ctx, out) {
    let kind = dodge_kind(ctx.moving, ctx.dirx, ctx.dirz, ctx.facing);
    out.naux = kind.to_float();
    out = enter_state(d, out, 11, dodge_clip(kind), false, 1.0, d.fade.dodge);
    dodge_act_into(d, out, kind, ctx.facing)
}

// 连招前 3 段沿用状态 id 15/16/17（兼容 P2 测试），第 4 段起统一 41；段号存 hero_demo.x。
fn combo_sid(idx) {
    if idx == 0 {
        return 15;
    }
    if idx == 1 {
        return 16;
    }
    if idx == 2 {
        return 17;
    }
    41
}

// 连招段：请求模板动作 combo_NN（速度/驱动/朝向锁归模板），方向由 [dx, dz] 指定。
fn attack_enter(d, out, idx, dx, dz) {
    out.naux = 0.0;
    out = enter_state(d, out, combo_sid(idx), d.combo_clips[idx], false, 1.0, d.fade.attack);
    out.nact = combo_act(idx);
    out.actx = dx;
    out.actz = dz;
    out.keep_act = true;
    let dm = get_pos("hero_demo");
    set_pos("hero_demo", idx.to_float(), dm[1], dm[2]);
    set_lock_field(2, 0.0);
    out
}

fn attack_finish(d, ctx, out, idx) {
    if out.naux >= 0.5 && idx < 12 {
        let f = facing_vec(ctx.facing);
        return attack_enter(d, out, idx + 1, f[0], f[1]);
    }
    to_idle(d, out)
}

fn apply_attack(d, inp, ctx, out) {
    let sid = ctx.sid;
    if sid != 41 && (sid < 15 || sid > 17) {
        return out;
    }
    out.handled = true;
    let idx = get_pos("hero_demo")[0].to_int();
    if idx < 0 || idx > 12 {
        idx = 0;
    }
    let dur = d.combo_durs[idx];
    out.keep_act = true;
    if inp.attack && cancel_ready(ctx, dur, d) && idx < 12 {
        out.naux = 1.0;
    }
    if inp.dodge && cancel_ready(ctx, dur, d) {
        return attack_to_dodge(d, ctx, out);
    }
    if ctx.t >= dur {
        return attack_finish(d, ctx, out, idx);
    }
    out
}

fn jump_land(d, inp, ctx, out) {
    if !ctx.moving {
        return to_idle(d, out);
    }
    let tier = tier_of(inp);
    out.tier = tier;
    out.swx = ctx.dirx;
    out.swz = ctx.dirz;
    out = ik(out, d, tier);
    if tier == "sprint" {
        return enter_state(d, out, 7, "Common_Sprint", true, 1.0, d.fade.sprint);
    }
    if tier == "run" {
        return enter_state(d, out, 4, "Common_Run_Start", false, 1.0, d.fade.run);
    }
    enter_state(d, out, 1, "Common_Walk_Start", false, 1.0, d.fade.walk)
}

fn apply_jump(d, inp, ctx, out) {
    let sid = ctx.sid;
    let old = sid >= 36 && sid <= 38;
    if !old && (sid < 8 || sid > 10) {
        return out;
    }
    out.handled = true;
    let st_start = 8;
    let st_loop = 9;
    let st_end = 10;
    let clip_start = "Common_Jump_Start";
    let clip_loop = "Common_Jump_Loop";
    let clip_end = "Common_Jump_End";
    let end_dur = d.dur.jump_end;
    if old {
        st_start = 36;
        st_loop = 37;
        st_end = 38;
        clip_start = "Jump_Start";
        clip_loop = "Jump_Loop";
        clip_end = "Jump_End";
        end_dur = d.old_jump_dur.end;
    }
    // 空中仍给方向 wish：目标速度与空中控制系数由模板（air_control）给出。
    if ctx.moving {
        out.tier = tier_of(inp);
        out.swx = ctx.dirx;
        out.swz = ctx.dirz;
    }
    // 切 Loop 的时机以模板跳跃相位为准（apex = 竖直速度过零，随模板 jump.height/gravity 变化）。
    let apex_reached = ctx.jphase == "apex" || ctx.jphase == "fall" || ctx.jphase == "land";
    if sid == st_start {
        if ctx.grounded && ctx.t > 0.001 {
            return enter_state(d, out, st_end, clip_end, false, 1.0, d.fade.jump);
        }
        if apex_reached {
            return enter_state(d, out, st_loop, clip_loop, true, 1.0, d.fade.jump);
        }
        return out;
    }
    if sid == st_loop && ctx.grounded {
        return enter_state(d, out, st_end, clip_end, false, 1.0, d.fade.jump);
    }
    if sid == st_end && ctx.t >= end_dur {
        return jump_land(d, inp, ctx, out);
    }
    out
}

// ---- 地面状态：高优动作与走跑冲刺状态机 ----

fn start_tier(d, ctx, out, tier) {
    out.tier = tier;
    out.swx = ctx.dirx;
    out.swz = ctx.dirz;
    out = ik(out, d, tier);
    if tier == "sprint" {
        return enter_state(d, out, 7, "Common_Sprint", true, 1.0, d.fade.sprint);
    }
    if tier == "run" {
        return enter_state(d, out, 4, "Common_Run_Start", false, 1.0, d.fade.run);
    }
    enter_state(d, out, 1, "Common_Walk_Start", false, 1.0, d.fade.walk)
}

fn loco_dodge(d, ctx, out) {
    let kind = dodge_kind(ctx.moving, ctx.dirx, ctx.dirz, ctx.facing);
    out.naux = kind.to_float();
    out = enter_state(d, out, 11, dodge_clip(kind), false, 1.0, d.fade.dodge);
    out.handled = true;
    dodge_act_into(d, out, kind, ctx.facing)
}

fn loco_jump(d, inp, ctx, out) {
    out.naux = 0.0;
    out.do_jump = true;
    out.handled = true;
    out = enter_state(d, out, 8, "Common_Jump_Start", false, 1.0, d.fade.jump);
    if ctx.moving {
        out.tier = tier_of(inp);
        out.swx = ctx.dirx;
        out.swz = ctx.dirz;
    }
    out
}

fn loco_jump_old(d, inp, ctx, out) {
    out.naux = 0.0;
    out.do_jump = true;
    out.handled = true;
    out = enter_state(d, out, 36, "Jump_Start", false, 1.0, d.fade.jump);
    if ctx.moving {
        out.tier = tier_of(inp);
        out.swx = ctx.dirx;
        out.swz = ctx.dirz;
    }
    out
}

fn loco_slide(d, ctx, out) {
    let f = facing_vec(ctx.facing);
    out.naux = 0.0;
    out = enter_state(d, out, 12, "Slide_Start", false, 1.0, d.fade.slide);
    out.nact = "slide_move";
    out.actx = f[0];
    out.actz = f[1];
    out.keep_act = true;
    if ctx.moving {
        out.fx = ctx.dirx;
        out.fz = ctx.dirz;
    }
    out.handled = true;
    out
}

fn loco_attack(d, ctx, out) {
    let ax = 0.0;
    let az = 0.0;
    if ctx.moving {
        ax = ctx.dirx;
        az = ctx.dirz;
    } else {
        let f = facing_vec(ctx.facing);
        ax = f[0];
        az = f[1];
    }
    let o = attack_enter(d, out, 0, ax, az);
    o.handled = true;
    o
}

fn loco_defend(d, ctx, out) {
    out.naux = 0.0;
    out = enter_state(d, out, 18, "Defense_Start", false, 1.0, d.fade.defense);
    out.handled = true;
    out
}

fn loco_equip(d, ctx, out) {
    out.naux = 0.0;
    out.handled = true;
    if ctx.armed >= 0.5 {
        out.narmed = 0.0;
        return enter_state(d, out, 27, "Unarm", false, 1.0, d.fade.equip);
    }
    out.narmed = 1.0;
    enter_state(d, out, 26, "Equip", false, 1.0, d.fade.equip)
}

fn loco_browse(d, root, ctx, out) {
    let clips = browse_clips(root);
    if clips.len() == 0 {
        out.acted = false;
        return out;
    }
    out.naux = 0.0;
    out = enter_state(d, out, 28, clips[0], false, 1.0, d.fade.browse);
    out.handled = true;
    out.acted = true;
    log_browse(0, clips.len(), clips[0]);
    out
}

fn loco_idle(d, inp, ctx, out) {
    out.handled = true;
    if ctx.lock >= 0.5 {
        if ctx.moving {
            return start_strafe(d, inp, ctx, out, tier_of(inp));
        }
        return idle_locked(d, ctx, out);
    }
    if ctx.moving {
        return start_tier(d, ctx, out, tier_of(inp));
    }
    ik(out, d, "idle")
}

fn walk_end(d, inp, ctx, out) {
    if !ctx.moving {
        if ctx.t >= d.dur.walk_end {
            return to_idle(d, out);
        }
        return out;
    }
    start_tier(d, ctx, out, tier_of(inp))
}

fn loco_walk(d, inp, ctx, out) {
    out.handled = true;
    out = ik(out, d, "walk");
    if ctx.sid == 3 {
        return walk_end(d, inp, ctx, out);
    }
    if !ctx.moving {
        return enter_state(d, out, 3, "Common_Walk_End", false, 1.0, d.fade.walk_end);
    }
    if inp.sprint || inp.run {
        return start_tier(d, ctx, out, tier_of(inp));
    }
    out.tier = "walk";
    out.swx = ctx.dirx;
    out.swz = ctx.dirz;
    if ctx.sid == 1 && ctx.t >= d.dur.walk_start {
        return enter_state(d, out, 2, "Common_Walk_Loop", true, 1.0, d.fade.walk);
    }
    out
}

fn run_end(d, inp, ctx, out) {
    if !ctx.moving {
        if ctx.t >= d.dur.run_end {
            return to_idle(d, out);
        }
        return out;
    }
    start_tier(d, ctx, out, tier_of(inp))
}

fn loco_run(d, inp, ctx, out) {
    out.handled = true;
    out = ik(out, d, "run");
    if ctx.sid == 6 {
        return run_end(d, inp, ctx, out);
    }
    if !ctx.moving {
        return enter_state(d, out, 6, "Common_Run_End", false, 1.0, d.fade.run_end);
    }
    if inp.sprint {
        return start_tier(d, ctx, out, "sprint");
    }
    if !inp.run {
        return start_tier(d, ctx, out, "walk");
    }
    out.tier = "run";
    out.swx = ctx.dirx;
    out.swz = ctx.dirz;
    if ctx.sid == 4 && ctx.t >= d.dur.run_start {
        return enter_state(d, out, 5, "Common_Run_Loop", true, 1.0, d.fade.run);
    }
    out
}

fn loco_sprint(d, inp, ctx, out) {
    out.handled = true;
    if !ctx.moving {
        return to_idle(d, out);
    }
    if !inp.sprint {
        if inp.run {
            out.tier = "run";
            out.swx = ctx.dirx;
            out.swz = ctx.dirz;
            out = ik(out, d, "run");
            return enter_state(d, out, 5, "Common_Run_Loop", true, 1.0, d.fade.run);
        }
        return start_tier(d, ctx, out, "walk");
    }
    out.tier = "sprint";
    out.swx = ctx.dirx;
    out.swz = ctx.dirz;
    ik(out, d, "sprint")
}

// ---- P3 扩展组：八向锁定移动 / Turn / 方向滑铲 / 旧跳跃 / Run_Sprint / 连招 / 蓄力 / 旋风 / SP / 处决 / 倒地 ----

fn strafe_dir8(moving, dirx, dirz, yaw) {
    if !moving {
        return -1;
    }
    let a = atan(dirx, dirz) * 57.29577951308232;
    let delta = wrap180(a - yaw);
    let idx = floor((delta + 22.5) / 45.0).to_int();
    let m = idx % 8;
    if m < 0 {
        m += 8;
    }
    m
}

fn strafe_sfx(d, dir) {
    if dir < 0 || dir >= 8 {
        return "F";
    }
    d.strafe_dirs[dir]
}

fn strafe_has_stage(tier, sfx) {
    if tier == "run" {
        return sfx == "F";
    }
    sfx == "F" || sfx == "B" || sfx == "L" || sfx == "R"
}

fn strafe_start_dur(d, tier, sfx) {
    if tier == "run" {
        return d.dur.strafe_run_f_start;
    }
    if d.strafe_start_dur.contains(sfx) {
        return d.strafe_start_dur[sfx];
    }
    0.0
}

fn strafe_end_dur(d, tier, sfx) {
    if tier == "run" {
        return d.dur.strafe_run_f_end;
    }
    if d.strafe_end_dur.contains(sfx) {
        return d.strafe_end_dur[sfx];
    }
    0.0
}

// 锁定移动动作 id（速度/驱动归模板：strafe_walk / strafe_run_<dir>）。
fn strafe_act(d, tier, dir) {
    if tier == "run" {
        return "strafe_run_" + strafe_sfx(d, dir).to_lower();
    }
    "strafe_walk"
}

fn strafe_clip(tier, sfx, part) {
    let base = "Strafe_Walk_";
    if tier == "run" {
        base = "Strafe_Run_";
    }
    base += sfx;
    base += part;
    base
}

fn strafe_sid(tier, part) {
    if tier == "run" {
        return 32 + part;
    }
    29 + part
}

fn strafe_fade(d, tier) {
    if tier == "run" {
        return d.fade.run;
    }
    d.fade.walk
}

fn start_strafe(d, inp, ctx, out, tier) {
    let dir = strafe_dir8(ctx.moving, ctx.dirx, ctx.dirz, ctx.yaw);
    if dir < 0 {
        return out;
    }
    let sfx = strafe_sfx(d, dir);
    out.nfdeg = ctx.yaw;
    out.nact = strafe_act(d, tier, dir);
    out.actx = ctx.dirx;
    out.actz = ctx.dirz;
    out.keep_act = true;
    out = ik(out, d, tier);
    out.naux = dir.to_float();
    if strafe_has_stage(tier, sfx) {
        return enter_state(
            d,
            out,
            strafe_sid(tier, 0),
            strafe_clip(tier, sfx, "_Start"),
            false,
            1.0,
            strafe_fade(d, tier),
        );
    }
    enter_state(
        d,
        out,
        strafe_sid(tier, 1),
        strafe_clip(tier, sfx, ""),
        true,
        1.0,
        strafe_fade(d, tier),
    )
}

fn strafe_end_step(d, inp, ctx, out, tier, sfx) {
    if ctx.moving {
        let want = "walk";
        if inp.run || inp.sprint {
            want = "run";
        }
        return start_strafe(d, inp, ctx, out, want);
    }
    out.nfdeg = ctx.yaw;
    out = ik(out, d, tier);
    if ctx.t >= strafe_end_dur(d, tier, sfx) {
        return to_idle(d, out);
    }
    out
}

fn strafe_move_step(d, inp, ctx, out, tier, sfx, dir, part) {
    out.nfdeg = ctx.yaw;
    let want = "walk";
    if inp.run || inp.sprint {
        want = "run";
    }
    if !ctx.moving {
        if strafe_has_stage(tier, sfx) {
            out.naux = dir.to_float();
            out = ik(out, d, tier);
            return enter_state(
                d,
                out,
                strafe_sid(tier, 2),
                strafe_clip(tier, sfx, "_End"),
                false,
                1.0,
                strafe_fade(d, tier),
            );
        }
        return to_idle(d, out);
    }
    let ndir = strafe_dir8(true, ctx.dirx, ctx.dirz, ctx.yaw);
    if ndir != dir || want != tier {
        return start_strafe(d, inp, ctx, out, want);
    }
    out.keep_act = true;
    out = ik(out, d, tier);
    out.naux = dir.to_float();
    if part == 0 {
        if ctx.t >= strafe_start_dur(d, tier, sfx) {
            return enter_state(
                d,
                out,
                strafe_sid(tier, 1),
                strafe_clip(tier, sfx, ""),
                true,
                1.0,
                strafe_fade(d, tier),
            );
        }
    }
    out
}

fn strafe_turn_step(d, inp, ctx, out) {
    if ctx.lock < 0.5 {
        return to_idle(d, out);
    }
    if ctx.moving {
        let tier = "walk";
        if inp.run || inp.sprint {
            tier = "run";
        }
        return start_strafe(d, inp, ctx, out, tier);
    }
    if ctx.t >= d.turn_dur {
        out.yawn = ctx.aux;
        return to_idle(d, out);
    }
    out
}

fn apply_strafe(d, inp, ctx, out) {
    let sid = ctx.sid;
    if sid < 29 || sid > 35 {
        return out;
    }
    out.handled = true;
    if sid == 35 {
        return strafe_turn_step(d, inp, ctx, out);
    }
    if ctx.lock < 0.5 {
        return to_idle(d, out);
    }
    let tier = "walk";
    if sid >= 32 {
        tier = "run";
    }
    let dir = ctx.aux.to_int();
    if dir < 0 || dir >= 8 {
        dir = 0;
    }
    let sfx = strafe_sfx(d, dir);
    if sid == 31 || sid == 34 {
        return strafe_end_step(d, inp, ctx, out, tier, sfx);
    }
    let part = 1;
    if sid == 29 || sid == 32 {
        part = 0;
    }
    strafe_move_step(d, inp, ctx, out, tier, sfx, dir, part)
}

fn idle_locked(d, ctx, out) {
    let diff = wrap180(ctx.yaw - ctx.facing);
    if absf(diff) >= 45.0 {
        let side = "R";
        if diff < 0.0 {
            side = "L";
        }
        let ang = 90;
        if absf(diff) >= 135.0 {
            ang = 180;
        }
        out.naux = ctx.yaw;
        return enter_state(
            d,
            out,
            35,
            "Turn_" + side + ang.to_string(),
            false,
            1.0,
            d.fade.walk,
        );
    }
    out.nfdeg = ctx.yaw;
    ik(out, d, "idle")
}

// ---- 方向滑铲（Slide_F/B/L/R，单段；X + 移动方向，默认 F） ----

fn slide_dir_clip(kind) {
    if kind == 1 {
        return "Slide_B";
    }
    if kind == 2 {
        return "Slide_L";
    }
    if kind == 3 {
        return "Slide_R";
    }
    "Slide_F"
}

fn slide_dir_act(kind) {
    if kind == 1 {
        return "slide_b";
    }
    if kind == 2 {
        return "slide_l";
    }
    if kind == 3 {
        return "slide_r";
    }
    "slide_f"
}

fn loco_slide_dir(d, ctx, out) {
    out.handled = true;
    let fr = ctx.facing * 0.017453292519943295;
    let wx = sin(fr);
    let wz = cos(fr);
    let ang = ctx.facing;
    let kind = 0;
    if ctx.moving {
        wx = ctx.dirx;
        wz = ctx.dirz;
        ang = yaw_of(wx, wz);
        kind = dodge_kind(true, wx, wz, ctx.facing);
    }
    out.naux = ang;
    out = enter_state(d, out, 39, slide_dir_clip(kind), false, 1.0, d.fade.slide);
    out.nact = slide_dir_act(kind);
    out.actx = wx;
    out.actz = wz;
    out.keep_act = true;
    out
}

fn apply_slide_dir(d, ctx, out) {
    if ctx.sid != 39 {
        return out;
    }
    out.handled = true;
    let ang = ctx.aux;
    let rad = ang * 0.017453292519943295;
    let wx = sin(rad);
    let wz = cos(rad);
    let kind = dodge_kind(true, wx, wz, ctx.facing);
    let dur = d.slide_dir_durs[kind];
    let mv = d.window.slide_max;
    if dur < mv {
        mv = dur;
    }
    if ctx.t <= mv {
        out.keep_act = true;
    }
    out.naux = ang;
    if ctx.t >= dur {
        return to_idle(d, out);
    }
    out
}

// ---- Run_Sprint（独立冲刺片段，8.10 m/s；速度归模板动作 run_sprint） ----

fn loco_runsprint(d, ctx, out) {
    out.handled = true;
    out.fx = ctx.dirx;
    out.fz = ctx.dirz;
    out = ik(out, d, "run");
    out = enter_state(d, out, 40, "Run_Sprint", true, 1.0, d.fade.sprint);
    out.nact = "run_sprint";
    out.actx = ctx.dirx;
    out.actz = ctx.dirz;
    out.keep_act = true;
    out
}

fn loco_runsprint_step(d, inp, ctx, out) {
    out.handled = true;
    if !ctx.moving {
        return to_idle(d, out);
    }
    if !inp.run_sprint {
        let tier = "walk";
        if inp.run || inp.sprint {
            tier = "run";
        }
        return start_tier(d, ctx, out, tier);
    }
    out.keep_act = true;
    out.fx = ctx.dirx;
    out.fz = ctx.dirz;
    ik(out, d, "run")
}

// ---- FocusEnergy 蓄力（O 按住：L/R_Loop → Enhance → Attack01/02/03） ----

fn side_name(side) {
    if side == 0 {
        return "L";
    }
    "R"
}

fn focus_act(side, idx) {
    if side == 0 {
        return "focus_l_a01";
    }
    if idx == 0 {
        return "focus_r_a01";
    }
    if idx == 1 {
        return "focus_r_a02";
    }
    "focus_r_a03"
}

fn focus_attack_dur(d, side, idx) {
    if side == 0 {
        return d.focus_dur.l_a01;
    }
    if idx == 0 {
        return d.focus_dur.r_a01;
    }
    if idx == 1 {
        return d.focus_dur.r_a02;
    }
    d.focus_dur.r_a03
}

fn focus_enter_attack(d, ctx, out, side, idx) {
    let f = facing_vec(ctx.facing);
    out.naux = (side * 10 + idx).to_float();
    out = enter_state(
        d,
        out,
        44,
        "FocusEnergy_" + side_name(side) + "_Attack0" + (idx + 1).to_string(),
        false,
        1.0,
        d.fade.attack,
    );
    out.nact = focus_act(side, idx);
    out.actx = f[0];
    out.actz = f[1];
    out.keep_act = true;
    out
}

fn loco_focus(d, inp, ctx, out) {
    out.handled = true;
    let side = 1;
    if inp.mx < -0.5 {
        side = 0;
    }
    out.naux = side.to_float();
    enter_state(
        d,
        out,
        42,
        "FocusEnergy_" + side_name(side) + "_Loop",
        true,
        1.0,
        d.fade.attack,
    )
}

fn apply_focus(d, inp, ctx, out) {
    let sid = ctx.sid;
    if sid < 42 || sid > 44 {
        return out;
    }
    out.handled = true;
    let raw = ctx.aux.to_int();
    if sid == 42 {
        out.naux = raw.to_float();
        if !inp.focus {
            out.naux = (raw * 10).to_float();
            let clipv = "FocusEnergy_" + side_name(raw) + "_Enhance";
            return enter_state(d, out, 43, clipv, false, 1.0, d.fade.attack);
        }
        return out;
    }
    let side = raw / 10;
    let idx = raw % 10;
    if sid == 43 {
        out.naux = raw.to_float();
        if ctx.t >= d.focus_dur.enhance {
            return focus_enter_attack(d, ctx, out, side, 0);
        }
        return out;
    }
    out.keep_act = true;
    out.naux = raw.to_float();
    if ctx.t >= focus_attack_dur(d, side, idx) {
        if side == 1 && idx < 2 {
            return focus_enter_attack(d, ctx, out, side, idx + 1);
        }
        return to_idle(d, out);
    }
    out
}

// ---- Whirlwind 旋风（1 按住：Start → Loop → End / PowerEnd1 / PowerEnd2） ----

fn whirl_end_clip(kind) {
    if kind == 1 {
        return "Whirlwind_PowerEnd1";
    }
    if kind == 2 {
        return "Whirlwind_PowerEnd2";
    }
    "Whirlwind_End"
}

fn whirl_act(kind) {
    if kind == 1 {
        return "whirl_p1";
    }
    if kind == 2 {
        return "whirl_p2";
    }
    "whirl_end"
}

fn whirl_end_dur(d, kind) {
    if kind == 1 {
        return d.whirl_dur.p1;
    }
    if kind == 2 {
        return d.whirl_dur.p2;
    }
    d.whirl_dur.end
}

// 请求/保持模板旋风动作（驱动方向 = 当前朝向）。
fn whirl_act_into(out, ctx, act) {
    let f = facing_vec(ctx.facing);
    out.nact = act;
    out.actx = f[0];
    out.actz = f[1];
    out.keep_act = true;
    out
}

fn loco_whirl(d, ctx, out) {
    out.handled = true;
    out.naux = 0.0;
    out = enter_state(d, out, 45, "Whirlwind_Start", false, 1.0, d.fade.attack);
    whirl_act_into(out, ctx, "whirl_start")
}

fn whirl_enter_loop(d, ctx, out) {
    out.naux = 0.0;
    out = enter_state(d, out, 46, "Whirlwind_Loop", true, 1.0, d.fade.attack);
    whirl_act_into(out, ctx, "whirl_loop")
}

fn whirl_enter_end(d, ctx, out, kind) {
    out.naux = kind.to_float();
    out = enter_state(d, out, 47, whirl_end_clip(kind), false, 1.0, d.fade.attack);
    whirl_act_into(out, ctx, whirl_act(kind))
}

fn apply_whirl(d, inp, ctx, out) {
    let sid = ctx.sid;
    if sid < 45 || sid > 47 {
        return out;
    }
    out.handled = true;
    out.keep_act = true;
    if sid == 45 {
        out.naux = 0.0;
        if ctx.t >= d.whirl_dur.start {
            return whirl_enter_loop(d, ctx, out);
        }
        return out;
    }
    if sid == 46 {
        if !inp.whirlwind {
            let kind = 0;
            if ctx.t >= 1.6 {
                kind = 2;
            } else if ctx.t >= 0.8 {
                kind = 1;
            }
            return whirl_enter_end(d, ctx, out, kind);
        }
        return out;
    }
    let kind = ctx.aux.to_int();
    out.naux = kind.to_float();
    if ctx.t >= whirl_end_dur(d, kind) {
        return to_idle(d, out);
    }
    out
}

// ---- SP 连段（2：SP_Combo_1 → 再按 SP_Combo_1_1 → 再按 SP2） ----

fn sp_act_into(out, ctx, act) {
    let f = facing_vec(ctx.facing);
    out.nact = act;
    out.actx = f[0];
    out.actz = f[1];
    out.keep_act = true;
    out
}

fn loco_sp(d, ctx, out) {
    out.handled = true;
    out.naux = 0.0;
    out = enter_state(d, out, 48, "SP_Combo_1", false, 1.0, d.fade.attack);
    sp_act_into(out, ctx, "sp_1")
}

fn apply_sp(d, inp, ctx, out) {
    let sid = ctx.sid;
    if sid < 48 || sid > 50 {
        return out;
    }
    out.handled = true;
    let fd = d.fade.attack;
    if sid == 48 {
        out.keep_act = true;
        let cyc = d.sp_dur.one;
        if inp.sp && cancel_ready(ctx, cyc, d) {
            out.naux = 1.0;
        }
        if ctx.t >= cyc {
            if out.naux >= 0.5 {
                out.naux = 0.0;
                out = enter_state(d, out, 49, "SP_Combo_1_1", false, 1.0, fd);
                return sp_act_into(out, ctx, "sp_1_1");
            }
            return to_idle(d, out);
        }
        return out;
    }
    if sid == 49 {
        out.keep_act = true;
        let cyc = d.sp_dur.one_1;
        if inp.sp && cancel_ready(ctx, cyc, d) {
            out.naux = 1.0;
        }
        if ctx.t >= cyc {
            if out.naux >= 0.5 {
                out.naux = 0.0;
                out = enter_state(d, out, 50, "SP2", false, 1.0, fd);
                return sp_act_into(out, ctx, "sp_2");
            }
            return to_idle(d, out);
        }
        return out;
    }
    out.keep_act = true;
    if ctx.t >= d.sp_dur.sp2 {
        return to_idle(d, out);
    }
    out
}

// ---- Execution / Ambush 处决八段（3 每次轮换一段；Execution2/Executed2 根旋转 180° 结束后叠加到朝向） ----

fn loco_execution(d, ctx, out) {
    out.handled = true;
    let dm = get_pos("hero_demo");
    let idx = dm[2].to_int();
    if idx < 0 || idx >= 8 {
        idx = 0;
    }
    set_pos("hero_demo", dm[0], dm[1], ((idx + 1) % 8).to_float());
    let f = facing_vec(ctx.facing);
    out.naux = idx.to_float();
    out = enter_state(d, out, 52, d.exec_clips[idx], false, 1.0, d.fade.attack);
    out.nact = exec_act(idx);
    out.actx = f[0];
    out.actz = f[1];
    out.keep_act = true;
    out
}

fn apply_execution(d, ctx, out) {
    if ctx.sid != 52 {
        return out;
    }
    out.handled = true;
    let idx = ctx.aux.to_int();
    if idx < 0 || idx >= 8 {
        idx = 0;
    }
    out.keep_act = true;
    out.naux = idx.to_float();
    if ctx.t >= d.exec_durs[idx] {
        if idx == 3 || idx == 6 {
            // 根旋转 180° 叠加到朝向：直接以新朝向落位（等同骨架瞬间对齐）。
            out.yawn = wrap180(ctx.facing + 180.0);
        }
        return to_idle(d, out);
    }
    out
}

// ---- Falldown（5 按住：Start → Loop；松开 End；S/下方向 = B 套） ----

fn falldown_clip(dir, part) {
    let base = "Falldown_F_";
    if dir == 1 {
        base = "Falldown_B_";
    }
    if part == 0 {
        base += "Start";
    } else if part == 1 {
        base += "Loop";
    } else {
        base += "End";
    }
    base
}

fn loco_falldown(d, inp, ctx, out) {
    out.handled = true;
    let dir = 0;
    if inp.my < -0.5 {
        dir = 1;
    }
    out.naux = (dir * 10).to_float();
    enter_state(d, out, 51, falldown_clip(dir, 0), false, 1.0, d.fade.hit)
}

fn apply_falldown(d, inp, ctx, out) {
    if ctx.sid != 51 {
        return out;
    }
    out.handled = true;
    let aux = ctx.aux.to_int();
    let dir = aux / 10;
    let stage = aux % 10;
    out.naux = aux.to_float();
    if stage == 0 {
        let sd = d.falldown_dur.f_start;
        if dir == 1 {
            sd = d.falldown_dur.b_start;
        }
        if ctx.t >= sd {
            out.naux = (dir * 10 + 1).to_float();
            return enter_state(d, out, 51, falldown_clip(dir, 1), true, 1.0, d.fade.hit);
        }
        return out;
    }
    if stage == 1 {
        if !inp.falldown {
            out.naux = (dir * 10 + 2).to_float();
            return enter_state(d, out, 51, falldown_clip(dir, 2), false, 1.0, d.fade.hit);
        }
        return out;
    }
    let ed = d.falldown_dur.f_end;
    if dir == 1 {
        ed = d.falldown_dur.b_end;
    }
    if ctx.t >= ed {
        return to_idle(d, out);
    }
    out
}

// 扩展状态分派：39 方向滑铲 / 42-44 蓄力 / 45-47 旋风 / 48-50 SP / 51 倒地 / 52 处决
fn apply_extras(d, inp, ctx, out) {
    let sid = ctx.sid;
    if sid == 39 {
        return apply_slide_dir(d, ctx, out);
    }
    if sid >= 42 && sid <= 44 {
        return apply_focus(d, inp, ctx, out);
    }
    if sid >= 45 && sid <= 47 {
        return apply_whirl(d, inp, ctx, out);
    }
    if sid >= 48 && sid <= 50 {
        return apply_sp(d, inp, ctx, out);
    }
    if sid == 51 {
        return apply_falldown(d, inp, ctx, out);
    }
    if sid == 52 {
        return apply_execution(d, ctx, out);
    }
    out
}

fn loco_priority(d, root, inp, ctx, out) {
    let acted = false;
    let o = out;
    // P3 扩展触发：演示/战斗动作（倒地、处决优先于闪避；方向滑铲、SP、蓄力、旋风、旧跳、Run_Sprint）。
    if !acted && inp.falldown && ctx.grounded {
        acted = true;
        o = loco_falldown(d, inp, ctx, o);
    }
    if !acted && inp.execution && ctx.grounded {
        acted = true;
        o = loco_execution(d, ctx, o);
    }
    if !acted && inp.dodge && ctx.grounded {
        acted = true;
        o = loco_dodge(d, ctx, o);
    }
    if !acted && inp.jump && ctx.grounded {
        acted = true;
        o = loco_jump(d, inp, ctx, o);
    }
    if !acted && inp.jump_combat && ctx.grounded {
        acted = true;
        o = loco_jump_old(d, inp, ctx, o);
    }
    if !acted && inp.slide_dir && ctx.grounded {
        acted = true;
        o = loco_slide_dir(d, ctx, o);
    }
    if !acted && inp.slide && ctx.moving && ctx.grounded {
        acted = true;
        o = loco_slide(d, ctx, o);
    }
    if !acted && inp.sp && ctx.grounded {
        acted = true;
        o = loco_sp(d, ctx, o);
    }
    if !acted && inp.focus && ctx.grounded {
        acted = true;
        o = loco_focus(d, inp, ctx, o);
    }
    if !acted && inp.whirlwind && ctx.grounded {
        acted = true;
        o = loco_whirl(d, ctx, o);
    }
    if !acted && inp.attack {
        acted = true;
        o = loco_attack(d, ctx, o);
    }
    if !acted && inp.defend {
        acted = true;
        o = loco_defend(d, ctx, o);
    }
    if !acted && inp.equip && ctx.sid == 0 && !ctx.moving {
        acted = true;
        o = loco_equip(d, ctx, o);
    }
    if !acted && inp.run_sprint && ctx.moving && ctx.grounded && ctx.sid != 40 && ctx.lock < 0.5 {
        acted = true;
        o = loco_runsprint(d, ctx, o);
    }
    if !acted && (inp.browse_next || inp.browse_prev) {
        o = loco_browse(d, root, ctx, o);
        acted = o.acted;
    }
    o.acted = acted;
    o
}

fn loco_machine(d, inp, ctx, out, root) {
    if ctx.sid == 0 {
        return loco_idle(d, inp, ctx, out);
    }
    if ctx.sid >= 1 && ctx.sid <= 3 {
        return loco_walk(d, inp, ctx, out);
    }
    if ctx.sid >= 4 && ctx.sid <= 6 {
        return loco_run(d, inp, ctx, out);
    }
    if ctx.sid == 7 {
        return loco_sprint(d, inp, ctx, out);
    }
    if ctx.sid >= 29 && ctx.sid <= 35 {
        return apply_strafe(d, inp, ctx, out);
    }
    if ctx.sid == 40 {
        return loco_runsprint_step(d, inp, ctx, out);
    }
    loco_browse(d, root, ctx, out)
}

fn apply_loco(d, root, inp, ctx, out) {
    let o = loco_priority(d, root, inp, ctx, out);
    if o.acted {
        o.acted = false;
        return o;
    }
    // 锁定/解锁切换：普通走跑冲刺态立即并入 Strafe 或回 Idle（Idle 下的锁定由 loco_idle 处理）。
    if ctx.lock >= 0.5 && ((ctx.sid >= 1 && ctx.sid <= 7) || ctx.sid == 40) {
        o.handled = true;
        if ctx.moving {
            return start_strafe(d, inp, ctx, o, tier_of(inp));
        }
        return to_idle(d, o);
    }
    loco_machine(d, inp, ctx, o, root)
}

// ---- 写回：控制器步进 → 状态/动画/实体/IK → 相机/HUD/日志 ----

// 上一帧 → 本帧的水平位移 / 坡度（|Δy| / 水平位移）。平地坡度 ≈ 0，16.7° 坡 ≈ 0.3，上台阶单帧 > 1。
fn hdist_of(prev, pp) {
    let hx = pp[0] - prev[0];
    let hz = pp[2] - prev[2];
    sqrt(hx * hx + hz * hz)
}

fn slope_of(prev, pp) {
    let hd = hdist_of(prev, pp);
    if hd <= 0.0005 {
        return 0.0;
    }
    absf(pp[1] - prev[1]) / hd
}

// IK 声明的幂等同步：只在「切片段」「开关切换」「补偿偏移变化」时写，避免每帧 set 清掉 rest 还原。
fn sync_ik(reset, ik_on, off, cur_off) {
    let has = anim_ik_chains("").len() > 0;
    let switch_on = anim_ik_enabled("");
    let changed_off = ik_on && has && absf(off - cur_off) > 0.00001;
    if reset || ik_on != has || changed_off || ik_on != switch_on {
        if ik_on {
            anim_ik_set_enabled("", true);
            set_ik(1.0, off);
        } else {
            anim_ik_set_enabled("", false);
            anim_ik_clear("");
        }
    }
}

fn finish_frame(d, root, inp, ctx, out) {
    let prev = get_pos("hero_prev");
    let ik_node = get_pos("hero_ik");

    // 模板唯一朝向权威（C6）：脚本只在「复位 / 锁定切换 / Turn 结束 / 处决翻面」时
    // 用 motion_teleport 直接落位与设朝向；其余朝向变化一律由模板 turn_rate 推进。
    if out.teleport {
        motion_teleport(root, d.origin.x, d.origin.y, d.origin.z, 0.0);
    } else if out.yawn != 99999.0 {
        motion_teleport(root, ctx.feet[0], ctx.feet[1], ctx.feet[2], out.yawn);
    }
    // 受击击退：作为外力位移交给模板（裁剪/碰撞/落地都在模板与求解器侧完成）。
    if out.kx != 0.0 || out.kz != 0.0 {
        motion_push_external(root, out.kx, 0.0, out.kz);
    }

    // 组装 MotionCommand（契约 §5.1）：wish 只给方向（满幅），速度由模板 tier / 动作驱动；
    // 动作仅在请求帧下发（同 id 不重启），离开动作态自动取消（取消清速度，C5 真实减速归模板）。
    let cmd = #{ dt: ctx.dt, wish_x: out.swx, wish_z: out.swz, tier: out.tier };
    if out.nact != "" && out.nact != ctx.act_id {
        cmd.action = out.nact;
        cmd.action_dir_x = out.actx;
        cmd.action_dir_z = out.actz;
    }
    if !out.keep_act && ctx.act_id != "" {
        cmd.cancel_action = true;
    }
    if out.do_jump {
        cmd.jump = true;
    }
    if out.nfdeg != 99999.0 {
        cmd.face_target_deg = out.nfdeg;
    }
    if out.fx != 0.0 || out.fz != 0.0 {
        cmd.face_target_x = out.fx;
        cmd.face_target_z = out.fz;
    }
    // 片段基准速度（C5）：本帧要播放的片段（切片段当帧用新片段名），模板据此在
    // 动作无 base_speed 时算 anim_rate_hint = speed / clip_base_speed。
    let base_clip = clip_canon(anim_clip(""));
    if out.do_play {
        base_clip = out.nclip;
    }
    let cbs = clip_base_speed(d, base_clip);
    if cbs > 0.0 {
        cmd.clip_base_speed = cbs;
    }
    let step_res = motion_step(root, cmd);

    let pp = [d.origin.x, d.origin.y, d.origin.z];
    let facing = ctx.facing;
    let grounded_now = false;
    let wmode = "script";
    let hint = 0.0;
    if step_res.ok {
        pp = step_res.feet;
        facing = step_res.facing_deg;
        grounded_now = step_res.grounded;
        wmode = step_res.writeback_mode;
        hint = step_res.anim_rate_hint;
    }

    // 坡面/台阶行进时控制器脚底按「前缘对齐」高于中心地表（M2-B03 口径），
    // 地面 IK 会把下坡侧腿拉直超限：不平地形上按 extra 抬升目标（0.36 m），
    // 刚跨完不平地形 0.35 s 内仍按补偿走；停在不平地形上（timer>0 且未移动）关闭 IK
    // 让动画按自身姿态站立；空中一律关闭 IK。
    // hero_ik = [不平地形冷却计时, 当前已应用的 ground_offset, 0]。
    let hd = hdist_of(prev, pp);
    let moving = hd > 0.0005;
    let uneven = slope_of(prev, pp) > 0.06;
    let timer_prev = ik_node[0];
    let cur_off = ik_node[1];
    let timer = timer_prev;
    if out.teleport {
        timer = 0.0;
    } else if uneven {
        timer = 0.35;
    } else if moving && timer_prev > ctx.dt {
        timer = timer_prev - ctx.dt;
    }
    let has_rough = !out.teleport && (uneven || timer > 0.0);
    // IK 总开关：hero_ik[2] > 0.5 为开（初值来自 hero_data.ik_enabled，默认关）；
    // 按 ik_toggle 键翻转。关闭时走完全纯动画，不做任何 IK 后处理。
    let ik_switch = ik_node[2] > 0.5;
    if inp.ik_toggle {
        ik_switch = !ik_switch;
        let note = "[GSC] IK 开关 -> ";
        if ik_switch {
            note += "开";
        } else {
            note += "关";
        }
        log(note);
    }
    let ik_on = false;
    let ik_off = out.ik_off;
    if ik_switch && out.want_ik && grounded_now {
        if moving {
            ik_on = true;
            if has_rough {
                ik_off = out.ik_off + 0.36;
            }
        } else if !has_rough {
            ik_on = true;
        }
    }

    put_state(out.ns, out.nt, out.naux);
    put_face(facing, out.narmed, ctx.conflicts);

    if out.do_play {
        play(out.nclip, out.nloop, out.nrate, out.nfade);
        log_transition(out.nclip, out.ns);
    }
    // 动态动画速率（C5）：移动态用模板输出 anim_rate_hint（speed / clip_base_speed），
    // 起步加速、收步减速、滑铲片段基准差与招式均速匹配都由此驱动。
    if step_res.ok && is_dyn_state(out.ns) && hint > 0.02 {
        set_anim_speed("", clampf(hint, 0.02, 3.0));
    }
    sync_ik(out.do_play, ik_on, ik_off, cur_off);

    let applied = -1.0;
    if ik_on {
        applied = ik_off;
    }
    let ik_flag = 0.0;
    if ik_switch {
        ik_flag = 1.0;
    }
    set_pos("hero_ik", timer, applied, ik_flag);
    set_pos("hero_prev", pp[0], pp[1], pp[2]);
    // 写回（C2/C7）：script 模式由脚本写视觉根且只写 yaw；host 模式由装配层写，脚本跳过。
    if wmode == "script" {
        set_pos(root, pp[0], pp[1], pp[2]);
        set_rot(root, 0.0, facing, 0.0);
    }
    update_camera(d, pp, ctx.dt);

    if out.do_play || (frame() % 15) == 0 {
        update_hud(d, out.ns, pp, grounded_now);
    }
    if (frame() % 30) == 0 {
        log_status(d, out.ns, pp, grounded_now);
    }
}

fn on_update(dt) {
    let d = hero_data();
    let root = asset_prefix();
    if root == "" {
        return;
    }
    let inp = collect_input(d);
    update_lock(inp);
    update_event_latch();
    // 锁定开启当帧：朝向立即对齐相机 yaw，避免一开锁定就被判成 Turn（模板是朝向权威，
    // 用 motion_teleport 同位置落位 + 新 yaw）。
    if inp.lock && get_pos("hero_lock")[0] >= 0.5 {
        let ms0 = motion_state(root);
        let cam0 = get_pos("hero_cam");
        motion_teleport(root, ms0.feet[0], ms0.feet[1], ms0.feet[2], cam0[0]);
    }
    let ctx = build_ctx(d, root, inp, dt);
    let out = base_out(d, ctx);

    out = apply_reset(d, inp, ctx, out);
    if !out.handled {
        out = apply_dead(ctx, out);
    }
    if !out.handled {
        out = apply_browse(d, root, inp, ctx, out);
    }
    if !out.handled {
        out = apply_die(d, inp, ctx, out);
    }
    if !out.handled {
        out = apply_defense(d, inp, ctx, out);
    }
    if !out.handled {
        out = apply_hurt(d, inp, ctx, out);
    }
    if !out.handled {
        out = apply_static_states(d, ctx, out);
    }
    if !out.handled {
        out = apply_dodge(d, ctx, out);
    }
    if !out.handled {
        out = apply_slide(d, inp, ctx, out);
    }
    if !out.handled {
        out = apply_attack(d, inp, ctx, out);
    }
    if !out.handled {
        out = apply_jump(d, inp, ctx, out);
    }
    if !out.handled {
        out = apply_extras(d, inp, ctx, out);
    }
    if !out.handled {
        out = apply_loco(d, root, inp, ctx, out);
    }
    finish_frame(d, root, inp, ctx, out);
}
