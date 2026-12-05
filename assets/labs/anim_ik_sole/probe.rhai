// M2 §19 F09 视觉验收探针：脚底为唯一锚点。
//
// 分工（与 sole_slope.r3e.json 严格对齐，改一处就要同时改另一处）：
// * 位移：脚本只做「把 hero 摆到当前坡段中点」这一步，且必须经过执行层
//   （set_pos → CharacterHost::nudge）；不做任何「向下射线找地面再抬升」的贴地运算。
// * 贴地：脚踝高度由 assets[].anim.ik 的两条腿链在 update_animations 尾部解算，
//   目标是「地表 + 脚掌厚度 + ground_offset(0)」，几何一律留在 r3e_core::scene::anim_ik。
// * 诊断：HUD 只陈述 anim_ik_stats / anim_ik_sole / get_pos 的事实，不改状态。
//
// 四段坡按 x 划分（与地形高度场同源）：[-9,-5] 5° · [-5,-1] 15° · [-1,3] 30° · [3,7] 40°。
// 段中点 -7 / -3 / 1 / 5 的摆位高度用解析式给（只用于摆放，不参与判据）。
//
// 【判据口径订正】`anim_ik_stats.last_error` **不是**脚底残差，而是「两骨解算后的末端
// 是否到达踝目标点」的可达性残差：目标点算对了它就恒近零（实测 3e-8 ~ 4e-8 m），
// 与脚底有没有埋进地表无关。F09 当初拿它当验收判据属于自证循环，特写图里脚仍在土里
// 就是这么漏过去的。真正的脚底判据在引擎侧：`r3e_runtime::probe::log_foot_sole_probe`
// 逐帧量「蒙皮变形后的脚底最低顶点」相对「该点脚下地表」的差值（阈值 5 mm），
// 运行时按 `FOOT_SOLE_SAMPLE_EVERY` 帧打印「脚底判据」行，脚本不再自己判贴地。
// 注意 get_pos 读的是节点局部坐标（骨骼是实体根的子节点链），拿它当世界高度会得到
// 负数米级偏差，所以脚本只把 hero 的脚底 y 当摆位事实陈述，不参与判据。
//
// 动画实例名是「<实体>/<clip>」；用实体名去查 anim_ik_stats / anim_ik_chains
// 会拿到空表 + 全 0 计数，看上去像「IK 根本没跑」。

let HERO = "TwinSword_Walk";
let INST = "TwinSword_Walk/Unreal Take";

// 坡上屈膝等效：把身子压低，给腿留裕度。TwinSword 自然姿态下「骨盆→脚踝」已经接近
// 腿全长（实测 reach ≈ 0.8276 m），根节点直接压在地表上会让任何非零坡度都超伸并被
// IK 夹紧；真实角色上坡时是屈膝降低骨盆，这里用同一个等效位移代替膝部预屈。
let DUCK = 0.12;

fn seg_x(i) {
    if i == 0 { -7.0 } else if i == 1 { -3.0 } else if i == 2 { 1.0 } else { 5.0 }
}

fn seg_deg(i) {
    if i == 0 { 5 } else if i == 1 { 15 } else if i == 2 { 30 } else { 40 }
}

// 解析式：从 x=-9 起按 5°/15°/30°/40° 各 4 米连续上坡（tan 累积），只用于摆位。
fn seg_est(i) {
    if i == 0 { 0.174977 } else if i == 1 { 0.886} else if i == 2 { 2.5765 } else { 5.4094 }
}

fn on_start() {
    log("f09 probe: 节点 " + count().to_string() + " 个，hero=" + HERO);
    log("f09 probe: anims " + anims().to_string());
    log("f09 probe: chains " + anim_ik_chains(INST).to_string());
}

fn on_update(dt) {
    let f = frame();
    let i = (f / 90) % 4;
    let x = seg_x(i);
    let est = seg_est(i);

    set_pos(HERO, x, est - DUCK, 0.0);

    // 摆位事实（不是判据）：hero 落地后的 y 由执行层 + 地面结算给，只用于陈述。
    // 判据见引擎侧「脚底判据」日志行（`r3e_runtime::probe`），脚本不再自己判贴地：
    // `last_error` 是踝目标可达性残差，恒近零，证明不了脚底有没有埋进地表。
    let hero = get_pos(HERO);
    let gy = hero[1];
    let sole = anim_ik_sole(INST, 0);
    let st = anim_ik_stats(INST);
    let err = st["last_error"];

    // 侧视（+Z 方向）：地形沿 X 变高、沿 Z 不变，所以相机与角色同 x 就能保证
    // 它永远在坡面之上；此前用 +X 位移做机位，在 40° 段会把相机埋进山坡，截出空图。
    camera(x, gy + 1.05, 2.6, x, gy + 0.45, 0.0);

    let s1 = "frame " + f.to_string() + " · 段 " + (i + 1).to_string() + "/4";
    s1 += " " + seg_deg(i).to_string() + "° · x " + x.to_string();
    s1 += " · 地表实测 " + gy.to_string();
    text_set("hud_seg", s1);

    let s2 = "IK frames " + st["frames"].to_string();
    s2 += " · solved " + st["solved"].to_string();
    s2 += " · clamped " + st["clamped"].to_string();
    text_set("hud_frames", s2);

    let s3 = "踝目标残差 " + err.to_string() + " m（非贴地判据）";
    s3 += " · sole " + sole.to_string();
    text_set("hud_err", s3);

    let s4 = "skip: node " + st["skipped_missing_node"].to_string();
    s4 += " · terrain " + st["skipped_no_terrain"].to_string();
    s4 += " · degenerate " + st["skipped_degenerate"].to_string();
    s4 += " · nonuniform " + st["skipped_nonuniform_scale"].to_string();
    s4 += " · nonfinite " + st["rejected_nonfinite"].to_string();
    text_set("hud_skip", s4);

    if f % 30 == 0 {
        log("f09 hero " + hero.to_string());
        log("f09 err " + err.to_string() + " sole " + sole.to_string());
        log("f09 stats " + st.to_string());
    }
}
