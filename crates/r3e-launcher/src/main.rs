mod editor;
mod filepick;
mod gifplayer;
mod jobs;
mod liveview;
mod motion_launch;
mod profile;
mod scenes;
mod task_status;
mod tools;
mod ui;
mod widgets;

use std::path::{Path, PathBuf};
use std::time::Duration;

use eframe::egui;
use profile::{discover_repo_root, resolve_output_dir, LightSettings, RenderProfile};
use ui::LauncherApp;

fn main() -> eframe::Result<()> {
    let root = discover_repo_root().unwrap_or_else(|message| {
        eprintln!("{message}");
        std::process::exit(1);
    });
    // `--batch-smoke Model1,Model2`：不开窗口，用真实抓图管线跑一遍批量截屏。
    // 用途是「没有显示环境也能验证启动器的任务队列」，顺带当命令行批量工具。
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    // `--live-smoke Model`：不开窗口，验证「生成场景 → 拉起预览流 → 收到帧」这条链。
    // 与 `--batch-smoke` 同理：没有显示环境也能证明内嵌预览真的出画。
    if let Some(index) = arguments.iter().position(|arg| arg == "--live-smoke") {
        let model = arguments
            .get(index + 1)
            .map(String::as_str)
            .unwrap_or("Box");
        std::process::exit(run_live_smoke(root, model));
    }
    // `--scene-list [输出目录]`：不开窗口，打印「可选加载的场景」清单。
    // 与 `--live-smoke` 同理：扫描口径（去哪找、怎么去重排序）没有显示环境也能验。
    // `--editor-smoke`：不开窗口验证装配编辑器数据层（加载 + 校验 + 控制器回写一致性）。
    if arguments.iter().any(|arg| arg == "--editor-smoke") {
        std::process::exit(run_editor_smoke(&root));
    }
    if let Some(index) = arguments.iter().position(|arg| arg == "--scene-list") {
        let output_dir = arguments
            .get(index + 1)
            .filter(|arg| !arg.starts_with("--"))
            .cloned()
            .unwrap_or_else(|| {
                profile::default_output_dir(&root)
                    .to_string_lossy()
                    .into_owned()
            });
        std::process::exit(run_scene_list(&root, &output_dir));
    }
    if let Some(index) = arguments.iter().position(|arg| arg == "--batch-smoke") {
        let models = arguments
            .get(index + 1)
            .map(|list| {
                list.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_else(|| vec!["Box", "DamagedHelmet"]);
        std::process::exit(run_batch_smoke(root, models));
    }
    // `--live-scene PATH`：直接用给定场景 JSON 起预览（不跑 r1_capture）。
    // 调材质 / 看局部细节时省掉「先生成场景」这一步。
    let explicit_scene = arguments
        .iter()
        .position(|arg| arg == "--live-scene")
        .and_then(|index| arguments.get(index + 1))
        .map(PathBuf::from);
    // `--live-autostart Model`：开好窗口就自动进入内嵌预览（真机验收用，
    // 免得每次都要手点；wgpu 校验失败会直接落在 stderr / 退出码上）。
    let autostart_scene = match explicit_scene {
        Some(path) => Some(path),
        None => arguments
            .iter()
            .position(|arg| arg == "--live-autostart")
            .map(|index| {
                let model = arguments
                    .get(index + 1)
                    .map(String::as_str)
                    .unwrap_or("Box");
                match ensure_preview_scene(&root, model) {
                    Ok(scene) => scene,
                    Err(error) => {
                        eprintln!("{error}");
                        std::process::exit(2);
                    }
                }
            }),
    };
    // `--live-capture PATH`（搭配 --live-autostart）：渲 30 帧后写 PNG 并退出，
    // 让「同进程 GPU 出图」有一条可自动判定的验收口径。
    let live_capture = arguments
        .iter()
        .position(|arg| arg == "--live-capture")
        .and_then(|index| arguments.get(index + 1))
        .map(PathBuf::from);
    // `--live-size WxH`：覆盖内嵌预览的渲染尺寸（4K/8K 与移动端比例的验收入口）。
    let live_size = arguments
        .iter()
        .position(|arg| arg == "--live-size")
        .and_then(|index| arguments.get(index + 1))
        .and_then(|raw| parse_live_size(raw));
    // `--live-model PATH`：开窗直接用单个 glb/gltf/fbx 起内嵌预览（不需要场景 JSON，
    // 也不要求 `<模型>/<变体>/` 排布）。`.blend` 会提示先在 Blender 导出。与 `--live-capture`
    // 搭配就是单文件通道的验收入口。
    let live_model = arguments
        .iter()
        .position(|arg| arg == "--live-model")
        .and_then(|index| arguments.get(index + 1))
        .map(PathBuf::from);
    // `--live-effect PATH`：开窗直接用单个 RON 粒子特效起预览（左栏「特效」页的验收入口，
    // 与 `--live-capture` 搭配就能把特效画面写成 PNG）。
    let live_effect = arguments
        .iter()
        .position(|arg| arg == "--live-effect")
        .and_then(|index| arguments.get(index + 1))
        .map(PathBuf::from);
    // `--live-sun yaw,pitch,intensity[,warmth]`：覆盖预览打光，用来验「光源旋钮真的
    // 改变画面」。与 `--live-capture` 搭配：同一条命令跑两个角度，出的图应当不同。
    let live_sun = arguments
        .iter()
        .position(|arg| arg == "--live-sun")
        .and_then(|index| arguments.get(index + 1))
        .and_then(|raw| parse_live_sun(raw));
    // `--live-anim-clip NAME[:SEC]`：切到模型自带的某条动画片段并停在 `SEC` 秒。
    // 「复数切换」的验收入口：同一条命令跑两个片段，出的图应当不同（且各自可复现）。
    let live_anim = arguments
        .iter()
        .position(|arg| arg == "--live-anim-clip")
        .and_then(|index| arguments.get(index + 1))
        .and_then(|raw| parse_live_anim(raw));
    let options = eframe::NativeOptions {
        // 与引擎统一走 wgpu 31（vendored egui-wgpu 与 workspace 版本同源）。
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1500.0, 900.0])
            // 小屏平板（1024×768 一类）也要放得下三栏：980 宽是最低可行值。
            .with_min_inner_size([980.0, 620.0]),
        ..Default::default()
    };
    let app_root: PathBuf = root;
    eframe::run_native(
        "r3e 启动器",
        options,
        Box::new(move |context| {
            let mut app = LauncherApp::new(context, app_root.clone());
            if let Some(scene) = autostart_scene.clone() {
                app.autostart_live(scene);
            }
            if let Some(model) = live_model.clone() {
                app.autostart_model(model);
            }
            if let Some(effect) = live_effect.clone() {
                app.autostart_effect(effect);
            }
            if let Some(path) = live_capture.clone() {
                app.set_live_capture(path);
            }
            if let Some(size) = live_size {
                app.set_live_size(size);
            }
            if let Some(sun) = live_sun {
                app.set_live_sun(sun);
            }
            if let Some((clip, time)) = live_anim.clone() {
                app.set_live_anim(clip, time);
            }
            Ok(Box::new(app))
        }),
    )
}

/// 解析 `--live-size WxH`（分隔符接受 `x` / `X` / `*`），与引擎的 `--window-size` 同口径。
fn parse_live_size(raw: &str) -> Option<(u32, u32)> {
    let (width, height) = raw
        .split_once(['x', 'X', '*'])
        .map(|(width, height)| (width.trim(), height.trim()))?;
    let width = width.parse::<u32>().ok()?;
    let height = height.parse::<u32>().ok()?;
    (width > 0 && height > 0).then_some((width, height))
}

/// 解析 `--live-sun yaw,pitch,intensity[,warmth]`。
///
/// 只覆盖四个最影响观感的旋钮（角度决定明暗面、强度决定曝光、色温决定冷暖）；
/// 环境强度 / 环境光仍走面板默认值，免得命令行参数变成第二套参数表。
fn parse_live_sun(raw: &str) -> Option<LightSettings> {
    let mut parts = raw.split(',').map(|part| part.trim().parse::<f32>());
    let yaw = parts.next().and_then(Result::ok)?;
    let pitch = parts.next().and_then(Result::ok)?;
    let intensity = parts.next().and_then(Result::ok)?;
    let mut lights = LightSettings {
        yaw_deg: yaw,
        pitch_deg: pitch,
        sun_intensity: intensity,
        ..LightSettings::default()
    };
    if let Some(warmth) = parts.next().and_then(Result::ok) {
        lights.warmth = warmth;
    }
    Some(lights)
}

/// 解析 `--live-anim-clip NAME[:SEC]`；`SEC` 省略按 0（片段起始处）。
///
/// 只给一个片段名，不指定实例：同一份资产在预览里可能有多条实例（节点动画 + 权重），
/// 「哪个实例有这条片段就切哪个」才是用户期待的口径，见 `PreviewHost::freeze_animation_at`。
fn parse_live_anim(raw: &str) -> Option<(String, f32)> {
    let (clip, time) = match raw.split_once(':') {
        Some((clip, time)) => (clip.trim(), time.trim().parse::<f32>().ok()?),
        None => (raw.trim(), 0.0),
    };
    (!clip.is_empty() && time.is_finite() && time >= 0.0).then(|| (clip.to_owned(), time))
}

/// 打印场景清单（`--scene-list`）。返回非 0 表示清单为空（便于当成验收门槛）。
fn run_scene_list(root: &Path, output_dir: &str) -> i32 {
    let entries = scenes::scan(root, output_dir);
    for entry in &entries {
        println!(
            "[{}] {:<44} {}",
            entry.source.tag(),
            entry.label,
            entry.path.display()
        );
    }
    println!("共 {} 个可加载场景", entries.len());
    i32::from(entries.is_empty())
}

/// 装配编辑器数据层验收（`--editor-smoke`）：加载 combat_verify 场景 / 伴生脚本 /
/// 控制器模块与全部战斗模板，校验并检查控制器回写与源文本逐字一致。
fn run_editor_smoke(root: &Path) -> i32 {
    let scene_path = root.join("scenes/combat_verify.r3e.json");
    let scene = match editor::scene::SceneDoc::load(&scene_path) {
        Ok(doc) => doc,
        Err(error) => {
            eprintln!("[editor-smoke] {error}");
            return 1;
        }
    };
    println!(
        "[editor-smoke] 场景 {}：{} 物体 / {} 资产",
        scene_path.display(),
        scene.objects().len(),
        scene.assets().len()
    );
    let Some(companion) = editor::companion_script(&scene_path) else {
        eprintln!("[editor-smoke] 未找到伴生脚本");
        return 1;
    };
    let Some(module) = editor::controller_module(&companion) else {
        eprintln!("[editor-smoke] 未解析到控制器模块");
        return 1;
    };
    let controller = match editor::controller::ControllerDoc::load(&module) {
        Ok(doc) => doc,
        Err(error) => {
            eprintln!("[editor-smoke] {error}");
            return 1;
        }
    };
    match controller.render() {
        Ok(rendered) if rendered == controller.source => {}
        Ok(_) => {
            eprintln!("[editor-smoke] 控制器回写与源文本不一致");
            return 1;
        }
        Err(error) => {
            eprintln!("[editor-smoke] {error}");
            return 1;
        }
    }
    println!(
        "[editor-smoke] 控制器 {}：origin={:?} cam(yaw={}, pitch={}, dist={}) 键位 {} 条",
        module.display(),
        controller.origin,
        controller.cam.yaw0,
        controller.cam.pitch0,
        controller.cam.dist0,
        controller.bindings.len()
    );
    let companion_cam = std::fs::read_to_string(&companion)
        .ok()
        .and_then(|text| editor::controller::parse_companion_camera(&text));
    println!("[editor-smoke] 伴生相机覆盖：{companion_cam:?}");
    for name in [
        "greatsword_hero.json",
        "sword_qi.json",
        "dummy_default.json",
        "dummy_guard.json",
        "dummy_phase.json",
    ] {
        let path = root.join("assets/combat").join(name);
        let loaded =
            editor::combat::CombatDoc::load(&path).and_then(|doc| doc.validate().map(|_| doc));
        match loaded {
            Ok(doc) => println!(
                "[editor-smoke] 模板 {name}：校验通过（hitbox {} / hurtbox {} / 表现档 {}）",
                doc.hitboxes().len(),
                doc.hurtboxes().len(),
                doc.fx_profile_ids().len()
            ),
            Err(error) => {
                eprintln!("[editor-smoke] 模板 {name} 失败：{error}");
                return 1;
            }
        }
    }
    let fx = editor::scan_assets(root, "assets/combat/fx", &["ron"]);
    println!("[editor-smoke] 特效资产 {} 个", fx.len());
    0
}

/// 生成预览场景（front 视图，保留场景 JSON），返回场景路径。
fn ensure_preview_scene(root: &PathBuf, model: &str) -> Result<PathBuf, String> {
    let out_dir = resolve_output_dir(root, "_ref/launcher_runs/live-smoke");
    let _ = std::fs::create_dir_all(&out_dir);
    let capture = root.join("target/debug/examples/r1_capture.exe");
    let args: Vec<String> = vec![
        "--model".into(),
        model.into(),
        "--variant".into(),
        "glTF-Binary".into(),
        "--out".into(),
        out_dir.to_string_lossy().into_owned(),
        "--views".into(),
        "front".into(),
        "--size".into(),
        "480x270".into(),
        "--no-gif".into(),
        "--keep-frames".into(),
    ];
    let status = std::process::Command::new(&capture)
        .current_dir(root)
        .args(&args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .status();
    if !matches!(status, Ok(status) if status.success()) {
        return Err(format!("生成场景失败（{capture:?}）：{status:?}"));
    }
    Ok(out_dir
        .join("R1")
        .join("_frames")
        .join(format!("_scene_{model}_glTF-Binary_front.json")))
}

/// 内嵌预览自检：生成场景（front 视图，保留场景 JSON）→ 用 `PreviewHost` 装配。
///
/// 同进程 GPU 预览的「装配方」可以脱离显示环境验证：资产导入与节点 spawn
/// 都是 CPU 侧工作。GPU 出帧那一半由窗口内的内嵌视口负责（见 `liveview.rs`），
/// 另有 `--live-autostart` 做真机验收。
fn run_live_smoke(root: PathBuf, model: &str) -> i32 {
    let scene = match ensure_preview_scene(&root, model) {
        Ok(scene) => scene,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    match r3e_runtime::PreviewHost::load(&scene, None) {
        Ok(host) => {
            let spawned = host.spawned_nodes();
            println!("内嵌预览装配自检：{model} spawn {spawned} 个节点");
            i32::from(spawned == 0)
        }
        Err(error) => {
            eprintln!("预览场景装配失败：{error}");
            2
        }
    }
}

/// 无窗口批量自检：逐个模型跑「截屏（front 视图）」，返回进程退出码。
fn run_batch_smoke(root: PathBuf, models: Vec<&str>) -> i32 {
    let profile = RenderProfile {
        width: 320,
        height: 180,
        views: [true, false, false, false, false],
        ..RenderProfile::default()
    };
    let out_dir = resolve_output_dir(&root, "_ref/launcher_runs/batch-smoke");
    let requests: Vec<jobs::JobRequest> = models
        .iter()
        .map(|model| jobs::JobRequest {
            action: jobs::JobAction::Capture,
            root: root.clone(),
            model: (*model).to_owned(),
            variant: "glTF-Binary".to_owned(),
            out_dir: out_dir.clone(),
            width: profile.width,
            height: profile.height,
            views: vec!["front".to_owned()],
            postfx: profile.postfx(),
            sheet_models: Vec::new(),
            rpc_port: 0,
            rpc_token: String::new(),
            scene: None,
        })
        .collect();
    let total = requests.len();
    // 无窗口场景用一个空 Context 收消息：只是 request_repaint 的落点，不参与绘制。
    let context = egui::Context::default();
    let mut manager = jobs::JobManager::new();
    if let Err(error) = manager.start_batch(requests, &context) {
        eprintln!("批量启动失败：{error}");
        return 2;
    }
    let mut failures = drain_until_idle(&mut manager, &context);
    // 顺手验证联系表入口：拿同一批产物拼一张单列表（只有 front 一列）。
    let sheet = jobs::JobRequest {
        action: jobs::JobAction::ContactSheet,
        root: root.clone(),
        model: String::new(),
        variant: String::new(),
        out_dir: out_dir.clone(),
        width: profile.width,
        height: profile.height,
        views: vec!["front".to_owned()],
        postfx: profile.postfx(),
        sheet_models: models.iter().map(|name| (*name).to_owned()).collect(),
        rpc_port: 0,
        rpc_token: String::new(),
        scene: None,
    };
    if let Err(error) = manager.start(sheet, &context) {
        eprintln!("联系表启动失败：{error}");
        failures += 1;
    } else {
        failures += drain_until_idle(&mut manager, &context);
    }
    println!(
        "批量自检结束：{total} 个模型，失败 {failures}，产物目录 {}",
        out_dir.display()
    );
    i32::from(failures > 0)
}

/// 收消息直到队列清空；返回失败任务数。
fn drain_until_idle(manager: &mut jobs::JobManager, context: &egui::Context) -> usize {
    let mut failures = 0;
    loop {
        for message in manager.drain_messages(context) {
            match message {
                jobs::JobMessage::Progress(text) | jobs::JobMessage::Log(text) => {
                    eprintln!("{text}");
                }
                jobs::JobMessage::Finished(report) => match report.result {
                    Ok(summary) => eprintln!("完成：{summary}"),
                    Err(error) => {
                        failures += 1;
                        eprintln!("失败：{error}");
                    }
                },
            }
        }
        if !manager.is_running() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `--live-anim-clip`：省 `:SEC` 按 0，带了就按秒；坏值一律当没写（不炸启动）。
    #[test]
    fn parse_live_anim_accepts_clip_and_optional_time() {
        assert_eq!(parse_live_anim("Survey"), Some(("Survey".to_owned(), 0.0)));
        assert_eq!(
            parse_live_anim(" Walk : 0.5 "),
            Some(("Walk".to_owned(), 0.5))
        );
        assert_eq!(parse_live_anim("Run:abc"), None);
        assert_eq!(parse_live_anim("  "), None);
    }
}
