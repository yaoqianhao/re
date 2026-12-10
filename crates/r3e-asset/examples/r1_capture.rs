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
fn parse_anim_duration(log: &str) -> Option<f32> {
    let mut max_dur = 0.0_f32;
    let mut found = false;
    for line in log.lines() {
        let t = line.trim();
        // 只认动画表行：`"Cube Animation"  3.00s  1 条轨道 / 181 关键帧`。
        // 日志里其它 "2.50s"（颜色轨道）不是节点动画时长，不能混进来。
        if !t.contains("条轨道") {
            continue;
        }
        for tok in t.split_whitespace() {
            if let Some(num) = tok.strip_suffix('s') {
                if let Ok(v) = num.parse::<f32>() {
                    if v > 0.0 {
                        max_dur = max_dur.max(v);
                        found = true;
                    }
                }
            }
        }
    }
    found.then_some(max_dur)
}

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

/// 相机：资产已被场景 assets 段归一化（中心归零、最大边=1），
/// 视线沿最短轴（投影面积最大），轻微斜角避免单面剔除。
fn camera_for_model(aabb: [f32; 6], back: bool) -> [f32; 7] {
    let cx = (aabb[0] + aabb[3]) / 2.0;
    let cy = (aabb[1] + aabb[4]) / 2.0;
    let cz = (aabb[2] + aabb[5]) / 2.0;
    let size = [aabb[3] - aabb[0], aabb[4] - aabb[1], aabb[5] - aabb[2]];
    let min_edge = size.iter().cloned().fold(f32::INFINITY, f32::min);
    let max_edge = size.iter().cloned().fold(0.0_f32, f32::max);
    let near_cubic = max_edge / min_edge.max(1e-4) < 1.35;
    let mut axis = 0;
    for (i, v) in size.iter().enumerate().skip(1) {
        if *v < size[axis] {
            axis = i;
        }
    }
    let mut proj = 0.0_f32;
    for (i, v) in size.iter().enumerate() {
        if i != axis {
            proj = proj.max(*v);
        }
    }
    proj = proj.max(1e-4);
    let half_fov = (FOV_DEG * std::f32::consts::PI / 180.0) / 2.0;
    let d = (proj / (2.0 * half_fov.tan()) * MARGIN).max(1.2);
    let sign = if back { -1.0 } else { 1.0 };
    let mut pos = [cx, cy, cz];
    if near_cubic {
        // 接近立方体：经典 3/4 视角（与官方 snapshot 一致）；
        // 三轴相近时"最短轴"方向任意，俯视会丢失轮廓。
        pos[0] += d * 0.55 * sign;
        pos[1] += d * 0.35;
        pos[2] += d * 0.85 * sign;
    } else {
        // 扁平/细长模型：沿最短轴看，投影面积最大。
        pos[axis] += d * sign;
        pos[(axis + 1) % 3] += d * 0.12;
        pos[(axis + 2) % 3] += d * 0.08;
    }
    [pos[0], pos[1], pos[2], cx, cy, cz, FOV_DEG]
}

/// 把 AABB 中心归零、最大边归一到 1 所需的 scale 与平移。
fn normalize_transform(aabb: [f32; 6]) -> ([f32; 3], f32) {
    let cx = (aabb[0] + aabb[3]) / 2.0;
    let cy = (aabb[1] + aabb[4]) / 2.0;
    let cz = (aabb[2] + aabb[5]) / 2.0;
    let max_edge = (aabb[3] - aabb[0])
        .max(aabb[4] - aabb[1])
        .max(aabb[5] - aabb[2])
        .max(1e-4);
    ([cx, cy, cz], 1.0 / max_edge)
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
    anim_time: Option<f32>,
) -> String {
    let f = |v: f32| format!("{v:.6}");
    // 阶段 A4：用场景 assets 段整体归一化 + spawn 全部网格。
    // 相机基于归一化后的 AABB（最大边=1），避免极小/极大尺度模型被裁剪。
    let asset_abs = std::fs::canonicalize(asset_rel)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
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
fn camera_up(cam: [f32; 7], _skinned: bool) -> String {
    let dy = (cam[1] - cam[4]).abs();
    let dx = (cam[0] - cam[3]).abs();
    let dz = (cam[2] - cam[5]).abs();
    // glTF 导入已把 Z-up 资产统一到 Y-up（见 gltf_import::is_axis_convention），
    // 角色视线沿 z（厚度轴）、up=+Y 即正视。仅当视线沿 y 时 up=+Y 退化，
    // 才改用 -z 避免 lookAt 退化导致画面旋转。
    if dy > dx && dy > dz {
        "[0.0, 0.0, -1.0]".to_string()
    } else {
        "[0.0, 1.0, 0.0]".to_string()
    }
}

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
        ("KHR_draco_mesh_compression", "Draco 压缩未支持（阶段 D3）"),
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
    let png_ok =
        |p: &Path| p.is_file() && fs::metadata(p).map(|m| m.len() > 25000).unwrap_or(false);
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
                    scene_json(&label, asset_arg, cam, center, scale, skinned, Some(t)),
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
            // GIF 帧是 640x360（静态图 1280x720），体积约为 1/4；
            // 阈值按该分辨率下调，避免把有效动画帧误判为空白。
            let frame_ok = frame.is_file()
                && fs::metadata(&frame)
                    .map(|m| m.len() > 5000)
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

    let mut records = BTreeMap::new();
    for model in &models {
        let variants = discover_variants(&models_dir.join(model));
        if variants.is_empty() {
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
        for (vi, variant) in variants.iter().enumerate() {
            let rec = capture_variant(
                &root,
                &models_dir,
                &r1,
                &frames_dir,
                model,
                variant,
                (vi + 1, variants.len()),
            );
            records.insert(format!("{model}::{variant}"), rec);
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
