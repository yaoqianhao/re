// 介质脚本写入验证样例（Phase 6：运行期 fluid_add / fluid_set_volume / fluid_set_simulation / fluid_clear）
//
// 启动方式：
//   1. 启动器场景列表选「fluid_script_write_demo」（scenes/ 下同名场景 + 伴生脚本），点「启动引擎」；
//   2. 或命令行：target/debug/r3e.exe scenes/fluid_script_write_demo.r3e.json scenes/fluid_script_write_demo.rhai
//
// 本样例的场景文件 `fluids` 为空数组：风洞 + 网格水池完全由脚本在 `on_start` 里用 `fluid_add`
// 构建（含嵌套 optical / acoustic / simulation 配置），用来验证「场景零预置、脚本全量写入」。
//
// 交互：
//   * 1：风洞开关（fluid_set_volume 改 velocity 5.5 ↔ 0 m/s）；
//   * 2：风应力开关（fluid_set_simulation 改 windStress 0.06 ↔ 0.0）；
//   * 3：模拟模式切换（fluid_set_simulation 改 mode grid ↔ analytic）；
//   * 4：清空重建（fluid_clear + fluid_add，重置网格场与全部介质）；
//   * R：重置三个浮标；
//   * WASD/QE：移动相机。
//
// 观察点：
//   * 启动即见水池 / 浮标 / 示踪薄雾（与 wind_over_water_demo 同一套参数，但由脚本写入）；
//   * 按 4 后介质全部重建：网格场清零、浮标回到起点，HUD 与日志仍读到 fluids=2；
//   * 按 3 切到 analytic 后 fluid_sim_info(1).active=false、maxAbsEta=0，水面退回程序波，
//     浮标仍受解析水体阻力 / 浮力；切回 grid 后重新建立 40×40 网格求解场。

let wind_on = true;
let stress_on = true;
let grid_on = true;
let strong = true;
let wind_speed = 5.5;
let reset_count = 0;
let rebuild_count = 0;
let log_msg = "场景已启动：空 fluids 场景由脚本 fluid_add 构建风洞 + 网格水池（Phase 6）";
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

fn build_fluids() {
    fluid_add(#{
        name: "wind_over_pool",
        kind: "wind",
        shape: "box",
        center: [0.0, 3.2, 0.0],
        extents: [7.0, 2.8, 4.8],
        feather: 0.25,
        velocity: [5.5, 0.0, 0.0],
        density: 0.0,
        drag: 0.06,
        buoyancy: 0.0,
        viscosity: 0.05
    });
    fluid_add(#{
        name: "wind_pool",
        kind: "water",
        shape: "box",
        center: [0.0, 1.0, 0.0],
        extents: [5.0, 1.0, 3.5],
        feather: 0.0,
        velocity: [0.0, 0.0, 0.0],
        density: 1.0,
        drag: 0.9,
        buoyancy: 1.7,
        viscosity: 0.15,
        optical: #{
            tint: [0.07, 0.34, 0.54],
            extinction: 0.4,
            underwaterFog: 0.5,
            refraction: 0.03,
            waveHeight: 0.2,
            waveScale: 1.7,
            foam: 0.75,
            caustics: 1.0,
            lightShafts: 0.9,
            dispersion: 0.02,
            spray: 1.2,
            shoreline: 0.85
        },
        acoustic: #{
            absorptionPerM: 0.5,
            lowpassHz: 900.0,
            speedOfSound: 1480.0,
            muffle: 0.7
        },
        simulation: #{
            mode: "grid",
            resolution: 40,
            damping: 0.08,
            gravity: 9.81,
            windStress: 0.06
        }
    });
}

fn apply_wind(on, speed) {
    let v = [0.0, 0.0, 0.0];
    if on {
        v = [speed, 0.0, 0.0];
    }
    fluid_set_volume(0, #{ velocity: v });
    let state = "关";
    if on { state = "开"; }
    log("[script_fluid] 风洞" + state + "：v=(" + f1(v[0]) + ", 0, 0) m/s");
}

fn apply_wind_stress(on) {
    let ws = 0.0;
    if on {
        ws = 0.06;
    }
    fluid_set_simulation(1, #{ windStress: ws });
    let state = "关";
    if on { state = "开"; }
    log("[script_fluid] 风应力" + state + "：windStress=" + f1(ws));
}

fn apply_mode(grid) {
    let mode = "analytic";
    if grid {
        mode = "grid";
    }
    fluid_set_simulation(1, #{ mode: mode });
    log("[script_fluid] 模拟模式：" + mode);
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
    text_add("sw_title", "脚本写入演示（Phase 6：空 fluids 场景 → fluid_add / fluid_set_volume / fluid_set_simulation）", 36.0, 22.0, 26.0, 0.58, 0.86, 1.0);
    text_add("sw_status", "", 36.0, 62.0, 17.0, 0.92, 0.95, 1.0);
    text_add("sw_wind", "", 36.0, 92.0, 16.0, 1.0, 0.84, 0.48);
    text_add("sw_pool", "", 36.0, 118.0, 16.0, 0.5, 0.9, 1.0);
    text_add("sw_flow", "", 36.0, 144.0, 16.0, 0.68, 0.96, 0.86);
    text_add("sw_buoys", "", 36.0, 170.0, 15.0, 0.86, 0.9, 0.98);
    text_add("sw_legend", "场景文件 fluids=[]；on_start 用 fluid_add 写入风洞与水池（含 optical/acoustic/simulation 嵌套 Map）", 36.0, 200.0, 14.0, 0.72, 0.78, 0.88);
    text_add("sw_log", "", 36.0, 226.0, 14.0, 0.62, 0.70, 0.80);
    text_add("sw_hint", "1 风洞开关 · 2 风应力开关 · 3 网格/解析模式 · 4 清空重建 · R 重置浮标 · WASD/QE 移动相机", 36.0, 668.0, 16.0, 0.62, 0.68, 0.78);
}

fn update_hud(w_on, s_on, g_on, strong_on, r_count, rb_count, msg) {
    let ws = 5.5;
    if !strong_on {
        ws = 2.5;
    }
    let w_state = "关";
    if w_on { w_state = "开"; }
    let s_state = "关";
    if s_on { s_state = "开"; }
    let m_state = "analytic";
    if g_on { m_state = "grid"; }
    let st = "风洞：" + w_state + "（1） · 风应力：" + s_state + "（2） · 模式：" + m_state + "（3） · 清空重建：" + rb_count.to_string() + " 次（4）";
    st = st + " · 浮标重置：" + r_count.to_string() + " · 介质数：" + fluid_count().to_string();
    text_set("sw_status", st);

    let wi = fluid_volume_info(0);
    let wv = fluid_sample_velocity(0.0, 2.3, 0.0);
    let wl = "风洞[" + wi.name + "] kind=" + wi.kind + " shape=" + wi.shape;
    wl = wl + " v=(" + f1(wi.velocity[0]) + ", " + f1(wi.velocity[1]) + ", " + f1(wi.velocity[2]) + ")";
    wl = wl + " drag=" + f1(wi.drag) + " · 水面采样(0,2.3,0)=" + f1(wv.x) + " m/s w=" + f1(wv.weight);
    text_set("sw_wind", wl);

    let si = fluid_sim_info(1);
    let pl = "水池[" + si.name + "] mode=" + si.mode + " 分辨率=" + si.resolution.to_string() + " windStress=" + f1(si.windStress);
    pl = pl + " · active=" + si.active.to_string() + " maxAbsEta=" + f3(si.maxAbsEta) + " maxSpeed=" + f3(si.maxSpeed);
    text_set("sw_pool", pl);

    let up = fluid_sample_velocity(-3.0, 1.8, 0.0);
    let down = fluid_sample_velocity(3.0, 1.8, 0.0);
    let fl = "表层流采样：上风(-3,1.8,0)=(" + f3(up.x) + ", " + f3(up.y) + ", " + f3(up.z) + ")";
    fl = fl + " · 下风(3,1.8,0)=(" + f3(down.x) + ", " + f3(down.y) + ", " + f3(down.z) + ") m/s";
    text_set("sw_flow", fl);

    let a = get_pos("buoy_a");
    let b = get_pos("buoy_b");
    let c = get_pos("buoy_c");
    let bx = "浮标A(" + f1(a[0]) + "," + f1(a[1]) + "," + f1(a[2]) + ")";
    bx = bx + " 浮标B(" + f1(b[0]) + "," + f1(b[1]) + "," + f1(b[2]) + ")";
    bx = bx + " 浮标C(" + f1(c[0]) + "," + f1(c[1]) + "," + f1(c[2]) + ")";
    text_set("sw_buoys", bx);
    text_set("sw_log", "日志：" + msg);
}

fn on_start() {
    if physics_backend() != "rapier" {
        physics_set_backend("rapier");
    }
    physics_set_enabled(true);
    setup_hud();
    let before = fluid_count();
    build_fluids();
    apply_wind(wind_on, wind_speed);
    apply_wind_stress(stress_on);
    apply_mode(grid_on);
    apply_tracer(true);
    update_hud(wind_on, stress_on, grid_on, strong, reset_count, rebuild_count, log_msg);
    let sm = fluid_smoke_info();
    let start = "[script_fluid] start before=" + before.to_string() + " fluids=" + fluid_count().to_string();
    start = start + " idx0=" + fluid_volume_info(0).name + " idx1=" + fluid_volume_info(1).name;
    start = start + " mode=" + fluid_sim_info(1).mode + " windStress=" + f1(fluid_sim_info(1).windStress);
    start = start + " fogPresent=" + sm.present.to_string() + " emitRate=" + f1(sm.particleEmitRate);
    print(start);
}

fn on_update(dt) {
    ticks = ticks + 1;
    if key_pressed("1") {
        wind_on = !wind_on;
        apply_wind(wind_on, wind_speed);
        if wind_on {
            log_msg = "风洞开启（fluid_set_volume 改 velocity）：水面流与浮标被吹向下风侧";
        } else {
            log_msg = "风洞关闭（fluid_set_volume 改 velocity）：水面恢复静水";
        }
    }
    if key_pressed("2") {
        stress_on = !stress_on;
        apply_wind_stress(stress_on);
        if stress_on {
            log_msg = "风应力开启（fluid_set_simulation windStress=0.06）";
        } else {
            log_msg = "风应力关闭（windStress=0）：风洞只吹浮标，不驱动水面";
        }
    }
    if key_pressed("3") {
        grid_on = !grid_on;
        apply_mode(grid_on);
        if grid_on {
            log_msg = "切回 grid：重建 40×40 网格求解场";
        } else {
            log_msg = "切到 analytic：网格场停止推进，水面退回程序波";
        }
    }
    if key_pressed("4") {
        let removed = fluid_clear();
        build_fluids();
        apply_wind(wind_on, wind_speed);
        apply_wind_stress(stress_on);
        apply_mode(grid_on);
        rebuild_count = rebuild_count + 1;
        log_msg = "清空重建：fluid_clear 删除 " + removed.to_string() + " 个 → fluid_add 重建 " + fluid_count().to_string() + " 个";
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
        let line = "[script_fluid] t=" + f1(time());
        line = line + " fluids=" + fluid_count().to_string();
        line = line + " wind=" + wind_on.to_string() + " speed=" + f1(wind_speed);
        line = line + " stress=" + stress_on.to_string();
        line = line + " mode=" + si.mode + " active=" + si.active.to_string();
        line = line + " windStress=" + f1(si.windStress);
        line = line + " maxAbsEta=" + f3(si.maxAbsEta);
        line = line + " maxSpeed=" + f3(si.maxSpeed);
        line = line + " flowDown=(" + f3(down.x) + "," + f3(down.y) + "," + f3(down.z) + ")";
        print(line);
    }
    update_hud(wind_on, stress_on, grid_on, strong, reset_count, rebuild_count, log_msg);
}
