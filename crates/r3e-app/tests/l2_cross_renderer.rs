//! L2 跨渲染器视觉对齐：引擎截图的宽松特征回归（**需要 GPU，默认跳过**）。
//!
//! 与 L1 逐像素回归的分工：
//! - L1 比「引擎当前 vs 引擎自己的像素基线」，严格 pixelmatch，防任意画面改动；
//! - L2 比「引擎当前 vs 引擎自己的宽松特征基线」，只抓大回归（模型消失 / 变黑 /
//!   构图大变 / 材质整体失效），容忍驱动精度与非确定性带来的小抖动。
//!
//! 参考图来自 `glTF-Sample-Assets` 官方 screenshot。官方图用 Khronos PBR Neutral +
//! Cannon_Exterior 环境 + fit-to-scene 相机，与本引擎口径不同，**逐像素必红**，
//! 故只把官方图作为构图参考（场景已按官方主体占比调过相机），不纳入断言。
//!
//! 三道闸门与 L1 一致：
//! 1. `R3E_VISUAL_REGRESSION=1` 才真正跑；
//! 2. 进程退出码 2 = 渲染器不可用，按跳过处理；
//! 3. 特征基线缺失/漂移超阈值时报错。

use std::path::{Path, PathBuf};
use std::process::Command;

use r3e_asset::visual_metrics::{features, load_any, VisualFeatures};

const CAPTURE_WIDTH: u32 = 640;
const CAPTURE_HEIGHT: u32 = 360;
const CAPTURE_AFTER_FRAME: u32 = 3;

/// 宽松阈值：抓大回归，容忍小抖动。
const MEAN_COLOR_DIST_LIMIT: f32 = 10.0;
const MEAN_LUMA_DELTA_LIMIT: f32 = 6.0;
const EDGE_DENSITY_DELTA_LIMIT: f32 = 0.03;

struct Golden {
    model: &'static str,
    /// 官方构图参考图（仅文档用途，不参与断言）。
    official: &'static str,
    mean_color: [f32; 3],
    mean_luma: f32,
    edge_density: f32,
}

const GOLDENS: &[Golden] = &[
    Golden {
        model: "AnisotropyBarnLamp",
        official: "Models/AnisotropyBarnLamp/screenshot/screenshot_Large.jpg",
        mean_color: [80.95182, 88.95269, 107.16232],
        mean_luma: 88.5654,
        edge_density: 0.036281,
    },
    Golden {
        model: "ClearCoatCarPaint",
        official: "Models/ClearCoatCarPaint/screenshot/screenshot_large.jpg",
        mean_color: [92.458336, 77.08724, 91.95052],
        mean_luma: 81.4276,
        edge_density: 0.092063,
    },
    Golden {
        model: "TransmissionRoughnessTest",
        official: "Models/TransmissionRoughnessTest/screenshot/screenshot-large.png",
        mean_color: [85.436195, 94.07509, 112.44141],
        mean_luma: 93.5636,
        edge_density: 0.128798,
    },
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/r3e-app 的上两级就是仓库根")
        .to_path_buf()
}

fn artifacts_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("l2-regression")
}

fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .map(|value| matches!(value.trim(), "1" | "true" | "TRUE" | "yes"))
        .unwrap_or(false)
}

/// 与 golden 的三个标量指标差（L2 不比逐像素，故不用 downsampled_mae）。
fn feature_dist(a: &VisualFeatures, g: &Golden) -> (f32, f32, f32) {
    let mean_color_dist = {
        let dr = a.mean_color[0] - g.mean_color[0];
        let dg = a.mean_color[1] - g.mean_color[1];
        let db = a.mean_color[2] - g.mean_color[2];
        (dr * dr + dg * dg + db * db).sqrt()
    };
    (
        mean_color_dist,
        (a.mean_luma - g.mean_luma).abs(),
        (a.edge_density - g.edge_density).abs(),
    )
}

fn run_model(g: &Golden) -> Result<(), String> {
    let root = repo_root();
    let scene = root
        .join("assets/regression/l2")
        .join(format!("{}.json", g.model));
    let glb = format!(
        "glTF-Sample-Assets/Models/{}/glTF-Binary/{}.glb",
        g.model, g.model
    );
    if !scene.is_file() || !root.join(&glb).is_file() {
        return Err(format!("场景或 glb 缺失: {} / {glb}", scene.display()));
    }
    // 官方参考图应存在（构图参考），缺失属资产问题。
    let official = root.join("glTF-Sample-Assets").join(g.official);
    if !official.is_file() {
        return Err(format!("官方参考图缺失: {}", official.display()));
    }

    let out_dir = artifacts_dir();
    std::fs::create_dir_all(&out_dir).map_err(|e| format!("建产物目录失败: {e}"))?;
    let actual = out_dir.join(format!("l2_{}.png", g.model));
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
    let _ = std::fs::write(out_dir.join(format!("l2_{}.log", g.model)), &log);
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

    let frame = load_any(&actual).map_err(|e| format!("{} 截图解码失败: {e:?}", g.model))?;
    let f = features(&frame);
    let (color_dist, luma_delta, edge_delta) = feature_dist(&f, g);
    eprintln!(
        "L2 {}: color_dist={:.2} luma_delta={:.2} edge_delta={:.4}",
        g.model, color_dist, luma_delta, edge_delta
    );
    assert!(
        color_dist < MEAN_COLOR_DIST_LIMIT,
        "{} 平均色偏离 golden 过远: {:.2} >= {:.2}",
        g.model,
        color_dist,
        MEAN_COLOR_DIST_LIMIT
    );
    assert!(
        luma_delta < MEAN_LUMA_DELTA_LIMIT,
        "{} 平均亮度偏离 golden 过远: {:.2} >= {:.2}",
        g.model,
        luma_delta,
        MEAN_LUMA_DELTA_LIMIT
    );
    assert!(
        edge_delta < EDGE_DENSITY_DELTA_LIMIT,
        "{} 边缘密度偏离 golden 过远: {:.4} >= {:.4}（模型可能消失/构图大变）",
        g.model,
        edge_delta,
        EDGE_DENSITY_DELTA_LIMIT
    );
    Ok(())
}

#[test]
fn l2_cross_renderer_loose_metrics() {
    if !env_flag("R3E_VISUAL_REGRESSION") {
        eprintln!("L2 跳过：需设 R3E_VISUAL_REGRESSION=1");
        return;
    }
    let mut skipped = Vec::new();
    let mut failed = Vec::new();
    for g in GOLDENS {
        match run_model(g) {
            Ok(()) => {}
            Err(e) if e.contains("渲染器不可用") => skipped.push(e),
            Err(e) => failed.push(format!("{}: {e}", g.model)),
        }
    }
    if !skipped.is_empty() {
        eprintln!("L2 跳过 {} 个（GPU 不可用）", skipped.len());
    }
    assert!(failed.is_empty(), "L2 失败:\n{}", failed.join("\n"));
}
