//! `flow-editor` 入口：r3e 场景流程装配器 GUI（eframe + r3e-tool-kit）。
//!
//! 用法：
//!   flow-editor [流程.flow.json] [--root <项目根>]

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use r3e_opening::gui::{FlowApp, Startup};
use r3e_tool_kit::eframe;

const USAGE: &str = "\
flow-editor —— r3e 场景流程装配器（独立 GUI/exe）

用法:
  flow-editor [流程.flow.json] [--root <项目根>]
  flow-editor --flow <流程.flow.json> --root <项目根>

界面：顶部工具栏（打开/保存/生成并校验/启动引擎）｜左侧节点列表｜中间流程图｜右侧属性与校验。
编辑的流程文件默认是 assets/flows/opening.flow.json；保存后由 r3e-opening build（或界面上的
「生成并校验」）投影成 scripts/flow_<name>.rhai 与 assets/flows/<name>.scene.json。
";

fn main() -> eframe::Result<()> {
    let mut flow: Option<PathBuf> = None;
    let mut root: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--flow" => flow = args.next().map(PathBuf::from),
            "--root" => root = args.next().map(PathBuf::from),
            other if other.starts_with("--flow=") => {
                flow = Some(PathBuf::from(&other["--flow=".len()..]));
            }
            other if other.starts_with("--root=") => {
                root = Some(PathBuf::from(&other["--root=".len()..]));
            }
            other if other.starts_with("--") => {
                eprintln!("[flow-editor] 未知选项: {other}\n{USAGE}");
                return Ok(());
            }
            other => flow = Some(PathBuf::from(other)),
        }
    }
    let startup = Startup {
        flow_path: flow,
        root,
    };
    r3e_tool_kit::run_window(
        "r3e 场景流程装配器",
        [1400.0, 880.0],
        [960.0, 600.0],
        move |cc| FlowApp::new(cc, startup.clone()),
    )
}
