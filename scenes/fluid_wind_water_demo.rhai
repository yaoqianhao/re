// 流体介质样例（Phase 1：风 / 水体积 → 刚体受力）
//
// 启动方式：
//   1. 启动器场景列表选「fluid_wind_water_demo」（scenes/ 下同名场景 + 伴生脚本），点「启动引擎」；
//   2. 或命令行：target/debug/r3e.exe scenes/fluid_wind_water_demo.r3e.json scenes/fluid_wind_water_demo.rhai
//
// 交互：
//   * 1：风洞开关（fluid_set_velocity(0, ...)）；
//   * 2：水池暗流开关（fluid_set_velocity(1, ...)，沿 -Z 推箱子）；
//   * R：重置四个动态箱子。
//
// 观察点：
//   * 风洞（橙色框架）：两个木箱被阻力推着沿 +X 滑动，风速越大越快，关风后靠地面摩擦停下；
//   * 水池（蓝色框架）：轻箱（float_box，质量 1.2）因浮力上浮并停在近水面，
//     重箱（sink_box，质量 4.0）浮力不足沉到池底；开暗流后轻箱被水流推着漂移。

let wind_on = true;
let current_on = false;
let wind_speed = 4.5;
let current_speed = -2.2;
let reset_count = 0;
let log_msg = "场景已启动：物理 rapier，介质 2 个（风 / 水）";

fn f1(v) {
    let r = (v * 10.0).round() / 10.0;
    return r.to_string();
}

fn apply_wind(on, speed) {
    if on {
        fluid_set_velocity(0, speed, 0.0, 0.0);
        log("[fluid_demo] 风洞开：v=(" + f1(speed) + ", 0, 0)");
    }
    if !on {
        fluid_set_velocity(0, 0.0, 0.0, 0.0);
        log("[fluid_demo] 风洞关：v=(0, 0, 0)");
    }
}

fn apply_current(on, speed) {
    if on {
        fluid_set_velocity(1, 0.0, 0.0, speed);
        log("[fluid_demo] 水池暗流开：v=(0, 0, " + f1(speed) + ")");
    }
    if !on {
        fluid_set_velocity(1, 0.0, 0.0, 0.0);
        log("[fluid_demo] 水池暗流关：v=(0, 0, 0)");
    }
}

fn reset_boxes() {
    set_pos("wind_box_a", -3.4, 1.4, -4.6);
    set_pos("wind_box_b", -3.4, 1.4, -3.0);
    set_pos("float_box", 1.6, 0.8, 3.2);
    set_pos("sink_box", -1.8, 0.8, 3.2);
}

fn wind_box_out(p) {
    if p[0] > 5.6 { return true; }
    if p[0] < -6.5 { return true; }
    if p[1] < -1.5 { return true; }
    if p[1] > 12.0 { return true; }
    if p[2] > -0.5 { return true; }
    if p[2] < -7.5 { return true; }
    return false;
}

fn water_box_out(p) {
    if p[0] > 5.2 { return true; }
    if p[0] < -5.2 { return true; }
    if p[1] < -1.5 { return true; }
    if p[1] > 8.0 { return true; }
    if p[2] > 6.4 { return true; }
    if p[2] < 0.2 { return true; }
    return false;
}

fn setup_hud() {
    text_add("fl_title", "流体介质演示（Phase 1：风 / 水体积 → 刚体受力）", 36.0, 24.0, 30.0, 1.0, 0.72, 0.28);
    text_add("fl_status", "", 36.0, 70.0, 20.0, 0.92, 0.95, 1.0);
    text_add("fl_wind", "", 36.0, 106.0, 17.0, 1.0, 0.82, 0.45);
    text_add("fl_water", "", 36.0, 134.0, 17.0, 0.48, 0.86, 1.0);
    text_add("fl_boxes", "", 36.0, 164.0, 16.0, 0.82, 0.88, 0.95);
    text_add("fl_legend", "风：阻力 = drag·area·|v_rel|·v_rel；水：浮力 = -g·density·buoyancy·volume + 阻力/粘性", 36.0, 196.0, 15.0, 0.72, 0.78, 0.88);
    text_add("fl_log", "", 36.0, 222.0, 15.0, 0.62, 0.70, 0.80);
    text_add("fl_hint", "1 风洞开关 · 2 水池暗流开关 · R 重置箱子", 36.0, 668.0, 17.0, 0.62, 0.68, 0.78);
}

fn update_hud(w_on, c_on, r_count, msg) {
    let w_state = "关";
    if w_on { w_state = "开"; }
    let c_state = "关";
    if c_on { c_state = "开"; }
    let st = "风洞：" + w_state + "（1） · 水池暗流：" + c_state + "（2）";
    st = st + " · 重置次数：" + r_count.to_string();
    st = st + " · 介质数：" + fluid_count().to_string();
    text_set("fl_status", st);

    let wi = fluid_volume_info(0);
    let ws = fluid_sample_velocity(0.0, 1.4, -4.0);
    let wl = "风洞[" + wi.name + "] kind=" + wi.kind;
    wl = wl + " v=(" + f1(wi.velocity[0]) + ", " + f1(wi.velocity[1]) + ", " + f1(wi.velocity[2]) + ")";
    wl = wl + " drag=" + f1(wi.drag) + " visc=" + f1(wi.viscosity);
    wl = wl + " · 采样(0,1.4,-4)=" + f1(ws.x) + " m/s w=" + f1(ws.weight);
    text_set("fl_wind", wl);

    let w = fluid_volume_info(1);
    let wsam = fluid_sample_velocity(0.0, 1.2, 3.2);
    let wm = "水池[" + w.name + "] kind=" + w.kind;
    wm = wm + " v=(" + f1(w.velocity[0]) + ", " + f1(w.velocity[1]) + ", " + f1(w.velocity[2]) + ")";
    wm = wm + " buoyancy=" + f1(w.buoyancy) + " density=" + f1(w.density);
    wm = wm + " · 采样(0,1.2,3.2)=" + f1(wsam.x) + "," + f1(wsam.y) + "," + f1(wsam.z) + " w=" + f1(wsam.weight);
    text_set("fl_water", wm);

    let a = get_pos("wind_box_a");
    let b = get_pos("wind_box_b");
    let f = get_pos("float_box");
    let s = get_pos("sink_box");
    let bx = "风箱A(" + f1(a[0]) + "," + f1(a[1]) + "," + f1(a[2]) + ")";
    bx = bx + " 风箱B(" + f1(b[0]) + "," + f1(b[1]) + "," + f1(b[2]) + ")";
    bx = bx + " · 浮箱(" + f1(f[0]) + "," + f1(f[1]) + "," + f1(f[2]) + ")";
    bx = bx + " 沉箱(" + f1(s[0]) + "," + f1(s[1]) + "," + f1(s[2]) + ")";
    text_set("fl_boxes", bx);
    text_set("fl_log", "日志：" + msg);
}

fn on_start() {
    if physics_backend() != "rapier" {
        physics_set_backend("rapier");
    }
    physics_set_enabled(true);
    setup_hud();
    apply_wind(wind_on, wind_speed);
    apply_current(current_on, current_speed);
    update_hud(wind_on, current_on, reset_count, log_msg);
}

fn on_update(dt) {
    if key_pressed("1") {
        wind_on = !wind_on;
        apply_wind(wind_on, wind_speed);
    }
    if key_pressed("2") {
        current_on = !current_on;
        apply_current(current_on, current_speed);
    }
    if key_pressed("r") {
        reset_boxes();
        reset_count = reset_count + 1;
        log_msg = "手动重置全部箱子";
    }

    let pa = get_pos("wind_box_a");
    if wind_box_out(pa) {
        set_pos("wind_box_a", -3.4, 1.4, -4.6);
        reset_count = reset_count + 1;
        log_msg = "风箱A 离开风洞，自动复位";
    }
    let pb = get_pos("wind_box_b");
    if wind_box_out(pb) {
        set_pos("wind_box_b", -3.4, 1.4, -3.0);
        reset_count = reset_count + 1;
        log_msg = "风箱B 离开风洞，自动复位";
    }
    let pf = get_pos("float_box");
    if water_box_out(pf) {
        set_pos("float_box", 1.6, 0.8, 3.2);
        reset_count = reset_count + 1;
        log_msg = "浮箱漂出水池，自动复位";
    }
    let ps = get_pos("sink_box");
    if water_box_out(ps) {
        set_pos("sink_box", -1.8, 0.8, 3.2);
        reset_count = reset_count + 1;
        log_msg = "沉箱离开水池，自动复位";
    }

    update_hud(wind_on, current_on, reset_count, log_msg);
}
