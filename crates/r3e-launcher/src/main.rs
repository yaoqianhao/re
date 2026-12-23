mod gifplayer;
mod jobs;
mod profile;
mod tools;
mod ui;
mod widgets;

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui;
use profile::{discover_repo_root, resolve_output_dir, RenderProfile};
use ui::LauncherApp;

fn main() -> eframe::Result<()> {
    let root = discover_repo_root().unwrap_or_else(|message| {
        eprintln!("{message}");
        std::process::exit(1);
    });
    // `--batch-smoke Model1,Model2`：不开窗口，用真实抓图管线跑一遍批量截屏。
    // 用途是「没有显示环境也能验证启动器的任务队列」，顺带当命令行批量工具。
    let arguments: Vec<String> = std::env::args().skip(1).collect();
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
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1500.0, 900.0])
            .with_min_inner_size([1100.0, 700.0]),
        ..Default::default()
    };
    let app_root: PathBuf = root;
    eframe::run_native(
        "r3e 启动器",
        options,
        Box::new(move |context| Ok(Box::new(LauncherApp::new(context, app_root.clone())))),
    )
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
