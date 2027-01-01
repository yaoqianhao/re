// 网格水体求解验证样例（Phase 3：浅水网格求解 + 刚体双向耦合）
//
// 启动方式：
//   1. 启动器场景列表选「fluid_grid_solver_demo」（scenes/ 下同名场景 + 伴生脚本），点「启动引擎」；
//   2. 或命令行：target/debug/r3e.exe scenes/fluid_grid_solver_demo.r3e.json scenes/fluid_grid_solver_demo.rhai
//
// 交互：
//   * 1：把 drop_box（重箱）重新吊到水面上方，落下制造入水水花与扩散波纹；
//   * 2：把 float_box（轻箱）抬到水面附近重新释放，观察浮力回弹与浮心力矩；
//   * R：重置全部动态箱子；
//   * WASD/QE：移动相机飞入水池观察水下效果。
//
// 观察点：
//   * 水池（grid_pool）：simulation.mode = grid，40×40 网格，CPU 浅水求解器逐帧推进；
//   * drop_box（质量 3.0）下沉 → 入水扰动注入环形波 → 水面位移/法线/泡沫由求解场驱动；
//   * float_box / float_box_b（质量 0.35 / 0.5）受局部水面浮力与浮心力矩作用随波起伏；
//   * HUD 实时显示场统计（min/max/mean η、最大流速、体积偏移）与采样点模拟流速。

let ticks = 0;
let drop_count = 0;
let reset_count = 0;
let log_msg = "场景已启动：grid 水池 40×40 + rapier 刚体双向耦合";
let log_tick = 0;

fn f2(v) {
    let r = (v * 100.0).round() / 100.0;
    return r.to_string();
}

fn f3(v) {
    let r = (v * 1000.0).round() / 1000.0;
    return r.to_string();
}

fn f4(v) {
    let r = (v * 10000.0).round() / 10000.0;
    return r.to_string();
}

fn reset_boxes() {
    set_pos("drop_box", -1.6, 5.2, 0.2);
    set_pos("float_box", 1.5, 1.6, 0.9);
    set_pos("float_box_b", 0.4, 1.9, -1.2);
}

fn setup_hud() {
    text_add("fg_title", "网格水体求解演示（Phase 3：浅水求解 + 刚体双向耦合）", 36.0, 22.0, 28.0, 0.55, 0.88, 1.0);
    text_add("fg_status", "", 36.0, 64.0, 18.0, 0.92, 0.95, 1.0);
    text_add("fg_sim", "", 36.0, 96.0, 17.0, 0.45, 0.9, 1.0);
    text_add("fg_field", "", 36.0, 124.0, 17.0, 0.72, 0.95, 1.0);
    text_add("fg_probe", "", 36.0, 152.0, 16.0, 1.0, 0.86, 0.5);
    text_add("fg_bodies", "", 36.0, 180.0, 16.0, 0.85, 0.9, 0.96);
    text_add("fg_legend", "浅水方程 ∂v/∂t=-g∇η-damping·v+ν∇²v，∂η/∂t=-∇·(h v)；刚体足迹四角采样浮力并产生浮心力矩", 36.0, 214.0, 15.0, 0.72, 0.78, 0.88);
    text_add("fg_log", "", 36.0, 242.0, 15.0, 0.62, 0.70, 0.80);
    text_add("fg_hint", "1 重箱落水 · 2 轻箱重放 · R 重置箱子 · WASD/QE 飞入水池观察水下效果", 36.0, 668.0, 17.0, 0.62, 0.68, 0.78);
}

fn update_hud(drops, resets, msg) {
    let s = fluid_sim_info(0);
    let st = "重箱落水：" + drops.to_string() + " 次 · 重置：" + resets.to_string() + " 次 · 介质数：" + fluid_count().to_string();
    text_set("fg_status", st);

    let sim = "模拟[" + s.name + "] mode=" + s.mode + " 分辨率=" + s.resolution.to_string() + "×" + s.resolution.to_string();
    sim = sim + " damping=" + f2(s.damping) + " gravity=" + f2(s.gravity) + " active=" + s.active.to_string();
    text_set("fg_sim", sim);

    let fl = "场：" + s.cols.to_string() + "×" + s.rows.to_string() + " 格（" + s.cells.to_string() + "）";
    fl = fl + " · η[min,max]=(" + f4(s.minEta) + ", " + f4(s.maxEta) + ") m";
    fl = fl + " 均值=" + f4(s.meanEta) + " |η|max=" + f4(s.maxAbsEta);
    fl = fl + " · 最大流速=" + f3(s.maxSpeed) + " m/s 体积偏移=" + f4(s.volumeOffset) + " m³";
    text_set("fg_field", fl);

    let v = fluid_sample_velocity(0.0, 1.5, 0.0);
    let pr = "采样点(0,1.5,0) source=" + v.source + " found=" + v.found.to_string();
    pr = pr + " v=(" + f3(v.x) + ", " + f3(v.y) + ", " + f3(v.z) + ") m/s";
    pr = pr + " weight=" + f3(v.weight);
    text_set("fg_probe", pr);

    let d = get_pos("drop_box");
    let a = get_pos("float_box");
    let b = get_pos("float_box_b");
    let bx = "重箱(" + f2(d[0]) + "," + f2(d[1]) + "," + f2(d[2]) + ")";
    bx = bx + " · 轻箱A(" + f2(a[0]) + "," + f2(a[1]) + "," + f2(a[2]) + ")";
    bx = bx + " · 轻箱B(" + f2(b[0]) + "," + f2(b[1]) + "," + f2(b[2]) + ")";
    text_set("fg_bodies", bx);
    text_set("fg_log", "日志：" + msg);
}

fn on_start() {
    if physics_backend() != "rapier" {
        physics_set_backend("rapier");
    }
    physics_set_enabled(true);
    setup_hud();
    update_hud(drop_count, reset_count, log_msg);
    print("[grid_demo] start fluids=" + fluid_count().to_string() + " sim=" + fluid_sim_info(0).mode);
}

fn on_update(dt) {
    ticks = ticks + 1;
    if key_pressed("1") {
        set_pos("drop_box", -1.6, 5.6, 0.2);
        drop_count = drop_count + 1;
        log_msg = "重箱重新吊到 y=5.6 释放，观察入水水花与波纹扩散";
    }
    if key_pressed("2") {
        set_pos("float_box", 1.5, 2.4, 0.9);
        log_msg = "轻箱抬到水面附近释放，观察浮力回弹与浮心力矩";
    }
    if key_pressed("r") {
        reset_boxes();
        reset_count = reset_count + 1;
        log_msg = "重置全部动态箱子";
    }
    let s = fluid_sim_info(0);
    if ticks - log_tick >= 60 {
        log_tick = ticks;
        let v = fluid_sample_velocity(0.0, 1.5, 0.0);
        let d = get_pos("drop_box");
        let a = get_pos("float_box");
        let line = "[grid_demo] t=" + f2(time());
        line = line + " active=" + s.active.to_string();
        line = line + " cells=" + s.cells.to_string();
        line = line + " eta=[" + f4(s.minEta) + "," + f4(s.maxEta) + "]";
        line = line + " maxSpeed=" + f3(s.maxSpeed);
        line = line + " probe=(" + f3(v.x) + "," + f3(v.y) + "," + f3(v.z) + ")";
        line = line + " dropY=" + f2(d[1]) + " floatY=" + f2(a[1]);
        print(line);
    }
    update_hud(drop_count, reset_count, log_msg);
}
