//! `r3e-read` 命令行入口：位置参数与引擎启动口径一致，输出中文报告或 `--json`。

use std::path::PathBuf;
use std::process::ExitCode;

use r3e_reader::{analyze, is_air_path, render_json, render_text, Options};

const USAGE: &str = "\
r3e-read — 独立只读的脚本/场景/AIR 阅读解析器（引擎启动 JSON + 配套 Rhai + AIR 资产）

用法:
  r3e-read [场景.json] [脚本.rhai] [选项]
  r3e-read <模型.air.bin|模型.air.json> [选项]
  r3e-read --air <模型.air.bin|模型.air.json> [选项]

位置参数（与引擎启动口径一致）:
  场景.json   省略时回落 assets/scene.json
  脚本.rhai   省略时：给了场景按同目录 <stem>.rhai 找伴生脚本；否则回落 scripts/main.rhai
  AIR 文件    文件名以 .air.bin / .air.json 结尾时自动按 AIR 模式解读（不回落默认场景/脚本）

选项:
  --root DIR     指定项目根目录（默认自动探测）
  --air FILE     解读 AIR 资产（可与场景/脚本同时给出）
  --json         输出稳定 JSON 模型（schema = r3e-reader/1）
  --scene-only   只解读场景 JSON，不读脚本
  --script-only  只解读脚本及其 import 模块
  --no-refs      不做外部模板/资源存在性解析（只读输入文件本身）
  --strict       warn 也作为失败退出（退出码 1）
  -h, --help     显示本帮助

退出码: 0 成功；1 有 error（或 --strict 有 warn）；2 用法错误";

enum Action {
    Help,
    Run { options: Options, json: bool },
}

fn main() -> ExitCode {
    match parse_args(std::env::args().skip(1)) {
        Ok(Action::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Action::Run { options, json }) => {
            let analysis = analyze(&options);
            if json {
                println!("{}", render_json(&analysis));
            } else {
                print!("{}", render_text(&analysis));
            }
            let _ = std::io::Write::flush(&mut std::io::stdout());
            if analysis.failed(options.strict) {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(message) => {
            eprintln!("参数错误：{message}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Action, String> {
    let mut options = Options::default();
    let mut json = false;
    let mut positionals: Vec<PathBuf> = Vec::new();
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Action::Help),
            "--json" => json = true,
            "--strict" => options.strict = true,
            "--scene-only" => options.scene_only = true,
            "--script-only" => options.script_only = true,
            "--no-refs" => options.no_refs = true,
            "--air" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--air 需要一个 AIR 文件参数".to_owned())?;
                options.air = Some(PathBuf::from(value));
            }
            other if other.starts_with("--air=") => {
                options.air = Some(PathBuf::from(&other["--air=".len()..]));
            }
            "--root" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--root 需要一个目录参数".to_owned())?;
                options.root = Some(PathBuf::from(value));
            }
            other if other.starts_with("--root=") => {
                options.root = Some(PathBuf::from(&other["--root=".len()..]));
            }
            other if other.starts_with('-') => {
                return Err(format!("未知选项：{other}"));
            }
            _ => positionals.push(PathBuf::from(arg)),
        }
    }
    if positionals.len() > 2 {
        return Err(format!(
            "最多两个位置参数（场景、脚本），实际给了 {} 个",
            positionals.len()
        ));
    }
    if options.scene_only && options.script_only {
        return Err("--scene-only 与 --script-only 不能同时使用".to_owned());
    }
    if let Some(first) = positionals.first() {
        if options.air.is_none() && is_air_path(first) {
            if positionals.len() > 1 {
                return Err("AIR 文件模式只支持一个位置参数（或使用 --air）".to_owned());
            }
            options.air = Some(first.clone());
        } else {
            options.scene = Some(first.clone());
            if let Some(second) = positionals.get(1) {
                options.script = Some(second.clone());
            }
        }
    }
    Ok(Action::Run { options, json })
}
