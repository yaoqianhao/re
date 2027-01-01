// 风吹水面验证样例（Phase 5：风洞体积 → 网格水体风应力 / 示踪粒子 / 浮标）
//
// 启动方式：
//   1. 启动器场景列表选「wind_over_water_demo」（scenes/ 下同名场景 + 伴生脚本），点「启动引擎」；
//   2. 或命令行：target/debug/r3e.exe scenes/wind_over_water_demo.r3e.json scenes/wind_over_water_demo.rhai
//
// 交互：
//   * 1：风洞开关（wind_over_pool 流速 5.5 ↔ 0 m/s）；
//   * 2：示踪粒子开关（fluid_set_smoke particleEmitRate 32 ↔ 0，用来把风画出来）；
//   * 3：风力档位（强 5.5 ↔ 弱 2.5 m/s，观察风应力对水面流/浮标的强弱变化）；
//   * 4：风应力开关（fluid_set_simulation 改 windStress 0.06 ↔ 0.0，Phase 6 脚本写入）；
//   * R：重置三个浮标；
//   * WASD/QE：移动相机。
//
// 观察点：
//   * 风洞（kind=wind）覆盖整个水池上方，网格水体 `simulation.windStress = 0.06` 让表层流速
//     向风洞速度松弛：水面出现顺风波动/下风侧壅水，水面渲染读取模拟高度与流速纹理；
//   * 三个浮标同时受风洞阻力（Phase 1 解析受力）与风生水流拖曳（Phase 3 网格双向耦合），
//     被吹向 +X 并随波起伏；
//   * 示踪粒子（Phase 5）从左侧发射，被风吹过水面，直观标出风的方向与强弱；
//   * HUD 显示风洞参数、网格场统计（maxAbsEta / maxSpeed）、水面采样流速与浮标位置。

let wind_on = true;
let tracer_on = true;
let stress_on = true;
let strong = true;
let wind_speed = 5.5;
let reset_count = 0;
let log_msg = "场景已启动：风洞覆盖水池，风应力驱动水面流与浮标（Phase 5）";
let log_tick = 0;
let ticks = 0;

fn f1(v) {
    let r = (v * 10.0).round() / 10.0;
    return r.to_string();
}

fn f3(v) {
    let r = (v * 1000.0).round() / 1000.0;
    return r.to_string();
}

fn apply_wind(on, speed) {
    if on {
        fluid_set_velocity(0, speed, 0.0, 0.0);
        log("[wind_water] 风洞开：v=(" + f1(speed) + ", 0, 0) m/s");
    }
    if !on {
        fluid_set_velocity(0, 0.0, 0.0, 0.0);
        log("[wind_water] 风洞关：v=(0, 0, 0)");
    }
}

fn apply_wind_stress(on) {
    let ws = 0.0;
    if on {
        ws = 0.06;
    }
    fluid_set_simulation(1, #{ windStress: ws });
    let state = "关";
    if on { state = "开"; }
    log("[wind_water] 风应力" + state + "：windStress=" + f1(ws));
}

fn apply_tracer(on) {
    let rate = 0.0;
    if on {
        rate = 32.0;
    }
    fluid_set_smoke(#{ particleEmitRate: rate });
}

fn reset_buoys() {
    set_pos("buoy_a", -3.4, 2.2, 0.6);
    set_pos("buoy_b", -2.6, 2.2, -0.9);
    set_pos("buoy_c", -1.6, 2.2, 1.3);
}

fn buoy_out(p) {
    if p[0] > 4.7 { return true; }
    if p[0] < -4.7 { return true; }
    if p[1] < -1.0 { return true; }
    if p[1] > 6.5 { return true; }
    if p[2] > 3.2 { return true; }
    if p[2] < -3.2 { return true; }
    return false;
}

fn setup_hud() {
    text_add("ww_title", "风吹水面演示（Phase 5：风洞 → 风应力 · 网格水面流 · 示踪粒子 · 浮标）", 36.0, 22.0, 28.0, 0.58, 0.86, 1.0);
    text_add("ww_status", "", 36.0, 64.0, 18.0, 0.92, 0.95, 1.0);
    text_add("ww_wind", "", 36.0, 96.0, 17.0, 1.0, 0.84, 0.48);
    text_add("ww_pool", "", 36.0, 124.0, 17.0, 0.5, 0.9, 1.0);
    text_add("ww_flow", "", 36.0, 152.0, 17.0, 0.68, 0.96, 0.86);
    text_add("ww_buoys", "", 36.0, 180.0, 16.0, 0.86, 0.9, 0.98);
    text_add("ww_legend", "风应力：表层流速向风洞速度松弛 k=clamp(windStress·h·weight, 0, 1)；浮标同时受风阻与水流拖曳", 36.0, 212.0, 15.0, 0.72, 0.78, 0.88);
    text_add("ww_log", "", 36.0, 240.0, 15.0, 0.62, 0.70, 0.80);
    text_add("ww_hint", "1 风洞开关 · 2 示踪粒子 · 3 风力档位 · 4 风应力开关 · R 重置浮标 · WASD/QE 移动相机", 36.0, 668.0, 17.0, 0.62, 0.68, 0.78);
}

fn update_hud(w_on, t_on, strong_on, s_on, r_count, msg) {
    let ws = 5.5;
    if !strong_on {
        ws = 2.5;
    }
    let w_state = "关";
    if w_on { w_state = "开"; }
    let t_state = "关";
    if t_on { t_state = "开"; }
    let tier = "强";
    if !strong_on { tier = "弱"; }
    let s_state = "关";
    if s_on { s_state = "开"; }
    let st = "风洞：" + w_state + "（1） · 示踪粒子：" + t_state + "（2） · 风力档位：" + tier + "(" + f1(ws) + " m/s)（3） · 风应力：" + s_state + "（4）";
    st = st + " · 重置次数：" + r_count.to_string() + " · 介质数：" + fluid_count().to_string();
    text_set("ww_status", st);

    let wi = fluid_volume_info(0);
    let wv = fluid_sample_velocity(0.0, 2.3, 0.0);
    let wl = "风洞[" + wi.name + "] kind=" + wi.kind;
    wl = wl + " v=(" + f1(wi.velocity[0]) + ", " + f1(wi.velocity[1]) + ", " + f1(wi.velocity[2]) + ")";
    wl = wl + " drag=" + f1(wi.drag) + " visc=" + f1(wi.viscosity);
    wl = wl + " · 水面采样(0,2.3,0)=" + f1(wv.x) + " m/s w=" + f1(wv.weight);
    text_set("ww_wind", wl);

    let si = fluid_sim_info(1);
    let pl = "水池[" + si.name + "] mode=" + si.mode + " 分辨率=" + si.resolution.to_string() + " 阻尼=" + f1(si.damping);
    pl = pl + " windStress=" + f1(si.windStress);
    pl = pl + " · 网格统计 maxAbsEta=" + f3(si.maxAbsEta) + " maxSpeed=" + f3(si.maxSpeed) + " meanEta=" + f3(si.meanEta);
    text_set("ww_pool", pl);

    let up = fluid_sample_velocity(-3.0, 1.8, 0.0);
    let down = fluid_sample_velocity(3.0, 1.8, 0.0);
    let fl = "表层流采样：上风(-3,1.8,0)=(" + f3(up.x) + ", " + f3(up.y) + ", " + f3(up.z) + ")";
    fl = fl + " · 下风(3,1.8,0)=(" + f3(down.x) + ", " + f3(down.y) + ", " + f3(down.z) + ") m/s";
    text_set("ww_flow", fl);

    let a = get_pos("buoy_a");
    let b = get_pos("buoy_b");
    let c = get_pos("buoy_c");
    let bx = "浮标A(" + f1(a[0]) + "," + f1(a[1]) + "," + f1(a[2]) + ")";
    bx = bx + " 浮标B(" + f1(b[0]) + "," + f1(b[1]) + "," + f1(b[2]) + ")";
    bx = bx + " 浮标C(" + f1(c[0]) + "," + f1(c[1]) + "," + f1(c[2]) + ")";
    text_set("ww_buoys", bx);
    text_set("ww_log", "日志：" + msg);
}

fn on_start() {
    if physics_backend() != "rapier" {
        physics_set_backend("rapier");
    }
    physics_set_enabled(true);
    setup_hud();
    apply_wind(wind_on, wind_speed);
    apply_wind_stress(stress_on);
    apply_tracer(tracer_on);
    update_hud(wind_on, tracer_on, strong, stress_on, reset_count, log_msg);
    let sm = fluid_smoke_info();
    let start = "[wind_water] start fluids=" + fluid_count().to_string();
    start = start + " windStress=" + f1(fluid_sim_info(1).windStress);
    start = start + " fogPresent=" + sm.present.to_string() + " smokeEnabled=" + sm.enabled.to_string();
    start = start + " emitRate=" + f1(sm.particleEmitRate);
    print(start);
}

fn on_update(dt) {
    ticks = ticks + 1;
    if key_pressed("1") {
        wind_on = !wind_on;
        apply_wind(wind_on, wind_speed);
        if wind_on {
            log_msg = "风洞开启：风应力驱动水面流，浮标被吹向下风侧";
        } else {
            log_msg = "风洞关闭：水面恢复静水，浮标靠惯性/阻尼停下";
        }
    }
    if key_pressed("2") {
        tracer_on = !tracer_on;
        apply_tracer(tracer_on);
        if tracer_on {
            log_msg = "示踪粒子开启：风的方向与强弱被画出来";
        } else {
            log_msg = "示踪粒子关闭";
        }
    }
    if key_pressed("3") {
        strong = !strong;
        if strong {
            wind_speed = 5.5;
        } else {
            wind_speed = 2.5;
        }
        if wind_on {
            apply_wind(wind_on, wind_speed);
        }
        log_msg = "切换风力档位：" + f1(wind_speed) + " m/s";
    }
    if key_pressed("4") {
        stress_on = !stress_on;
        apply_wind_stress(stress_on);
        if stress_on {
            log_msg = "风应力开启（fluid_set_simulation windStress=0.06）：水面被风驱动";
        } else {
            log_msg = "风应力关闭（windStress=0）：风洞只吹浮标，水面保持静水";
        }
    }
    if key_pressed("r") {
        reset_buoys();
        reset_count = reset_count + 1;
        log_msg = "手动重置三个浮标";
    }
    let pa = get_pos("buoy_a");
    if buoy_out(pa) {
        set_pos("buoy_a", -3.4, 2.2, 0.6);
        reset_count = reset_count + 1;
        log_msg = "浮标A 漂出水池，自动复位";
    }
    let pb = get_pos("buoy_b");
    if buoy_out(pb) {
        set_pos("buoy_b", -2.6, 2.2, -0.9);
        reset_count = reset_count + 1;
        log_msg = "浮标B 漂出水池，自动复位";
    }
    let pc = get_pos("buoy_c");
    if buoy_out(pc) {
        set_pos("buoy_c", -1.6, 2.2, 1.3);
        reset_count = reset_count + 1;
        log_msg = "浮标C 漂出水池，自动复位";
    }
    if ticks - log_tick >= 60 {
        log_tick = ticks;
        let si = fluid_sim_info(1);
        let down = fluid_sample_velocity(3.0, 1.8, 0.0);
        let line = "[wind_water] t=" + f1(time());
        line = line + " wind=" + wind_on.to_string() + " speed=" + f1(wind_speed);
        line = line + " tracer=" + tracer_on.to_string();
        line = line + " windStress=" + f1(si.windStress);
        line = line + " maxAbsEta=" + f3(si.maxAbsEta);
        line = line + " maxSpeed=" + f3(si.maxSpeed);
        line = line + " flowDown=(" + f3(down.x) + "," + f3(down.y) + "," + f3(down.z) + ")";
        print(line);
    }
    update_hud(wind_on, tracer_on, strong, stress_on, reset_count, log_msg);
}
