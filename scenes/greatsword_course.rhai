// GreatSword 真资产综合巡检驱动（M2 F11/F13/F14/F15 可视化样例）
//
// 演示内容：
//   * Walk / Run 两个 GreatSword 实例并行穿越课程：
//       起点平地 → 16.7° 地形坡 → 三级台阶（0.15m/级）→ 3m 无地形缺口上的静态桥面
//       → 斜向贴障碍墙滑行（F14）→ 终点，循环往复。
//   * 位移：不可见物理代理 `tracker_walk` / `tracker_run` 走统一运动模板入口
//     （`motion_create` 绑定 `greatsword_tracker_walk/run` + `motion_step` 水平扫掠，
//     模板 `gravity_scale=0` 保持 y=2.6 水平巡游），撞上静态障碍墙时由 F14 切向滑行
//     并回报 `blocked`；资产根节点按代理 x/z + 烘焙地形高度表落位（脚本不读地形 API，
//     高度表与场景 terrain_a / terrain_b 的 0.25m 网格逐点一致）。
//   * 贴地：两条腿链都在资产 `anim.ik` 里声明；脚底/脚趾高度由 `update_animations`
//     尾部解算（F11：桥面缺口处没有地形，必须靠静态支撑盒接住脚底）。
//   * 穿透（F13/F15）：引擎探针每 30 帧打印穿透命中/峰值；脚本 HUD 同步显示 IK
//     计数与 foot error 超限数。
//   * 资产标定：GreatSword 蹬地卷趾与 Run 腾空相拉腿需要 `ground_offset`
//     0.13m（Walk）/ 0.22m（Run），否则脚底会扎进地面或腿被拉直超限。
//
// 注：Rhai 函数内看不到脚本顶层变量，累计值借 `stat_walk` / `stat_run` 节点坐标存：
//   x = 撞墙阻挡帧数，y = 完成圈数。

fn h_sample(x) {
    // 与 gen 脚本 h_grid 一致：按 0.25m 网格取样
    if x <= 2.0 { return 0.0; }
    if x < 8.0 { return 0.3 * (x - 2.0); }
    if x < 8.5 { return 1.8; }
    if x < 9.0 { return 1.95; }
    if x < 9.5 { return 2.10; }
    if x < 10.0 { return 2.25; }
    if x < 10.75 { return 2.25; }
    if x < 11.25 { return 2.10; }
    if x < 11.75 { return 1.95; }
    1.8
}

fn ground_h(x) {
    // 与场景地形/桥面一致的线性插值高度表（z 方向等高）
    if x <= -4.0 { return 0.0; }
    if x >= 24.0 { return 1.8; }
    let gx = (x + 4.0) / 0.25;
    let i = gx.to_int();
    let f = gx - i.to_float();
    let xa = -4.0 + i.to_float() * 0.25;
    let a = h_sample(xa);
    let b = h_sample(xa + 0.25);
    a + (b - a) * f
}

fn zone_of(x) {
    if x < 2.0 { return "起点平地"; }
    if x < 8.25 { return "坡度 16.7°"; }
    if x < 12.35 { return "三级台阶"; }
    if x < 16.6 { return "静态桥面(F11)"; }
    if x < 19.2 { return "障碍墙(F14)"; }
    "终点平地"
}

fn acc_bump(node, dx, dy) {
    let p = get_pos(node);
    set_pos(node, p[0] + dx, p[1] + dy, 0.0);
}

fn wish(x, z, lane_z, outward) {
    // 障碍区把 z 目标推到外侧 2.4m：朝墙斜向推进 → 撞墙后沿墙滑行，
    // 滑出墙端（z 越过墙端 + 胶囊半径）后恢复 +x，再被拉回本车道。
    let zt = lane_z;
    if x > 17.2 && x < 18.95 {
        zt = lane_z + outward * 2.4;
    }
    let dz = (zt - z) * 5.0;
    if dz > 2.0 { dz = 2.0; }
    if dz < -2.0 { dz = -2.0; }
    let len = sqrt(1.0 + dz * dz);
    [1.0 / len, dz / len]
}

fn advance(asset_name, tracker, lane_z, outward, speed, dt, stat_node) {
    let p = get_pos(tracker);
    let d = wish(p[0], p[2], lane_z, outward);
    let out = motion_step(tracker, #{dt: dt, wish_x: d[0], wish_z: d[1], tier: "walk"});
    let bound = out.ok;
    let blocked = false;
    if bound {
        // Script 模式由脚本写回节点（Host 模式运行时已写，避免双写）；y 由模板 gravity_scale=0 保持。
        if out.writeback_mode == "script" {
            let feet = out.feet;
            set_pos(tracker, feet[0], feet[1], feet[2]);
        }
        blocked = out.blocked;
    } else {
        set_pos(tracker, p[0] + d[0] * speed * dt, p[1], p[2] + d[1] * speed * dt);
    }
    if blocked {
        acc_bump(stat_node, 1.0, 0.0);
    }
    let q = get_pos(tracker);
    let gy = ground_h(q[0]);
    set_pos(asset_name, q[0], gy, q[2]);
    if q[0] >= 21.0 {
        if bound {
            motion_teleport(tracker, -1.5, 2.6, lane_z, 0.0);
            set_pos(tracker, -1.5, 2.6, lane_z);
        } else {
            set_pos(tracker, -1.5, p[1], lane_z);
        }
        set_pos(asset_name, -1.5, 0.0, lane_z);
        acc_bump(stat_node, 0.0, 1.0);
        log("[GW] LOOP asset=" + asset_name);
    }
    blocked
}

fn stats_line(tag, inst) {
    let s = anim_ik_stats(inst);
    let t = tag;
    t += " solved=" + s.solved.to_string();
    t += " clamped=" + s.clamped.to_string();
    t += " no_support=" + s.skipped_no_terrain.to_string();
    t += " max_err=" + s.max_error.to_string();
    t += " over=" + s.foot_error_over_limit.to_string();
    t
}

fn on_start() {
    // 模板：`assets/motion/greatsword_tracker_walk.json` / `_run.json`。
    // 物理代理：胶囊只做水平扫掠；脚底放在 y=2.6（高于全部地形/台阶，避免蹭地），
    // 与 2m 高障碍墙的 [1.8, 3.8] 区间相交，从而真正走到运动模板撞墙/滑行路径。
    // 胶囊半径 0.45 / 0.62：盖住步幅前探的脚（Run 前伸约 0.52m），否则贴墙滑行时脚尖
    // 会扎进墙面 AABB 被 F13 判成穿透。
    let ok_w = motion_create("tracker_walk", "greatsword_tracker_walk");
    let ok_r = motion_create("tracker_run", "greatsword_tracker_run");
    log("[GW] anims=" + anims().len().to_string() + " motion_bound=" + (ok_w && ok_r).to_string());
    motion_teleport("tracker_walk", -1.5, 2.6, 1.5, 0.0);
    motion_teleport("tracker_run", -1.5, 2.6, -1.5, 0.0);
    set_pos("tracker_walk", -1.5, 2.6, 1.5);
    set_pos("tracker_run", -1.5, 2.6, -1.5);
    set_pos("stat_walk", 0.0, 0.0, 0.0);
    set_pos("stat_run", 0.0, 0.0, 0.0);

    camera(8.5, 7.5, 15.0, 8.5, 1.0, 0.0);
    text_add("gw_title", "GreatSword 真资产综合巡检 · 坡 / 台阶 / 静态桥面 / 障碍墙", 20.0, 14.0, 18.0, 1.0, 0.92, 0.68);
    text_add("gw_walk", "", 20.0, 42.0, 15.0, 0.72, 0.95, 0.80);
    text_add("gw_run", "", 20.0, 66.0, 15.0, 0.70, 0.88, 1.0);
    text_add("gw_zone", "", 20.0, 92.0, 15.0, 1.0, 0.86, 0.55);
    text_add("gw_note", "F11 桥面无地形支撑 · F13/F15 每 30 帧日志输出穿透统计 · F14 撞墙切向滑行", 20.0, 120.0, 13.0, 0.62, 0.70, 0.82);
}

fn on_update(dt) {
    let f = frame();
    let bw = advance("GreatSword_Strafe_Walk_F", "tracker_walk", 1.5, 1.0, 1.5, dt, "stat_walk");
    let br = advance("GreatSword_Strafe_Run_F", "tracker_run", -1.5, -1.0, 2.8, dt, "stat_run");

    if f % 30 == 0 {
        let pw = get_pos("tracker_walk");
        let pr = get_pos("tracker_run");
        let sw = anim_ik_stats("GreatSword_Strafe_Walk_F/Unreal Take");
        let sr = anim_ik_stats("GreatSword_Strafe_Run_F/Unreal Take");
        let line = "[GW] f=" + f.to_string() + " zone=" + zone_of(pw[0]);
        line += " walk=(" + pw[0].to_string() + "," + pw[2].to_string() + ")";
        line += " run=(" + pr[0].to_string() + "," + pr[2].to_string() + ")";
        line += " walk_err=" + sw.max_error.to_string() + " walk_over=" + sw.foot_error_over_limit.to_string();
        line += " walk_ns=" + sw.skipped_no_terrain.to_string();
        line += " run_err=" + sr.max_error.to_string() + " run_over=" + sr.foot_error_over_limit.to_string();
        line += " run_ns=" + sr.skipped_no_terrain.to_string();
        line += " blocked_total=" + motion_stats().blocked.to_string();
        let stw = get_pos("stat_walk");
        let str = get_pos("stat_run");
        line += " walk_blocked=" + stw[0].to_string() + " walk_loops=" + stw[1].to_string();
        line += " run_blocked=" + str[0].to_string() + " run_loops=" + str[1].to_string();
        log(line);
    }
    if f % 15 == 0 || bw || br {
        let pw = get_pos("tracker_walk");
        let pr = get_pos("tracker_run");
        let stw = get_pos("stat_walk");
        let str = get_pos("stat_run");
        let sw = anim_ik_stats("GreatSword_Strafe_Walk_F/Unreal Take");
        let sr = anim_ik_stats("GreatSword_Strafe_Run_F/Unreal Take");
        let l1 = "Walk x=" + pw[0].to_string() + " z=" + pw[2].to_string();
        l1 += " 阻挡帧=" + stw[0].to_string() + " 圈=" + stw[1].to_string();
        l1 += " clamped=" + sw.clamped.to_string() + " max_err=" + sw.max_error.to_string();
        l1 += " over=" + sw.foot_error_over_limit.to_string();
        text_set("gw_walk", l1);
        let l2 = "Run  x=" + pr[0].to_string() + " z=" + pr[2].to_string();
        l2 += " 阻挡帧=" + str[0].to_string() + " 圈=" + str[1].to_string();
        l2 += " clamped=" + sr.clamped.to_string() + " max_err=" + sr.max_error.to_string();
        l2 += " over=" + sr.foot_error_over_limit.to_string();
        text_set("gw_run", l2);
        let l3 = "当前区域：" + zone_of(pw[0]) + " · 本帧撞墙 Walk=" + bw.to_string() + " Run=" + br.to_string();
        text_set("gw_zone", l3);
    }
}
