// P3/P4/P5 空间音频人耳测试脚本：外部 HRTF 数据集卷积、合成 HRIR 回退、遮挡 / 绕射、
// 距离空气吸收低通、混响区、多路径反射、多声道设备映射。
// 运行：cargo run --bin r3e -- assets/scene.json scripts/spatial_ear_test.rhai
// 操作：W/A/S/D 移动声源（前/左/后/右），Q/E 降低/抬高声源（仰角线索），
//       O 开关遮挡（衰减 + 高频吸收低通），M 开关多路径反射（叠加混响），
//       H 开关双耳（外部 HRTF 卷积 / 合成 HRIR），L 开关距离低通，R 开关混响区，
//       空格 重播，Esc 退出。
// 听感：声源移到左/右时声像与远耳衰减明显；抬高 / 降低时耳廓陷波染色变化；
//       拉远后声音变闷；靠近听者混响变强；遮挡时声音变远变闷但低频仍在；
//       多路径反射增加环境尾音；5.1/7.1 输出设备上环绕声模式还会把后置声道填满。

let sx = 4.0;
let sy = 0.0;
let sz = -3.0;
let hrtf_on = true;
let lowpass_on = true;
let reverb_on = true;
let occlusion_on = false;
let reflection_on = false;

fn on_start() {
    audio_set_enabled(true);
    audio_set_master_volume(0.9);
    audio_set_profile("standard");
    audio_hrtf_load("assets/audio/hrtf/hrtf.txt");
    audio_spatial_set_listener(0.0, 0.0, 0.0, 0.0, 0.0, -1.0);
    audio_spatial_attach("spatial_p3", 0.8, 25.0);
    audio_spatial_set_position("spatial_p3", sx, sy, sz);
    audio_spatial_set_fx("spatial_p3", 0.85, 0.5, 10.0, true);
    audio_play_bus("spatial_p3", "assets/audio/ear_test/test_voice.wav", 0.9, true, "sfx");
    ui_rect("p3_bg", "center", "0px", "0px", "100%", "100%", 0.02, 0.02, 0.03, 0.86);
    ui_set_layer("p3_bg", 1);
    text_add("p3_title", "P3/P4/P5 空间音频人耳测试", 120.0, 60.0, 44.0, 1.0, 0.85, 0.55);
    text_add("p3_pos", "", 120.0, 150.0, 28.0, 0.9, 0.95, 1.0);
    text_add("p3_fx", "", 120.0, 200.0, 26.0, 0.85, 0.9, 1.0);
    text_add("p3_hrtf", "", 120.0, 240.0, 22.0, 0.75, 0.85, 0.95);
    text_add(
        "p3_help",
        "W/A/S/D 移动声源 · Q/E 升降(仰角) · O 遮挡 · M 反射 · H 双耳 · L 距离低通 · R 混响区 · 空格 重播 · Esc 退出",
        120.0,
        300.0,
        22.0,
        0.78,
        0.82,
        0.9
    );
    text_set("p3_pos", "声源 (4.0, 0.0, -3.0)  距离 5.0m");
    text_set("p3_fx", "双耳 开 / 距离低通 开 / 混响区 开 / 遮挡 关 / 反射 关");
    let info = audio_hrtf_info();
    text_set("p3_hrtf", "HRTF 来源：" + info);
    log("[spatial_p3] started");
}

fn on_update(dt) {
    let moved = false;
    if key_pressed("w") { sz -= 2.5 * dt; moved = true; }
    if key_pressed("s") { sz += 2.5 * dt; moved = true; }
    if key_pressed("a") { sx -= 2.5 * dt; moved = true; }
    if key_pressed("d") { sx += 2.5 * dt; moved = true; }
    if key_pressed("q") { sy -= 2.5 * dt; moved = true; }
    if key_pressed("e") { sy += 2.5 * dt; moved = true; }
    if sx > 20.0 { sx = 20.0; }
    if sx < -20.0 { sx = -20.0; }
    if sz > 20.0 { sz = 20.0; }
    if sz < -20.0 { sz = -20.0; }
    if sy > 10.0 { sy = 10.0; }
    if sy < -10.0 { sy = -10.0; }
    if moved {
        audio_spatial_set_position("spatial_p3", sx, sy, sz);
        let d = audio_spatial_distance("spatial_p3");
        let g = audio_spatial_gain("spatial_p3");
        let coords = "(" + sx + ", " + sy + ", " + sz + ")";
        let tail = "  距离 " + d + "m  增益 " + g;
        text_set("p3_pos", "声源 " + coords + tail);
    }
    if key_pressed("o") {
        occlusion_on = !occlusion_on;
        let occ = 0.0;
        if occlusion_on { occ = 1.0; }
        audio_spatial_set_occlusion("spatial_p3", occ);
    }
    if key_pressed("m") {
        reflection_on = !reflection_on;
        let refl = 0.0;
        if reflection_on { refl = 0.85; }
        audio_spatial_set_reflection("spatial_p3", refl);
    }
    if key_pressed("h") {
        hrtf_on = !hrtf_on;
        let lp = 0.0;
        if lowpass_on { lp = 0.85; }
        let rev = 0.0;
        if reverb_on { rev = 0.5; }
        audio_spatial_set_fx("spatial_p3", lp, rev, 10.0, hrtf_on);
    }
    if key_pressed("l") {
        lowpass_on = !lowpass_on;
        let lp = 0.0;
        if lowpass_on { lp = 0.85; }
        let rev = 0.0;
        if reverb_on { rev = 0.5; }
        audio_spatial_set_fx("spatial_p3", lp, rev, 10.0, hrtf_on);
    }
    if key_pressed("r") {
        reverb_on = !reverb_on;
        let lp = 0.0;
        if lowpass_on { lp = 0.85; }
        let rev = 0.0;
        if reverb_on { rev = 0.5; }
        audio_spatial_set_fx("spatial_p3", lp, rev, 10.0, hrtf_on);
    }
    if key_pressed("space") {
        audio_stop("spatial_p3");
        audio_play_bus("spatial_p3", "assets/audio/ear_test/test_voice.wav", 0.9, true, "sfx");
    }
    let h = "关";
    if hrtf_on { h = "开"; }
    let l = "关";
    if lowpass_on { l = "开"; }
    let r = "关";
    if reverb_on { r = "开"; }
    let o = "关";
    if occlusion_on { o = "开"; }
    let m = "关";
    if reflection_on { m = "开"; }
    let fx_a = "双耳 " + h + " / 距离低通 " + l;
    let fx_b = " / 混响区 " + r + " / 遮挡 " + o;
    let fx_c = " / 反射 " + m;
    let fx_ab = fx_a + fx_b;
    text_set("p3_fx", fx_ab + fx_c);
}

fn on_stop() {
    audio_stop_all();
}
