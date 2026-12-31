//! `asset3d-gui` 入口：asset3d 面板迁移到 r3e 系统后的独立 GUI/exe。
//!
//! 用法：
//!   asset3d-gui [模型.glb]
//!   asset3d-gui --model <模型> [--capture <输出.png>]
//!   asset3d-gui --smoke <模型> [--out <报告.json>]    # 无窗口：导入 + 审计 + 报告

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use r3e_tool_kit::eframe;

mod app;
mod assemble_ui;
mod hair_ui;

use std::path::PathBuf;

use app::AssetToolApp;
use r3e_asset_tool::report;

const USAGE: &str = "\
asset3d-gui — r3e 资产检查器（独立 GUI/exe，视口走 r3e 渲染器）

用法:
  asset3d-gui [模型.glb|gltf|fbx|obj|air]
  asset3d-gui --model <模型> [--capture <输出.png>]
  asset3d-gui --smoke <模型> [--out <报告.json>]

面板：概览 / 材质 / 贴图 / 动画 / 骨架 / 问题 / 重定向 / 组装 / 毛发；右侧引擎实时视口与报告导出。
毛发页：加载 OBJ 发卡 + 手动插入贴图 → 组装毛发资产 → 导出 AIR（引擎毛发管线直接消费）。
重定向结果自动切到新 GLB 预览。
";

fn main() -> eframe::Result<()> {
    let mut model: Option<PathBuf> = None;
    let mut capture: Option<PathBuf> = None;
    let mut smoke = false;
    let mut out: Option<PathBuf> = None;
    let mut extensions: Vec<PathBuf> = Vec::new();
    let mut positional: Vec<PathBuf> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--model" => model = args.next().map(PathBuf::from),
            "--ext" => {
                if let Some(ext) = args.next() {
                    extensions.push(PathBuf::from(ext));
                }
            }
            "--capture" => capture = args.next().map(PathBuf::from),
            "--smoke" => smoke = true,
            "--out" => out = args.next().map(PathBuf::from),
            other if other.starts_with("--model=") => {
                model = Some(PathBuf::from(&other["--model=".len()..]));
            }
            other => positional.push(PathBuf::from(other)),
        }
    }
    if model.is_none() {
        model = positional.into_iter().next();
    }
    if smoke {
        let Some(path) = model else {
            eprintln!("--smoke 需要模型路径");
            std::process::exit(2);
        };
        let entry = match r3e_asset::ImporterRegistry::with_builtin().import(&path) {
            Ok(entry) => entry,
            Err(error) => {
                eprintln!("导入失败：{error}");
                std::process::exit(2);
            }
        };
        let bytes = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        println!("{}", report::summary_text(&entry, &path));
        let problems = report::problems(&entry);
        println!("问题 {} 条", problems.len());
        if let Some(out) = out {
            let json = report::build_report(&entry, &path, bytes);
            if let Some(parent) = out.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::write(
                &out,
                serde_json::to_string_pretty(&json).unwrap_or_default(),
            ) {
                Ok(()) => println!("报告已写出：{}", out.display()),
                Err(error) => {
                    eprintln!("写出报告失败：{error}");
                    std::process::exit(3);
                }
            }
        }
        std::process::exit(0);
    }

    let startup = app::Startup {
        model,
        capture,
        extensions,
    };
    r3e_tool_kit::run_window(
        "r3e 资产检查器",
        [1440.0, 900.0],
        [960.0, 600.0],
        move |cc| AssetToolApp::new(cc, startup.clone()),
    )
}
