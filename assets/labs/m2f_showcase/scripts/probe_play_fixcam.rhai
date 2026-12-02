// M1 修复后 · 播放态固定机位采样（查「黑色闪烁」是否消失）
//
// 与修复前诊断同口径：机位仍锁在出生点 camera(-8.8, 2.6, 5.0, -5.6, 1.0, 0.0)，
// 但这次**不冻结动画**（speed=1.0），也不推进实体 x —— 让角色原地走。
// 这样若仍有穿模黑块，会在不同动画相位反复出现/消失，暗像素面积会大幅跳变。
// 判据：多相位暗像素面积稳定在角色本体尺度（无突增黑块）、且旧黑块区域恒为 0。
let ENT = "TwinSword_Walk";
let ANIM = "TwinSword_Walk/Unreal Take";

fn on_start() {
    camera(-8.8, 2.6, 5.0, -5.6, 1.0, 0.0);
    set_anim_speed(ANIM, 1.0);
    log("PLAY start speed=" + anim_speed(ANIM).to_string() + " t=" + anim_time(ANIM).to_string());
}

fn on_update(dt) {
    let f = frame();
    if (f - (f / 20.0).floor() * 20.0) < 0.5 {
        let p = get_pos(ENT);
        log("PLAY f=" + f.to_string() + " t=" + anim_time(ANIM).to_string()
            + " x=" + p[0].to_string() + " y=" + p[1].to_string());
    }
}
