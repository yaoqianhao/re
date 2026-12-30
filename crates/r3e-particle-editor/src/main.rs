//! `particle-editor` 入口：独立的粒子特效编辑器 GUI（eframe + r3e 视口/渲染器）。
//!
//! 用法：
//!   particle-editor [--effect <特效.ron>] [--capture <png>]

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use r3e_tool_kit::eframe;

mod app;
mod editors;
mod model;

use std::path::PathBuf;

use app::ParticleEditorApp;

const USAGE: &str = "\
particle-editor — r3e 粒子特效编辑器（独立 GUI/exe）

用法:
  particle-editor [特效.ron]
  particle-editor --effect <特效.ron>
  particle-editor --effect <特效.ron> --capture <输出.png>

界面：左侧特效树 / 中间引擎实时视口 / 右侧属性、模块、材质、曲线与 RON 源码。
";

fn main() -> eframe::Result<()> {
    let mut effect: Option<PathBuf> = None;
    let mut capture: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    let mut positional: Vec<PathBuf> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--effect" => effect = args.next().map(PathBuf::from),
            "--capture" => capture = args.next().map(PathBuf::from),
            other if other.starts_with("--effect=") => {
                effect = Some(PathBuf::from(&other["--effect=".len()..]));
            }
            other => positional.push(PathBuf::from(other)),
        }
    }
    if effect.is_none() {
        effect = positional.into_iter().next();
    }

    let initial = app::Startup { effect, capture };
    r3e_tool_kit::run_window(
        "r3e 粒子特效编辑器",
        [1440.0, 900.0],
        [960.0, 600.0],
        move |cc| ParticleEditorApp::new(cc, initial.clone()),
    )
}
