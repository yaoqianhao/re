// M2 F01–F06 真窗口实测脚本（m2f_demo.r3e.json 配套）
//
// 与 anim_terrain/scripts/walk.rhai 的差别（真窗口下必须改的三点）：
//   1. 实例名不再写死 "walk"：真 FBX 的实例名是 `TwinSword_Walk/Unreal Take`，运行时从 anims() 取。
//   2. 实体推进改为脚本帧驱动：0.01 m/帧，保证「第 N 帧 = 固定位置」，截图可复现
//      （真窗口 app 主循环未接入 RootMotionDriver，实体级根运动不会自己位移，见交付报告）。
//   3. 事件轨 fps=74：把 33 条事件（原为 headless 10s 合成 clip 设计）压进真实 1.37s clip。
//
// 计数器借 #acc 节点位置存储（Rhai 函数内看不到脚本全局变量）：
//   #acc.x = 累计 audio_play 调用次数；#acc.y = 累计事件条数；#acc.z = 已完成循环数。

// 地形高度表（x 从 -6.0 起，步长 0.25m，共 81 点；与 m2f_demo.r3e.json 的 terrain.heights 沿 x 中心线一致）
fn ground_h(x) {
    let tb = [
    0.0000, 0.0000, 0.0000, 0.0000, 0.0000, 0.0000, 0.0000, 0.0000,
    0.0000, 0.0000, 0.0000, 0.1000, 0.2333, 0.3667, 0.5000, 0.5000,
    0.5000, 0.5000, 0.5000, 0.5000, 0.5000, 0.5000, 0.5000, 0.6166,
    0.7331, 0.8497, 0.9663, 1.0829, 1.1995, 1.3160, 1.4326, 1.5492,
    1.6658, 1.7824, 1.8989, 1.8989, 1.8989, 1.8989, 1.8989, 1.7546,
    1.6102, 1.4659, 1.3216, 1.1772, 1.0329, 0.8886, 0.7442, 0.7442,
    0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442,
    0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442,
    0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442,
    0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442, 0.7442,
    0.7442
    ];
    if x <= -6.0 { return 0.0; }
    if x >= 14.0 { return 0.7442; }
    let u = (x + 6.0) / 0.25;
    let i = u.to_int();
    if i < 0 { i = 0; }
    if i > 79 { i = 79; }
    let f = u - i.to_float();
    tb[i] + (tb[i + 1] - tb[i]) * f
}

fn seg_name(x) {
    if x < -4.0 { return "S1 平地"; }
    if x < -2.0 { return "S2 五级台阶"; }
    if x < -1.0 { return "S3 0.50m 平台"; }
    if x < 3.0 { return "S4 25° 上坡"; }
    if x < 4.2 { return "S5 山脊"; }
    if x < 6.0 { return "S6 30° 下坡"; }
    "S7 平地(0.744m)"
}

fn inst() {
    let l = anims();
    if l.len() > 0 { return l[0]; }
    ""
}

fn fp(n) {
    let p = get_pos(n);
    p[0]
}

fn play_sfx(evs) {
    let k = 0;
    for e in evs {
        if e.name == "sfx.step.l" {
            audio_play("step_left", "assets/audio/blip.wav");
            k += 1;
        }
        if e.name == "sfx.step.r" {
            audio_play("step_right", "assets/audio/blip.wav");
            k += 1;
        }
    }
    k
}

fn ev_names(evs) {
    let s = "";
    for e in evs {
        s += e.name;
        s += "#";
        s += e.frame.to_string();
        s += " ";
    }
    s
}

fn acc_add(a, b) {
    let p = get_pos("#acc");
    set_pos("#acc", p[0] + a, p[1] + b, p[2]);
}

fn acc_x() { fp("#acc") }

fn on_start() {
    let i = inst();
    log("DEMO 实例=" + i);
    log("DEMO 动画 clip 数=" + anim_clips().len().to_string());
    log("DEMO IK 链数=" + anim_ik_chains(i).len().to_string());
    log("DEMO 音频后端=" + audio_backend() + " 可用=" + audio_available().to_string());
    audio_set_master_volume(0.20);

    text_add("hud_t", "r3e M2 F01-F06 真窗口实测（真实 FBX 动画 · 事件轨 · 两骨脚 IK · 地形行走）", 20.0, 14.0, 19.0, 1.0, 0.92, 0.68);
    text_add("hud_f", "", 20.0, 44.0, 17.0, 0.85, 0.92, 1.0);
    text_add("hud_e", "", 20.0, 68.0, 17.0, 1.0, 0.90, 0.55);
    text_add("hud_k", "", 20.0, 92.0, 17.0, 0.55, 0.95, 0.85);
    text_add("hud_p", "", 20.0, 116.0, 17.0, 0.95, 0.80, 0.60);
    text_add("hud_c", "判据：脚 IK 每帧解算 · 悬空帧 0 · 事件帧=clip 帧/74s · 步态随地形抬落", 20.0, 148.0, 14.0, 0.60, 0.68, 0.78);
    let p = get_pos("TwinSword_Walk");
    camera(p[0] - 2.6, p[1] + 1.9, p[2] + 4.6, p[0] + 0.3, p[1] + 0.85, p[2]);
    log("DEMO 起始实体位置 x=" + p[0].to_string());
}

fn on_update(dt) {
    let i = inst();
    let f = frame();
    let t = anim_time(i);
    let evs = anim_events();
    let n = evs.len();
    let played = play_sfx(evs);
    acc_add(played, n);

    // 帧驱动推进：0.01 m/帧；y 跟随地形高度表（脚本读不到 terrain API，用与场景一致的烘焙高度表）
    let p = get_pos("TwinSword_Walk");
    let x = p[0];
    let gh = ground_h(x);
    if x < 7.6 {
        x = x + 0.01;
        gh = ground_h(x);
        set_pos("TwinSword_Walk", x, gh, p[2]);
    }
    camera(x - 2.6, gh + 1.9, p[2] + 4.6, x + 0.3, gh + 0.85, p[2]);

    let ik = anim_ik_stats(i);
    let err_mm = ik.last_error * 1000.0;
    let seg = seg_name(x);

    let l1 = "F02/F01  f=" + f.to_string();
    l1 += "  clip t=" + t.to_string();
    l1 += "s  本帧事件 " + n.to_string();
    text_set("hud_f", l1);

    let l2 = "事件 ";
    l2 += ev_names(evs);
    l2 += "  累计事件 " + fp("#acc").to_string();
    text_set("hud_e", l2);

    let l3 = "F04 IK 帧=" + ik.frames.to_string();
    l3 += " 解算=" + ik.solved.to_string();
    l3 += " 夹紧=" + ik.clamped.to_string();
    l3 += " 缺骨=" + ik.skipped_missing_node.to_string();
    l3 += " 无地形=" + ik.skipped_no_terrain.to_string();
    l3 += " 误差=" + err_mm.to_string() + "mm";
    text_set("hud_k", l3);

    let l4 = "F06 实体 x=" + x.to_string();
    l4 += " y=" + gh.to_string();
    l4 += "  地形段 " + seg;
    l4 += "  音频调用=" + fp("#acc").to_string();
    l4 += " 溢出=" + anim_event_overflow().to_string();
    text_set("hud_p", l4);

    if n > 0 {
        let le = "EV f=" + f.to_string();
        le += " t=" + t.to_string();
        le += " " + ev_names(evs);
        le += " played_total=" + fp("#acc");
        log(le);
    }
    if f % 24 == 0 {
        let ls = "TICK f=" + f.to_string();
        ls += " t=" + t.to_string();
        ls += " x=" + x.to_string();
        ls += " y=" + gh.to_string();
        ls += " seg=" + seg;
        ls += " ik_frames=" + ik.frames.to_string();
        ls += " solved=" + ik.solved.to_string();
        ls += " clamped=" + ik.clamped.to_string();
        ls += " missing=" + ik.skipped_missing_node.to_string();
        ls += " err_mm=" + err_mm.to_string();
        ls += " ev=" + n.to_string();
        log(ls);
    }
}
