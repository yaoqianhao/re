//! L1 引擎自回归：Khronos 样例模型的像素级基线回归（**需要 GPU，默认跳过**）。
//!
//! 与 `visual_regression.rs` 同一套三道闸门与更新口径：
//! 1. `R3E_VISUAL_REGRESSION=1` 才真正跑；
//! 2. 进程退出码 2 = 渲染器不可用，按跳过处理；
//! 3. 基准图缺失时明确报错，提示用 `R3E_UPDATE_BASELINE=1` 建档。
//!
//! 这一层比的是「引擎当前 vs 引擎自己此前的基线」，严格 pixelmatch，
//! 用于捕获代码改动引入的意外画面变化（与跨渲染器的 L2 不同）。
//!
//! 资产锁：模型来自 `glTF-Sample-Assets`（本地固定 commit，见归档），
//! 路径写在 `assets/regression/l1/<Model>.json`，CLI `--asset` 预加载同一路径。

use std::path::{Path, PathBuf};
use std::process::Command;

use r3e_asset::visual_regression::{
    assert_png_matches, RgbaFrame, Tolerance, DEFAULT_BAD_PIXEL_RATIO, DEFAULT_CHANNEL_DELTA,
};

const CAPTURE_WIDTH: u32 = 640;
const CAPTURE_HEIGHT: u32 = 360;
const CAPTURE_AFTER_FRAME: u32 = 3;

/// 纳入基线的模型（相对 `assets/regression/l1/`）。
const MODELS: [&str; 3] = ["ClearCoatCarPaint", "TransmissionTest", "Avocado"];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/r3e-app 的上两级就是仓库根")
        .to_path_buf()
}

fn baseline_path(model: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("baselines")
        .join(format!("l1_{model}_{CAPTURE_WIDTH}x{CAPTURE_HEIGHT}.png"))
}

fn artifacts_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("l1-regression")
}

fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .map(|value| matches!(value.trim(), "1" | "true" | "TRUE" | "yes"))
        .unwrap_or(false)
}

fn tolerance() -> Tolerance {
    let channel_delta = std::env::var("R3E_VISUAL_CHANNEL_DELTA")
        .ok()
        .and_then(|v| v.trim().parse::<u8>().ok())
        .unwrap_or(DEFAULT_CHANNEL_DELTA);
    let bad_pixel_ratio = std::env::var("R3E_VISUAL_BAD_RATIO")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .unwrap_or(DEFAULT_BAD_PIXEL_RATIO);
    Tolerance::new(channel_delta, bad_pixel_ratio).sanitized()
}

/// 跑一个模型并比对；返回 `Err(跳过原因)`。
fn run_model(model: &str) -> Result<(), String> {
    let root = repo_root();
    let scene = root
        .join("assets/regression/l1")
        .join(format!("{model}.json"));
    let glb = format!("glTF-Sample-Assets/Models/{model}/glTF-Binary/{model}.glb");
    if !scene.is_file() || !root.join(&glb).is_file() {
        return Err(format!("场景或 glb 缺失: {} / {glb}", scene.display()));
    }

    let out_dir = artifacts_dir();
    std::fs::create_dir_all(&out_dir).map_err(|e| format!("建产物目录失败: {e}"))?;
    let actual = out_dir.join(format!("l1_{model}_{CAPTURE_WIDTH}x{CAPTURE_HEIGHT}.png"));
    let _ = std::fs::remove_file(&actual);

    let output = Command::new(env!("CARGO_BIN_EXE_r3e"))
        .current_dir(&root)
        .arg(&scene)
        .arg("assets/quality/stage3/pbr_noop.rhai")
        .arg("--asset")
        .arg(&glb)
        .arg("--window-size")
        .arg(format!("{CAPTURE_WIDTH}x{CAPTURE_HEIGHT}"))
        .arg("--capture-frame")
        .arg(&actual)
        .arg("--capture-after")
        .arg(CAPTURE_AFTER_FRAME.to_string())
        .output()
        .map_err(|e| format!("启动 r3e 失败: {e}"))?;

    let log = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::write(out_dir.join(format!("l1_{model}.log")), &log);

    match output.status.code() {
        Some(0) => {}
        Some(2) => return Err("渲染器不可用（无 GPU 或窗口创建失败），跳过".to_string()),
        other => {
            return Err(format!(
                "r3e 异常退出: {other:?}\n{}",
                &log[log.len().min(log.len().saturating_sub(800))..]
            ))
        }
    }
    if !actual.is_file() {
        return Err(format!("进程退出 0 但没有落盘截图: {}", actual.display()));
    }

    let baseline = baseline_path(model);
    let update = env_flag("R3E_UPDATE_BASELINE");
    if !baseline.is_file() {
        if !update {
            return Err(format!(
                "基准图缺失: {}\n首次建档请用 R3E_VISUAL_REGRESSION=1 R3E_UPDATE_BASELINE=1 重跑。",
                baseline.display()
            ));
        }
        std::fs::create_dir_all(baseline.parent().expect("基准图必有父目录"))
            .map_err(|e| format!("建基准目录失败: {e}"))?;
        std::fs::copy(&actual, &baseline).map_err(|e| format!("写入基准图失败: {e}"))?;
        eprintln!("L1 已生成基准图: {}", baseline.display());
        return Ok(());
    }

    let report = assert_png_matches(&baseline, &actual, tolerance(), &out_dir)
        .map_err(|e| format!("{model} 比对失败: {e}"))?;
    if !report.passed() && update {
        std::fs::copy(&actual, &baseline).map_err(|e| format!("覆盖基准图失败: {e}"))?;
        eprintln!("L1 基准图已更新: {}", baseline.display());
        return Ok(());
    }
    if !report.passed() {
        return Err(format!(
            "L1 {model} 像素回归失败（基准 {} / 实际 {}）\n{}\n如确认变化是预期内的，用 R3E_UPDATE_BASELINE=1 更新基准图。",
            baseline.display(), actual.display(), report.summary()
        ));
    }
    eprintln!("L1 {model}: OK（bad_ratio={}）", report.bad_ratio);
    Ok(())
}

#[test]
fn l1_khronos_baselines() {
    if env_flag("R3E_VISUAL_REGRESSION") {
        for model in MODELS {
            if let Err(reason) = run_model(model) {
                // 渲染器不可用按跳过处理（无 GPU 的 CI 不能因此变红）
                if reason.contains("渲染器不可用") {
                    eprintln!("L1 {model} 跳过: {reason}");
                    continue;
                }
                panic!("{reason}");
            }
        }
    }
}

/// 纯 CPU 体检：任何 runner 都跑，保证基准图存在、可解码、尺寸正确。
/// 没有它，无 GPU 的 CI 上「跳过」会掩盖基准图被误删/尺寸漂移。
#[test]
fn l1_baselines_present_with_capture_size() {
    for model in MODELS {
        let p = baseline_path(model);
        assert!(
            p.is_file(),
            "L1 基准图缺失: {}\n请用 R3E_UPDATE_BASELINE=1 建档",
            p.display()
        );
        let f = RgbaFrame::load_png(&p).unwrap_or_else(|e| panic!("{} 无法解码: {e}", p.display()));
        assert_eq!(
            (f.width, f.height),
            (CAPTURE_WIDTH, CAPTURE_HEIGHT),
            "{} 尺寸漂移",
            p.display()
        );
    }
}
