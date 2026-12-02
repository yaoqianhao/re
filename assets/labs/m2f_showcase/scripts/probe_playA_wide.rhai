// M1/M2 修复后 · 播放态全景采样（查「循环回绕瞬移黑闪」）
//
// 与 probe_fixA_wide.rhai 同一机位（全景，覆盖 -5.6..+5.0），但**不冻结动画**：
// speed=1.0，动画片段 1.37 s（≈60 fps 下 82 帧一圈），因此在 f=78/82/86 附近必然跨过回绕点。
// 实体每帧被钉在 (0, 1.0, 0)，于是画面里看到的一切位置变化都只能来自动画侧。
//
// 判据：修复前根位移推动网格 → 回绕时网格瞬移（旧诊断实测 Δcx=-124.73 px）；
//      修复后根平移恒置零、实体是唯一位置权威 → 跨回绕帧 bbox/质心不跳。
let ENT = "TwinSword_Walk";
let ANIM = "TwinSword_Walk/Unreal Take";

fn on_start() {
    camera(-0.3, 4.6, 15.5, -0.3, 1.0, 0.0);
    set_anim_speed(ANIM, 1.0);
    log("PLAYA start speed=1.0 t=" + anim_time(ANIM).to_string());
}

fn on_update(dt) {
    let f = frame();
    set_pos(ENT, 0.0, 1.0, 0.0);
    let p = get_pos(ENT);
    log("PLAYA f=" + f.to_string()
        + " t=" + anim_time(ANIM).to_string()
        + " x=" + p[0].to_string() + " y=" + p[1].to_string());
}
