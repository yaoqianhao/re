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

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "r1_modules/geom.rs"]
mod r1_geom;
#[path = "r1_modules/parallel.rs"]
mod r1_parallel;
use r1_geom::*;

use image::codecs::gif::{GifEncoder, Repeat};
use image::{Delay, Frame};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const GIF_FRAMES: u32 = 12;
const GIF_DELAY_MS: u32 = 100;

#[derive(Debug, Clone, serde::Serialize)]
struct ModelRecord {
    model: String,
    /// 格式变体名（glTF / glTF-Binary / glTF-Draco / glTF-Embedded ...）。
    /// 单变体模型为 None；逐变体回归时为 Some。
    #[serde(skip_serializing_if = "Option::is_none")]
    variant: Option<String>,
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

/// 截图「有内容」判定：拿四角当背景色，统计明显偏离背景的像素占比。
///
/// 早先用 PNG 字节数（>25KB）当空白判据，对内容少的模型会误判：`UnlitTest`
/// 只有 24 个不发光小球，1280×720 的 PNG 压缩后 23KB，被判成「空白」，
/// 于是明明抓帧成功却记为失败。改成直接看像素后，空白图命中率是 0，
/// 稀疏内容只要占 0.15% 就不会被误杀。
fn frame_has_content(png: &Path) -> bool {
    let Ok(img) = image::open(png) else {
        return false;
    };
    let img = img.to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return false;
    }
    // 四角差异大 ⇒ 画面没有纯色背景（模型铺满视图），直接算有内容。
    let c0 = img.get_pixel(0, 0);
    let c1 = img.get_pixel(w - 1, h - 1);
    let corner_delta: u32 = (0..3).map(|k| c0[k].abs_diff(c1[k]) as u32).sum();
    if corner_delta > 36 {
        return true;
    }
    let mut bg = [0u32; 3];
    for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
        let p = img.get_pixel(x, y);
        for k in 0..3 {
            bg[k] += p[k] as u32;
        }
    }
    let bg = bg.map(|v| v / 4);
    let mut hit = 0usize;
    let mut total = 0usize;
    // 隔像素抽样：判「有没有内容」不需要全量，速度更关键。
    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2) {
            let p = img.get_pixel(x, y);
            let d: i32 = (0..3).map(|k| (p[k] as i32 - bg[k] as i32).abs()).sum();
            if d > 24 {
                hit += 1;
            }
            total += 1;
        }
    }
    total > 0 && (hit as f32) / (total as f32) > 0.0015
}

fn run_r3e(root: &Path, args: &[&str], timeout_secs: u64) -> Result<String, String> {
    // stdout/stderr 直接落临时文件，避免 pipe + try_wait + wait_with_output
    // 在 Windows 上的死锁（84 网格模型输出 1194 行时 pipe 缓冲区满必现）。
    // 并行抓帧时同一进程内多个线程同时调用，文件名必须唯一（不能用 PID）。
    static LOG_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = LOG_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("r3e_r1_{}_{seq}.log", std::process::id()));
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
        other => {
            // 按字节切尾部会切进 UTF-8 多字节字符中间（中文日志必现 panic），
            // 用 char_indices 回退到安全边界。
            let tail_start = log.len().saturating_sub(500);
            let safe_start = log
                .char_indices()
                .map(|(i, _)| i)
                .find(|&i| i >= tail_start)
                .unwrap_or(log.len());
            Err(format!("r3e 退出码 {other:?}: {}", &log[safe_start..]))
        }
    }
}

/// 从 --dump-asset 输出解析所有网格 AABB 的并集。
/// 固定仿真步长（秒）：让回归抓帧的动画相位与墙钟负载无关。
const FIXED_DT: f32 = 1.0 / 60.0;

/// 从 `--dump-asset` 报告读动画时长（取最长片段）。无动画返回 None。
/// 相机：资产已被场景 assets 段归一化（中心归零、最大边=1），
/// 视线沿最短轴（投影面积最大），轻微斜角避免单面剔除。
/// 把 AABB 中心归零、最大边归一到 1 所需的 scale 与平移。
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

fn official_is_gif(model_dir: &Path) -> bool {
    let path = model_dir.join("metadata.json");
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    let metadata_gif = v
        .get("screenshot")
        .and_then(|s| s.as_str())
        .map(|s| s.to_ascii_lowercase().ends_with(".gif"))
        .unwrap_or(false);
    if metadata_gif {
        return true;
    }
    // 有些模型 metadata 指向 jpg，但官方在 screenshot/ 另放了动画 GIF
    // （如 PotOfCoalsAnimationPointer.gif）。配合调用处的 has_animations
    // 守卫，不会把纯静态模型的说明动图误判为动画。
    fs::read_dir(model_dir.join("screenshot"))
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .any(|e| {
            e.path()
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| x.eq_ignore_ascii_case("gif"))
        })
}

fn scene_json(
    model: &str,
    asset_rel: &str,
    cam: [f32; 7],
    center: [f32; 3],
    scale: f32,
    skinned: bool,
    anim_time: Option<f32>,
) -> String {
    let f = |v: f32| format!("{v:.6}");
    // 阶段 A4：用场景 assets 段整体归一化 + spawn 全部网格。
    // 相机基于归一化后的 AABB（最大边=1），避免极小/极大尺度模型被裁剪。
    let asset_abs = std::fs::canonicalize(asset_rel)
        .map(|p| {
            // Windows canonicalize 返回 \\?\ 长路径前缀；r3e 的资产路径解析不认它，
            // 会导致 mesh provider 用不同 asset id、材质查找回退默认（emissive 全丢）。
            let s = p.to_string_lossy().replace('\\', "/");
            s.strip_prefix("//?/").unwrap_or(&s).to_string()
        })
        .unwrap_or_else(|_| asset_rel.to_string());
    // GIF 抓帧用 anim.time 直接跳相位并冻结（play=false）：
    // 每帧独立场景、固定 capture-after 3，避免长动画逐帧推进导致的巨量渲染。
    let anim = anim_time
        .map(|t| format!(r#", "anim": {{ "time": {}, "play": false }}"#, f(t)))
        .unwrap_or_default();
    let assets = format!(
        r#"{{ "path": "{asset_abs}", "scale": [{}, {}, {}], "position": [{}, {}, {}], "spawn": true{anim} }}"#,
        f(scale),
        f(scale),
        f(scale),
        f(-center[0] * scale),
        f(-center[1] * scale),
        f(-center[2] * scale),
    );
    format!(
        r#"{{
 "name": "R1 {model}",
 "camera": {{ "position": [{}, {}, {}], "target": [{}, {}, {}], "fov": {}, "up": {} }},
 "light": {{ "direction": [0.3, 1.0, 0.4], "color": [1.0, 0.97, 0.94], "intensity": 1.5, "ambient": [0.3, 0.3, 0.34] }},
 "environment": {{ "skyZenith": [0.35,0.45,0.65], "skyHorizon": [0.6,0.62,0.68], "ground": [0.2,0.18,0.16], "intensity": 1.0 }},
 "background": [0.08, 0.1, 0.15, 1.0],
 "assets": [{assets}],
 "objects": []
}}"#,
        f(cam[0]),
        f(cam[1]),
        f(cam[2]),
        f(cam[3]),
        f(cam[4]),
        f(cam[5]),
        f(cam[6]),
        camera_up(cam, skinned),
    )
}

/// 视线沿 Y 时 lookAt 的 up(+Y) 会退化 → 画面旋转（Z-up 人形模型躺倒）。
/// 此时改用 +Z 作 up，让画面垂直方向对齐模型高度轴。
fn make_gif(frames_dir: &Path, model: &str, out: &Path, delay_ms: u32) -> Result<(), String> {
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
        let delay = Delay::from_numer_denom_ms(delay_ms, 1);
        let f = Frame::from_parts(frame.clone(), 0, 0, delay);
        enc.encode_frame(f)
            .map_err(|e| format!("GIF 编码失败: {e}"))?;
    }
    Ok(())
}

/// 列出模型目录下所有含 gltf/glb 的格式变体子目录名（排除 screenshot）。
fn discover_variants(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .ok()
        .into_iter()
        .flat_map(|rd| rd.filter_map(|e| e.ok()))
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if name == "screenshot" || find_asset_in(&e.path()).is_none() {
                return None;
            }
            Some(name)
        })
        .collect();
    out.sort();
    out
}

/// 在变体目录里找第一个 .glb 或 .gltf。
fn find_asset_in(dir: &Path) -> Option<PathBuf> {
    let rd = fs::read_dir(dir).ok()?;
    let mut entries: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            matches!(
                p.extension().and_then(|x| x.to_str()),
                Some("glb") | Some("gltf")
            )
        })
        .collect();
    entries.sort();
    // glb 优先（与旧口径一致）
    let glb = entries
        .iter()
        .find(|p| p.extension().and_then(|x| x.to_str()) == Some("glb"))
        .cloned();
    glb.or_else(|| entries.into_iter().next())
}

/// 从 dump 日志/错误里提取可读的失败根因（用于 manifest note）。
fn failure_reason(dump: Option<&str>, err: &str) -> String {
    let text = format!("{}\n{}", dump.unwrap_or(""), err);
    let known = [
        (
            "KHR_draco_mesh_compression",
            "Draco 解码失败（阶段 D3 已接入，见 gltf_draco.rs）",
        ),
        ("data:application", "data URI 内嵌缓冲未支持"),
        ("没有可用的顶点或索引", "内嵌缓冲为空导致顶点缺失"),
        ("Unsupported extension", "扩展不支持"),
        ("Missing data", "accessor 缺 bufferView"),
    ];
    for (needle, desc) in known {
        if text.contains(needle) {
            return desc.to_string();
        }
    }
    format!("dump-asset 失败: {err}")
}

/// 抓取单个模型 × 单格式变体的截图 / GIF，返回一条记录。
fn capture_variant(
    root: &Path,
    models_dir: &Path,
    r1: &Path,
    frames_dir: &Path,
    model: &str,
    variant: &str,
    progress: (usize, usize),
) -> ModelRecord {
    eprintln!("[{}/{}] {}/{}", progress.0, progress.1, model, variant);
    let dir = models_dir.join(model);
    // 1. 找资产：在指定格式变体目录里找 glb/gltf
    let vdir = dir.join(variant);
    let asset = find_asset_in(&vdir);
    let Some(asset) = asset else {
        return ModelRecord {
            model: model.to_string(),
            variant: Some(variant.to_string()),
            asset: None,
            status: "skipped: no asset".into(),
            note: Some("无 glb 也无 gltf".into()),
            aabb: None,
            camera: None,
            gif: None,
        };
    };
    let label = format!("{model}_{variant}");
    let asset_rel = asset
        .strip_prefix(root)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    let asset_arg = asset_rel.as_str();

    // 2. dump-asset 读 AABB
    let dump = run_r3e(root, &["--dump-asset", asset_arg], 60);
    let skinned = dump
        .as_ref()
        .map(|l| l.contains("骨骼表:"))
        .unwrap_or(false);
    let (aabb, cam) = match dump.as_ref().ok().and_then(|l| parse_aabb(l)) {
        Some(a) => {
            let (c, sc) = normalize_transform(a);
            let norm = [
                (a[0] - c[0]) * sc,
                (a[1] - c[1]) * sc,
                (a[2] - c[2]) * sc,
                (a[3] - c[0]) * sc,
                (a[4] - c[1]) * sc,
                (a[5] - c[2]) * sc,
            ];
            (a, camera_for_model(norm, false))
        }
        None => {
            return ModelRecord {
                model: model.to_string(),
                variant: Some(variant.to_string()),
                asset: Some(asset_rel),
                status: "failed: aabb".into(),
                note: Some({
                    let err_text = format!("{:?}", dump.as_ref().err());
                    failure_reason(dump.as_ref().ok().map(|s| s.as_str()), &err_text)
                }),
                aabb: None,
                camera: None,
                gif: None,
            };
        }
    };

    // 3. 生成场景
    let (center, scale) = normalize_transform(aabb);
    let scene_path = frames_dir.join(format!("_scene_{label}.json"));
    if fs::write(
        &scene_path,
        scene_json(&label, asset_arg, cam, center, scale, skinned, None),
    )
    .is_err()
    {
        return ModelRecord {
            model: model.to_string(),
            variant: Some(variant.to_string()),
            asset: Some(asset_rel),
            status: "failed: scene".into(),
            note: Some("写场景失败".into()),
            aabb: Some(aabb),
            camera: Some(cam),
            gif: None,
        };
    }
    let scene_rel = scene_path
        .strip_prefix(root)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");

    // 4. 静态截图。gif_scene_rel 记录 GIF 该用哪个场景：
    // 平面/薄片模型正面被剔除时会走背面 fallback，GIF 必须同步用背面场景，
    // 否则动画帧全空白（静态图靠 fallback 成功、GIF 却用正面场景的坑）。
    let mut gif_scene_rel = scene_rel.clone();
    let mut gif_cam = cam;
    let model_out = r1.join(model);
    let _ = fs::create_dir_all(&model_out);
    let png = model_out.join(format!("{label}.png"));
    let _ = fs::remove_file(&png);
    let size = format!("{}x{}", WIDTH, HEIGHT);
    let cap = run_r3e(
        root,
        &[
            &scene_rel,
            "assets/quality/stage3/pbr_noop.rhai",
            "--window-size",
            &size,
            "--capture-frame",
            &png.to_string_lossy(),
            "--capture-after",
            "3",
        ],
        120,
    );
    let png_ok = |p: &Path| p.is_file() && frame_has_content(p);
    let mut png_ok_flag = cap.is_ok() && png_ok(&png);
    let mut note = if png_ok_flag {
        None
    } else {
        eprintln!(
            "  静态图失败: cam={:?} cap_err={:?} size={:?}",
            cam,
            cap.as_ref().err(),
            fs::metadata(&png).ok().map(|m| m.len())
        );
        cap.err()
            .or_else(|| Some("截图过小或缺失（疑似空白）".into()))
    };

    // Fallback：正面空白时（平面模型背面剔除），翻到 -z 侧重试一次。
    if !png_ok_flag {
        let (c, sc) = normalize_transform(aabb);
        let norm = [
            (aabb[0] - c[0]) * sc,
            (aabb[1] - c[1]) * sc,
            (aabb[2] - c[2]) * sc,
            (aabb[3] - c[0]) * sc,
            (aabb[4] - c[1]) * sc,
            (aabb[5] - c[2]) * sc,
        ];
        let back_cam = camera_for_model(norm, true);
        let back_scene = frames_dir.join(format!("_scene_back_{label}.json"));
        if fs::write(
            &back_scene,
            scene_json(model, asset_arg, back_cam, center, scale, skinned, None),
        )
        .is_ok()
        {
            let back_rel = back_scene
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let retry = run_r3e(
                root,
                &[
                    &back_rel,
                    "assets/quality/stage3/pbr_noop.rhai",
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
                // GIF 也用背面场景，且此时不能删——后面 GIF 抓取还要读它。
                gif_scene_rel = back_rel.clone();
                gif_cam = back_cam;
            } else {
                let _ = fs::remove_file(&back_scene);
            }
        }
    }

    // 5. 动画 GIF
    let mut gif_name = None;
    if has_animations(&asset) && official_is_gif(&dir) {
        // 每帧用 anim.time 直接跳到目标相位并冻结（play=false），固定抓第 3 帧。
        // 不再逐帧推进到越来越大的 after —— 那是全量 17→41 分钟的根源。
        let duration = dump.as_ref().ok().and_then(|d| parse_anim_duration(d));
        let gif_delay_ms = duration
            .map(|d| ((d / GIF_FRAMES as f32) * 1000.0).round() as u32)
            .unwrap_or(GIF_DELAY_MS);
        let mut ok = true;
        for i in 0..GIF_FRAMES {
            let frame = frames_dir.join(format!("{label}_{i:03}.png"));
            let _ = fs::remove_file(&frame);
            // 有时长则按周期等分相位并冻结；无时长回退原场景（仍能抓首帧）。
            let scene_for_frame: std::borrow::Cow<str> = if let Some(d) = duration {
                let t = d * i as f32 / GIF_FRAMES as f32;
                let p = frames_dir.join(format!("_scene_gif_{label}_{i:03}.json"));
                if fs::write(
                    &p,
                    scene_json(&label, asset_arg, gif_cam, center, scale, skinned, Some(t)),
                )
                .is_err()
                {
                    ok = false;
                    break;
                }
                std::borrow::Cow::Owned(p.to_string_lossy().into_owned())
            } else {
                std::borrow::Cow::Borrowed(gif_scene_rel.as_str())
            };
            let r = run_r3e(
                root,
                &[
                    &scene_for_frame,
                    "assets/quality/stage3/pbr_noop.rhai",
                    "--window-size",
                    "640x360",
                    "--capture-frame",
                    &frame.to_string_lossy(),
                    "--capture-after",
                    "3",
                    "--fixed-dt",
                    &format!("{FIXED_DT:.8}"),
                ],
                120,
            );
            // GIF 帧是 640x360（静态图 1280x720），同样按像素判空白。
            let frame_ok = frame.is_file() && frame_has_content(&frame);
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
            let gif = model_out.join(format!("{label}.gif"));
            match make_gif(frames_dir, &label, &gif, gif_delay_ms) {
                Ok(()) => gif_name = Some(format!("{label}.gif")),
                Err(e) => note = Some(format!("GIF 合成失败: {e}")),
            }
        } else {
            note = Some("动画序列帧抓取失败".into());
        }
        // 清理序列帧与逐帧场景（不入库）
        for i in 0..GIF_FRAMES {
            let _ = fs::remove_file(frames_dir.join(format!("{label}_{i:03}.png")));
            let _ = fs::remove_file(frames_dir.join(format!("_scene_gif_{label}_{i:03}.json")));
        }
    }
    let _ = fs::remove_file(&scene_path);
    let _ = fs::remove_file(frames_dir.join(format!("_scene_back_{label}.json")));
    if !png_ok_flag {
        // 失败项不留空白 PNG，避免与成功产物混淆。
        let _ = fs::remove_file(&png);
    }

    ModelRecord {
        model: model.to_string(),
        variant: Some(variant.to_string()),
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
    }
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

    // 并行抓帧：CPU 侧导入可重叠，GPU 渲染串行化——并发度取 min(核数, 4)。
    let jobs: Vec<(String, String)> = models
        .iter()
        .flat_map(|m| {
            discover_variants(&models_dir.join(m))
                .into_iter()
                .map(|v| (m.clone(), v))
        })
        .collect();
    let parallel = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(4);
    let mut records = r1_parallel::run_parallel(jobs, parallel, |model, variant, progress| {
        capture_variant(
            &root,
            &models_dir,
            &r1,
            &frames_dir,
            model,
            variant,
            progress,
        )
    });
    // 无变体模型补 skipped 记录
    for model in &models {
        if discover_variants(&models_dir.join(model)).is_empty() {
            records.insert(
                format!("{model}::none"),
                ModelRecord {
                    model: model.clone(),
                    variant: None,
                    asset: None,
                    status: "skipped: no asset".into(),
                    note: Some("无任何格式变体资产".into()),
                    aabb: None,
                    camera: None,
                    gif: None,
                },
            );
        }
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
