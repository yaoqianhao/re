// 流体粒子与烟雾耦合验证样例（Phase 5）
//
// 启动方式：
//   1. 启动器场景列表选「fluid_smoke_coupling_demo」（scenes/ 下同名场景 + 伴生脚本），点「启动引擎」；
//   2. 或命令行：target/debug/r3e.exe scenes/fluid_smoke_coupling_demo.r3e.json scenes/fluid_smoke_coupling_demo.rhai
//
// 交互：
//   * 1：开关风洞（wind_tunnel 流速 3.6 m/s ↔ 0）；
//   * 2：开关风耦合（烟雾速度向风场松弛 windCoupling 1.6 ↔ 0）；
//   * 3：开关粒子密度耦合（粒子 splat 进烟雾 particleCoupling 1.6 ↔ 0）；
//   * 4：开关烟雾显示（densityScale 1.5 ↔ 0，示踪粒子仍可见）；
//   * 5：开关流体示踪粒子发射（particleEmitRate 36 ↔ 0）；
//   * R：重置全部开关；
//   * WASD/QE：移动相机。
//
// 观察点：
//   * 发射器（emitter_stack 顶部）持续生成 NS 烟雾 + 流体示踪粒子；
//   * 开风洞 + 风耦合：烟柱被 +X 风吹弯并沿风洞漂移（耦合场 xyz 来自合并流场采样）；
//   * 开粒子耦合：示踪粒子密度三线性 splat 进耦合场 w，注入烟雾后烟团随粒子分布更密；
//   * HUD 实时显示烟雾配置、耦合场统计（格数 / 有风格 / 最大风速 / 粒子密度）与发射器采样流速。

let ticks = 0;
let wind_on = 1;
let wind_speed = 3.6;
let wind_coupling = 1.6;
let particle_coupling = 1.6;
let smoke_scale = 1.5;
let emit_rate = 36.0;
let log_msg = "场景已启动：风洞 + 流体示踪粒子 + NS 烟雾耦合（Phase 5）";
let log_tick = 0;

fn f2(v) {
    let r = (v * 100.0).round() / 100.0;
    return r.to_string();
}

fn f3(v) {
    let r = (v * 1000.0).round() / 1000.0;
    return r.to_string();
}

fn setup_hud() {
    text_add("fg_title", "流体粒子与烟雾耦合演示（Phase 5：风场耦合 + 粒子密度注入）", 36.0, 22.0, 28.0, 0.58, 0.86, 1.0);
    text_add("fg_status", "", 36.0, 64.0, 18.0, 0.92, 0.95, 1.0);
    text_add("fg_smoke", "", 36.0, 96.0, 17.0, 0.5, 0.9, 1.0);
    text_add("fg_couple", "", 36.0, 124.0, 17.0, 0.74, 0.95, 1.0);
    text_add("fg_probe", "", 36.0, 152.0, 16.0, 1.0, 0.86, 0.5);
    text_add("fg_legend", "烟雾速度向外部介质速度松弛 k=clamp(windCoupling·dt,0,1)；粒子密度按 particleCoupling·dt 注入烟雾", 36.0, 186.0, 15.0, 0.72, 0.78, 0.88);
    text_add("fg_log", "", 36.0, 214.0, 15.0, 0.62, 0.70, 0.80);
    text_add("fg_hint", "1 风洞 · 2 风耦合 · 3 粒子耦合 · 4 烟雾显示 · 5 示踪发射 · R 重置 · WASD/QE 移动相机", 36.0, 668.0, 17.0, 0.62, 0.68, 0.78);
}

fn update_hud(wind_flag, wc, pc, scale, rate, msg) {
    let ws = 3.6;
    let st = "风洞：";
    if wind_flag > 0 {
        st = st + "开启(" + f2(ws) + " m/s)";
    } else {
        st = st + "关闭";
    }
    st = st + " · windCoupling=" + f2(wc) + " particleCoupling=" + f2(pc);
    st = st + " · densityScale=" + f2(scale) + " emitRate=" + f2(rate) + "/s";
    text_set("fg_status", st);

    let s = fluid_smoke_info();
    let sm = "烟雾：enabled=" + s.enabled.to_string() + " active=" + s.active.to_string();
    sm = sm + " mode=" + s.sourceMode + " 分辨率=" + s.resolution.to_string() + "³";
    sm = sm + " buoyancy=" + f2(s.buoyancy) + " vorticity=" + f2(s.vorticity);
    sm = sm + " dissipation=" + f3(s.dissipation) + " densityScale=" + f2(s.densityScale);
    text_set("fg_smoke", sm);

    let cp = "耦合场：" + s.couplingDim.to_string() + "³（" + s.couplingCells.to_string() + " 格）";
    cp = cp + " 有风格=" + s.activeWindCells.to_string();
    cp = cp + " 最大风速=" + f3(s.maxWindSpeed) + " m/s 平均=" + f3(s.meanWindSpeed);
    cp = cp + " · 粒子密度=" + f3(s.particleDensity);
    cp = cp + " · 粒子发射=" + f2(s.particleEmitRate) + "/s 寿命=" + f2(s.particleLife) + "s";
    text_set("fg_couple", cp);

    let v = fluid_sample_velocity(-3.2, 2.2, 0.0);
    let pr = "发射器采样(-3.2,2.2,0) source=" + v.source + " found=" + v.found.to_string();
    pr = pr + " v=(" + f3(v.x) + ", " + f3(v.y) + ", " + f3(v.z) + ") m/s weight=" + f3(v.weight);
    text_set("fg_probe", pr);
    text_set("fg_log", "日志：" + msg);
}

fn apply_all(wind_flag, wc, pc, scale, rate) {
    let ws = 3.6;
    if wind_flag > 0 {
        fluid_set_velocity(0, ws, 0.0, 0.0);
    } else {
        fluid_set_velocity(0, 0.0, 0.0, 0.0);
    }
    fluid_set_smoke(#{ windCoupling: wc, particleCoupling: pc, densityScale: scale, particleEmitRate: rate });
}

fn on_start() {
    if physics_backend() != "rapier" {
        physics_set_backend("rapier");
    }
    physics_set_enabled(true);
    setup_hud();
    update_hud(wind_on, wind_coupling, particle_coupling, smoke_scale, emit_rate, log_msg);
    print("[smoke_demo] start fluids=" + fluid_count().to_string() + " resolution=" + fluid_smoke_info().resolution.to_string());
}

fn on_update(dt) {
    ticks = ticks + 1;
    if key_pressed("1") {
        if wind_on > 0 {
            wind_on = 0;
            log_msg = "关闭风洞：烟雾只受浮力与粒子耦合驱动";
        } else {
            wind_on = 1;
            log_msg = "开启风洞：风耦合把烟柱吹向 +X";
        }
        apply_all(wind_on, wind_coupling, particle_coupling, smoke_scale, emit_rate);
    }
    if key_pressed("2") {
        if wind_coupling > 0.1 {
            wind_coupling = 0.0;
            log_msg = "关闭风耦合：烟雾速度不再向风场松弛";
        } else {
            wind_coupling = 1.6;
            log_msg = "开启风耦合：烟雾速度向风场松弛";
        }
        apply_all(wind_on, wind_coupling, particle_coupling, smoke_scale, emit_rate);
    }
    if key_pressed("3") {
        if particle_coupling > 0.1 {
            particle_coupling = 0.0;
            log_msg = "关闭粒子耦合：示踪粒子密度不再注入烟雾";
        } else {
            particle_coupling = 1.6;
            log_msg = "开启粒子耦合：粒子密度注入烟雾";
        }
        apply_all(wind_on, wind_coupling, particle_coupling, smoke_scale, emit_rate);
    }
    if key_pressed("4") {
        if smoke_scale > 0.1 {
            smoke_scale = 0.0;
            log_msg = "关闭烟雾显示（densityScale=0），示踪粒子仍可见";
        } else {
            smoke_scale = 1.5;
            log_msg = "开启烟雾显示";
        }
        apply_all(wind_on, wind_coupling, particle_coupling, smoke_scale, emit_rate);
    }
    if key_pressed("5") {
        if emit_rate > 0.1 {
            emit_rate = 0.0;
            log_msg = "停止发射流体示踪粒子";
        } else {
            emit_rate = 36.0;
            log_msg = "恢复发射流体示踪粒子";
        }
        apply_all(wind_on, wind_coupling, particle_coupling, smoke_scale, emit_rate);
    }
    if key_pressed("r") {
        wind_on = 1;
        wind_coupling = 1.6;
        particle_coupling = 1.6;
        smoke_scale = 1.5;
        emit_rate = 36.0;
        apply_all(wind_on, wind_coupling, particle_coupling, smoke_scale, emit_rate);
        log_msg = "重置全部耦合开关";
    }
    if ticks - log_tick >= 60 {
        log_tick = ticks;
        let s = fluid_smoke_info();
        let v = fluid_sample_velocity(-3.2, 2.2, 0.0);
        let line = "[smoke_demo] t=" + f2(time());
        line = line + " wind=" + wind_on.to_string();
        line = line + " windCoupling=" + f2(s.windCoupling);
        line = line + " particleCoupling=" + f2(s.particleCoupling);
        line = line + " densityScale=" + f2(s.densityScale);
        line = line + " windCells=" + s.activeWindCells.to_string();
        line = line + " maxWind=" + f3(s.maxWindSpeed);
        line = line + " particleDensity=" + f3(s.particleDensity);
        line = line + " probe=(" + f3(v.x) + "," + f3(v.y) + "," + f3(v.z) + ")";
        print(line);
    }
    update_hud(wind_on, wind_coupling, particle_coupling, smoke_scale, emit_rate, log_msg);
}
