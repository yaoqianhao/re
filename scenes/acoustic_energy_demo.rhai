// 声学能量可视化样例（P9 · 多材质障碍物 + 频道切换 + 材质教程弹窗）
//
// 启动方式：
//   1. 启动器场景列表选「acoustic_energy_demo」（scenes/ 下同名场景 + 伴生脚本），点「启动引擎」；
//   2. 或命令行：target/debug/r3e.exe scenes/acoustic_energy_demo.r3e.json scenes/acoustic_energy_demo.rhai
//
// 交互：
//   * T / Enter：材质教程弹窗开关（进入场景默认弹出，列出每个物体→材质→方案→光学/声学数值，
//     以及两种方案的计算方式 / 固定数值；右侧为 6 种材质的卡片）；
//   * E：能量可视化开关；V：空间音频开关；R：几何声学探针开关；
//   * 0 / 1 / 2 / 3：听者频道切到 default（全部）/ zone_a / zone_b / zone_c；C：轮换频道。
//
// 频道设计（障碍物与声源均带 default + 分区频道，渲染可见性保持 default）：
//   zone_a：混凝土北墙、金属箱 crate_metal（brushed_metal）、橙色声源 emitter_a
//   zone_b：石柱西墙、木箱 panel_wood（matte_wood）、青色声源 emitter_b
//   zone_c：吸声东墙、泡沫屏障 barrier_foam（foam_panel）、紫色声源 emitter_c
//   共享 "*"：地面 ground、中央石柱 pillar_center、听者标记 listener_mark
//   切到某分区频道时，只有该频道的声源发声、只有该频道的障碍物参与遮挡/反射射线，
//   能量场分布随之变化；default 频道下 3 个声源与全部障碍物同时生效。

let angle = 0.0;
let report_acc = 0.0;
let tutorial_open = true;
let current_channel = "default";

fn px(v) {
    v.to_string() + "px"
}

// 0..1 → 四舍五入整数百分比（整数循环避免浮点尾数噪音）。
fn ac_percent(v) {
    let n = 0;
    while n < 100 && v * 100.0 + 0.5 >= n + 1 {
        n = n + 1;
    }
    return n.to_string() + "%";
}

fn ac_vals(m) {
    return "吸=" + ac_percent(m.absorption) + " 反=" + ac_percent(m.reflection);
}

fn card_color(i) {
    if i == 0 { return [0.62, 0.64, 0.68]; }
    if i == 1 { return [0.68, 0.55, 0.40]; }
    if i == 2 { return [0.20, 0.72, 0.62]; }
    if i == 3 { return [0.55, 0.70, 0.88]; }
    if i == 4 { return [0.78, 0.58, 0.32]; }
    return [0.72, 0.45, 0.85];
}

fn next_channel(cur) {
    if cur == "default" { return "zone_a"; }
    if cur == "zone_a" { return "zone_b"; }
    if cur == "zone_b" { return "zone_c"; }
    return "default";
}

fn apply_channel(ch) {
    if ch == "default" {
        audio_spatial_set_listener_channel("");
    }
    if ch != "default" {
        audio_spatial_set_listener_channel(ch);
    }
    log("[acoustic_demo] 听者频道 → " + ch);
}

fn channel_desc(ch) {
    if ch == "default" { return "全部通道：3 声源 + 全部障碍物"; }
    if ch == "zone_a" { return "zone_a：橙声源 + 混凝土北墙 + 金属箱"; }
    if ch == "zone_b" { return "zone_b：青声源 + 石柱西墙 + 木箱"; }
    if ch == "zone_c" { return "zone_c：紫声源 + 吸声东墙 + 泡沫屏障"; }
    return "自定义频道：" + ch;
}

fn obj_row(obj) {
    let a = acoustics_of(obj);
    if !a.found {
        return obj + " → 未定义\n";
    }
    let mat = a.material;
    if mat == "" {
        return obj + " → 无材质 ｜缺省｜ — ｜ " + ac_vals(a) + "\n";
    }
    let m = material_acoustics(mat);
    let opt = "m=" + ac_percent(m.metallic) + " r=" + ac_percent(m.roughness);
    let ac = ac_vals(a);
    return obj + " → " + mat + " ｜" + m.modeLabel + "｜ " + opt + " ｜ " + ac + "\n";
}

fn objects_text() {
    let s = obj_row("ground");
    s = s + obj_row("wall_north");
    s = s + obj_row("wall_west");
    s = s + obj_row("wall_east_absorb");
    s = s + obj_row("pillar_center");
    s = s + obj_row("crate_metal");
    s = s + obj_row("panel_wood");
    s = s + obj_row("barrier_foam");
    s = s + obj_row("emitter_a");
    s = s + obj_row("emitter_b");
    s = s + obj_row("emitter_c");
    s = s + obj_row("listener_mark");
    return s;
}

fn formula_text() {
    let c = material_acoustics("concrete");
    let st = material_acoustics("stone_pillar");
    let tile = material_acoustics("acoustic_tile");
    let foam = material_acoustics("foam_panel");
    let s = "auto 光学自动推导：由材质表 metallic / roughness 计算\n";
    s = s + "  A = 0.10 + 0.35·(r² − 0.36) − 0.05·m\n";
    s = s + "  R = 1 − 0.80·max(0, A − 0.10) + 0.05·m\n";
    s = s + "  锚点 r=60% m=0 → 吸10% 反100%；结果随光学参数自动变化\n";
    s = s + "defined 材质定义：直接使用材质表 acoustics 固定值（不随光学变化）\n";
    s = s + "  concrete " + ac_vals(c) + " · stone_pillar " + ac_vals(st) + "\n";
    s = s + "  acoustic_tile " + ac_vals(tile) + " · foam_panel " + ac_vals(foam);
    return s;
}

fn controls_text() {
    let s = "E 能量可视化 · V 空间音频 · R 声学探针 · T 教程 · 0-3 切换频道 · C 轮换频道\n";
    s = s + "能量场：蓝→青→绿→黄→红=由弱到强，光柱高度∝强度；探针关=自由场；空间音频关=暂停\n";
    s = s + "频道：0 default（全部）· 1 zone_a · 2 zone_b · 3 zone_c（障碍物与声源按频道参与遮挡/发声）";
    return s;
}

fn update_tutorial_text() {
    text_set("ae_tut_objs", objects_text());
    text_set("ae_tut_formula", formula_text());
    text_set("ae_tut_controls", controls_text());
    let mats = ["concrete", "stone_pillar", "acoustic_tile", "brushed_metal", "matte_wood", "foam_panel"];
    for i in 0..6 {
        let s = i.to_string();
        let m = material_acoustics(mats[i]);
        if m.found {
            text_set("ae_card_name_" + s, m.name + " ｜ " + m.modeLabel);
            let opt = "m=" + ac_percent(m.metallic) + " r=" + ac_percent(m.roughness);
            text_set("ae_card_vals_" + s, opt + " → " + ac_vals(m));
            if m.mode == "defined" {
                text_set("ae_card_src_" + s, "defined · 材质表固定数值");
            }
            if m.mode != "defined" {
                text_set("ae_card_src_" + s, "auto · 由光学参数自动推导");
            }
        }
        if !m.found {
            text_set("ae_card_name_" + s, mats[i] + " ｜ 未定义");
            text_set("ae_card_vals_" + s, "—");
            text_set("ae_card_src_" + s, "");
        }
    }
}

fn set_hud_visible(on) {
    let a = 0.0;
    if on {
        a = 1.0;
    }
    text_set_alpha("ae_title", a);
    text_set_alpha("ae_status", a);
    text_set_alpha("ae_channel", a);
    text_set_alpha("ae_stats", a);
    text_set_alpha("ae_legend", a);
    text_set_alpha("ae_material", a);
    text_set_alpha("ae_hint", a);
}

fn set_tutorial_visible(on) {
    let a = 0.0;
    if on {
        a = 1.0;
    }
    let rects = ["ae_tut_dim", "ae_tut_panel", "ae_tut_border", "ae_tut_accent", "ae_tut_head", "ae_tut_div1", "ae_tut_div2", "ae_tut_footline"];
    for k in rects {
        ui_set_visible(k, on);
    }
    for i in 0..6 {
        let s = i.to_string();
        ui_set_visible("ae_card_bg_" + s, on);
        ui_set_visible("ae_card_bar_" + s, on);
        text_set_alpha("ae_card_name_" + s, a);
        text_set_alpha("ae_card_vals_" + s, a);
        text_set_alpha("ae_card_src_" + s, a);
    }
    let texts = ["ae_tut_title", "ae_tut_sub", "ae_tut_close", "ae_tut_h_obj", "ae_tut_objs", "ae_tut_h_fx", "ae_tut_formula", "ae_tut_controls", "ae_tut_h_mat", "ae_tut_footer"];
    for k in texts {
        text_set_alpha(k, a);
    }
}

fn place_ui(key, lx, ly, lw, lh, pw, ph, k) {
    let w = px((lw * k).round());
    let h = px((lh * k).round());
    let cx = (lx + lw * 0.5 - pw * 0.5) * k;
    let cy = (ly + lh * 0.5 - ph * 0.5) * k;
    ui_set_size(key, w, h);
    ui_set_pos(key, px(cx.round()), px(cy.round()));
}

fn place_text(key, lx, ly, sw, sh, pw, ph, k) {
    let x = sw * 0.5 + (lx - pw * 0.5) * k;
    let y = sh * 0.5 + (ly - ph * 0.5) * k;
    text_set_pos(key, x, y);
}

fn layout_tutorial(sw, sh) {
    let k = sh / 720.0;
    if k < 0.5 { k = 0.5; }
    if k > 1.45 { k = 1.45; }
    let pw = 1080.0;
    let ph = 690.0;
    let panel_w = px((pw * k).round());
    let panel_h = px((ph * k).round());
    ui_set_size("ae_tut_panel", panel_w, panel_h);
    ui_set_pos("ae_tut_panel", "0px", "0px");
    ui_set_size("ae_tut_border", panel_w, panel_h);
    ui_set_pos("ae_tut_border", "0px", "0px");
    place_ui("ae_tut_accent", 0.0, 0.0, 1080.0, 6.0, pw, ph, k);
    place_ui("ae_tut_head", 0.0, 6.0, 1080.0, 66.0, pw, ph, k);
    place_ui("ae_tut_div1", 28.0, 360.0, 600.0, 1.0, pw, ph, k);
    place_ui("ae_tut_div2", 28.0, 545.0, 600.0, 1.0, pw, ph, k);
    place_ui("ae_tut_footline", 28.0, 636.0, 1024.0, 1.0, pw, ph, k);
    for i in 0..6 {
        let y = 112.0 + i * 86.0;
        let s = i.to_string();
        place_ui("ae_card_bg_" + s, 650.0, y, 382.0, 78.0, pw, ph, k);
        place_ui("ae_card_bar_" + s, 650.0, y, 5.0, 78.0, pw, ph, k);
    }

    // 标题区
    let title_size = 26.0 * k;
    text_set_size("ae_tut_title", title_size);
    place_text("ae_tut_title", 28.0, 14.0, sw, sh, pw, ph, k);
    let sub_size = 13.0 * k;
    text_set_size("ae_tut_sub", sub_size);
    place_text("ae_tut_sub", 28.0, 46.0, sw, sh, pw, ph, k);
    let close_size = 13.5 * k;
    text_set_size("ae_tut_close", close_size);
    let cw = text_width(text_content("ae_tut_close"), close_size);
    let cx = sw * 0.5 + (pw * 0.5 - 28.0) * k - cw;
    let cy = sh * 0.5 + (20.0 - ph * 0.5) * k;
    text_set_pos("ae_tut_close", cx, cy);

    // 左栏：物体映射 + 方案公式 + 操作说明
    let h_size = 16.5 * k;
    text_set_size("ae_tut_h_obj", h_size);
    place_text("ae_tut_h_obj", 28.0, 84.0, sw, sh, pw, ph, k);
    let body_size = 13.5 * k;
    text_set_size("ae_tut_objs", body_size);
    text_set_line_height("ae_tut_objs", 1.45);
    place_text("ae_tut_objs", 28.0, 112.0, sw, sh, pw, ph, k);
    text_set_size("ae_tut_h_fx", h_size);
    place_text("ae_tut_h_fx", 28.0, 368.0, sw, sh, pw, ph, k);
    let fx_size = 13.0 * k;
    text_set_size("ae_tut_formula", fx_size);
    text_set_line_height("ae_tut_formula", 1.45);
    place_text("ae_tut_formula", 28.0, 394.0, sw, sh, pw, ph, k);
    let ctl_size = 12.5 * k;
    text_set_size("ae_tut_controls", ctl_size);
    text_set_line_height("ae_tut_controls", 1.45);
    place_text("ae_tut_controls", 28.0, 553.0, sw, sh, pw, ph, k);

    // 右栏：材质卡片
    text_set_size("ae_tut_h_mat", h_size);
    place_text("ae_tut_h_mat", 650.0, 84.0, sw, sh, pw, ph, k);
    let name_size = 15.0 * k;
    let vals_size = 12.5 * k;
    let src_size = 11.5 * k;
    for i in 0..6 {
        let y = 112.0 + i * 86.0;
        let s = i.to_string();
        text_set_size("ae_card_name_" + s, name_size);
        place_text("ae_card_name_" + s, 666.0, y + 5.0, sw, sh, pw, ph, k);
        text_set_size("ae_card_vals_" + s, vals_size);
        place_text("ae_card_vals_" + s, 666.0, y + 26.0, sw, sh, pw, ph, k);
        text_set_size("ae_card_src_" + s, src_size);
        place_text("ae_card_src_" + s, 666.0, y + 46.0, sw, sh, pw, ph, k);
    }

    // 底部提示
    let foot_size = 13.0 * k;
    text_set_size("ae_tut_footer", foot_size);
    let fw = text_width(text_content("ae_tut_footer"), foot_size);
    text_set_pos("ae_tut_footer", sw * 0.5 - fw * 0.5, sh * 0.5 + (652.0 - ph * 0.5) * k);
}

fn setup_hud() {
    text_add("ae_title", "声学能量可视化演示（P9）", 36.0, 24.0, 32.0, 1.0, 0.72, 0.28);
    text_add("ae_status", "", 36.0, 74.0, 20.0, 0.92, 0.95, 1.0);
    text_add("ae_channel", "", 36.0, 104.0, 20.0, 1.0, 0.78, 0.42);
    text_add("ae_stats", "", 36.0, 134.0, 18.0, 0.62, 0.86, 1.0);
    text_add("ae_legend", "热力：蓝 → 青 → 绿 → 黄 → 红 = 能量由弱到强 · 光柱高度 = 强度", 36.0, 164.0, 16.0, 0.82, 0.88, 0.95);
    text_add("ae_material", "障碍物/声源频道：北墙+金属箱+橙源=zone_a · 西墙+木箱+青源=zone_b · 东墙+泡沫屏障+紫源=zone_c · 地面/石柱=共享", 36.0, 190.0, 15.0, 0.72, 0.78, 0.88);
    text_add("ae_hint", "T 材质教程 · E 能量可视化 · V 空间音频 · R 探针开关 · 0-3 切换频道 · C 轮换频道", 36.0, 668.0, 17.0, 0.62, 0.68, 0.78);

    // 教程弹窗：分层卡片式布局（顶栏 + 左栏物体/公式 + 右栏材质卡片 + 底栏提示）。
    ui_rect("ae_tut_dim", "center", "0px", "0px", "100%", "100%", 0.0, 0.0, 0.0, 0.68);
    ui_set_layer("ae_tut_dim", 10);
    ui_rect("ae_tut_panel", "center", "0px", "0px", "1080px", "690px", 0.035, 0.045, 0.065, 0.985);
    ui_set_layer("ae_tut_panel", 11);
    ui_rect("ae_tut_head", "center", "0px", "0px", "1080px", "66px", 0.075, 0.095, 0.13, 0.98);
    ui_set_layer("ae_tut_head", 12);
    ui_rect("ae_tut_accent", "center", "0px", "0px", "1080px", "6px", 1.0, 0.66, 0.24, 1.0);
    ui_set_layer("ae_tut_accent", 13);
    ui_rect("ae_tut_div1", "center", "0px", "0px", "600px", "1px", 0.22, 0.27, 0.35, 0.8);
    ui_set_layer("ae_tut_div1", 12);
    ui_rect("ae_tut_div2", "center", "0px", "0px", "600px", "1px", 0.22, 0.27, 0.35, 0.8);
    ui_set_layer("ae_tut_div2", 12);
    ui_rect("ae_tut_footline", "center", "0px", "0px", "1024px", "1px", 0.22, 0.27, 0.35, 0.8);
    ui_set_layer("ae_tut_footline", 12);
    ui_border("ae_tut_border", "center", "0px", "0px", "1080px", "690px", 2.0, 0.55, 0.42, 0.25, 0.95);
    ui_set_layer("ae_tut_border", 14);

    text_add("ae_tut_title", "材质与声学参数教程", 0.0, 0.0, 26.0, 1.0, 0.86, 0.62);
    text_add("ae_tut_sub", "acoustic_energy_demo · 实时读取引擎材质表 / 节点解析 / 频道", 0.0, 0.0, 13.0, 0.58, 0.65, 0.75);
    text_add("ae_tut_close", "T / Enter 关闭", 0.0, 0.0, 13.5, 1.0, 0.72, 0.32);
    text_add("ae_tut_h_obj", "① 场景物体 → 材质与生效声学", 0.0, 0.0, 16.5, 1.0, 0.72, 0.32);
    text_add("ae_tut_objs", "", 0.0, 0.0, 13.5, 0.84, 0.89, 0.95);
    text_add("ae_tut_h_fx", "② 两种声学方案与计算方式", 0.0, 0.0, 16.5, 0.35, 0.82, 1.0);
    text_add("ae_tut_formula", "", 0.0, 0.0, 13.0, 0.78, 0.84, 0.92);
    text_add("ae_tut_controls", "", 0.0, 0.0, 12.5, 0.62, 0.70, 0.80);
    text_add("ae_tut_h_mat", "③ 材质表（6 种材质）", 0.0, 0.0, 16.5, 1.0, 0.72, 0.32);
    text_add("ae_tut_footer", "T / Enter 关闭教程 · 再按 T 重开 · 0 全部 / 1 zone_a / 2 zone_b / 3 zone_c · C 轮换频道", 0.0, 0.0, 13.0, 0.58, 0.65, 0.75);

    for i in 0..6 {
        let s = i.to_string();
        let c = card_color(i);
        ui_rect("ae_card_bg_" + s, "center", "0px", "0px", "382px", "78px", 0.07, 0.085, 0.115, 0.96);
        ui_set_layer("ae_card_bg_" + s, 12);
        ui_rect("ae_card_bar_" + s, "center", "0px", "0px", "5px", "78px", c[0], c[1], c[2], 1.0);
        ui_set_layer("ae_card_bar_" + s, 13);
        text_add("ae_card_name_" + s, "", 0.0, 0.0, 15.0, 1.0, 0.92, 0.82);
        text_add("ae_card_vals_" + s, "", 0.0, 0.0, 12.5, 0.74, 0.82, 0.92);
        text_add("ae_card_src_" + s, "", 0.0, 0.0, 11.5, 0.55, 0.63, 0.74);
    }
}

fn setup_audio() {
    if physics_backend() != "rapier" {
        physics_set_backend("rapier");
    }
    physics_set_enabled(true);
    audio_spatial_set_enabled(true);
    audio_spatial_attach_node("energy_a", "emitter_a", 1.0, 20.0);
    audio_spatial_attach_node("energy_b", "emitter_b", 1.0, 20.0);
    audio_spatial_attach_node("energy_c", "emitter_c", 1.0, 20.0);
    audio_spatial_set_model("energy_a", "inverse");
    audio_spatial_set_model("energy_b", "inverse");
    audio_spatial_set_model("energy_c", "inverse");
    audio_play_bus("energy_a", "assets/audio/blip.wav", 0.9, true, "sfx");
    audio_play_bus("energy_b", "assets/audio/ambience.wav", 0.8, true, "sfx");
    audio_play_bus("energy_c", "assets/audio/ear_test/test_mix.wav", 0.65, true, "sfx");
    audio_spatial_set_fx("energy_a", 0.7, 0.3, 12.0, true);
    audio_spatial_set_fx("energy_b", 0.7, 0.3, 12.0, true);
    audio_spatial_set_fx("energy_c", 0.7, 0.3, 12.0, true);
    audio_spatial_set_probe_enabled(true);
    audio_spatial_set_energy_viz(true);
    log("[acoustic_demo] 能量可视化已开启：3 个空间声源（3 个分区频道），6 种材质");
}

fn hud_text(tut_open) {
    let viz = "关";
    if audio_spatial_energy_viz() {
        viz = "开";
    }
    let sp = "关";
    if audio_spatial_enabled() {
        sp = "开";
    }
    let pr = "关";
    if audio_spatial_probe_enabled() {
        pr = "开";
    }
    let tut = "关";
    if tut_open {
        tut = "开";
    }
    text_set("ae_status", "能量可视化：" + viz + "（E） · 空间音频：" + sp + "（V） · 声学探针：" + pr + "（R） · 教程：" + tut + "（T）");
    let eff = audio_spatial_listener_channel();
    text_set("ae_channel", "当前频道：" + eff + " — " + channel_desc(eff) + "（0 全部 · 1/2/3 切换 · C 轮换）");
    if audio_spatial_energy_viz() {
        text_set("ae_stats", audio_spatial_energy_stats());
    }
    if !audio_spatial_energy_viz() {
        text_set("ae_stats", "能量可视化已关闭（按 E 重新开启）");
    }
}

fn on_start() {
    // 弹窗有全屏压暗层 + 面板矩形：必须让文本在 UI 之后绘制（与流程模板同口径），
    // 否则默认「先文本后 UI」会把弹窗文字整块盖住。
    set_ui_above_text(true);
    setup_audio();
    setup_hud();
    apply_channel("default");
    update_tutorial_text();
    hud_text(tutorial_open);
}

fn on_update(dt) {
    angle += dt * 0.7;
    // 三个声源沿不同轨迹移动，便于观察能量场随声源位置与频道切换实时重排。
    set_pos("emitter_a", -4.2 + 1.8 * cos(angle), 1.2, 1.2 + 1.8 * sin(angle));
    set_pos("emitter_b", 4.2 + 2.0 * sin(angle * 0.8), 1.2, -1.2 + 1.5 * cos(angle * 1.1));
    set_pos("emitter_c", 1.3 * cos(angle * 0.6), 1.2, -5.2 + 1.3 * sin(angle * 0.6));

    if key_pressed("t") {
        tutorial_open = !tutorial_open;
    }
    if tutorial_open && action_pressed("confirm") {
        tutorial_open = false;
    }
    if key_pressed("e") {
        let now = !audio_spatial_energy_viz();
        audio_spatial_set_energy_viz(now);
        audio_save_config();
        log("[acoustic_demo] 能量可视化 " + now.to_string());
    }
    if key_pressed("v") {
        let now = !audio_spatial_enabled();
        audio_spatial_set_enabled(now);
        audio_save_config();
        log("[acoustic_demo] 空间音频 " + now.to_string());
    }
    if key_pressed("r") {
        let now = !audio_spatial_probe_enabled();
        audio_spatial_set_probe_enabled(now);
        audio_save_config();
        log("[acoustic_demo] 声学探针 " + now.to_string());
    }
    if key_pressed("0") {
        current_channel = "default";
        apply_channel(current_channel);
    }
    if key_pressed("1") {
        current_channel = "zone_a";
        apply_channel(current_channel);
    }
    if key_pressed("2") {
        current_channel = "zone_b";
        apply_channel(current_channel);
    }
    if key_pressed("3") {
        current_channel = "zone_c";
        apply_channel(current_channel);
    }
    if key_pressed("c") {
        current_channel = next_channel(current_channel);
        apply_channel(current_channel);
    }

    hud_text(tutorial_open);
    let sw = screen_width();
    let sh = screen_height();
    if tutorial_open {
        update_tutorial_text();
        layout_tutorial(sw, sh);
    }
    set_hud_visible(!tutorial_open);
    set_tutorial_visible(tutorial_open);
    report_acc += dt;
    if report_acc >= 2.0 {
        report_acc = 0.0;
        log("[acoustic_demo] 频道=" + audio_spatial_listener_channel() + " · " + audio_spatial_energy_stats());
    }
}
