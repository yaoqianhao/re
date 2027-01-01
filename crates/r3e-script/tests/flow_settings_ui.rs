//! 生成的流程脚本 `scripts/flow_opening.rhai` 的设置页无窗口交互测试。
//!
//! 用真实 `ScriptHost` 载入生成脚本，逐帧 `tick` 并注入键盘输入，锁：
//! ① 主菜单已无音效开关项（只剩 3 个 goto 按钮）；
//! ② 设置页三分类（显示 / 音效 / 控制）：Tab 切换、↑↓ 选行、←→ 改值；
//! ③ 音效类设置写入会话（主音量 / 音效模式）；
//! ④ 控制类键位行展示当前绑定，回车进入录制、按 F 完成自定义，冲突时与占用动作互换；
//! ⑤ 自定义后的确认键在菜单真正生效（F 触发「开始游戏」→ 发起场景切换）；
//! ⑥ 场景节点暂停菜单：默认隐藏，Esc 唤出并暂停场景世界，再按 Esc 关闭恢复，
//!    确认键触发返回主菜单；流程脚本接管 Esc（引擎快捷键退出被关闭）。

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use r3e_core::{InputState, KeyCode, Scene, SceneCommand};
use r3e_doc::Document;
use r3e_physics::{Physics, PhysicsFacade};
use r3e_script::ScriptHost;

struct Fixture {
    host: ScriptHost,
    input: Rc<RefCell<InputState>>,
    time: f64,
    frame: u64,
}

impl Fixture {
    fn new() -> Self {
        Self::with_scene_name("flow_opening")
    }

    fn with_scene_name(name: &str) -> Self {
        let mut scene = Scene::new();
        // 流程脚本靠场景名 `flow_opening` 判断「当前是流程层」而不是引擎场景；
        // 引擎场景层则用场景 JSON 里的 name（如 `r3e-tech-demo`）匹配 flow 节点的 marker。
        scene.name = name.to_string();
        let doc = Rc::new(RefCell::new(Document::new(scene)));
        let physics = Rc::new(RefCell::new(Physics::new()));
        let input = Rc::new(RefCell::new(InputState::default()));
        let mut host = ScriptHost::new(doc, PhysicsFacade::wrap(physics), input.clone());
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/flow_opening.rhai");
        host.load_file(&path).expect("生成脚本应能载入");
        Fixture {
            host,
            input,
            time: 0.0,
            frame: 0,
        }
    }

    fn tick(&mut self) {
        self.frame += 1;
        self.time += 1.0 / 60.0;
        self.host.tick(1.0 / 60.0, self.time, self.frame, 60.0);
    }

    /// 按一下某个键（本帧按下 → tick → 清边沿 → 松开）。
    fn press(&mut self, key: KeyCode) {
        self.input.borrow_mut().keyboard.set(key, true);
        self.tick();
        self.input.borrow_mut().end_frame();
        self.input.borrow_mut().keyboard.set(key, false);
        self.input.borrow_mut().end_frame();
    }

    fn eval_string(&mut self, src: &str) -> String {
        self.host
            .eval(src)
            .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"))
            .into_string()
            .unwrap_or_else(|_| panic!("{src} 应返回字符串"))
    }

    fn eval_i64(&mut self, src: &str) -> i64 {
        self.host
            .eval(src)
            .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"))
            .as_int()
            .unwrap_or_else(|_| panic!("{src} 应返回整数"))
    }

    fn eval_bool(&mut self, src: &str) -> bool {
        self.host
            .eval(src)
            .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"))
            .as_bool()
            .unwrap_or_else(|_| panic!("{src} 应返回布尔"))
    }

    /// 一路按空格跳过播放型节点，直到进入目标节点（最多 900 帧）。
    fn advance_to(&mut self, node: &str) {
        for i in 0..900 {
            if self.eval_string("node_id") == node {
                return;
            }
            if i % 12 == 0 {
                self.input.borrow_mut().keyboard.set(KeyCode::Space, true);
            } else {
                self.input.borrow_mut().keyboard.set(KeyCode::Space, false);
            }
            self.tick();
            self.input.borrow_mut().end_frame();
        }
        panic!(
            "未能到达节点 {node}，当前 node_id={}",
            self.eval_string("node_id")
        );
    }
}

#[test]
fn opening_menu_has_no_sound_toggle_item() {
    // 流程定义里主菜单只剩 3 个 goto 按钮（音效开关已移入设置页）；模板仍保留 toggle_sound 兼容旧流程
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/flow_opening.rhai");
    let src = std::fs::read_to_string(path).expect("读取生成脚本");
    assert!(!src.contains("\"action\": \"toggle_sound\""));
    assert!(src.contains("it.action == \"toggle_sound\""));
    assert!(src.contains("\"key\": \"sound\""));
    assert!(src.contains("\"key\": \"audio_profile\""));
    assert!(src.contains("\"key\": \"bind.confirm\""));
    let mut f = Fixture::new();
    assert_eq!(f.eval_string("node_id"), "logo");
}

#[test]
fn settings_categories_audio_and_key_binding_work_end_to_end() {
    let mut f = Fixture::new();
    f.advance_to("menu");
    // 主菜单：↓ 选中「设置」，回车进入
    f.press(KeyCode::ArrowDown);
    f.press(KeyCode::Enter);
    assert_eq!(f.eval_string("node_id"), "settings");
    // 进入设置页后下一帧才初始化选项表
    f.tick();
    assert_eq!(f.eval_string("opt_node"), "settings");
    assert_eq!(f.eval_i64("opt_cat"), 0, "进入设置页默认停在「显示」分类");
    assert_eq!(
        f.eval_i64("opt_vals.len()"),
        25,
        "设置页 25 项（6 显示 + 12 音效 + 7 控制）"
    );

    // Tab → 音效分类；↓ 到主音量，→ 100 → 80
    f.press(KeyCode::Tab);
    assert_eq!(f.eval_i64("opt_cat"), 1);
    assert_eq!(f.eval_i64("opt_sel"), 0, "切分类后选中行回到第一行");
    f.press(KeyCode::ArrowDown);
    assert_eq!(f.eval_i64("opt_sel"), 1);
    f.press(KeyCode::ArrowRight);
    assert_eq!(f.eval_string(r#"settings_get("volume", "")"#), "80");
    assert_eq!(
        f.eval_i64("opt_vals[7]"),
        1,
        "主音量是第 8 个选项（下标 7）"
    );
    // ↓ 到音效模式，→ standard → stereo → surround
    f.press(KeyCode::ArrowDown);
    assert_eq!(f.eval_i64("opt_sel"), 2);
    f.press(KeyCode::ArrowRight);
    assert_eq!(
        f.eval_string(r#"settings_get("audio_profile", "")"#),
        "stereo"
    );
    f.press(KeyCode::ArrowRight);
    assert_eq!(
        f.eval_string(r#"settings_get("audio_profile", "")"#),
        "surround"
    );
    // ↓ 到音乐 / 音效 / 界面音量与试听行：各切一档并确认设置表写入
    f.press(KeyCode::ArrowDown);
    assert_eq!(f.eval_i64("opt_sel"), 3);
    f.press(KeyCode::ArrowRight);
    assert_eq!(f.eval_string(r#"settings_get("bgm_volume", "")"#), "80");
    f.press(KeyCode::ArrowDown);
    f.press(KeyCode::ArrowRight);
    assert_eq!(f.eval_string(r#"settings_get("sfx_volume", "")"#), "80");
    f.press(KeyCode::ArrowDown);
    f.press(KeyCode::ArrowRight);
    assert_eq!(f.eval_string(r#"settings_get("ui_volume", "")"#), "80");
    f.press(KeyCode::ArrowDown);
    assert_eq!(f.eval_i64("opt_sel"), 6);
    f.press(KeyCode::ArrowRight);
    assert_eq!(
        f.eval_string(r#"settings_get("audio_test", "")"#),
        "play",
        "试听行是动作行：按 → 仍为 play 并触发播放"
    );
    // P6：空间音频开关与 HRTF 数据集选择（音效分类第 8 / 9 行）
    f.press(KeyCode::ArrowDown);
    assert_eq!(f.eval_i64("opt_sel"), 7);
    f.press(KeyCode::ArrowRight);
    assert_eq!(f.eval_string(r#"settings_get("spatial", "")"#), "off");
    f.press(KeyCode::ArrowDown);
    assert_eq!(f.eval_i64("opt_sel"), 8);
    f.press(KeyCode::ArrowRight);
    assert_eq!(f.eval_string(r#"settings_get("hrtf", "")"#), "demo");
    // P7：反射强度与声学探针开关（音效分类第 10 / 11 行）
    f.press(KeyCode::ArrowDown);
    assert_eq!(f.eval_i64("opt_sel"), 9);
    f.press(KeyCode::ArrowRight);
    assert_eq!(f.eval_string(r#"settings_get("reflection", "")"#), "80");
    f.press(KeyCode::ArrowDown);
    assert_eq!(f.eval_i64("opt_sel"), 10);
    f.press(KeyCode::ArrowRight);
    assert_eq!(f.eval_string(r#"settings_get("probe", "")"#), "off");
    // P9：声学能量可视化开关（音效分类第 12 行）
    f.press(KeyCode::ArrowDown);
    assert_eq!(f.eval_i64("opt_sel"), 11);
    f.press(KeyCode::ArrowRight);
    assert_eq!(f.eval_string(r#"settings_get("energy_viz", "")"#), "on");
    // Tab → 控制分类；↓ 到确认键（第 2 行），回车进入录制，按 F 绑定
    f.press(KeyCode::Tab);
    assert_eq!(f.eval_i64("opt_cat"), 2);
    assert_eq!(f.eval_i64("opt_sel"), 0);
    f.press(KeyCode::ArrowDown);
    assert_eq!(f.eval_i64("opt_sel"), 1);
    f.press(KeyCode::Enter);
    assert_eq!(f.eval_string("bind_capture"), "confirm");
    f.press(KeyCode::F);
    assert_eq!(f.eval_string("bind_capture"), "");
    assert_eq!(f.eval_string(r#"bind_get("confirm")"#), "f");
    assert_eq!(f.eval_string(r#"settings_get("bind.confirm", "")"#), "f");

    // 冲突互换：把「上移键」也绑到 F → confirm 换回 up 的旧键 up，up 变成 f
    f.press(KeyCode::ArrowDown);
    f.press(KeyCode::ArrowDown);
    assert_eq!(f.eval_i64("opt_sel"), 3, "第 4 行是上移键");
    // 确认键已改成 F：回车不再触发确认，按 F 进入录制，再按 F 完成绑定
    f.press(KeyCode::Enter);
    assert_eq!(f.eval_string("bind_capture"), "", "旧确认键已解绑");
    f.press(KeyCode::F);
    assert_eq!(f.eval_string("bind_capture"), "up");
    f.press(KeyCode::F);
    assert_eq!(f.eval_string(r#"bind_get("up")"#), "f");
    assert_eq!(f.eval_string(r#"bind_get("confirm")"#), "up");
    // 互换后：上移键 = F（按 F 往上走两行），确认键 = ↑（按 ↑ 进入录制）
    f.press(KeyCode::F);
    f.press(KeyCode::F);
    assert_eq!(f.eval_i64("opt_sel"), 1);
    f.press(KeyCode::ArrowUp);
    assert_eq!(f.eval_string("bind_capture"), "confirm");
    // 再把确认键绑回 F：互换复原
    f.press(KeyCode::F);
    assert_eq!(f.eval_string(r#"bind_get("confirm")"#), "f");
    assert_eq!(f.eval_string(r#"bind_get("up")"#), "up");

    // 退格（默认 back）返回主菜单；按新确认键 F 应触发「开始游戏」并请求切场景
    f.press(KeyCode::Backspace);
    assert_eq!(f.eval_string("node_id"), "menu");
    // 旧确认键 enter 已解绑，不再触发
    f.press(KeyCode::Enter);
    assert!(
        f.host.take_scene_command().is_none(),
        "回车已解绑，不应发起场景切换"
    );
    f.press(KeyCode::F);
    assert!(
        f.host.take_scene_command().is_some(),
        "自定义确认键 F 应触发「开始游戏」并切到游戏场景"
    );
}

#[test]
fn scene_pause_menu_hidden_by_default_and_pauses_world() {
    // 引擎场景层：场景名命中 game 节点的 marker，on_start 走 scene 分支
    let mut f = Fixture::with_scene_name("r3e-tech-demo");
    assert_eq!(f.eval_string("scene_id"), "game");
    assert!(!f.eval_bool("pause_open"), "暂停菜单默认不显示");
    // 流程脚本接管 Esc：不再由引擎快捷键直接退出
    assert!(!f.host.escape_exit_enabled());
    assert!(f.host.take_scene_command().is_none(), "进入场景不排队命令");

    // 默认不显示菜单：按普通键既不打开菜单也不暂停世界
    f.press(KeyCode::F);
    assert!(!f.eval_bool("pause_open"));
    assert!(f.host.take_scene_command().is_none());

    // Esc 唤出：请求暂停场景世界（set_world_paused(true)），菜单打开
    f.press(KeyCode::Escape);
    assert!(f.eval_bool("pause_open"));
    assert_eq!(
        f.host.take_scene_command(),
        Some(SceneCommand::world_set_paused(true)),
        "唤出暂停菜单应暂停场景世界"
    );

    // 再按 Esc 关闭：请求恢复场景世界（set_world_paused(false)）
    f.press(KeyCode::Escape);
    assert!(!f.eval_bool("pause_open"));
    assert_eq!(
        f.host.take_scene_command(),
        Some(SceneCommand::world_set_paused(false)),
        "关闭暂停菜单应恢复场景世界"
    );

    // 再次唤出后按确认键：触发返回主菜单（切回流程层场景），菜单关闭
    f.press(KeyCode::Escape);
    assert!(f.eval_bool("pause_open"));
    assert_eq!(
        f.host.take_scene_command(),
        Some(SceneCommand::world_set_paused(true))
    );
    f.press(KeyCode::Enter);
    assert!(!f.eval_bool("pause_open"));
    let back = f.host.take_scene_command().expect("确认返回应发起场景命令");
    assert!(
        matches!(
            back,
            SceneCommand::Switch { .. } | SceneCommand::Back | SceneCommand::LoadArchive { .. }
        ),
        "应请求切回主菜单流程层，实际 {back:?}"
    );
}

#[test]
fn settings_survive_scene_rebuild_restore() {
    let mut f = Fixture::new();
    f.advance_to("menu");
    f.press(KeyCode::ArrowDown);
    f.press(KeyCode::Enter);
    // 音效：音量 80、音效模式 surround；控制：确认键 F
    f.press(KeyCode::Tab);
    f.press(KeyCode::ArrowDown);
    f.press(KeyCode::ArrowRight);
    f.press(KeyCode::ArrowDown);
    f.press(KeyCode::ArrowRight);
    f.press(KeyCode::ArrowRight);
    f.press(KeyCode::Tab);
    f.press(KeyCode::ArrowDown);
    f.press(KeyCode::Enter);
    f.press(KeyCode::F);
    // 模拟进入游戏场景后脚本重建：绑定表与设置表挂在宿主上，不丢
    let bind = f.eval_string(r#"bind_get("confirm")"#);
    let prof = f.eval_string(r#"settings_get("audio_profile", "")"#);
    let vol = f.eval_string(r#"settings_get("volume", "")"#);
    assert_eq!(bind, "f");
    assert_eq!(prof, "surround");
    assert_eq!(vol, "80");
    // 模拟脚本重建（重新载入 → 顶层重新执行 → on_start 再跑 restore_settings）：绑定与设置都保留
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/flow_opening.rhai");
    f.host.load_file(&path).expect("重新载入脚本应成功");
    assert_eq!(f.eval_string(r#"bind_get("confirm")"#), "f");
    assert_eq!(
        f.eval_string(r#"settings_get("audio_profile", "")"#),
        "surround"
    );
    assert_eq!(f.eval_string(r#"settings_get("volume", "")"#), "80");
    assert_eq!(f.eval_string("node_id"), "logo");
}

/// 人耳测试脚本 `scripts/audio_ear_test.rhai`：可载入、on_start/on_update 可运行，
/// A-E 切模式、Q 切测试音、空格播放/停止、R 重播均不报错并更新脚本状态。
fn ear_tick(host: &mut ScriptHost, frame: u64) {
    host.tick(1.0 / 60.0, frame as f64 / 60.0, frame, 60.0);
}

fn ear_press(host: &mut ScriptHost, input: &Rc<RefCell<InputState>>, key: KeyCode, frame: u64) {
    input.borrow_mut().keyboard.set(key, true);
    ear_tick(host, frame);
    input.borrow_mut().end_frame();
    input.borrow_mut().keyboard.set(key, false);
    input.borrow_mut().end_frame();
}

#[test]
fn ear_test_script_runs_and_switches_mode_and_clip() {
    let scene = Rc::new(RefCell::new(Document::new(Scene::new())));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    let mut host = ScriptHost::new(scene, PhysicsFacade::wrap(physics), input.clone());
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/audio_ear_test.rhai");
    host.load_file(&path).expect("人耳测试脚本应能载入");
    ear_tick(&mut host, 1);
    let mode = |host: &mut ScriptHost| host.eval("mode_idx").unwrap().as_int().unwrap();
    ear_press(&mut host, &input, KeyCode::B, 2);
    assert_eq!(mode(&mut host), 1);
    ear_press(&mut host, &input, KeyCode::C, 3);
    assert_eq!(mode(&mut host), 2);
    ear_press(&mut host, &input, KeyCode::D, 4);
    assert_eq!(mode(&mut host), 3);
    ear_press(&mut host, &input, KeyCode::E, 5);
    assert_eq!(mode(&mut host), 4);
    ear_press(&mut host, &input, KeyCode::A, 6);
    assert_eq!(mode(&mut host), 0);
    ear_press(&mut host, &input, KeyCode::Q, 7);
    assert_eq!(host.eval("clip_idx").unwrap().as_int().unwrap(), 1);
    ear_press(&mut host, &input, KeyCode::Space, 8);
    ear_press(&mut host, &input, KeyCode::R, 9);
}

/// P3 空间音频人耳测试脚本：可载入运行，W/A/S/D 移动声源、H/L/R 开关效果不报错。
#[test]
fn spatial_ear_test_script_runs_and_moves_source() {
    let scene = Rc::new(RefCell::new(Document::new(Scene::new())));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    let mut host = ScriptHost::new(scene, PhysicsFacade::wrap(physics), input.clone());
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/spatial_ear_test.rhai");
    host.load_file(&path).expect("P3 空间测试脚本应能载入");
    ear_tick(&mut host, 1);
    let x0 = host.eval("sx").unwrap().as_float().unwrap();
    let z0 = host.eval("sz").unwrap().as_float().unwrap();
    ear_press(&mut host, &input, KeyCode::D, 2);
    ear_press(&mut host, &input, KeyCode::W, 3);
    let x1 = host.eval("sx").unwrap().as_float().unwrap();
    let z1 = host.eval("sz").unwrap().as_float().unwrap();
    assert!(x1 > x0, "D 应向右移动声源：{x0} → {x1}");
    assert!(z1 < z0, "W 应向前（-Z）移动声源：{z0} → {z1}");
    ear_press(&mut host, &input, KeyCode::H, 4);
    assert!(!host.eval("hrtf_on").unwrap().as_bool().unwrap());
    ear_press(&mut host, &input, KeyCode::L, 5);
    assert!(!host.eval("lowpass_on").unwrap().as_bool().unwrap());
    ear_press(&mut host, &input, KeyCode::R, 6);
    assert!(!host.eval("reverb_on").unwrap().as_bool().unwrap());
    // P4：E/Q 调整仰角，O 切换遮挡
    ear_press(&mut host, &input, KeyCode::E, 7);
    assert!(host.eval("sy").unwrap().as_float().unwrap() > 0.0);
    ear_press(&mut host, &input, KeyCode::Q, 8);
    let y_after = host.eval("sy").unwrap().as_float().unwrap();
    ear_press(&mut host, &input, KeyCode::O, 9);
    assert!(host.eval("occlusion_on").unwrap().as_bool().unwrap());
    ear_press(&mut host, &input, KeyCode::O, 10);
    assert!(!host.eval("occlusion_on").unwrap().as_bool().unwrap());
    // P5：M 切换多路径反射
    ear_press(&mut host, &input, KeyCode::M, 11);
    assert!(host.eval("reflection_on").unwrap().as_bool().unwrap());
    ear_press(&mut host, &input, KeyCode::M, 12);
    assert!(!host.eval("reflection_on").unwrap().as_bool().unwrap());
    assert!(y_after.is_finite());
    ear_press(&mut host, &input, KeyCode::Space, 13);
}

/// 引擎启动时加载的持久化音频配置（`Audio::open_default` 读 `_ref/audio_settings.json`）
/// 不应被流程 `on_start` 重置；首次 `on_start` 会把引擎当前音效状态同步进会话设置。
#[test]
fn flow_start_syncs_persisted_audio_config_from_engine() {
    use r3e_audio::{Audio, AudioFacade};
    let mut raw_scene = Scene::new();
    raw_scene.name = "flow_opening".to_string();
    let scene = Rc::new(RefCell::new(Document::new(raw_scene)));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    let audio = Rc::new(RefCell::new(Audio::silent("单测不碰音频设备")));
    {
        let mut a = audio.borrow_mut();
        a.set_master_volume(0.4);
        assert!(a.set_profile_name("bass"));
        assert!(a.set_bus_volume("sfx", 0.2));
        a.set_spatial_enabled(false);
    }
    let mut host = ScriptHost::new_with_audio(
        scene,
        PhysicsFacade::wrap(physics),
        input,
        AudioFacade::wrap(audio.clone()),
    );
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/flow_opening.rhai");
    host.load_file(&path).expect("流程脚本应能载入");
    host.tick(1.0 / 60.0, 1.0 / 60.0, 1, 60.0);
    let get = |host: &mut ScriptHost, key: &str| {
        host.eval(&format!(r#"settings_get("{key}", "")"#))
            .unwrap()
            .into_string()
            .unwrap()
    };
    assert_eq!(get(&mut host, "volume"), "40");
    assert_eq!(get(&mut host, "audio_profile"), "bass");
    assert_eq!(get(&mut host, "sfx_volume"), "20");
    assert_eq!(get(&mut host, "bgm_volume"), "100");
    assert_eq!(get(&mut host, "spatial"), "off");
    assert_eq!(get(&mut host, "hrtf"), "builtin");
    assert_eq!(get(&mut host, "reflection"), "100");
    assert_eq!(get(&mut host, "probe"), "on");
    let a = audio.borrow();
    assert!(
        (a.master_volume() - 0.4).abs() < 1e-6,
        "on_start 不得重置总音量"
    );
    assert_eq!(a.profile().name(), "bass");
    assert!((a.bus_volume("sfx").unwrap_or(-1.0) - 0.2).abs() < 1e-6);
}
