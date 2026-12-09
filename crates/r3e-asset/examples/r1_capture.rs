//! R1 全资产截图 + 动画 GIF 抓取工具。
//!
//! 用法：
//!   cargo run -p r3e-asset --example r1_capture -- [--pilot N] [--model NAME]
//!
//! 流程（每个模型）：
//!   1. 找资产：优先 glTF-Binary/*.glb，否则 glTF/*.gltf
//!   2. `--dump-asset` 读 AABB → 算 per-model 相机（中心 + 半径 × margin）
//!   3. 生成临时场景 JSON（1280×720 由 CLI 参数控制）
//!   4. `--capture-frame` 截静态图 → R1/{model}.png
//!   5. 若含动画：多次 `--capture-after N` 截序列帧 → 合成 R1/{model}.gif
//!   6. 写 manifest.json（成功/失败/跳过 + 状态）
//!
//! 产物不入库（用户决策）；目录 screenshots/R1 若不存在自动创建。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use image::codecs::gif::{GifEncoder, Repeat};
use image::{Delay, Frame};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const MARGIN: f32 = 1.55;
const FOV_DEG: f32 = 50.0;
const GIF_FRAMES: u32 = 12;
const GIF_FRAME_STEP: u32 = 4;
const GIF_DELAY_MS: u32 = 100;

#[derive(Debug, Clone, serde::Serialize)]
struct ModelRecord {
    model: String,
    asset: Option<String>,
    status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    aabb: Option<[f32; 6]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    camera: Option<[f32; 7]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gif: Option<String>,
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/r3e-asset 上两级是仓库根")
        .to_path_buf()
}

fn run_r3e(root: &Path, args: &[&str], timeout_secs: u64) -> Result<String, String> {
    // stdout/stderr 直接落临时文件，避免 pipe + try_wait + wait_with_output
    // 在 Windows 上的死锁（84 网格模型输出 1194 行时 pipe 缓冲区满必现）。
    let tmp = std::env::temp_dir().join(format!("r3e_r1_{}.log", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let log_file = fs::File::create(&tmp).map_err(|e| format!("建临时日志失败: {e}"))?;
    let err_file = log_file
        .try_clone()
        .map_err(|e| format!("克隆日志句柄失败: {e}"))?;

    let mut child = Command::new(root.join("target/debug/r3e.exe"))
        .current_dir(root)
        .args(args)
        .stdout(std::process::Stdio::from(log_file))
        .stderr(std::process::Stdio::from(err_file))
        .spawn()
        .map_err(|e| format!("启动 r3e 失败: {e}"))?;

    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if start.elapsed().as_secs() > timeout_secs {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = fs::remove_file(&tmp);
                    return Err(format!("r3e 超时 {timeout_secs}s"));
                }
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(format!("try_wait 失败: {e}"));
            }
        }
    };

    let log = fs::read_to_string(&tmp).unwrap_or_default();
    let _ = fs::remove_file(&tmp);
    match status.code() {
        Some(0) => Ok(log),
        Some(2) => Err("渲染器不可用（无 GPU）".to_string()),
        other => Err(format!(
            "r3e 退出码 {other:?}: {}",
            &log[log.len().min(log.len().saturating_sub(500))..]
        )),
    }
}

/// 从 --dump-asset 输出解析所有网格 AABB 的并集。
fn parse_aabb(log: &str) -> Option<[f32; 6]> {
    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];
    let mut found = false;
    for line in log.lines() {
        let t = line.trim();
        // AABB 行可能带 "尺寸: (...)" 后缀，只取第一个 ')' 之前的部分。
        for (prefix, is_min) in [("AABB min: (", true), ("AABB max: (", false)] {
            if let Some(rest) = t.strip_prefix(prefix) {
                let coords = rest.split(')').next().unwrap_or(rest);
                let nums: Vec<f32> = coords
                    .split(',')
                    .filter_map(|s| s.trim().parse().ok())
                    .collect();
                if nums.len() == 3 {
                    for i in 0..3 {
                        if is_min {
                            min[i] = min[i].min(nums[i]);
                        } else {
                            max[i] = max[i].max(nums[i]);
                        }
                    }
                    found = true;
                }
            }
        }
    }
    if found && min.iter().all(|v| v.is_finite()) && max.iter().all(|v| v.is_finite()) {
        Some([min[0], min[1], min[2], max[0], max[1], max[2]])
    } else {
        None
    }
}

/// dump-asset 输出含 "骨骼表:" 即为蒙皮模型。
fn has_skin(log: &str) -> bool {
    log.contains("骨骼表:")
}

/// 蒙皮模型：相机对准原始 AABB 中心，距离按原始包围球算（不归一化，
/// 因为 --asset 自动 spawn 的模型在原坐标系）。
fn camera_for_skinned(aabb: [f32; 6], back: bool) -> [f32; 7] {
    let cx = (aabb[0] + aabb[3]) / 2.0;
    let cy = (aabb[1] + aabb[4]) / 2.0;
    let cz = (aabb[2] + aabb[5]) / 2.0;
    let sx = aabb[3] - aabb[0];
    let sy = aabb[4] - aabb[1];
    let sz = aabb[5] - aabb[2];
    let max_edge = sx.max(sy).max(sz).max(1e-4);
    // 对角线包围球对细长模型过远（RiggedSimple z=9.15 算出 d=15.9 导致
    // 模型缩成一点）。改用 max_edge * 系数，从斜角看细长模型反而更清楚。
    let d = (max_edge * 0.55).max(1.0);
    let sign = if back { -1.0 } else { 1.0 };
    [
        cx + d * 0.55,
        cy + d * 0.3,
        cz + d * sign,
        cx,
        cy,
        cz,
        FOV_DEG,
    ]
}

fn has_animations(asset: &Path) -> bool {
    let Ok(bytes) = fs::read(asset) else {
        return false;
    };
    if asset.extension().and_then(|e| e.to_str()) == Some("glb") {
        // GLB JSON chunk 在 header(12) + chunk header(8) 之后
        let n = (bytes.len() - 20).min(512 * 1024);
        let chunk = &bytes[20..20 + n];
        return chunk.windows(12).any(|w| w == b"\"animations\"");
    }
    let text = String::from_utf8_lossy(&bytes);
    text.contains("\"animations\"")
}

fn camera_for(aabb: [f32; 6], back: bool) -> [f32; 7] {
    // 模型已归一化到最大边=1。相机距离按包围球半径算；
    // 视线方向选在**最短轴**上，避免细长模型沿视线投影成 tiny 端面
    // （RiggedSimple z 跨 9.15，从 z 看只有一个小截面）。
    let sx = aabb[3] - aabb[0];
    let sy = aabb[4] - aabb[1];
    let sz = aabb[5] - aabb[2];
    let max_edge = sx.max(sy).max(sz).max(1e-6);
    let n = [sx / max_edge, sy / max_edge, sz / max_edge];
    let r = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() / 2.0;
    let half_fov = (FOV_DEG * std::f32::consts::PI / 180.0) / 2.0;
    let d = (r / half_fov.tan() * MARGIN).max(2.0);
    // 找最短轴作为视线方向（该轴投影面积最大）
    let mut min_i = 0;
    for i in 1..3 {
        if n[i] < n[min_i] {
            min_i = i;
        }
    }
    let sign = if back { -1.0 } else { 1.0 };
    let mut pos = [0.0, 0.0, 0.0];
    pos[min_i] = d * sign;
    // 给一点斜角，避免完全正对导致某些单面片被剔除
    pos[(min_i + 1) % 3] += d * 0.25;
    pos[(min_i + 2) % 3] += d * 0.15;
    [pos[0], pos[1], pos[2], 0.0, 0.0, 0.0, FOV_DEG]
}

/// 把 AABB 中心归零、最大边归一到 1 所需的 scale 与平移。
fn normalize_transform(aabb: [f32; 6]) -> ([f32; 3], f32) {
    let cx = (aabb[0] + aabb[3]) / 2.0;
    let cy = (aabb[1] + aabb[4]) / 2.0;
    let cz = (aabb[2] + aabb[5]) / 2.0;
    let max_edge = (aabb[3] - aabb[0])
        .max(aabb[4] - aabb[1])
        .max(aabb[5] - aabb[2])
        .max(1e-6);
    ([cx, cy, cz], 1.0 / max_edge)
}

/// 官方截图是 gif 才生成动画 GIF（如 RecursiveSkeletons 官方是 jpg，
/// 虽然资产带动画但展示为静态图——避免无谓的 12 帧渲染）。
fn official_is_gif(model_dir: &Path) -> bool {
    let path = model_dir.join("metadata.json");
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    v.get("screenshot")
        .and_then(|s| s.as_str())
        .map(|s| s.to_ascii_lowercase().ends_with(".gif"))
        .unwrap_or(false)
}

fn scene_json(
    model: &str,
    asset_rel: &str,
    cam: [f32; 7],
    center: [f32; 3],
    scale: f32,
    skinned: bool,
) -> String {
    let f = |v: f32| format!("{v:.6}");
    // 蒙皮模型不能用 #0 单网格 + 手动变换（会破坏骨架绑定），
    // 必须让 --asset 自动 spawn 整个资产。
    let objects = if skinned {
        String::new()
    } else {
        format!(
            r#"{{ "name": "{model}", "mesh": "asset:{asset_rel}#0", "position": [{}, {}, {}], "scale": [{}, {}, {}] }}"#,
            f(-center[0] * scale),
            f(-center[1] * scale),
            f(-center[2] * scale),
            f(scale),
            f(scale),
            f(scale),
        )
    };
    format!(
        r#"{{
 "name": "R1 {model}",
 "camera": {{ "position": [{}, {}, {}], "target": [{}, {}, {}], "fov": {} }},
 "light": {{ "direction": [0.3, 1.0, 0.4], "color": [1.0, 0.97, 0.94], "intensity": 1.5, "ambient": [0.3, 0.3, 0.34] }},
 "environment": {{ "skyZenith": [0.35,0.45,0.65], "skyHorizon": [0.6,0.62,0.68], "ground": [0.2,0.18,0.16], "intensity": 1.0 }},
 "background": [0.08, 0.1, 0.15, 1.0],
 "objects": [{objects}]
}}"#,
        f(cam[0]),
        f(cam[1]),
        f(cam[2]),
        f(cam[3]),
        f(cam[4]),
        f(cam[5]),
        f(cam[6]),
    )
}

fn make_gif(frames_dir: &Path, model: &str, out: &Path) -> Result<(), String> {
    let mut frames: Vec<image::RgbaImage> = Vec::new();
    for i in 0..GIF_FRAMES {
        let p = frames_dir.join(format!("{model}_{i:03}.png"));
        let img = image::open(&p)
            .map_err(|e| format!("读序列帧失败 {}: {e}", p.display()))?
            .to_rgba8();
        // GIF 通常 256 色，缩放到 640×360 控制体积
        frames.push(image::imageops::resize(
            &img,
            640,
            360,
            image::imageops::FilterType::Lanczos3,
        ));
    }
    let file = fs::File::create(out).map_err(|e| format!("创建 GIF 失败: {e}"))?;
    let mut enc = GifEncoder::new_with_speed(file, 10);
    let _ = enc.set_repeat(Repeat::Infinite);
    for frame in &frames {
        let delay = Delay::from_numer_denom_ms(GIF_DELAY_MS, 1);
        let f = Frame::from_parts(frame.clone(), 0, 0, delay);
        enc.encode_frame(f)
            .map_err(|e| format!("GIF 编码失败: {e}"))?;
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let pilot = args
        .windows(2)
        .find(|w| w[0] == "--pilot")
        .and_then(|w| w[1].parse::<usize>().ok());
    let only = args
        .windows(2)
        .find(|w| w[0] == "--model")
        .map(|w| w[1].clone());

    let root = repo_root();
    let models_dir = root.join("glTF-Sample-Assets/Models");
    let r1 = root.join("glTF-Sample-Assets/screenshot/R1");
    let frames_dir = r1.join("_frames");
    fs::create_dir_all(&r1).expect("创建 R1 目录失败");
    fs::create_dir_all(&frames_dir).expect("创建 _frames 目录失败");

    let mut models: Vec<String> = fs::read_dir(&models_dir)
        .expect("遍历 Models 失败")
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| only.as_ref().map(|m| m == n).unwrap_or(true))
        .collect();
    models.sort();
    if let Some(n) = pilot {
        models.truncate(n);
    }

    let mut records = BTreeMap::new();
    for (idx, model) in models.iter().enumerate() {
        eprintln!("[{}/{}] {}", idx + 1, models.len(), model);
        let dir = models_dir.join(model);
        // 1. 找资产：优先 glb，否则 gltf
        let glb = fs::read_dir(dir.join("glTF-Binary")).ok().and_then(|rd| {
            rd.filter_map(|e| e.ok())
                .find(|e| e.path().extension().and_then(|x| x.to_str()) == Some("glb"))
                .map(|e| e.path())
        });
        let gltf = fs::read_dir(dir.join("glTF")).ok().and_then(|rd| {
            rd.filter_map(|e| e.ok())
                .find(|e| e.path().extension().and_then(|x| x.to_str()) == Some("gltf"))
                .map(|e| e.path())
        });
        let Some(asset) = glb.or(gltf) else {
            records.insert(
                model.clone(),
                ModelRecord {
                    model: model.clone(),
                    asset: None,
                    status: "skipped: no asset".into(),
                    note: Some("无 glb 也无 gltf".into()),
                    aabb: None,
                    camera: None,
                    gif: None,
                },
            );
            continue;
        };
        let asset_rel = asset
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let asset_arg = asset_rel.as_str();

        // 2. dump-asset 读 AABB
        let dump = run_r3e(&root, &["--dump-asset", asset_arg], 60);
        let skinned = dump.as_ref().map(|l| has_skin(l)).unwrap_or(false);
        let (aabb, cam) = match dump.as_ref().ok().and_then(|l| parse_aabb(l)) {
            Some(a) => {
                let c = if skinned {
                    camera_for_skinned(a, false)
                } else {
                    camera_for(a, false)
                };
                (a, c)
            }
            None => {
                records.insert(
                    model.clone(),
                    ModelRecord {
                        model: model.clone(),
                        asset: Some(asset_rel),
                        status: "failed: aabb".into(),
                        note: Some(format!("dump-asset 失败或无 AABB: {:?}", dump.err())),
                        aabb: None,
                        camera: None,
                        gif: None,
                    },
                );
                continue;
            }
        };

        // 3. 生成场景
        let (center, scale) = normalize_transform(aabb);
        let scene_path = frames_dir.join(format!("_scene_{model}.json"));
        if fs::write(
            &scene_path,
            scene_json(model, asset_arg, cam, center, scale, skinned),
        )
        .is_err()
        {
            records.insert(
                model.clone(),
                ModelRecord {
                    model: model.clone(),
                    asset: Some(asset_rel),
                    status: "failed: scene".into(),
                    note: Some("写场景失败".into()),
                    aabb: Some(aabb),
                    camera: Some(cam),
                    gif: None,
                },
            );
            continue;
        }
        let scene_rel = scene_path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");

        // 4. 静态截图
        let png = r1.join(format!("{model}.png"));
        let _ = fs::remove_file(&png);
        let size = format!("{}x{}", WIDTH, HEIGHT);
        let cap = run_r3e(
            &root,
            &[
                &scene_rel,
                "assets/quality/stage3/pbr_noop.rhai",
                "--asset",
                asset_arg,
                "--window-size",
                &size,
                "--capture-frame",
                &png.to_string_lossy(),
                "--capture-after",
                "3",
            ],
            120,
        );
        let png_ok =
            |p: &Path| p.is_file() && fs::metadata(p).map(|m| m.len() > 25000).unwrap_or(false);
        let mut png_ok_flag = cap.is_ok() && png_ok(&png);
        let mut note = if png_ok_flag {
            None
        } else {
            eprintln!(
                "  静态图失败: skinned={} cam={:?} cap_err={:?} size={:?}",
                skinned,
                cam,
                cap.as_ref().err(),
                fs::metadata(&png).ok().map(|m| m.len())
            );
            cap.err()
                .or_else(|| Some("截图过小或缺失（疑似空白）".into()))
        };

        // Fallback：正面空白时（平面模型背面剔除），翻到 -z 侧重试一次。
        if !png_ok_flag {
            let back_cam = if skinned {
                camera_for_skinned(aabb, true)
            } else {
                camera_for(aabb, true)
            };
            let back_scene = frames_dir.join(format!("_scene_back_{model}.json"));
            if fs::write(
                &back_scene,
                scene_json(model, asset_arg, back_cam, center, scale, skinned),
            )
            .is_ok()
            {
                let back_rel = back_scene
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let retry = run_r3e(
                    &root,
                    &[
                        &back_rel,
                        "assets/quality/stage3/pbr_noop.rhai",
                        "--asset",
                        asset_arg,
                        "--window-size",
                        &size,
                        "--capture-frame",
                        &png.to_string_lossy(),
                        "--capture-after",
                        "3",
                    ],
                    120,
                );
                if retry.is_ok() && png_ok(&png) {
                    png_ok_flag = true;
                    note = Some("使用背面相机（平面模型正面被剔除）".into());
                }
                let _ = fs::remove_file(&back_scene);
            }
        }

        // 5. 动画 GIF
        let mut gif_name = None;
        if has_animations(&asset) && official_is_gif(&dir) {
            let mut ok = true;
            for i in 0..GIF_FRAMES {
                let frame = frames_dir.join(format!("{model}_{i:03}.png"));
                let _ = fs::remove_file(&frame);
                let after = (3 + i * GIF_FRAME_STEP + 1).to_string();
                let r = run_r3e(
                    &root,
                    &[
                        &scene_rel,
                        "assets/quality/stage3/pbr_noop.rhai",
                        "--asset",
                        asset_arg,
                        "--window-size",
                        "640x360",
                        "--capture-frame",
                        &frame.to_string_lossy(),
                        "--capture-after",
                        &after,
                    ],
                    120,
                );
                let frame_ok = frame.is_file()
                    && fs::metadata(&frame)
                        .map(|m| m.len() > 15000)
                        .unwrap_or(false);
                if r.is_err() || !frame_ok {
                    eprintln!(
                        "  GIF 帧 {i} 失败: run={:?} frame_ok={} size={:?}",
                        r.as_ref().err(),
                        frame_ok,
                        fs::metadata(&frame).ok().map(|m| m.len())
                    );
                    ok = false;
                    break;
                }
            }
            if ok {
                let gif = r1.join(format!("{model}.gif"));
                match make_gif(&frames_dir, model, &gif) {
                    Ok(()) => gif_name = Some(format!("{model}.gif")),
                    Err(e) => note = Some(format!("GIF 合成失败: {e}")),
                }
            } else {
                note = Some("动画序列帧抓取失败".into());
            }
            // 清理序列帧（不入库）
            for i in 0..GIF_FRAMES {
                let _ = fs::remove_file(frames_dir.join(format!("{model}_{i:03}.png")));
            }
        }
        let _ = fs::remove_file(&scene_path);
        if !png_ok_flag {
            // 失败项不留空白 PNG，避免与成功产物混淆。
            let _ = fs::remove_file(&png);
        }

        records.insert(
            model.clone(),
            ModelRecord {
                model: model.clone(),
                asset: Some(asset_rel),
                status: if png_ok_flag {
                    "success".into()
                } else {
                    "failed: screenshot".into()
                },
                note,
                aabb: Some(aabb),
                camera: Some(cam),
                gif: gif_name,
            },
        );
    }

    let manifest = r1.join("_manifest.json");
    let json = serde_json::to_string_pretty(&records.values().collect::<Vec<_>>()).unwrap();
    if fs::write(&manifest, json).is_err() {
        eprintln!("写 manifest 失败");
    }
    let success = records.values().filter(|r| r.status == "success").count();
    let gifs = records.values().filter(|r| r.gif.is_some()).count();
    let failed = records
        .values()
        .filter(|r| r.status.starts_with("failed"))
        .count();
    let skipped = records
        .values()
        .filter(|r| r.status.starts_with("skipped"))
        .count();
    eprintln!("\n=== R1 抓取完成 ===");
    eprintln!(
        "总计 {} | 成功 {} | GIF {} | 失败 {} | 跳过 {}",
        records.len(),
        success,
        gifs,
        failed,
        skipped
    );
    eprintln!("产物目录: {}", r1.display());
}

// 需要 serde/serde_json：r3e-asset 已有 serde 吗？见 Cargo.toml
