// 元素属性组合特效展示场景（element_matrix 4×4 样例）
//
// 运行（窗口）：
//   cargo run -p r3e-app -- scenes/element_combo.r3e.json scenes/element_combo.rhai
// 启动器：场景列表选 element_combo 点启动（自动带同目录 element_combo.rhai）
// 无窗口冒烟：
//   cargo run -p r3e-app -- scenes/element_combo.r3e.json scenes/element_combo.rhai --headless-frames 900
//
// 内容：
//   - hit 侧（element_matrix hitboxes）：none / fire / water / lightning
//   - hurt 侧（element_matrix hurtboxes，由 target phase 切换）：none / fire / water / lightning
//   - 无属性 × 无属性：无任何特效 cue；任一有属性：按 element_fx 分别产出 hit（攻击方）与 hurt（受击方）两侧表现档
//   - fx_reactions：水克火 overcome 1.5x + reaction_steam、雷遇水 generate 1.25x + reaction_spark、
//     火打水 cancel 0.5x 且不产出 reaction（抵消样例）
//   - 属性特效颜色区分（模板 fx_profiles.<id>.vfx.tint 颜色参数入口）：
//     火=橙红、水=蓝、雷=金黄、reaction_steam=青白、reaction_spark=紫白
//   - 全程手动：无自动行动/自动攻击；按下 U/左键才出招，命中时由模板自动出命中特效
//
// 键位：
//   Q   切换 hit 元素（none -> fire -> water -> lightning）
//   E   切换 hurt 元素（none -> fire -> water -> lightning，木桩本体同步着色）
//   U / 鼠标左键  控制器攻击（触发当前选择的 hitbox 元素判定）
//   L   显示/隐藏 hitbox / hurtbox 调试球（默认隐藏；显示时亮色=生效，暗色=未生效）
//   FX 系统参数入口：
//   G   FX 总开关（fx_set_enabled）
//   B   vfx 粒子通道开关（fx_set_channel）
//   N   sfx 音效通道开关
//   M   camera shake 震屏通道开关
//   R   rumble 手柄震动通道开关
//   P   清空 FX 运行态与未消费描述符（fx_clear）
//   H   用当前元素颜色手动触发一次参数化粒子（fx_particle_ex RGBA 重载，验证颜色入口）
//
// 隐藏节点：
//   sys_state = [hit_idx, hurt_idx, active_t]
//   sys_view  = [debug_on, prev_sid, active_hb_idx]
//   sys_fx    = [hit fx baseline cues, 0, pending_hb_idx]

import "greatsword_controller" as gsc;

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

fn elem_key(i) {
    let a = ["none", "fire", "water", "lightning"];
    a[i]
}

fn elem_name(i) {
    let a = ["无属性", "火", "水", "雷"];
    a[i]
}

fn elem_color(i) {
    let a = [
        [0.62, 0.66, 0.74],
        [1.0, 0.32, 0.08],
        [0.12, 0.52, 1.0],
        [0.98, 0.84, 0.16],
    ];
    a[i]
}

fn hitbox_of(i) {
    let a = ["hit_none", "hit_fire", "hit_water", "hit_lightning"];
    a[i]
}

fn elem_idx_of_id(id) {
    if id == "hit_none" || id == "hurt_none" {
        return 0;
    }
    if id == "hit_fire" || id == "hurt_fire" {
        return 1;
    }
    if id == "hit_water" || id == "hurt_water" {
        return 2;
    }
    3
}

fn create_helper(name, mesh) {
    let json = "{\"name\":\"" + name + "\",\"mesh\":\"" + mesh + "\",\"position\":[0.0,-50.0,0.0],\"visible\":false,\"color\":[1.0,0.2,0.1,1.0],\"material\":{\"metallic\":0.0,\"roughness\":0.35,\"emissive\":[0.0,0.0,0.0]},\"hoverable\":false,\"selectable\":false,\"tags\":[\"element_debug\"]}";
    create_node_json(json);
}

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

fn set_hurt_element(i) {
    combat_phase("target", elem_key(i));
    let c = elem_color(i);
    set_color("target_body", c[0] * 0.55, c[1] * 0.55, c[2] * 0.55);
}

fn combo_lines(hi, hu) {
    let names = elem_names();
    let hk = elem_key(hi);
    let uk = elem_key(hu);
    let head = names[hi] + "(" + hk + ") × " + names[hu] + "(" + uk + ")";
    if hi == 0 && hu == 0 {
        return [head + "：无属性 × 无属性 → 无特效", "hit 侧: 无", "hurt 侧: 无", "reaction: 无"];
    }
    let hs = 1.0;
    let us = 1.0;
    let rel = "";
    let rp = "";
    let rs = 0.0;
    let note = "基础分侧特效";
    if hi == 2 && hu == 1 {
        hs = 1.5;
        us = 1.5;
        rel = "overcome";
        rp = "reaction_steam";
        rs = 1.5;
        note = "水克火 · 相克放大";
    } else if hi == 3 && hu == 2 {
        hs = 1.25;
        us = 1.25;
        rel = "generate";
        rp = "reaction_spark";
        rs = 1.25;
        note = "雷遇水 · 相生放大";
    } else if hi == 1 && hu == 2 {
        hs = 0.5;
        us = 0.5;
        rel = "cancel";
        rp = "";
        rs = 0.0;
        note = "火打水 · 抵消（不出反应档，基础档削弱）";
    }
    let hline = "hit 侧: 无（无属性不配置基础档）";
    if hi > 0 {
        hline = "hit 侧: hit_" + hk + " x" + hs.to_string();
    }
    let uline = "hurt 侧: 无（无属性不配置基础档）";
    if hu > 0 {
        uline = "hurt 侧: hurt_" + uk + " x" + us.to_string();
    }
    let rline = "reaction: 无";
    if rp != "" {
        rline = "reaction: " + rp + " x" + rs.to_string() + " [" + rel + "]";
    }
    let sum = head + " -> " + note;
    if rel != "" {
        sum += " [" + rel + "]";
    }
    [sum, hline, uline, rline]
}

fn event_text(e) {
    if e.kind == "hit" {
        let s = "hit " + e.attacker + "->" + e.target;
        s += " [" + e.hitbox_id + "->" + e.hurtbox_id + "]";
        s += " dmg=" + e.damage.to_string();
        return s;
    }
    if e.kind == "block" {
        let s = "block " + e.attacker + "->" + e.target;
        s += " [" + e.hitbox_id + "->" + e.hurtbox_id + "]";
        return s;
    }
    if e.kind == "resource" {
        let s = "resource " + e.actor + "." + e.resource;
        return s;
    }
    if e.kind == "notice" {
        let s = "notice " + e.notice_kind;
        return s;
    }
    e.kind
}

fn paint_volume(name, kind, ei, active) {
    let c = elem_color(ei);
    if active {
        set_color4(name, c[0], c[1], c[2], 1.0);
        if kind == "hitbox" {
            set_emissive(name, c[0] * 1.6, c[1] * 1.6, c[2] * 1.6);
        } else {
            set_emissive(name, c[0] * 0.9, c[1] * 0.9, c[2] * 0.9);
        }
        return;
    }
    set_color4(name, c[0] * 0.22, c[1] * 0.22, c[2] * 0.22, 1.0);
    set_emissive(name, c[0] * 0.03, c[1] * 0.03, c[2] * 0.03);
}

fn elem_names() {
    ["无属性", "火", "水", "雷"]
}

fn draw_actor_volumes(actor, kind, start) {
    let vols = combat_debug_boxes(actor);
    let i = start;
    for v in vols {
        if v.kind == kind && i < 8 {
            let name = "dbg_s" + i.to_string();
            let c = v.center;
            let d = v.radius + v.radius;
            set_pos(name, c[0], c[1], c[2]);
            set_scale(name, d, d, d);
            set_visible(name, true);
            paint_volume(name, kind, elem_idx_of_id(v.id), v.active);
            i += 1;
        }
    }
    i
}

fn hide_debug_volumes() {
    let i = 0;
    while i < 8 {
        set_visible("dbg_s" + i.to_string(), false);
        i += 1;
    }
}

fn fx_switch_state(fs) {
    let s = "总开关=";
    s += fs.enabled.to_string();
    s += " vfx=";
    s += fs.vfx_enabled.to_string();
    s += " sfx=";
    s += fs.sfx_enabled.to_string();
    s += " shake=";
    s += fs.shake_enabled.to_string();
    s += " rumble=";
    s += fs.rumble_enabled.to_string();
    s
}

fn preview_color(hi, hu) {
    if hi > 0 {
        return elem_color(hi);
    }
    if hu > 0 {
        return elem_color(hu);
    }
    [0.85, 0.88, 0.95]
}

fn toggle_fx_channel(channel, label) {
    let fs = fx_stats();
    let cur = false;
    if channel == "vfx" {
        cur = fs.vfx_enabled;
    } else if channel == "sfx" {
        cur = fs.sfx_enabled;
    } else if channel == "shake" {
        cur = fs.shake_enabled;
    } else {
        cur = fs.rumble_enabled;
    }
    let next = !cur;
    fx_set_channel(channel, next);
    let msg = "[EC] FX 参数 " + label + " -> ";
    msg += next.to_string();
    log(msg);
}

fn on_start() {
    gsc::on_start();
    set_pos("hero_cam", -58.0, 17.0, 6.4);
    let root = hero_actor();
    let tp = get_pos("target");
    if root != "" {
        motion_teleport(root, tp[0] - 1.35, 0.0, tp[2], 90.0);
        set_pos("hero_prev", tp[0] - 1.35, 0.0, tp[2]);
    }
    apply_hero_cam_now(root);

    let i = 0;
    while i < 8 {
        create_helper("dbg_s" + i.to_string(), "sphere");
        i += 1;
    }

    let hero_ok = false;
    let target_ok = false;
    if root != "" {
        hero_ok = combat_create(root, "element_matrix");
        combat_channel(root, ["default"]);
    }
    target_ok = combat_create("target", "element_matrix");
    combat_channel("target", ["default"]);
    combat_guard("target", false);
    combat_invulnerable("target", false, 0.0);
    combat_reset_hits("target");
    set_hurt_element(0);
    set_pos("sys_state", 0.0, 0.0, 0.0);
    // 判定体积调试球默认隐藏（L 才显示），避免角色/木桩被圆球遮挡。
    set_pos("sys_view", 0.0, 0.0, -1.0);
    set_pos("sys_fx", 0.0, 0.0, -1.0);

    text_add("ec_title", "元素属性组合特效展示 · element_matrix（hitbox[无/火/水/雷] × hurtbox[无/火/水/雷]）", 20.0, 150.0, 16.0, 1.0, 0.94, 0.72);
    text_add("ec_keys", "Q=切 hit 元素  E=切 hurt 元素  U/左键=攻击  L=判定体积(默认隐藏)  |  FX 参数: G=总开关 B=vfx N=sfx M=shake R=rumble P=清空 H=按当前元素颜色粒子", 20.0, 172.0, 13.0, 0.68, 0.82, 1.0);
    text_add("ec_combo", "", 20.0, 198.0, 15.0, 1.0, 0.92, 0.62);
    text_add("ec_hit", "", 20.0, 222.0, 14.0, 1.0, 0.50, 0.22);
    text_add("ec_hurt", "", 20.0, 244.0, 14.0, 0.30, 0.62, 1.0);
    text_add("ec_react", "", 20.0, 266.0, 14.0, 0.78, 0.58, 1.0);
    text_add("ec_fx", "", 20.0, 290.0, 13.0, 0.82, 0.90, 0.72);
    text_add("ec_event", "本帧事件: -", 20.0, 312.0, 13.0, 1.0, 0.95, 0.75);
    text_add("ec_param", "", 20.0, 334.0, 13.0, 0.72, 0.78, 0.95);
    text_add("ec_rule", "颜色: 火=橙红 水=蓝 雷=金黄 steam=青白 spark=紫白；模板 fx_profiles.<id>.vfx.tint 即 FX 参数入口（RGBA 0..2），脚本 fx_particle_ex 10 参为手动着色入口", 20.0, 356.0, 12.0, 0.62, 0.68, 0.78);
    text_add("ec_rule2", "规则：none×none 无特效；任一有属性=对应侧基础特效；水克火 overcome 1.5x+steam；雷遇水 generate 1.25x+spark；火打水 cancel 0.5x 无 reaction", 20.0, 380.0, 12.0, 0.62, 0.68, 0.78);
    log("[EC] 元素组合展示就绪 root=`" + root + "` hero=" + hero_ok.to_string() + " target=" + target_ok.to_string());
}

fn refresh_debug(root, debug_on) {
    if debug_on <= 0 || root == "" {
        hide_debug_volumes();
        return;
    }
    let used = draw_actor_volumes(root, "hitbox", 0);
    let used2 = draw_actor_volumes("target", "hurtbox", used);
    let k = used2;
    while k < 8 {
        set_visible("dbg_s" + k.to_string(), false);
        k += 1;
    }
}

fn handle_fx_keys(hi, hu) {
    if key_pressed("g") {
        let next = !fx_enabled();
        fx_set_enabled(next);
        log("[EC] FX 参数 总开关 -> " + next.to_string());
    }
    if key_pressed("b") {
        toggle_fx_channel("vfx", "vfx 粒子通道");
    }
    if key_pressed("n") {
        toggle_fx_channel("sfx", "sfx 音效通道");
    }
    if key_pressed("m") {
        toggle_fx_channel("shake", "camera shake 震屏通道");
    }
    if key_pressed("r") {
        toggle_fx_channel("rumble", "rumble 手柄震动通道");
    }
    if key_pressed("p") {
        let ok = fx_clear();
        log("[EC] FX 参数 清空运行态 -> " + ok.to_string());
    }
    if key_pressed("h") {
        let c = preview_color(hi, hu);
        let tp = get_pos("target");
        let ok = fx_particle_ex("assets/combat/fx/hit_spark.ron", tp[0] - 0.15, tp[1] + 1.05, tp[2] + 0.7, "cpu", 1.6, c[0], c[1], c[2], 1.0);
        let msg = "[EC] FX 参数 手动颜色粒子 ok=";
        msg += ok.to_string();
        msg += " rgb=(" + c[0].to_string() + "," + c[1].to_string() + "," + c[2].to_string() + ")";
        log(msg);
    }
}

fn on_update(dt) {
    let root = hero_actor();
    let st = get_pos("sys_state");
    let vw = get_pos("sys_view");
    let fxst = get_pos("sys_fx");
    let hit_i = st[0].to_int();
    let hurt_i = st[1].to_int();
    let active_t = st[2];
    let debug_on = vw[0].to_int();
    let prev_sid = vw[1].to_int();
    let active_hb = vw[2].to_int();
    let base_cues = fxst[0];
    let pending_hb = fxst[2].to_int();

    if key_pressed("q") {
        hit_i = (hit_i + 1) % 4;
        let msg = "[EC] hit 元素 -> ";
        msg += elem_name(hit_i);
        log(msg);
    }
    if key_pressed("e") {
        hurt_i = (hurt_i + 1) % 4;
        set_hurt_element(hurt_i);
        let msg = "[EC] hurt 元素 -> ";
        msg += elem_name(hurt_i);
        log(msg);
    }
    if key_pressed("l") {
        if debug_on > 0 {
            debug_on = 0;
        } else {
            debug_on = 1;
        }
        let msg = "[EC] 判定体积 -> ";
        if debug_on > 0 {
            msg += "显示（hitbox/hurtbox 调试球）";
        } else {
            msg += "隐藏";
        }
        log(msg);
    }
    handle_fx_keys(hit_i, hurt_i);

    set_pos("sys_state", hit_i.to_float(), hurt_i.to_float(), active_t);
    set_pos("sys_fx", base_cues, 0.0, pending_hb.to_float());

    gsc::on_update(dt);

    let hs = get_pos("hero_state");
    let sid = hs[0].to_int();
    let attacking = sid == 15 || sid == 16 || sid == 17 || sid == 41;
    if root != "" && pending_hb >= 0 {
        combat_reset_hits(root);
        let hb = hitbox_of(pending_hb);
        let ok = combat_activate(root, hb, "element_demo");
        let old_hb_idx = active_hb;
        if active_hb < 0 {
            old_hb_idx = 0;
        }
        let old_hb = hitbox_of(old_hb_idx);
        if ok && active_hb >= 0 && active_hb != pending_hb {
            combat_deactivate(root, old_hb);
        }
        if ok {
            active_t = 0.38;
            active_hb = pending_hb;
            base_cues = fx_stats().cues.to_float();
            let alog = "[EC] f=";
            alog += frame().to_string();
            alog += " 激活 hitbox=";
            alog += hb;
            log(alog);
        }
        pending_hb = -1;
    }
    if root != "" && attacking && sid != prev_sid {
        pending_hb = hit_i;
    }
    if active_t > 0.0 {
        active_t = active_t - dt;
    }
    if active_t <= 0.0 && active_hb >= 0 && root != "" {
        combat_deactivate(root, hitbox_of(active_hb));
        active_hb = -1;
        active_t = 0.0;
    }

    let evs = combat_resolve(dt);
    for e in evs {
        let line = event_text(e);
        log("[EC] event " + line);
        text_set("ec_event", "本帧事件: " + line);
    }

    refresh_debug(root, debug_on);

    let lines = combo_lines(hit_i, hurt_i);
    text_set("ec_combo", lines[0]);
    text_set("ec_hit", lines[1]);
    text_set("ec_hurt", lines[2]);
    text_set("ec_react", lines[3]);

    let fs = fx_stats();
    let delta = fs.cues - base_cues.to_int();
    let fx_line = "实际命中特效探针: 本击 cues 增量=+" + delta.to_string();
    fx_line += " / 累计 cues=" + fs.cues.to_string();
    fx_line += " · vfx=" + fs.vfx_spawned.to_string();
    fx_line += " · sfx=" + fs.sfx_played.to_string();
    fx_line += " · shake=" + fs.shake_triggered.to_string();
    fx_line += " · rumble=" + fs.rumble_triggered.to_string();
    text_set("ec_fx", fx_line);

    let param_line = "FX 参数入口: ";
    param_line += fx_switch_state(fs);
    param_line += " · 手动请求=" + fs.manual_requests.to_string();
    param_line += " · rejected=" + fs.rejected.to_string();
    text_set("ec_param", param_line);

    set_pos("sys_state", hit_i.to_float(), hurt_i.to_float(), active_t);
    set_pos("sys_fx", base_cues, 0.0, pending_hb.to_float());
    set_pos("sys_view", debug_on.to_float(), sid.to_float(), active_hb.to_float());
}
