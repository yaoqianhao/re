//! R1 全资产截图 + 动画 GIF 抓取工具。
//!
//! 用法：
//!   cargo run -p r3e-asset --example r1_capture -- [--pilot N] [--model NAME]
//!        [--out DIR] [--gif-all] [--views front,iso,top,side,back]
//!
//! 流程（每个模型）：
//!   1. 找资产：优先 glTF-Binary/*.glb，否则 glTF/*.gltf；变体目录也接受 FBX
//!   2. `--dump-asset` 读 AABB → 算 per-model 相机（中心 + 半径 × margin）
//!   3. 生成临时场景 JSON（1280×720 由 CLI 参数控制）
//!   4. `--capture-frame` 截静态图 → {out}/R1/{model}.png
//!   5. 若含动画：多次 `--capture-after N` 截序列帧 → 合成 {out}/R1/{model}.gif
//!   6. 写 manifest.json（成功/失败/跳过 + 状态）
//!
//! `--out` 缺省为 `screenshot/`（产物落 `screenshot/R1`）；回归比对时传时间戳目录，
//! 让每次运行与冻结基线各自独立、互不覆盖。
//!
//! `--gif-all`：对**所有**含 `animations` 的模型出 GIF。缺省只在官方样例本身给了
//! GIF 时才出（见 [`official_is_gif`]）——那是为了让我们的动图能和官方动图对齐比较；
//! 回归场景想要「有动画就有动图」，用这个开关。
//!
//! 产物不入库（用户决策）；输出目录若不存在自动创建。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "r1_modules/geom.rs"]
mod r1_geom;
#[path = "r1_modules/media.rs"]
mod r1_media;
#[path = "r1_modules/parallel.rs"]
mod r1_parallel;
#[path = "r1_modules/scene.rs"]
mod r1_scene;
use r1_geom::*;
use r1_media::*;
use r1_scene::{capture_one_gif, scene_json};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
/// 动画资产的静态图取周期的哪个相位（0..1）：1/4 避开绑定姿态，且完全确定。
const STATIC_PHASE_FRACTION: f32 = 0.25;
/// 固定仿真步长（秒）：让回归抓帧的动画相位与墙钟负载无关。
const FIXED_DT: f32 = 1.0 / 60.0;

#[derive(Debug, Clone, serde::Serialize)]
struct ModelRecord {
    model: String,
    /// 格式变体名（glTF / glTF-Binary / glTF-Draco / glTF-Embedded / FBX ...）。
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
    /// 本变体成功出图的视图名（front/iso/top/side/back）。脚本据此逐视图核对文件。
    #[serde(skip_serializing_if = "Option::is_none")]
    views: Option<Vec<String>>,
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

/// `r3e.exe` 的位置。
///
/// 默认是仓库内 `target/debug/r3e.exe`。但 `CARGO_TARGET_DIR` 一旦被设成仓库外的
/// 路径（构建目录迁移、默认 target 损坏后改道都会这么做），二进制就不在那里了，
/// 抓图会全线失败却只在日志里留一句「启动 r3e 失败」。所以按三级优先找：
/// `R3E_BIN` 显式指定 → `CARGO_TARGET_DIR` → 仓库默认 `target`。
/// 不设这两个环境变量时行为与原来逐字节一致。
fn r3e_bin(root: &Path) -> PathBuf {
    if let Some(p) = std::env::var_os("R3E_BIN") {
        return PathBuf::from(p);
    }
    let base = match std::env::var_os("CARGO_TARGET_DIR") {
        // cargo 对相对路径的解释是「相对调用它的工作目录」，脚本都在仓库根执行。
        Some(dir) => {
            let dir = PathBuf::from(dir);
            if dir.is_absolute() {
                dir
            } else {
                root.join(dir)
            }
        }
        None => root.join("target"),
    };
    base.join("debug/r3e.exe")
}

fn run_r3e(root: &Path, args: &[&str], timeout_secs: u64) -> Result<String, String> {
    // stdout/stderr 直接落临时文件，避免 pipe + try_wait + wait_with_output
    // 在 Windows 上的死锁（84 网格模型输出 1194 行时 pipe 缓冲区满必现）。
    // 并行抓帧时同一进程内多个线程同时调用，文件名必须唯一（不能用 PID）。
    static LOG_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = LOG_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("r3e_r1_{}_{seq}.log", std::process::id());
    let mut tmp = std::env::temp_dir().join(&name);
    let _ = fs::remove_file(&tmp);
    // 临时日志优先放系统 TEMP；受限环境（TEMP 只读 / 被策略拒绝写）退到当前目录。
    // 这条退路不是洁癖：建不出日志时**每个视图**都会记成「dump-asset 失败」，
    // 而真因（写不了临时文件）只在 note 里露一次，排查会绕远路。
    let log_file = match fs::File::create(&tmp) {
        Ok(f) => f,
        Err(_) => {
            tmp = std::env::current_dir().unwrap_or_default().join(&name);
            let _ = fs::remove_file(&tmp);
            fs::File::create(&tmp).map_err(|e| format!("建临时日志失败: {e}"))?
        }
    };
    let err_file = log_file
        .try_clone()
        .map_err(|e| format!("克隆日志句柄失败: {e}"))?;

    let mut child = Command::new(r3e_bin(root))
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

/// 仓库内路径 → 相对仓库根的正斜杠串（r3e 的 CLI 与场景 JSON 都按它解析）。
///
/// 输出目录可能在仓库外（`--out` 允许任意路径），此时 `strip_prefix` 会失败：
/// 回退成绝对路径并同样正斜杠化，而不是 `unwrap` 掉。
fn rel_to_root(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(p) => p.to_string_lossy().replace('\\', "/"),
        Err(_) => path.to_string_lossy().replace('\\', "/"),
    }
}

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

/// 在变体目录里找第一个 .glb、.gltf 或 .fbx。
fn find_asset_in(dir: &Path) -> Option<PathBuf> {
    let rd = fs::read_dir(dir).ok()?;
    let mut entries: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.extension().and_then(|x| x.to_str()).is_some_and(|ext| {
                ["glb", "gltf", "fbx"]
                    .iter()
                    .any(|format| ext.eq_ignore_ascii_case(format))
            })
        })
        .collect();
    entries.sort();
    // 保持 GLB 优先，再按 glTF、FBX 顺序选择，避免同目录多格式时结果漂移。
    let glb = entries
        .iter()
        .find(|p| {
            p.extension()
                .and_then(|x| x.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("glb"))
        })
        .cloned();
    let gltf = entries
        .iter()
        .find(|p| {
            p.extension()
                .and_then(|x| x.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("gltf"))
        })
        .cloned();
    glb.or(gltf).or_else(|| entries.into_iter().next())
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
#[allow(clippy::too_many_arguments)]
fn capture_variant(
    root: &Path,
    models_dir: &Path,
    r1: &Path,
    frames_dir: &Path,
    model: &str,
    variant: &str,
    gif_all: bool,
    no_gif: bool,
    views: &[ViewDef],
    progress: (usize, usize),
    // 启动器预览：静态图分辨率 / postfx 段 JSON / 是否保留临时场景。
    // 缺省值与旧常量一致，回归产物逐字节不变。
    size: (u32, u32),
    postfx: Option<&str>,
    keep_frames: bool,
) -> ModelRecord {
    eprintln!("[{}/{}] {}/{}", progress.0, progress.1, model, variant);
    // 画幅宽高比：距离拟合与 xfov 都必须用它，不能当常数。
    let aspect = size.0 as f32 / size.1 as f32;
    let dir = models_dir.join(model);
    // 1. 找资产：在指定格式变体目录里找 glb/gltf/fbx
    let vdir = dir.join(variant);
    let asset = find_asset_in(&vdir);
    let Some(asset) = asset else {
        return ModelRecord {
            model: model.to_string(),
            variant: Some(variant.to_string()),
            asset: None,
            status: "skipped: no asset".into(),
            note: Some("无 glb/gltf/fbx".into()),
            aabb: None,
            camera: None,
            views: None,
            gif: None,
        };
    };
    let label = format!("{model}_{variant}");
    let asset_rel = rel_to_root(root, &asset);
    let asset_arg = asset_rel.as_str();

    // 2. dump-asset 读 AABB
    let dump = run_r3e(root, &["--dump-asset", asset_arg], 60);
    let skinned = dump
        .as_ref()
        .map(|l| l.contains("骨骼表:"))
        .unwrap_or(false);
    let (aabb, norm) = match dump.as_ref().ok().and_then(|l| parse_aabb(l)) {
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
            (a, norm)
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
                views: None,
                gif: None,
            };
        }
    };

    // 3. 生成场景
    //
    // 动画资产：静态图也必须锁相位。不锁的话 `--capture-after 3` 走的是墙钟时间，
    // 每次抓到的是动画某个随机姿态 —— 同一个二进制连跑两次都不逐字节一致，
    // 像素回归直接失效（实测 AnimatedCube 两次相差 31% 像素）。
    // 取周期的 1/4 而不是 0：0 常落在绑定姿态（T-pose），既不好看也不代表运行态。
    let anim_duration = dump.as_ref().ok().and_then(|d| parse_anim_duration(d));
    let static_anim = has_animations(&asset).then(|| {
        anim_duration
            .map(|d| d * STATIC_PHASE_FRACTION)
            .unwrap_or(0.0)
    });
    let (center, scale) = normalize_transform(aabb);
    // manifest 里记的 camera 取第一个视图，便于和旧记录逐项对照。
    let cam = camera_for_view(norm, &views[0], VIEW_FOV_DEG, aspect);

    // 4. 静态截图：对**每个**样本跑同一组固定视图（front/iso/top/side/back）。
    //    以前是「一个按形状手调的相机 + 正面空白时翻到背面重拍」；现在 back 本来就在
    //    视图集合里，那套 fallback 分支整体删掉。
    let model_out = r1.join(model);
    let _ = fs::create_dir_all(&model_out);
    let size = format!("{}x{}", size.0, size.1);
    let mut captured: Vec<String> = Vec::new();
    let mut note: Option<String> = None;
    for v in views {
        let cam = camera_for_view(norm, v, VIEW_FOV_DEG, aspect);
        let scene = frames_dir.join(format!("_scene_{label}_{}.json", v.name));
        let png = model_out.join(format!("{label}__{}.png", v.name));
        let _ = fs::remove_file(&png);
        if fs::write(
            &scene,
            scene_json(
                &label,
                asset_arg,
                cam,
                center,
                scale,
                skinned,
                static_anim,
                has_punctual_lights(&asset),
                None,
                postfx,
            ),
        )
        .is_err()
        {
            note.get_or_insert_with(|| "写场景失败".into());
            continue;
        }
        let scene_rel = rel_to_root(root, &scene);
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
                // 锁定步长：静态图的姿态由 `anim.time` 决定，但 dt 也一并固定，
                // 免得任何依赖仿真步长的量（动画采样、粒子）掺进墙钟噪声。
                "--fixed-dt",
                &format!("{FIXED_DT:.8}"),
            ],
            120,
        );
        if !keep_frames {
            let _ = fs::remove_file(&scene);
        }
        if cap.is_ok() && png.is_file() && frame_has_content(&png) {
            captured.push(v.name.to_string());
        } else {
            // 失败项不留空白 PNG，避免与成功产物混淆。
            let _ = fs::remove_file(&png);
            eprintln!("  视图 {} 失败: cam={cam:?} err={:?}", v.name, cap.err());
            note.get_or_insert_with(|| format!("视图 {} 抓图失败", v.name));
        }
    }
    let png_ok_flag = !captured.is_empty();
    // 默认视图（front）被剔除是平面模型的常态，只要别的视图出了图就不算失败。
    let mut note = note.map(|n| {
        if png_ok_flag {
            format!("{n}（其余视图已出图）")
        } else {
            n
        }
    });

    // GIF 用等轴 3/4（能看到最多面）；该视图没出图就退回第一个成功的视图。
    let gif_view = views
        .iter()
        .find(|v| v.name == "iso")
        .copied()
        .or_else(|| {
            views
                .iter()
                .find(|v| captured.iter().any(|c| c == v.name))
                .copied()
        })
        .unwrap_or(views[0]);
    let gif_cam = camera_for_view(norm, &gif_view, VIEW_FOV_DEG, aspect);

    // 5. 动画 GIF。`--gif-all` 时不看官方有没有给 GIF，只要资产含 animations 就出。
    //
    // morph 资产按**权重片段**逐条出图（方案 §8 P0）：`MorphStressTest` 一个文件里
    // 三条片段，参考实现按片段选择播放、官方截图也是每条一个 GIF。多条片段时
    // 文件名带 `__morph_<片段名>`；恰好一条时沿用原文件名（R1 基线不动）。
    let morph_clips = dump
        .as_ref()
        .ok()
        .map(|d| parse_morph_clips(d))
        .unwrap_or_default();
    let mut gif_name = None;
    if !no_gif && has_animations(&asset) && (gif_all || official_is_gif(&dir)) {
        let lit = has_punctual_lights(&asset);
        if morph_clips.len() > 1 {
            let mut made: Vec<String> = Vec::new();
            for (name, dur) in &morph_clips {
                let frame_label = format!("{label}__morph_{}", slug(name));
                let gif_path = model_out.join(format!("{frame_label}.gif"));
                let run = |args: &[&str], timeout: u64| run_r3e(root, args, timeout);
                match capture_one_gif(
                    frames_dir,
                    &frame_label,
                    &gif_path,
                    asset_arg,
                    gif_cam,
                    center,
                    scale,
                    skinned,
                    lit,
                    dur.or(anim_duration),
                    Some(name.as_str()),
                    &run,
                    FIXED_DT,
                    postfx,
                ) {
                    Ok(()) => made.push(format!("{frame_label}.gif")),
                    Err(e) => {
                        eprintln!("  片段 `{name}` 的 GIF 失败: {e}");
                        note = Some(format!("片段 `{name}` 的 GIF 抓取失败"));
                    }
                }
            }
            gif_name = made.first().cloned();
            if made.len() > 1 {
                note.get_or_insert_with(|| format!("morph 片段 GIF {} 条", made.len()));
            } else if made.is_empty() {
                gif_name = None;
            }
        } else {
            let single_clip = morph_clips.first().map(|(n, _)| n.as_str());
            let gif = model_out.join(format!("{label}.gif"));
            let run = |args: &[&str], timeout: u64| run_r3e(root, args, timeout);
            match capture_one_gif(
                frames_dir,
                &label,
                &gif,
                asset_arg,
                gif_cam,
                center,
                scale,
                skinned,
                lit,
                anim_duration,
                single_clip,
                &run,
                FIXED_DT,
                postfx,
            ) {
                Ok(()) => gif_name = Some(format!("{label}.gif")),
                Err(e) => note = Some(format!("动画序列帧抓取失败: {e}")),
            }
        }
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
        views: Some(captured),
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
    let out = args
        .windows(2)
        .find(|w| w[0] == "--out")
        .map(|w| PathBuf::from(&w[1]));
    let gif_all = args.iter().any(|a| a == "--gif-all");
    // `--no-gif`：只出静态图（单模型快速预览用，省掉 12 帧 GIF 抓取）。
    let no_gif = args.iter().any(|a| a == "--no-gif");
    // `--variant NAME`：只跑指定格式变体（如 glTF / glTF-Binary / FBX）。
    let only_variant = args
        .windows(2)
        .find(|w| w[0] == "--variant")
        .map(|w| w[1].clone());
    // 启动器预览扩展（缺省与旧行为逐字节一致）：
    // `--size WxH`：静态图分辨率（GIF 帧仍 640x360，与基线同口径）。
    let size: (u32, u32) = args
        .windows(2)
        .find(|w| w[0] == "--size")
        .and_then(|w| {
            let (w, h) = w[1].split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((WIDTH, HEIGHT));
    // `--postfx PATH`：JSON 对象文本，作为场景 `postfx` 段注入（曝光/色调映射/bloom 等）。
    let postfx: Option<String> = args
        .windows(2)
        .find(|w| w[0] == "--postfx")
        .map(|w| fs::read_to_string(&w[1]).expect("读 --postfx 文件失败"));
    // `--keep-frames`：保留临时场景 JSON（启动器拿它去启动交互式引擎窗口）。
    let keep_frames = args.iter().any(|a| a == "--keep-frames");
    // `--views front,iso,top,side,back`：缺省全跑。回归靠「每个样本同一组视图」，
    // 所以这里只允许从固定集合里取子集，不接受任意角度——否则基线会随参数漂。
    let views: Vec<ViewDef> = {
        let picked = args
            .windows(2)
            .find(|w| w[0] == "--views")
            .map(|w| {
                w[1].split(',')
                    .filter_map(view_by_name)
                    .collect::<Vec<ViewDef>>()
            })
            .unwrap_or_else(|| VIEWS.to_vec());
        if picked.is_empty() {
            let names: Vec<&str> = VIEWS.iter().map(|v| v.name).collect();
            eprintln!("错误：--views 里没有可用视图名（可选 {}）", names.join(","));
            std::process::exit(2);
        }
        picked
    };

    let root = repo_root();
    let models_dir = root.join("glTF-Sample-Assets/Models");
    let out_root = out.unwrap_or_else(|| root.join("glTF-Sample-Assets/screenshot"));
    let r1 = out_root.join("R1");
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
                .filter(|v| only_variant.as_ref().map(|x| x == v).unwrap_or(true))
                .map(|v| (m.clone(), v))
        })
        .collect();
    let parallel = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(4);
    let postfx_ref = postfx.as_deref();
    let mut records = r1_parallel::run_parallel(jobs, parallel, |model, variant, progress| {
        capture_variant(
            &root,
            &models_dir,
            &r1,
            &frames_dir,
            model,
            variant,
            gif_all,
            no_gif,
            &views,
            progress,
            size,
            postfx_ref,
            keep_frames,
        )
    });
    // 临时序列帧目录到这儿就没用了：GIF 已合成，逐帧 PNG 与逐帧场景都已删。
    // 留着的话，比对会把它下面的残留 PNG 当成「新增项」——目录名虽然被 r1_compare
    // 的 walk 跳过，但基线与实测两侧都扫，靠排除不如干脆不落盘。
    // `--keep-frames` 时保留：启动器要用其中的 `_scene_*_front.json` 启动引擎。
    if !keep_frames {
        let _ = fs::remove_dir_all(&frames_dir);
    }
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
                    views: None,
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
    eprintln!(
        "产物目录: {}（GIF 口径：{}；视图：{}）",
        r1.display(),
        if gif_all {
            "所有含 animations 的模型"
        } else {
            "仅官方样例本身提供 GIF 的模型"
        },
        views
            .iter()
            .map(|v| v.name)
            .collect::<Vec<&str>>()
            .join(",")
    );
}

// 需要 serde/serde_json：r3e-asset 已有 serde 吗？见 Cargo.toml
