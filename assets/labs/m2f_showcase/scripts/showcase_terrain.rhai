// M2 F01–F06 真窗口实测台（地形穿越版）
// 位移由脚本逐帧推进（本场景未声明 root_motion），y 取自地形剖面，脚部贴地由引擎 IK 解算。

let ENT = "TwinSword_Walk";
let X0 = -5.6;
let X_END = 6.0;
let SPEED = 0.01;        // m/帧（60fps → 0.6 m/s）
let WARM = 30;           // 前 30 帧冻结动画，做 F02 固定帧演示
let cum_ev = 0.0;
let max_ik_err = 0.0;
let phase = "就绪";
let snap_a = 0;
let snap_b = 0;

fn ground(x) {
    if x <= -3.45 { return 0.0; }
    if x <= -2.50 {
        let t = x + 3.45;
        let k = 0.0;
        while t > 0.2 { t -= 0.2; k += 1.0; }
        if t <= 0.15 { return k * 0.1 + (t / 0.15) * 0.1; }
        return (k + 1.0) * 0.1;
    }
    if x <= -0.50 { return 0.5; }
    if x <= 2.50 { return 0.5 + (x + 0.50) * 0.466307; }
    if x <= 3.50 { return 1.89892; }
    if x <= 5.50 { return 1.89892 - (x - 3.50) * 0.57735; }
    return 0.74422;
}

fn ph_name(x) {
    if x < -3.45 { return "S1 起始平台"; }
    if x < -2.50 { return "S2 台阶x5"; }
    if x < -0.50 { return "S3 高台"; }
    if x < 2.50 { return "S4 上坡"; }
    if x < 3.50 { return "S5 山脊"; }
    if x < 5.50 { return "S6 下坡"; }
    return "S7 落点平台";
}

fn on_start() {
    text_add("hud0", "r3e · M2 F01-F06 真窗口实测台（地形穿越）", 14.0, 12.0, 22.0, 240.0, 240.0, 240.0);
    text_add("hud1", "F01 事件轨 / F02 固定帧 / F03 根运动 / F04 脚 IK / F05 事件命令面 / F06 地形行走", 14.0, 44.0, 15.0, 170.0, 200.0, 230.0);
    text_add("hud2", "-", 14.0, 78.0, 16.0, 230.0, 230.0, 210.0);
    text_add("hud3", "-", 14.0, 104.0, 16.0, 230.0, 230.0, 210.0);
    text_add("hud4", "-", 14.0, 130.0, 16.0, 230.0, 230.0, 210.0);
    text_add("hud5", "-", 14.0, 156.0, 16.0, 230.0, 230.0, 210.0);
    text_add("hud6", "-", 14.0, 182.0, 16.0, 230.0, 230.0, 210.0);
    text_add("hud7", "-", 14.0, 208.0, 16.0, 230.0, 230.0, 210.0);
    camera(-8.8, 2.6, 5.0, -5.6, 1.0, 0.0);
    set_anim_speed(ENT, 0.0);
    set_anim_time(ENT, 1.0);
    let a = anim_events();
    let b = anim_events();
    snap_a = a.len();
    snap_b = b.len();
    log("F02 FREEZE t=" + anim_time(ENT).to_string() + " snap1=" + a.len().to_string() + " snap2=" + b.len().to_string());
    log("F01 TRACK 溢出=" + anim_event_overflow().to_string());
}

fn on_update(dt) {
    let f = frame();
    if f > WARM - 0.5 && f < WARM + 0.5 {
        set_anim_speed(ENT, 1.0);
        log("F02 RELEASE 解冻，动画恢复播放 t=" + anim_time(ENT).to_string());
    }
    let adv = f - WARM;
    if adv < 0.0 { adv = 0.0; }
    let x = X0 + adv * SPEED;
    if x > X_END { x = X_END; }
    let g = ground(x);
    set_pos(ENT, x, g, 0.0);
    camera(x - 3.2, g + 1.9, 4.4, x, g + 0.95, 0.0);

    let evs = anim_events(ENT);
    let n = evs.len();
    if n > 0 {
        cum_ev += n;
        for e in evs {
            log("EV f=" + f.to_string() + " clip_frame=" + e.frame.to_string() + " " + e.name + " payload=" + e.payload);
            audio_play(e.payload, "../../Audio/sfx/" + e.payload + ".wav");
        }
    }

    let st = anim_ik_stats(ENT);
    let solved = st["solved"];
    let clamped = st["clamped"];
    let errmm = st["max_error"].to_float() * 1000.0;
    if errmm > max_ik_err { max_ik_err = errmm; }

    phase = ph_name(x);
    let py = get_pos(ENT);

    text_set("hud2", "F06 " + phase + " · x=" + x.to_string() + " 地面y=" + g.to_string() + " 实体y=" + py[1].to_string());
    text_set("hud3", "F01 事件累计=" + cum_ev.to_string() + "/33 · 本帧=" + n.to_string() + " · 溢出=" + anim_event_overflow().to_string());
    text_set("hud4", "F02 固定帧 t=1.000s 首读=" + snap_a.to_string() + " 复读=" + snap_b.to_string());
    text_set("hud5", "F04 IK solved=" + solved.to_string() + " clamped=" + clamped.to_string() + " max_err(mm)=" + errmm.to_string() + " 峰值=" + max_ik_err.to_string());
    text_set("hud6", "F05 audio_play=" + cum_ev.to_string() + " 次 · 活跃音源=" + audio_count().to_string() + " · 错误=" + audio_error_count().to_string());
    text_set("hud7", "F03 本场景 root_motion 关闭（脚本推进位移）；根运动版见 sceneA");

    if f % 20.0 == 0.0 {
        log("TICK f=" + f.to_string() + " x=" + x.to_string() + " g=" + g.to_string()
            + " solved=" + solved.to_string() + " clamped=" + clamped.to_string()
            + " errmm=" + errmm.to_string() + " ev=" + cum_ev.to_string()
            + " audio=" + audio_count().to_string() + " phase=" + phase);
    }
}
