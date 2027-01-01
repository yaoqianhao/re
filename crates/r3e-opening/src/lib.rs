//! r3e 场景流程装配工具（`r3e-opening`）。
//!
//! 把「商标视频 / 图片 / 菜单 / 设置 / 引擎场景」抽象成流程节点，用一份
//! `assets/flows/<name>.flow.json` 串起来，再投影成引擎能直接跑的脚本与场景：
//!
//! ```text
//!   *.flow.json ──prepare──▶ 视频图集 + 音轨 + 清单（ffmpeg，仅 video 节点）
//!        │
//!        └──build──▶ scripts/flow_<name>.rhai（通用流程解释器 + 注入的节点表）
//!                    assets/flows/<name>.scene.json（流程层空场景）
//!        │
//!        └──run / verify──▶ r3e 引擎（场景节点 scene_switch 进游戏，back 返回流程）
//! ```
//!
//! 分工：
//! - `flow.rs`：流程数据模型（Flow / FlowNode / MenuItem）、校验、线性时间线、路径派生；
//! - `prepare.rs`：调 ffmpeg 把视频变成引擎 UI 通道能直接吃的图集 + 音轨 + 清单；
//! - `generate.rs`：把流程与清单渲染成 Rhai 脚本与场景，并做漂移检查；
//! - `engine.rs`：定位 r3e 可执行文件、带流程启动、无窗口校验逐节点标记；
//! - `gui.rs`：eframe/egui 图形化装配器（bin `flow-editor`）；
//! - 本文件：命令行分发（`prepare` / `build` / `check` / `timeline` / `run` / `verify` / `gui`）。

pub mod engine;
pub mod flow;
pub mod generate;
pub mod gui;
mod gui_widgets;
pub mod prepare;

use std::path::{Path, PathBuf};
use std::process::Command;

use flow::{Flow, NodeKind, CLICK_SFX_REL, DEFAULT_FLOW_REL};
use generate::BuildReport;
use prepare::{load_manifest, manifest_fresh, prepare_flow, VideoManifest};

const USAGE: &str = "\
r3e-opening —— r3e 场景流程装配工具（流程图 JSON → Rhai 脚本 + 场景，可串任意节点/游戏场景）

用法:
  r3e-opening <命令> [选项]

命令:
  prepare    把流程里 video 节点的视频转成图集纹理 + 音轨 + 清单（已是最新则跳过）
  build      由流程与清单生成 scripts/flow_<name>.rhai 与 assets/flows/<name>.scene.json
  check      校验流程 / 素材 / 清单 / 生成物是否一致（不一致返回非 0）
  timeline   打印从入口到第一个交互节点的线性时间线
  run        串联：prepare(按需) → build → 启动引擎；`--` 之后的参数透传给引擎
  verify     无窗口跑完整条流程前缀，确认各节点依次进入且脚本无报错
  gui        启动图形化装配器 flow-editor（等价于直接运行 flow-editor 可执行文件）

选项:
  --flow PATH     流程文件（默认 assets/flows/opening.flow.json，相对路径先按项目根解析）
  --root DIR      项目根（默认从当前目录向上查找）
  --ffmpeg PATH   ffmpeg 可执行文件（默认 FFMPEG 环境变量 / PATH / imageio-ffmpeg）
  --force         prepare 时忽略缓存强制重转
  --exe PATH      r3e 可执行文件（默认 target/debug|release/r3e.exe，没有则 cargo run）
  --release       使用 release 配置（现成 exe 或 cargo run --release）
  --cargo         强制走 `cargo run -p r3e-app`，不用现成 exe

示例:
  cargo run -p r3e-opening -- run
  cargo run -p r3e-opening -- run -- --window-size 1280x720
  cargo run -p r3e-opening -- verify
  cargo run -p r3e-opening -- gui
";

#[derive(Debug, Default, Clone, PartialEq)]
struct Options {
    root: Option<PathBuf>,
    flow: Option<PathBuf>,
    ffmpeg: Option<String>,
    force: bool,
    exe: Option<String>,
    release: bool,
    cargo: bool,
    passthrough: Vec<String>,
}

/// 命令行入口：返回进程退出码（0 = 成功）。
pub fn run(args: &[String]) -> i32 {
    let Some(cmd) = args.first().map(String::as_str) else {
        print!("{USAGE}");
        return 0;
    };
    if matches!(cmd, "-h" | "--help" | "help") {
        print!("{USAGE}");
        return 0;
    }
    let opts = match parse_options(&args[1..]) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("[r3e-opening] 参数错误: {e}");
            return 2;
        }
    };
    let result = match cmd {
        "prepare" => cmd_prepare(&opts),
        "build" => cmd_build(&opts),
        "check" => cmd_check(&opts),
        "timeline" => cmd_timeline(&opts),
        "run" => cmd_run(&opts),
        "verify" => cmd_verify(&opts),
        "gui" => cmd_gui(&opts),
        other => {
            eprintln!("[r3e-opening] 未知命令: {other}\n");
            print!("{USAGE}");
            return 2;
        }
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("[r3e-opening] {e}");
            1
        }
    }
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            o.passthrough = args[i + 1..].to_vec();
            break;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((k, v)) => (k, Some(v.to_string())),
            None => (arg.as_str(), None),
        };
        let take_value = |i: &mut usize| -> Result<String, String> {
            if let Some(v) = inline.clone() {
                *i += 1;
                return Ok(v);
            }
            if *i + 1 < args.len() {
                let v = args[*i + 1].clone();
                *i += 2;
                Ok(v)
            } else {
                Err(format!("{name} 缺少取值"))
            }
        };
        match name {
            "--root" => o.root = Some(PathBuf::from(take_value(&mut i)?)),
            "--flow" => o.flow = Some(PathBuf::from(take_value(&mut i)?)),
            "--ffmpeg" => o.ffmpeg = Some(take_value(&mut i)?),
            "--exe" => o.exe = Some(take_value(&mut i)?),
            "--force" => {
                o.force = true;
                i += 1;
            }
            "--release" => {
                o.release = true;
                i += 1;
            }
            "--cargo" => {
                o.cargo = true;
                i += 1;
            }
            other => return Err(format!("未知选项: {other}")),
        }
    }
    Ok(o)
}

fn resolve_root(opts: &Options) -> Result<PathBuf, String> {
    if let Some(root) = &opts.root {
        return Ok(root.clone());
    }
    let cwd = std::env::current_dir().map_err(|e| format!("读取当前目录失败: {e}"))?;
    engine::find_project_root(&cwd)
}

/// 解析流程文件路径：`--flow` 相对路径先按项目根找，找不到再按当前目录。
fn resolve_flow_path(root: &Path, opts: &Options) -> PathBuf {
    match &opts.flow {
        None => root.join(DEFAULT_FLOW_REL),
        Some(p) if p.is_absolute() => p.clone(),
        Some(p) => {
            let under_root = root.join(p);
            if under_root.is_file() {
                under_root
            } else {
                p.clone()
            }
        }
    }
}

/// 读取流程 + 各视频节点的清单；清单缺失或过期时给出「先跑 prepare」的明确提示。
fn load_ready(root: &Path, flow_path: &Path) -> Result<(Flow, Vec<VideoManifest>), String> {
    let flow = Flow::load(flow_path)?;
    let mut manifests: Vec<VideoManifest> = Vec::new();
    for node in &flow.nodes {
        if node.kind != NodeKind::Video {
            continue;
        }
        let stem = flow::media_stem(&node.source);
        if manifests.iter().any(|m| m.stem == stem) {
            continue;
        }
        let manifest = load_manifest(root, &stem).ok_or_else(|| {
            format!(
                "缺少视频清单 {}：请先运行 `r3e-opening prepare`",
                flow::media_manifest_rel(&stem)
            )
        })?;
        if !manifest_fresh(root, &node.source, node.cell_width, &manifest) {
            return Err(format!(
                "视频清单 {} 与当前流程/素材不同步：请重新运行 `r3e-opening prepare`",
                flow::media_manifest_rel(&stem)
            ));
        }
        manifests.push(manifest);
    }
    Ok((flow, manifests))
}

fn print_manifest(m: &VideoManifest) {
    println!(
        "[r3e-opening] 视频 {}：{} 帧 / {:.3} fps / {:.2}s（源 {}×{}）",
        m.stem, m.frame_count, m.fps, m.duration, m.video_width, m.video_height
    );
    println!(
        "[r3e-opening] 图集 {}（{}×{} 网格，单帧 {}×{}，{} KB）",
        m.atlas,
        m.grid_cols,
        m.grid_rows,
        m.cell_width,
        m.cell_height,
        m.atlas_bytes / 1024
    );
    if m.audio.is_empty() {
        println!("[r3e-opening] 音轨：源视频没有音轨，已跳过");
    } else {
        println!(
            "[r3e-opening] 音轨 {}（{} KB）",
            m.audio,
            m.audio_bytes / 1024
        );
    }
    println!("[r3e-opening] 清单 {}", flow::media_manifest_rel(&m.stem));
}

fn cmd_prepare(opts: &Options) -> Result<i32, String> {
    let root = resolve_root(opts)?;
    let flow_path = resolve_flow_path(&root, opts);
    let flow = Flow::load(&flow_path)?;
    let video_nodes: Vec<_> = flow
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Video)
        .collect();
    if video_nodes.is_empty() {
        println!(
            "[r3e-opening] 流程 {} 里没有 video 节点，无需转码",
            flow.name
        );
        return Ok(0);
    }
    let all_fresh = !opts.force
        && video_nodes.iter().all(|n| {
            load_manifest(&root, &flow::media_stem(&n.source))
                .map(|m| manifest_fresh(&root, &n.source, n.cell_width, &m))
                .unwrap_or(false)
        });
    let manifests = prepare_flow(&root, &flow, opts.ffmpeg.as_deref(), opts.force)?;
    if all_fresh {
        println!("[r3e-opening] 视频清单已是最新，跳过转码（--force 可强制重转）");
    }
    for m in &manifests {
        print_manifest(m);
    }
    Ok(0)
}

fn print_build(report: &BuildReport) {
    let tag = |changed: bool| if changed { "已更新" } else { "无变化" };
    println!(
        "[r3e-opening] 脚本 {}（{} 字节，{}）",
        report.script_path,
        report.script_bytes,
        tag(report.script_changed)
    );
    println!(
        "[r3e-opening] 场景 {}（{} 字节，{}）",
        report.scene_path,
        report.scene_bytes,
        tag(report.scene_changed)
    );
}

fn cmd_build(opts: &Options) -> Result<i32, String> {
    let root = resolve_root(opts)?;
    let flow_path = resolve_flow_path(&root, opts);
    let (flow, manifests) = load_ready(&root, &flow_path)?;
    let report = generate::build(&root, &flow, &manifests)?;
    print_build(&report);
    Ok(0)
}

fn cmd_timeline(opts: &Options) -> Result<i32, String> {
    let root = resolve_root(opts)?;
    let flow_path = resolve_flow_path(&root, opts);
    let flow = Flow::load(&flow_path)?;
    let manifests: Vec<VideoManifest> = flow
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Video)
        .filter_map(|n| load_manifest(&root, &flow::media_stem(&n.source)))
        .collect();
    let lookup = |node: &flow::FlowNode| {
        let stem = flow::media_stem(&node.source);
        manifests
            .iter()
            .find(|m| m.stem == stem)
            .map(|m| m.duration)
    };
    print!("{}", flow.format_timeline(&lookup));
    Ok(0)
}

/// 收集 `check` 的所有问题；空列表 = 全部一致。GUI 的校验页读同一份结果。
pub fn collect_issues(root: &Path, flow: &Flow, manifests: &[VideoManifest]) -> Vec<String> {
    let mut issues = flow.validate_all();
    if !root.join(CLICK_SFX_REL).is_file() {
        issues.push(format!("缺少点击音效: {CLICK_SFX_REL}"));
    }
    for node in &flow.nodes {
        let who = if node.label.trim().is_empty() {
            node.id.as_str()
        } else {
            node.label.as_str()
        };
        let mut must_exist: Vec<(&str, &str)> = Vec::new();
        match node.kind {
            NodeKind::Video => must_exist.push(("视频源", &node.source)),
            NodeKind::Image => must_exist.push(("图片", &node.image)),
            NodeKind::Menu => must_exist.push(("菜单背景图", &node.background)),
            NodeKind::Scene => must_exist.push(("场景文件", &node.scene)),
            NodeKind::Settings => must_exist.push(("设置背景图", &node.background)),
        }
        for (label, rel) in must_exist {
            if !rel.trim().is_empty() && !root.join(rel).is_file() {
                issues.push(format!("{who}: 缺少{label} {rel}"));
            }
        }
        if node.kind == NodeKind::Video && !node.source.trim().is_empty() {
            let stem = flow::media_stem(&node.source);
            match manifests.iter().find(|m| m.stem == stem) {
                None => issues.push(format!(
                    "{who}: 缺少视频清单 {}（先运行 `r3e-opening prepare`）",
                    flow::media_manifest_rel(&stem)
                )),
                Some(m) => {
                    if !manifest_fresh(root, &node.source, node.cell_width, m) {
                        issues.push(format!(
                            "{who}: 视频清单与源视频/产物不一致（源文件变了、单帧宽改了或图集/音轨缺失，需重新 prepare）"
                        ));
                    } else if node.fade_in + node.fade_out > m.duration {
                        issues.push(format!(
                            "{who}: fade_in + fade_out 超过视频时长 {:.2}s",
                            m.duration
                        ));
                    }
                }
            }
        }
    }
    if flow.validate_all().is_empty() && !flow.nodes.is_empty() {
        issues.extend(generate::stale_issues(root, flow, manifests));
    }
    issues
}

fn cmd_check(opts: &Options) -> Result<i32, String> {
    let root = resolve_root(opts)?;
    let flow_path = resolve_flow_path(&root, opts);
    let flow = match Flow::load(&flow_path) {
        Ok(f) => f,
        Err(e) => {
            println!("[r3e-opening] check FAIL: {e}");
            return Ok(1);
        }
    };
    let manifests: Vec<VideoManifest> = flow
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Video)
        .filter_map(|n| load_manifest(&root, &flow::media_stem(&n.source)))
        .collect();
    let issues = collect_issues(&root, &flow, &manifests);
    if issues.is_empty() {
        println!(
            "[r3e-opening] check ok：流程 / 素材 / 清单 / 生成物一致（{} 个节点，入口 {}）",
            flow.nodes.len(),
            flow.entry
        );
        println!(
            "[r3e-opening] 生成物：{}、{}",
            flow::script_rel(&flow.name),
            flow::scene_rel(&flow.name)
        );
        return Ok(0);
    }
    println!("[r3e-opening] check FAIL（{} 项）:", issues.len());
    for issue in &issues {
        println!("  - {issue}");
    }
    Ok(1)
}

fn cmd_run(opts: &Options) -> Result<i32, String> {
    let root = resolve_root(opts)?;
    let flow_path = resolve_flow_path(&root, opts);
    let flow = Flow::load(&flow_path)?;
    // 串联：素材不新鲜就自动 prepare，再 build，最后起引擎。
    let manifests = prepare_flow(&root, &flow, opts.ffmpeg.as_deref(), opts.force)?;
    let report = generate::build(&root, &flow, &manifests)?;
    print_build(&report);
    engine::launch_engine(
        &root,
        &flow,
        opts.exe.as_deref(),
        opts.release,
        opts.cargo,
        &opts.passthrough,
    )
}

fn cmd_verify(opts: &Options) -> Result<i32, String> {
    let root = resolve_root(opts)?;
    let flow_path = resolve_flow_path(&root, opts);
    let flow = Flow::load(&flow_path)?;
    let manifests = prepare_flow(&root, &flow, opts.ffmpeg.as_deref(), opts.force)?;
    let report = generate::build(&root, &flow, &manifests)?;
    print_build(&report);
    let verify = engine::verify_headless(
        &root,
        &flow,
        &manifests,
        opts.exe.as_deref(),
        opts.release,
        opts.cargo,
    )?;
    println!(
        "[r3e-opening] 无窗口校验：{} 帧（60Hz 固定步长）",
        verify.frames
    );
    for marker in &verify.expected {
        let hit = verify.reached.contains(marker);
        println!("  {} {marker}", if hit { "✓" } else { "✗" });
    }
    if !verify.script_errors.is_empty() {
        println!("[r3e-opening] 脚本报错:");
        for e in &verify.script_errors {
            println!("  {e}");
        }
    }
    if verify.ok() {
        println!(
            "[r3e-opening] verify ok：{} 个节点依次进入，脚本无报错",
            verify.expected.len()
        );
        return Ok(0);
    }
    println!(
        "[r3e-opening] verify FAIL：未按顺序到达 {:?}",
        verify.missing
    );
    println!("--- 输出尾部 ---\n{}", verify.output_tail);
    Ok(1)
}

fn cmd_gui(opts: &Options) -> Result<i32, String> {
    let root = resolve_root(opts)?;
    let flow_path = resolve_flow_path(&root, opts);
    let name = if cfg!(windows) {
        "flow-editor.exe"
    } else {
        "flow-editor"
    };
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(name)))
        .filter(|p| p.is_file())
        .ok_or_else(|| {
            format!(
                "找不到 {name}：请先 `cargo build -p r3e-opening --bin flow-editor`，\
                 或直接 `cargo run -p r3e-opening --bin flow-editor`"
            )
        })?;
    let status = Command::new(&exe)
        .arg("--root")
        .arg(&root)
        .arg(&flow_path)
        .status()
        .map_err(|e| format!("启动 {} 失败: {e}", exe.display()))?;
    Ok(status.code().unwrap_or(0))
}
