//! `r3e-read-gui` 入口：启动独立窗口，可选位置参数预填场景/脚本/项目根。
//! 业务与输出全部在 `r3e-reader` 库中，本 crate 只是 eframe 薄壳。
//!
//! 发布构建为 Windows GUI 子系统：双击 exe 不会先闪一个控制台窗口，
//! 项目根由 exe 位置向上探测（放在仓库根或 target/.../release 均可直接打开）。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod filepick;
mod font;
mod ui_common;

use std::path::PathBuf;

const USAGE: &str = "\
r3e-read-gui — 脚本阅读解析器桌面界面（独立窗口）

用法:
  r3e-read-gui [场景.json] [脚本.rhai] [--root DIR]
  r3e-read-gui <模型.air.bin|模型.air.json> [--root DIR]
  r3e-read-gui --air <模型.air.bin|模型.air.json> [--root DIR]

不传参数时进入界面，点「解析」按引擎默认口径读 assets/scene.json + scripts/main.rhai。
也可把 .json / .rhai / .air.bin / .air.json 文件直接拖进窗口。";

fn main() -> eframe::Result<()> {
    let mut root: Option<PathBuf> = None;
    let mut scene: Option<PathBuf> = None;
    let mut script: Option<PathBuf> = None;
    let mut air: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1).peekable();
    let mut positionals: Vec<PathBuf> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--root" => {
                if let Some(value) = args.next() {
                    root = Some(PathBuf::from(value));
                }
            }
            "--air" => {
                if let Some(value) = args.next() {
                    air = Some(PathBuf::from(value));
                }
            }
            other if other.starts_with("--air=") => {
                air = Some(PathBuf::from(&other["--air=".len()..]));
            }
            other if other.starts_with("--root=") => {
                root = Some(PathBuf::from(&other["--root=".len()..]));
            }
            _ => positionals.push(PathBuf::from(arg)),
        }
    }
    if let Some(first) = positionals.first() {
        if air.is_none() && r3e_reader::is_air_path(first) {
            air = Some(first.clone());
        } else {
            scene = Some(first.clone());
            if let Some(second) = positionals.get(1) {
                script = Some(second.clone());
            }
        }
    }

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([860.0, 560.0])
            // Windows 上 winit 默认关闭文件拖放，必须显式开启才能收到 dropped_files。
            .with_drag_and_drop(true),
        ..Default::default()
    };
    let init = app::InitialInputs {
        root,
        scene,
        script,
        air,
    };
    eframe::run_native(
        "r3e 脚本阅读解析器",
        options,
        Box::new(move |context| {
            font::install_chinese_font(&context.egui_ctx);
            Ok(Box::new(app::ReaderApp::new(init.clone())))
        }),
    )
}
