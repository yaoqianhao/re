//! `cargo xtask gif-diff`：把 `scripts/gif_diff.py` 接成**可执行**门禁。
//!
//! 为什么不并进 `verify`：`verify` 的 11 步必须无 GPU、无 Python 三方依赖，而这条
//! 判据的输入（R1 抓图产出的 GIF）本来就要 GPU 与官方资产。所以它是独立子命令，
//! 由 GPU 作业（`docs/CI_GPU_RUNNER.md` 第 8 节）在 R1 之后调用。
//!
//! 退出码（**绝不允许「没产物」被当成通过**）：
//! * `0`：所有给定 GIF 都跑完，且 `--min-distinct` 等判据全部通过；
//! * `1`：有 GIF 的判据不通过（例如 morph 片段 GIF 冻住，`distinct_frames` 掉到 8 以下）；
//! * `2`：没跑成（没有产物 / 没有 python 或 Pillow / GIF 读不出 / 参数错）。
//!
//! 为什么 `--min-distinct` 默认 8：这是方案 §6.2 的门槛，且四个官方 morph 资产的
//! 逐片段 GIF 实测都是 12 帧 / `distinct_frames = 11`（`_ref/r1_runs/20261223-*`），
//! 留了 3 帧余量。想让非 morph 的短动画也过时显式传 `--min-distinct 0` 关掉。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const USAGE: &str = "\
用法: cargo xtask gif-diff --ours <file|dir> [选项]
      cargo xtask gif-diff --self-test

  --ours <file|dir>     本仓产出的 GIF；给目录时递归取其中全部 .gif
  --official <file>     官方 GIF（只允许配单个 --ours，对拍时用）
  --min-distinct <n>    distinct_frames 下限（默认 8，与方案 §6.2 同口径；0 = 关掉）
  --phase-align         按 round(i/N×n) 对齐官方帧
  --pix-delta <f>       单像素差阈值（默认 8）
  --distinct-ratio <f>  判「不同」的差异像素占比（默认 0.0005）
  --max-mean-diff <f>   与官方逐帧平均绝对差上限
  --json                透传脚本的 JSON 输出（结论仍走 stderr）
  --self-test           反向自检：缺文件=2、冻住的 GIF=1、正常 GIF=0（不需要 GPU / 资产）

产物缺失时打印 skip 并返回 2 —— skip 不是通过。
";

pub fn run(root: &Path, args: &[String]) -> i32 {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{USAGE}");
        return 0;
    }
    if args.iter().any(|a| a == "--self-test") {
        println!("[gif-diff] 反向自检（合成 GIF，不需要 GPU / 官方资产）");
        return run_script(root, &["--selftest".to_string()]);
    }

    let mut ours: Option<PathBuf> = None;
    let mut official: Option<String> = None;
    // 透传给脚本的参数：官方 GIF 之外的全部判据开关。
    let mut passthrough: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        match flag {
            "--ours" => {
                let Some(v) = args.get(i + 1) else {
                    return usage_error("--ours 需要一个文件或目录");
                };
                ours = Some(PathBuf::from(v));
                i += 2;
            }
            "--official" => {
                let Some(v) = args.get(i + 1) else {
                    return usage_error("--official 需要一个 GIF 文件");
                };
                official = Some(v.clone());
                i += 2;
            }
            "--min-distinct" | "--pix-delta" | "--distinct-ratio" | "--max-mean-diff" => {
                let Some(v) = args.get(i + 1) else {
                    return usage_error(&format!("{flag} 需要一个数值"));
                };
                passthrough.push(flag.to_string());
                passthrough.push(v.clone());
                i += 2;
            }
            "--phase-align" | "--json" => {
                passthrough.push(flag.to_string());
                i += 1;
            }
            other => return usage_error(&format!("未知参数：{other}")),
        }
    }

    let Some(ours) = ours else {
        return usage_error("缺少 --ours");
    };
    if !passthrough.iter().any(|a| a == "--min-distinct") {
        passthrough.push("--min-distinct".into());
        passthrough.push("8".into());
    }

    let targets = collect_gifs(&ours);
    if targets.is_empty() {
        println!(
            "[gif-diff] skip：{} 下没有 .gif 产物（退出码 2，不算通过）",
            ours.display()
        );
        return 2;
    }
    if official.is_some() && targets.len() > 1 {
        eprintln!(
            "[gif-diff] --official 只能配单个 --ours；目录里有 {} 份 GIF，无法确定谁对谁",
            targets.len()
        );
        return 2;
    }

    let (mut passed, mut failed, mut skipped) = (0, 0, 0);
    let mut worst = 0;
    for target in &targets {
        let mut script_args: Vec<String> = vec!["--ours".into(), target.display().to_string()];
        script_args.extend(passthrough.clone());
        if let Some(o) = &official {
            script_args.push("--official".into());
            script_args.push(o.clone());
        }
        println!("[gif-diff] {}", target.display());
        match run_script(root, &script_args) {
            0 => passed += 1,
            1 => {
                failed += 1;
                worst = worst.max(1);
            }
            _ => {
                skipped += 1;
                worst = 2;
            }
        }
    }

    println!("[gif-diff] 通过 {passed} / 不通过 {failed} / 没跑成 {skipped}");
    if worst == 2 {
        println!("[gif-diff] FAIL：有产物没跑成（按红处理，详见上面 stderr）");
    } else if worst == 1 {
        println!("[gif-diff] FAIL：判据不通过");
    }
    worst
}

fn usage_error(msg: &str) -> i32 {
    eprintln!("[gif-diff] {msg}\n");
    print!("{USAGE}");
    2
}

/// 文件直接返回；目录递归收集 `.gif`（按路径排序，输出可复现）。
fn collect_gifs(path: &Path) -> Vec<PathBuf> {
    if path.is_file() {
        return if is_gif(path) {
            vec![path.to_path_buf()]
        } else {
            Vec::new()
        };
    }
    let mut out = Vec::new();
    if path.is_dir() {
        walk(path, &mut out);
    }
    out.sort();
    out
}

fn is_gif(path: &Path) -> bool {
    path.extension()
        .map(|e| e.eq_ignore_ascii_case("gif"))
        .unwrap_or(false)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            walk(&p, out);
        } else if is_gif(&p) {
            out.push(p);
        }
    }
}

/// 执行 `scripts/gif_diff.py`。
///
/// 脚本自己的退出码（0 / 1 / 2）原样透传；**其它退出码一律归成 2**：python 抛
/// traceback 时退出码是 1，与「判据不通过」同码，混起来会把「没跑成」伪装成
/// 「判据红」，而这两件事的处置完全不同。
fn run_script(root: &Path, args: &[String]) -> i32 {
    let script = root.join("scripts").join("gif_diff.py");
    if !script.is_file() {
        eprintln!("[gif-diff] 缺脚本：{}", script.display());
        return 2;
    }
    let python = std::env::var("R3E_PYTHON").unwrap_or_else(|_| "python".to_string());
    let status = Command::new(&python)
        .arg(&script)
        .args(args)
        .current_dir(root)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status();
    match status {
        Ok(s) => match s.code() {
            Some(0) => 0,
            Some(1) => 1,
            Some(2) => 2,
            Some(other) => {
                eprintln!("[gif-diff] 脚本异常退出（{other}）——按「没跑成」处理");
                2
            }
            None => {
                eprintln!("[gif-diff] 脚本被信号终止——按「没跑成」处理");
                2
            }
        },
        Err(e) => {
            eprintln!("[gif-diff] 无法启动 {python}：{e}");
            eprintln!(
                "           需要 python + numpy + Pillow（见 scripts/gif_diff.py 头部）；可用 R3E_PYTHON 指定解释器"
            );
            2
        }
    }
}
