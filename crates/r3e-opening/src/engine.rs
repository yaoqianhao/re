//! 引擎侧串联：找项目根、找 r3e 可执行文件、带流程场景/脚本启动，以及
//! 无窗口跑完整条流程前缀并核对逐节点日志标记（`verify` 子命令 / GUI 校验）。

use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use crate::flow::{self, Flow, NodeKind};
use crate::prepare::VideoManifest;

/// 从 `start` 向上找项目根：含 `assets/flows/`，或同时含 `assets/` 与 `Cargo.toml`。
pub fn find_project_root(start: &Path) -> Result<PathBuf, String> {
    let mut dir = Some(start.to_path_buf());
    while let Some(d) = dir {
        if d.join("assets/flows").is_dir()
            || (d.join("assets").is_dir() && d.join("Cargo.toml").is_file())
        {
            return Ok(d);
        }
        dir = d.parent().map(Path::to_path_buf);
    }
    Err(format!(
        "找不到 r3e 项目根（从 {} 向上没有 assets/ 目录）",
        start.display()
    ))
}

/// 引擎启动方式：`cargo run -p r3e-app -- ...` 或直接跑已编译的 exe。
#[derive(Debug, Clone, PartialEq)]
pub struct EngineCommand {
    pub program: String,
    pub prefix: Vec<String>,
}

/// 解析引擎启动命令。
///
/// 优先级：`--exe` / 环境变量 `R3E_EXE` → 已编译的 `target/{debug,release}/r3e.exe`
/// （`--cargo` 可强制走 cargo）→ `cargo run -p r3e-app`。
pub fn resolve_engine(
    root: &Path,
    explicit_exe: Option<&str>,
    release: bool,
    force_cargo: bool,
) -> EngineCommand {
    if let Some(p) = explicit_exe.filter(|p| !p.trim().is_empty()) {
        return EngineCommand {
            program: p.trim().to_string(),
            prefix: Vec::new(),
        };
    }
    if let Ok(p) = std::env::var("R3E_EXE") {
        if !p.trim().is_empty() {
            return EngineCommand {
                program: p.trim().to_string(),
                prefix: Vec::new(),
            };
        }
    }
    if !force_cargo {
        let profile = if release { "release" } else { "debug" };
        let exe = root.join("target").join(profile).join(exe_name());
        if exe.is_file() {
            return EngineCommand {
                program: exe.display().to_string(),
                prefix: Vec::new(),
            };
        }
    }
    let mut prefix = vec![
        "run".to_string(),
        "-q".to_string(),
        "-p".to_string(),
        "r3e-app".to_string(),
        "--".to_string(),
    ];
    if release {
        prefix.insert(1, "--release".to_string());
    }
    EngineCommand {
        program: "cargo".to_string(),
        prefix,
    }
}

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "r3e.exe"
    } else {
        "r3e"
    }
}

/// 组装引擎命令行参数：流程场景 + 流程脚本 + 透传参数。
///
/// 不传 `--font`：仓库自带的 `DroidSansFallbackFull.ttf` 只有 CJK 没有拉丁字形，
/// 标题里的 "R3E" 会缺字；交给引擎自动挑系统中文字体（Windows 的 msyh.ttc 同时
/// 覆盖拉丁与中文）。
pub fn engine_args(flow: &Flow, extra: &[String]) -> Vec<String> {
    let mut args = vec![flow::scene_rel(&flow.name), flow::script_rel(&flow.name)];
    args.extend(extra.iter().cloned());
    args
}

/// 启动引擎（阻塞到退出），返回退出码。
pub fn launch_engine(
    root: &Path,
    flow: &Flow,
    explicit_exe: Option<&str>,
    release: bool,
    force_cargo: bool,
    extra: &[String],
) -> Result<i32, String> {
    let cmd = resolve_engine(root, explicit_exe, release, force_cargo);
    let mut full = cmd.prefix.clone();
    full.extend(engine_args(flow, extra));
    println!("[run] {} {}", cmd.program, full.join(" "));
    let status = Command::new(&cmd.program)
        .args(&full)
        .current_dir(root)
        .status()
        .map_err(|e| format!("启动引擎失败（{}）: {e}", cmd.program))?;
    Ok(status.code().unwrap_or(1))
}

/// 非阻塞启动引擎（GUI「启动引擎」用），返回子进程句柄。
pub fn spawn_engine(
    root: &Path,
    flow: &Flow,
    explicit_exe: Option<&str>,
    release: bool,
    force_cargo: bool,
    extra: &[String],
) -> Result<Child, String> {
    let cmd = resolve_engine(root, explicit_exe, release, force_cargo);
    let mut full = cmd.prefix.clone();
    full.extend(engine_args(flow, extra));
    Command::new(&cmd.program)
        .args(&full)
        .current_dir(root)
        .spawn()
        .map_err(|e| format!("启动引擎失败（{}）: {e}", cmd.program))
}

/// 线性前缀上每个节点进入时打印的标记（脚本 `log("[flow] enter <id> kind=<kind>...")`）。
pub fn expected_markers(flow: &Flow) -> Vec<String> {
    flow.linear_chain()
        .iter()
        .map(|n| format!("[flow] enter {} kind={}", n.id, n.kind.as_str()))
        .collect()
}

/// 无窗口校验的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct VerifyReport {
    pub frames: u64,
    pub expected: Vec<String>,
    pub reached: Vec<String>,
    pub missing: Vec<String>,
    pub script_errors: Vec<String>,
    pub output_tail: String,
}

impl VerifyReport {
    pub fn ok(&self) -> bool {
        self.missing.is_empty() && self.script_errors.is_empty()
    }
}

/// 按流程线性前缀算出覆盖到第一个交互节点所需的 headless 帧数（60Hz 固定步长，留 40 帧余量）。
pub fn verify_frames(flow: &Flow, manifests: &[VideoManifest]) -> u64 {
    let mut total = 0.0f64;
    for node in flow.linear_chain() {
        match node.kind {
            NodeKind::Video => {
                let stem = flow::media_stem(&node.source);
                if let Some(m) = manifests.iter().find(|m| m.stem == stem) {
                    total += m.duration as f64;
                }
            }
            NodeKind::Image => total += node.duration as f64,
            NodeKind::Menu | NodeKind::Scene | NodeKind::Settings => {}
        }
    }
    (total * 60.0).ceil() as u64 + 40
}

/// 检查日志文本里期望的节点标记是否**按顺序**全部出现。
pub fn check_markers(markers: &[String], output: &str) -> (Vec<String>, Vec<String>) {
    let mut reached: Vec<String> = Vec::new();
    let mut cursor = 0usize;
    for marker in markers {
        if let Some(pos) = output[cursor..].find(marker.as_str()) {
            reached.push(marker.clone());
            cursor += pos + marker.len();
        }
    }
    let missing = markers
        .iter()
        .filter(|m| !reached.contains(m))
        .cloned()
        .collect();
    (reached, missing)
}

/// 从输出里摘出脚本运行期错误（`on_start 出错` / `on_update 出错`）。
pub fn script_errors(output: &str) -> Vec<String> {
    output
        .lines()
        .filter(|l| l.contains("on_start 出错") || l.contains("on_update 出错"))
        .map(|l| l.trim().to_string())
        .collect()
}

/// 无窗口跑完整条流程前缀，确认各节点依次出现且脚本无报错。
pub fn verify_headless(
    root: &Path,
    flow: &Flow,
    manifests: &[VideoManifest],
    explicit_exe: Option<&str>,
    release: bool,
    force_cargo: bool,
) -> Result<VerifyReport, String> {
    let frames = verify_frames(flow, manifests);
    let cmd = resolve_engine(root, explicit_exe, release, force_cargo);
    let mut full = cmd.prefix.clone();
    full.extend(engine_args(flow, &[]));
    full.push("--headless-frames".to_string());
    full.push(frames.to_string());
    let out = Command::new(&cmd.program)
        .args(&full)
        .current_dir(root)
        .env("RUST_LOG", "warn")
        .output()
        .map_err(|e| format!("启动引擎失败（{}）: {e}", cmd.program))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let combined = format!("{stdout}{stderr}");
    let expected = expected_markers(flow);
    let (reached, missing) = check_markers(&expected, &combined);
    let script_errors = script_errors(&combined);
    let tail: Vec<&str> = combined
        .lines()
        .filter(|l| !l.trim().is_empty())
        .rev()
        .take(8)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Ok(VerifyReport {
        frames,
        expected,
        reached,
        missing,
        script_errors,
        output_tail: tail.join("\n"),
    })
}
