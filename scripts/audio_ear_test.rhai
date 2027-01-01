// 音效模式人耳测试脚本（配合 assets/audio/ear_test/*.wav 使用）。
// 运行：cargo run --bin r3e -- assets/scene.json scripts/audio_ear_test.rhai
// 操作：A-E 切换音效模式（标准/双声道/环绕声/高保真/重低音），Q 切换测试音，
//       空格 播放/停止，R 从头重播，Esc 退出。
// 观察点：
//   test_bass.wav  重低音模式低频明显更厚，其余模式接近原声；
//   test_high.wav  高保真模式高频更亮；
//   test_stereo.wav 双声道模式左右分离更开，环绕声模式能听到对侧延迟串音；
//   test_mono.wav  非标准模式单声道应展开为双声道（双声道/环绕声有左右差异）。

let modes = ["standard", "stereo", "surround", "hifi", "bass"];
let clips = [
    ["test_mix.wav", "综合（低频→中高频→左右分离→扫频）"],
    ["test_bass.wav", "低频 45 / 60 / 120 Hz"],
    ["test_high.wav", "高频 4k / 8k / 12k Hz"],
    ["test_stereo.wav", "左 440 / 右 660 / 双声道 / 中置"],
    ["test_mono.wav", "单声道 220 + 1000 Hz"],
];
let mode_idx = 0;
let clip_idx = 0;
let playing = false;

fn on_start() {
    audio_set_enabled(true);
    audio_set_master_volume(0.9);
    audio_set_profile(modes[mode_idx]);
    ui_rect("ear_bg", "center", "0px", "0px", "100%", "100%", 0.02, 0.02, 0.03, 0.86);
    ui_set_layer("ear_bg", 1);
    text_add("ear_title", "音效模式人耳测试", 120.0, 60.0, 44.0, 1.0, 0.85, 0.55);
    text_add("ear_mode", "", 120.0, 150.0, 30.0, 0.9, 0.95, 1.0);
    text_add("ear_clip", "", 120.0, 200.0, 26.0, 0.85, 0.9, 1.0);
    text_add("ear_state", "", 120.0, 245.0, 26.0, 0.75, 0.9, 0.75);
    text_add(
        "ear_help",
        "A 标准 · B 双声道 · C 环绕声 · D 高保真 · E 重低音 | Q 切换测试音 · 空格 播放/停止 · R 重播 · Esc 退出",
        120.0,
        320.0,
        22.0,
        0.78,
        0.82,
        0.9
    );
    let m = modes[mode_idx];
    let clip = clips[clip_idx];
    text_set("ear_mode", "音效模式：" + m + "（A-E 切换）");
    text_set("ear_clip", "测试音：" + clip[0] + " · " + clip[1]);
    audio_play_bus("ear_test", "assets/audio/ear_test/" + clip[0], 0.85, true, "sfx");
    playing = audio_is_playing("ear_test");
    if playing {
        text_set("ear_state", "状态：播放中");
    } else {
        text_set("ear_state", "状态：已停止（空格播放）");
    }
    log("[ear_test] started profile=" + audio_profile() + " clip=" + clip[0]);
}

fn on_update(dt) {
    let mode_changed = false;
    if key_pressed("a") { mode_idx = 0; mode_changed = true; }
    if key_pressed("b") { mode_idx = 1; mode_changed = true; }
    if key_pressed("c") { mode_idx = 2; mode_changed = true; }
    if key_pressed("d") { mode_idx = 3; mode_changed = true; }
    if key_pressed("e") { mode_idx = 4; mode_changed = true; }
    if mode_changed {
        let m = modes[mode_idx];
        audio_set_profile(m);
        text_set("ear_mode", "音效模式：" + m + "（A-E 切换）");
        log("[ear_test] profile=" + audio_profile());
    }
    if key_pressed("q") {
        clip_idx = (clip_idx + 1) % clips.len();
        let clip = clips[clip_idx];
        text_set("ear_clip", "测试音：" + clip[0] + " · " + clip[1]);
        audio_play_bus("ear_test", "assets/audio/ear_test/" + clip[0], 0.85, true, "sfx");
        playing = audio_is_playing("ear_test");
        if playing {
            text_set("ear_state", "状态：播放中");
        } else {
            text_set("ear_state", "状态：已停止");
        }
        log("[ear_test] clip=" + clip[0]);
    }
    if key_pressed("space") {
        if playing {
            audio_stop("ear_test");
            playing = false;
            text_set("ear_state", "状态：已停止");
        }
        if !playing {
            let clip = clips[clip_idx];
            audio_play_bus("ear_test", "assets/audio/ear_test/" + clip[0], 0.85, true, "sfx");
            playing = audio_is_playing("ear_test");
            if playing {
                text_set("ear_state", "状态：播放中");
            }
        }
    }
    if key_pressed("r") {
        let clip = clips[clip_idx];
        audio_play_bus("ear_test", "assets/audio/ear_test/" + clip[0], 0.85, true, "sfx");
        playing = audio_is_playing("ear_test");
        if playing {
            text_set("ear_state", "状态：播放中");
        }
    }
}

fn on_stop() {
    audio_stop_all();
}
