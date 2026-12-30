//! `anim-editor` 入口：动画编辑器（独立 GUI/exe，文档模型来自迁移的 r3e-anim-core，视口走 r3e 渲染器）。
//!
//! 用法：
//!   anim-editor [工程.json | 资产.air.bin | 源模型.glb]
//!   anim-editor --project <工程.json> [--asset <air|glb>] [--source <模型.glb>] [--capture <输出.png>]
//!   anim-editor --import-air <air> [--project-out <工程.json>]     # 无窗口：AIR 导入
//!   anim-editor --export-air <工程.json> [--out-dir <目录>] [--stem <名>] [--format bin|json|both] [--bake-fps <fps>]
//!   anim-editor --writeback-glb <工程.json> [--out <输出.glb>] [--bake-fps <fps>]
//!   anim-editor --smoke <工程.json>                                # 无窗口：打开并校验摘要

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use r3e_tool_kit::eframe;

mod air;
mod app;
mod inspector;
mod project;
mod timeline;

use std::path::PathBuf;

use app::AnimEditorApp;

const USAGE: &str = "\
anim-editor — r3e 动画编辑器（独立 GUI/exe）

用法:
  anim-editor [工程.json | 资产.air.bin | 源模型.glb]
  anim-editor --project <工程.json> [--asset <air|glb>] [--source <模型.glb>] [--capture <输出.png>]
  anim-editor --smoke <工程.json>
  anim-editor --import-air <air> [--project-out <工程.json>]
  anim-editor --export-air <工程.json> [--out-dir <目录>] [--stem <名>] [--format bin|json|both] [--bake-fps <fps>]
  anim-editor --writeback-glb <工程.json> [--out <输出.glb>] [--bake-fps <fps>]

面板：片段/轨道树 · 引擎视口 · 时间轴与曲线 · 关键帧/Notify 属性 · AIR 导入/导出 · 源模型预览。
";

fn main() -> eframe::Result<()> {
    let mut project: Option<PathBuf> = None;
    let mut air_path: Option<PathBuf> = None;
    let mut source: Option<String> = None;
    let mut capture: Option<PathBuf> = None;
    let mut smoke = false;
    let mut import_air: Option<PathBuf> = None;
    let mut project_out: Option<PathBuf> = None;
    let mut export_air: Option<PathBuf> = None;
    let mut writeback_glb: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut out_glb: Option<PathBuf> = None;
    let mut stem: Option<String> = None;
    let mut format = "both".to_owned();
    let mut bake_fps: Option<f32> = None;
    let mut positional: Vec<PathBuf> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--project" => project = args.next().map(PathBuf::from),
            "--asset" => air_path = args.next().map(PathBuf::from),
            "--source" => source = args.next(),
            "--capture" | "--screenshot" => capture = args.next().map(PathBuf::from),
            "--smoke" => smoke = true,
            "--import-air" => import_air = args.next().map(PathBuf::from),
            "--project-out" => project_out = args.next().map(PathBuf::from),
            "--export-air" => export_air = args.next().map(PathBuf::from),
            "--writeback-glb" => writeback_glb = args.next().map(PathBuf::from),
            "--out-dir" => out_dir = args.next().map(PathBuf::from),
            "--out" => out_glb = args.next().map(PathBuf::from),
            "--stem" => stem = args.next(),
            "--format" => format = args.next().unwrap_or_else(|| "both".to_owned()),
            "--bake-fps" => {
                bake_fps = args.next().and_then(|value| value.parse::<f32>().ok());
                if bake_fps.is_none() {
                    eprintln!("--bake-fps 不是数字");
                    std::process::exit(2);
                }
            }
            other if other.starts_with("--project=") => {
                project = Some(PathBuf::from(&other["--project=".len()..]));
            }
            other if other.starts_with("--import-air=") => {
                import_air = Some(PathBuf::from(&other["--import-air=".len()..]));
            }
            other if other.starts_with("--export-air=") => {
                export_air = Some(PathBuf::from(&other["--export-air=".len()..]));
            }
            other => positional.push(PathBuf::from(other)),
        }
    }
    for path in positional {
        if air_path.is_none() && is_source_asset(&path) {
            air_path = Some(path);
        } else if project.is_none() {
            project = Some(path);
        }
    }

    if let Some(path) = import_air {
        match air::import_air_doc(&path) {
            Ok(imported) => {
                let clips = imported.doc.clips.len();
                let tracks: usize = imported
                    .doc
                    .clips
                    .iter()
                    .map(|clip| clip.tracks.len())
                    .sum();
                println!(
                    "{}: {} 个片段 / {} 条轨道 / {} 条告警",
                    path.display(),
                    clips,
                    tracks,
                    imported.warnings.len()
                );
                for warning in &imported.warnings {
                    println!("  ! {warning}");
                }
                // 对齐 anim-cli import：默认与资产同目录写出 `<asset>.a3d-anim.json`。
                let out = project_out.unwrap_or_else(|| path.with_extension("a3d-anim.json"));
                match project::save_project(&out, &imported.doc) {
                    Ok(()) => println!("工程已写出：{}", out.display()),
                    Err(error) => {
                        eprintln!("{error}");
                        std::process::exit(3);
                    }
                }
                std::process::exit(0);
            }
            Err(error) => {
                eprintln!("AIR 导入失败：{error}");
                std::process::exit(2);
            }
        }
    }

    if let Some(path) = export_air {
        let (opened, snapshot) = open_with_snapshot(&path, "导出");
        // 对齐 anim-cli export：默认工程目录 + 工程 stem，可被 --out-dir / --stem 覆盖。
        let out_dir = out_dir.unwrap_or_else(|| {
            path.parent()
                .map(|dir| dir.to_path_buf())
                .unwrap_or_else(|| PathBuf::from("."))
        });
        let stem = stem.unwrap_or_else(|| air::cli_project_stem(&path));
        let fps = bake_fps.unwrap_or(30.0);
        match air::export_doc_with_fps(&opened.doc, &snapshot, &out_dir, &stem, &format, fps) {
            Ok(exported) => {
                println!("AIR 导出完成：{}", air::describe_export(&exported));
                std::process::exit(0);
            }
            Err(error) => {
                eprintln!("AIR 导出失败：{error}");
                std::process::exit(2);
            }
        }
    }

    if let Some(path) = writeback_glb {
        let (opened, snapshot) = open_with_snapshot(&path, "回写");
        let Some(source) = opened.source.clone() else {
            eprintln!("不能回写：源资产路径不可用");
            std::process::exit(2);
        };
        if !source
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("glb"))
        {
            eprintln!("回写 GLB 需要源资产是 .glb：{}", source.display());
            std::process::exit(2);
        }
        let out = out_glb.unwrap_or_else(|| {
            let stem = source
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .unwrap_or_else(|| "model".to_owned());
            source.with_file_name(format!("{stem}.edited.glb"))
        });
        let fps = bake_fps.unwrap_or(30.0);
        match air::writeback_doc(&opened.doc, &snapshot, &source, &out, fps) {
            Ok(report) => {
                println!(
                    "GLB 回写完成：{}（{} 条动画）",
                    out.display(),
                    report.animations
                );
                std::process::exit(0);
            }
            Err(error) => {
                eprintln!("GLB 回写失败：{error}");
                std::process::exit(2);
            }
        }
    }

    if smoke {
        let Some(path) = project else {
            eprintln!("--smoke 需要工程路径");
            std::process::exit(2);
        };
        match project::open_project(&path) {
            Ok((doc, resolved)) => {
                println!(
                    "{}: {} 个片段, fps={}, 源={}",
                    path.display(),
                    doc.clips.len(),
                    doc.fps,
                    resolved
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| "(未解析)".to_owned())
                );
                for clip in &doc.clips {
                    println!(
                        "  - {} ({:.2}s): {} 轨道 / {} Notify",
                        clip.name,
                        clip.duration,
                        clip.tracks.len(),
                        clip.notifies.len()
                    );
                }
                std::process::exit(0);
            }
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(2);
            }
        }
    }

    let startup = app::Startup {
        project,
        air: air_path,
        capture,
    };
    r3e_tool_kit::run_window(
        "r3e 动画编辑器",
        [1480.0, 920.0],
        [1000.0, 640.0],
        move |cc| {
            let mut app = AnimEditorApp::new(cc, startup.clone());
            if let Some(source) = &source {
                app.replace_source(source);
            }
            app
        },
    )
}

/// 打开工程并要求存在源资产快照（无快照直接退出 2）；导出与回写共用。
fn open_with_snapshot(
    path: &std::path::Path,
    action: &str,
) -> (air::OpenedProject, anim_asset::AssetSnapshot) {
    let opened = match air::open_project(path) {
        Ok(opened) => opened,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    let Some(snapshot) = opened.snapshot.clone() else {
        eprintln!("不能{action}：{}", opened.source_status);
        std::process::exit(2);
    };
    (opened, snapshot)
}

fn is_source_asset(path: &std::path::Path) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    lower.ends_with(".air.bin")
        || lower.ends_with(".air.json")
        || lower.ends_with(".glb")
        || lower.ends_with(".gltf")
        || lower.ends_with(".fbx")
        || lower.ends_with(".vrm")
}
