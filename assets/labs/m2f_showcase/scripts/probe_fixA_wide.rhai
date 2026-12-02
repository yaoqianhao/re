// M1 修复后 · 组 A 全景复跑（与 probe_freeze.rhai 同口径，只把相机后拉）
//
// 同口径部分：动画冻结（speed=0, time=1.0）+ 相机固定不动 + 实体 x 四段阶跃
//            (-5.6 -> -2.0 -> +2.0 -> +5.0)。
// 唯一差别：probe_freeze 的机位只盯 -5.6，修复后角色一过 x=+2 就贴边、到 +5 完全出画，
//          无法量出「10.6 m 位移对应多少像素」。这里把机位后拉到能覆盖 -5.6..+5.0 全程，
//          于是四段都能在同一画面里数 bbox 位移。
//
// 判据：修复前四段黑块 bbox 恒定（511,230,624,376）→ 修复后应随实体整体右移 300+ px。
let ENT = "TwinSword_Walk";
let ANIM = "TwinSword_Walk/Unreal Take";

fn on_start() {
    camera(-0.3, 4.6, 15.5, -0.3, 1.0, 0.0);
    set_anim_speed(ANIM, 0.0);
    set_anim_time(ANIM, 1.0);
    log("FIXA freeze anim_time=" + anim_time(ANIM).to_string() + " speed=0");
    let p = get_pos(ENT);
    log("FIXA spawn read=" + p[0].to_string() + "," + p[1].to_string() + "," + p[2].to_string());
}

fn on_update(dt) {
    let f = frame();
    let x = -5.6;
    let g = 0.0;
    let seg = "S1";
    if f >= 40.0 {
        x = -2.0;
        g = 0.5;
        seg = "S3";
    }
    if f >= 80.0 {
        x = 2.0;
        g = 1.665770;
        seg = "S4";
    }
    if f >= 120.0 {
        x = 5.0;
        g = 1.032895;
        seg = "S6";
    }
    set_pos(ENT, x, g, 0.0);
    let p = get_pos(ENT);
    let m = "FIXA f=" + f.to_string();
    m += " seg=" + seg;
    m += " set_x=" + x.to_string();
    m += " ground_y=" + g.to_string();
    m += " read_x=" + p[0].to_string();
    m += " read_y=" + p[1].to_string();
    log(m);
}
