// t3 的固定机位变体：相机锁在出生点（不跟随脚本推进的 x），
// 作用是把「角色网格 + HUD 数据」同框，肉眼同时看到：
//   · 人形网格（黑剪影）留在 x≈-5.6 的平台边缘不动；
//   · HUD 的 F06 x / F04 IK frames / F01 事件累计 持续递增；
// 从而一张图说明「脚本推进的是实体，蒙皮网格绘制位置不跟随实体位移」。
// 其余逻辑与 show_t3.rhai 完全一致。
let ENT = "TwinSword_Walk";
let ANIM = "TwinSword_Walk/Unreal Take";
let X0 = -5.6;
let X_END = 6.0;
let WARM = 30;
let cum_ev = 0.0;
let max_ik = 0.0;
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
    text_add("hud0", "r3e · M2 F01-F06 真窗口实测台（固定机位版）", 14.0, 12.0, 22.0, 240.0, 240.0, 240.0);
    text_add("hud1", "F01 事件轨 / F02 固定帧 / F03 根运动 / F04 脚 IK / F05 事件命令面 / F06 地形行走", 14.0, 44.0, 15.0, 170.0, 200.0, 230.0);
    text_add("hud2", "-", 14.0, 76.0, 16.0, 235.0, 235.0, 210.0);
    text_add("hud3", "-", 14.0, 102.0, 16.0, 235.0, 235.0, 210.0);
    text_add("hud4", "-", 14.0, 128.0, 16.0, 235.0, 235.0, 210.0);
    text_add("hud5", "-", 14.0, 154.0, 16.0, 235.0, 235.0, 210.0);
    text_add("hud6", "-", 14.0, 180.0, 16.0, 235.0, 235.0, 210.0);
    text_add("hud7", "-", 14.0, 206.0, 16.0, 235.0, 235.0, 210.0);
    // 机位固定：始终对准出生点平台，不随实体 x 移动
    camera(-8.8, 2.6, 5.0, -5.6, 1.0, 0.0);
    set_anim_speed(ANIM, 0.0);
    set_anim_time(ANIM, 1.0);
    let a = anim_events();
    let b = anim_events();
    snap_a = a.len();
    snap_b = b.len();
    log("F02 FREEZE t=" + anim_time(ANIM).to_string() + " snap1=" + snap_a.to_string() + " snap2=" + snap_b.to_string());
    log("F01 TRACK 溢出=" + anim_event_overflow().to_string());
}

fn on_update(dt) {
    let f = frame();
    if f > WARM - 0.5 && f < WARM + 0.5 {
        set_anim_speed(ANIM, 1.0);
        log("F02 RELEASE 解冻 t=" + anim_time(ANIM).to_string());
    }
    let adv = f - WARM;
    if adv < 0.0 { adv = 0.0; }
    let x = X0 + adv * 0.01;
    if x > X_END { x = X_END; }
    let g = ground(x);
    set_pos(ENT, x, g, 0.0);   // 实体位移（脚本侧读回会变），机位不动

    let evs = anim_events();
    let n = evs.len();
    if n > 0 {
        cum_ev += n;
        for e in evs {
            let m = "EV f=" + f.to_string() + " clip_frame=";
            m += e.frame.to_string();
            m += " ";
            m += e.name;
            m += " payload=";
            m += e.payload;
            log(m);
            let p = "assets/audio/sfx/";
            audio_play(e.payload, p + e.payload + ".wav");
        }
    }

    let st = anim_ik_stats(ANIM);
    let errmm = st["last_error"].to_float() * 1000.0;
    if errmm > max_ik { max_ik = errmm; }

    let py = get_pos(ENT);
    let s2 = "F06 " + ph_name(x) + " · x=" + x.to_string() + " 地面y=" + g.to_string() + " 实体y=" + py[1].to_string();
    let s3 = "F01 事件累计=" + cum_ev.to_string() + "/33 · 本帧=" + n.to_string() + " · 溢出=" + anim_event_overflow().to_string();
    let s4 = "F02 固定帧 t=1.000s 首读=" + snap_a.to_string() + " 复读=" + snap_b.to_string();
    let s5 = "F04 IK frames=" + st["frames"].to_string() + " solved=" + st["solved"].to_string() + " clamped=" + st["clamped"].to_string() + " last_err=" + errmm.to_string() + "mm 峰值=" + max_ik.to_string();
    let s6 = "F05 audio_play=" + cum_ev.to_string() + " 次 · 活跃=" + audio_count().to_string() + " · 错误=" + audio_error_count().to_string();
    text_set("hud2", s2);
    text_set("hud3", s3);
    text_set("hud4", s4);
    text_set("hud5", s5);
    text_set("hud6", s6);
    text_set("hud7", "F03 本场景 root_motion 关闭（脚本推进位移）；根运动版见 sceneA");

    if f % 30.0 == 0.0 {
        let t = "TICK f=" + f.to_string() + " x=" + x.to_string() + " g=" + g.to_string();
        t += " ev=" + cum_ev.to_string() + " err=" + errmm.to_string();
        t += " ik_frames=" + st["frames"].to_string();
        t += " solved=" + st["solved"].to_string();
        t += " audio_err=" + audio_error_count().to_string();
        t += " " + ph_name(x);
        log(t);
    }
}
