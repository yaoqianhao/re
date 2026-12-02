// 诊断用：固定相机 + 固定实体位置 + 用 anim_time 精确参数化动画相位。
// 目的：把"第 N 帧"映射成确定的 clip 时间 t = N/30 秒，使不同进程的截图可直接比较，
// 从而排除跨进程"帧号→动画相位"漂移，单独观测蒙皮姿态随时间推进时的像素变化。
// 不做任何位移，避免把"网格不跟随实体"混进来。
let ENT = "TwinSword_Walk";
let ANIM = "TwinSword_Walk/Unreal Take";

fn on_start() {
    camera(-8.8, 2.6, 5.0, -5.6, 1.0, 0.0);
    set_anim_speed(ANIM, 0.0);
    set_anim_time(ANIM, 0.0);
    set_pos(ENT, -5.6, 0.0, 0.0);
    log("CLIPT start anim_time=" + anim_time(ANIM).to_string() + " speed=" + anim_speed(ANIM).to_string());
}

fn on_update(dt) {
    let f = frame();
    let t = f / 30.0;
    set_anim_time(ANIM, t);
    if f % 5.0 == 0.0 {
        let m = "CLIPT f=" + f.to_string();
        m += " t=" + t.to_string();
        m += " read=" + anim_time(ANIM).to_string();
        log(m);
    }
}
