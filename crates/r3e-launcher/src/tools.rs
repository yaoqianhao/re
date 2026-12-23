//! 两个「外部工具」动作：生成联系表、实时调参。
//!
//! 从 `jobs.rs` 拆出来的理由是单文件 800 行门禁（`xtask lint-size`）：任务编排本身
//! 已经够长，这两个动作各自是一段独立的命令行拼装，放在一起读起来反而更清楚。

use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use eframe::egui::Context;
use serde_json::json;

use crate::jobs::{
    process_log_path, run_child, JobArtifacts, JobMessage, JobReport, JobRequest, PngArtifact,
};

/// 联系表：把 `<输出目录>/R1` 里已有的抓图拼成一张 PNG。
///
/// 复用 `scripts/r1_contact_sheet.py` 而不是在启动器里再写一份拼图逻辑——
/// 回归基线用的就是这张表，两处各画一遍必然漂移。
pub fn contact_sheet(
    request: &JobRequest,
    sender: &std::sync::mpsc::Sender<JobMessage>,
    context: &Context,
    child_slot: Arc<Mutex<Option<Child>>>,
    cancel_requested: Arc<AtomicBool>,
) -> JobReport {
    let run_dir = request.out_dir.join("R1");
    if !run_dir.is_dir() {
        return JobReport {
            result: Err(format!(
                "输出目录 {} 里还没有 R1 产物：先跑一次截屏或批量截屏",
                request.out_dir.display()
            )),
            artifacts: None,
        };
    }
    let script = request.root.join("scripts").join("r1_contact_sheet.py");
    if !script.is_file() {
        return JobReport {
            result: Err(format!("找不到联系表脚本 {}", script.display())),
            artifacts: None,
        };
    }
    let python = match find_python() {
        Ok(python) => python,
        Err(error) => {
            return JobReport {
                result: Err(error),
                artifacts: None,
            };
        }
    };
    let sheet = request.out_dir.join("contact_sheet.png");
    let mut command = Command::new(&python);
    command
        .current_dir(&request.root)
        .arg(&script)
        .arg("--run")
        .arg(&run_dir)
        .arg("--out")
        .arg(&sheet)
        .arg("--views")
        .arg(request.views.join(","));
    if !request.sheet_models.is_empty() {
        command.arg("--models").arg(request.sheet_models.join(","));
    }
    let log_path = process_log_path(&request.out_dir, "contact_sheet");
    if let Err(error) = run_child(
        &mut command,
        "生成联系表",
        &log_path,
        sender,
        context,
        child_slot,
        cancel_requested,
    ) {
        return JobReport {
            result: Err(error),
            artifacts: None,
        };
    }
    if !sheet.is_file() {
        return JobReport {
            result: Err(format!("联系表脚本跑完了，但没有产出 {}", sheet.display())),
            artifacts: None,
        };
    }
    let scope = if request.sheet_models.is_empty() {
        "全部模型".to_owned()
    } else {
        format!("{} 个模型", request.sheet_models.len())
    };
    JobReport {
        result: Ok(format!("联系表已生成：{}", sheet.display())),
        artifacts: Some(JobArtifacts {
            model: "联系表".to_owned(),
            variant: scope,
            pngs: vec![PngArtifact {
                view: "contact_sheet".to_owned(),
                path: sheet,
            }],
            gif: None,
        }),
    }
}

/// 实时调参：把参数面板的后处理参数推给正在运行的引擎。
///
/// 走 `r3e-cli rpc`（子进程）而不是在启动器里手写 TCP 客户端：启动器的依赖规则是
/// `allow: []`，连协议层都不能链接；子进程既守住这条线，也不会与引擎的协议漂移。
pub fn rpc_postfx(
    request: &JobRequest,
    sender: &std::sync::mpsc::Sender<JobMessage>,
    context: &Context,
    child_slot: Arc<Mutex<Option<Child>>>,
    cancel_requested: Arc<AtomicBool>,
) -> JobReport {
    if request.rpc_port == 0 {
        return JobReport {
            result: Err("RPC 端口未设置：先点「启动引擎（可调参）」".to_owned()),
            artifacts: None,
        };
    }
    let cli = request
        .root
        .join("target")
        .join("debug")
        .join("r3e-cli.exe");
    if !cli.is_file() {
        return JobReport {
            result: Err(format!(
                "找不到 {}：先 cargo build -p r3e-cli",
                cli.display()
            )),
            artifacts: None,
        };
    }
    let fx = &request.postfx;
    let addr = format!("127.0.0.1:{}", request.rpc_port);
    let patches = [
        (
            "scene.set_postfx",
            json!({
                "exposure": fx.exposure,
                "tonemap": fx.tonemap,
                "bloom_enabled": fx.bloom.enabled,
                "bloom_threshold": fx.bloom.threshold,
                "bloom_knee": fx.bloom.knee,
                "bloom_intensity": fx.bloom.intensity,
                "fxaa": fx.fxaa,
            }),
        ),
        (
            "scene.set_ssao",
            json!({
                "enabled": fx.ssao.enabled,
                "radius": fx.ssao.radius,
                "bias": fx.ssao.bias,
                "intensity": fx.ssao.intensity,
                "samples": fx.ssao.samples,
            }),
        ),
    ];
    let log_path = process_log_path(&request.out_dir, "rpc");
    for (method, args) in patches {
        let mut command = Command::new(&cli);
        command
            .current_dir(&request.root)
            .arg("rpc")
            .arg(method)
            .arg("--args")
            .arg(args.to_string())
            .arg("--addr")
            .arg(&addr);
        if !request.rpc_token.trim().is_empty() {
            command.arg("--token").arg(&request.rpc_token);
        }
        let result = run_child(
            &mut command,
            "实时调参",
            &log_path,
            sender,
            context,
            Arc::clone(&child_slot),
            Arc::clone(&cancel_requested),
        );
        if let Err(error) = result {
            return JobReport {
                result: Err(format!("{method} 下发失败：{error}")),
                artifacts: None,
            };
        }
    }
    JobReport {
        result: Ok(format!("后处理参数已推送到 {addr}")),
        artifacts: None,
    }
}

/// 联系表脚本要 Python + Pillow：先找解释器，找不到就明确报依赖缺失，
/// 而不是让用户对着 `os error 2` 猜。
fn find_python() -> Result<String, String> {
    for name in ["python", "py"] {
        let probe = Command::new(name)
            .arg("-c")
            .arg("import sys")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if matches!(probe, Ok(status) if status.success()) {
            return Ok(name.to_owned());
        }
    }
    Err("未找到 python：生成联系表需要 Python 与 Pillow（pip install pillow）".to_owned())
}
