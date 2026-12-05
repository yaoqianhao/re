// M2 §19 F09 脚部特写探针：与 probe.rhai 同一场景、同一摆位、同一判据读数，
// 唯一差别是相机贴到脚踝高度 —— 四段坡各出一张，用来肉眼确认「脚底贴面而不是埋进去」。
//
// 分工与 probe.rhai 完全一致：位移只走 set_pos（执行层结算），贴地只由
// assets[].anim.ik 的两条腿链在 update_animations 尾部解算，本脚本不碰任何几何。
// 【判据口径订正】`anim_ik_stats.last_error` 是「踝目标可达性残差」，不是脚底埋深 ——
// 目标点算对它恒近零，无法证伪「脚底入地」。脚底贴地的真判据在引擎侧
// `r3e_runtime::probe::log_foot_sole_probe`（蒙皮脚底最低顶点 vs 脚下地表，5 mm 阈值），
// 本脚本只负责出图与摆位，贴地结论以运行时「脚底判据」日志行为准。

let HERO = "TwinSword_Walk";
let INST = "TwinSword_Walk/Unreal Take";
let DUCK = 0.12;

fn seg_x(i) {
    if i == 0 { -7.0 } else if i == 1 { -3.0 } else if i == 2 { 1.0 } else { 5.0 }
}

fn seg_deg(i) {
    if i == 0 { 5 } else if i == 1 { 15 } else if i == 2 { 30 } else { 40 }
}

fn seg_est(i) {
    if i == 0 { 0.174977 } else if i == 1 { 0.886} else if i == 2 { 2.5765 } else { 5.4094 }
}

fn on_update(dt) {
    let f = frame();
    let i = (f / 90) % 4;
    let x = seg_x(i);
    let est = seg_est(i);

    set_pos(HERO, x, est - DUCK, 0.0);

    let st = anim_ik_stats(INST);
    let err = st["last_error"];
    let sole = anim_ik_sole(INST, 0);

    // 特写：侧视（+Z），机位与角色同 x —— 坡沿 X 升高，同 x 才保证相机不被山坡埋掉；
    // 视线落在脚踝略下方，正好切在「脚底 / 地表」的接缝上。
    camera(x + 0.12, est + 0.30, 1.10, x, est + 0.09, 0.0);

    let s1 = "段 " + (i + 1).to_string() + "/4 · " + seg_deg(i).to_string() + "° 脚部特写";
    text_set("hud_seg", s1);

    let s2 = "踝目标残差 " + err.to_string() + " m（非贴地判据）";
    s2 += " · sole " + sole.to_string();
    text_set("hud_err", s2);

    if f % 30 == 0 {
        log("f09 feet " + s1 + " · err " + err.to_string() + " · sole " + sole.to_string());
    }
}
