//! 素材准备：把流程里 `video` 节点引用的视频转成引擎能直接消费的
//! 「图集纹理 + 音轨 + 清单」，按视频源文件主名落在 `assets/flows/media/` 下。
//!
//! 引擎的 UI 通道只认静态图片（png / jpg / webp 等）与 `uv` 子区间，没有视频解码器；
//! 所以工具在**构建期**调用 ffmpeg 把 mp4 解成一张 N×M 的帧图集（每格一帧，
//! 行优先），运行时脚本每帧只改一次 `ui_set_uv` 就能逐帧播放，且整段视频
//! 只上传一张纹理。音轨单独抽成 16-bit PCM WAV，交给引擎现成的 `audio_play_ex`。
//!
//! ffmpeg 查找顺序：显式参数 → 环境变量 `FFMPEG` → `PATH` → Python `imageio-ffmpeg`
//! 自带的二进制（`pip install imageio-ffmpeg` 即可，无需系统级安装）。

use std::path::Path;
use std::process::Command;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::flow::{
    media_atlas_rel, media_audio_rel, media_manifest_rel, media_stem, Flow, NodeKind, MEDIA_DIR,
};

/// 单个视频源的转码产物清单：记录源视频指纹与图集布局，`build` 只认这份事实。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VideoManifest {
    pub stem: String,
    pub source: String,
    pub source_bytes: u64,
    /// 源文件修改时间（Unix 秒）；与 `source_bytes` 一起判定是否需要重转。
    pub source_mtime: u64,
    pub fps: f32,
    pub duration: f32,
    pub frame_count: u32,
    pub video_width: u32,
    pub video_height: u32,
    pub cell_width: u32,
    pub cell_height: u32,
    pub grid_cols: u32,
    pub grid_rows: u32,
    pub atlas: String,
    pub atlas_bytes: u64,
    /// 源视频没有音轨时为空串，生成脚本会跳过播放。
    pub audio: String,
    pub audio_bytes: u64,
}

/// ffmpeg 探测到的视频事实。
#[derive(Debug, Clone, PartialEq)]
pub struct VideoProbe {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub duration: f32,
    pub frame_count: u32,
}

/// 查找可用的 ffmpeg 可执行文件。
pub fn find_ffmpeg(explicit: Option<&str>) -> Result<String, String> {
    if let Some(p) = explicit {
        if p.trim().is_empty() {
            return Err("--ffmpeg 给了空路径".into());
        }
        return Ok(p.trim().to_string());
    }
    if let Ok(p) = std::env::var("FFMPEG") {
        if !p.trim().is_empty() {
            return Ok(p.trim().to_string());
        }
    }
    if command_works("ffmpeg") {
        return Ok("ffmpeg".to_string());
    }
    for py in ["python", "py", "python3"] {
        let script = "import imageio_ffmpeg;print(imageio_ffmpeg.get_ffmpeg_exe(),end='')";
        if let Ok(out) = Command::new(py).args(["-c", script]).output() {
            if out.status.success() {
                let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !p.is_empty() && Path::new(&p).exists() {
                    return Ok(p);
                }
            }
        }
    }
    Err("找不到 ffmpeg：请安装并加入 PATH，或设置环境变量 FFMPEG，\
         或执行 `pip install imageio-ffmpeg` 使用其自带二进制"
        .to_string())
}

fn command_works(program: &str) -> bool {
    Command::new(program)
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// 用 `ffmpeg -i` 与一次空解码探测分辨率 / 帧率 / 时长 / 精确帧数。
pub fn probe_video(ffmpeg: &str, source: &Path) -> Result<VideoProbe, String> {
    let info = Command::new(ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(source)
        .output()
        .map_err(|e| format!("启动 ffmpeg 失败: {e}"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&info.stdout),
        String::from_utf8_lossy(&info.stderr)
    );
    let (width, height, fps) = parse_video_stream(&text)
        .ok_or_else(|| format!("无法从 ffmpeg 输出解析视频流信息（{}）", source.display()))?;
    let duration = parse_duration(&text)
        .ok_or_else(|| format!("无法从 ffmpeg 输出解析时长（{}）", source.display()))?;
    let frames = count_frames(ffmpeg, source).unwrap_or_else(|| (duration * fps).round() as u32);
    if width == 0 || height == 0 || fps <= 0.0 || duration <= 0.0 || frames == 0 {
        return Err(format!(
            "视频探测结果非法: {width}x{height} {fps}fps {duration}s {frames} 帧"
        ));
    }
    Ok(VideoProbe {
        width,
        height,
        fps,
        duration,
        frame_count: frames,
    })
}

/// 从 `ffmpeg -i` 文本里取第一条 Video 流的分辨率与帧率。
pub fn parse_video_stream(text: &str) -> Option<(u32, u32, f32)> {
    let line = text.lines().find(|l| l.contains("Video:"))?;
    let mut resolution = None;
    let mut fps = None;
    let mut prev_num: Option<f32> = None;
    for token in line.split_whitespace() {
        let clean = token.trim_matches(|c: char| c == ',' || c == '[' || c == ']' || c == '(');
        if let Some((w, h)) = parse_resolution(clean) {
            if resolution.is_none() {
                resolution = Some((w, h));
            }
        }
        if clean == "fps" && fps.is_none() {
            fps = prev_num;
        }
        prev_num = parse_ratio(clean);
    }
    let (w, h) = resolution?;
    Some((w, h, fps?))
}

/// 解析 `3840x2160` 这类分辨率 token；`0x31637668` 这类十六进制码与 `1:1` 不算。
fn parse_resolution(token: &str) -> Option<(u32, u32)> {
    if token.starts_with("0x") || token.starts_with("0X") {
        return None;
    }
    let (w, h) = token.split_once('x')?;
    if w.is_empty() || h.is_empty() || !w.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if !h.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let w: u32 = w.parse().ok()?;
    let h: u32 = h.parse().ok()?;
    if w < 32 || h < 32 {
        return None;
    }
    Some((w, h))
}

/// 解析 `24` 或 `30000/1001` 形式的数值 token。
fn parse_ratio(token: &str) -> Option<f32> {
    let t = token.trim_matches(|c: char| !(c.is_ascii_digit() || c == '.' || c == '/'));
    if t.is_empty() {
        return None;
    }
    if let Some((a, b)) = t.split_once('/') {
        let a: f32 = a.parse().ok()?;
        let b: f32 = b.parse().ok()?;
        if b == 0.0 {
            return None;
        }
        return Some(a / b);
    }
    t.parse::<f32>().ok()
}

/// 解析 `Duration: 00:00:05.05` → 5.05 秒。
pub fn parse_duration(text: &str) -> Option<f32> {
    let idx = text.find("Duration: ")?;
    let rest = &text[idx + "Duration: ".len()..];
    let stamp = rest.split(',').next()?.trim();
    let mut parts = stamp.split(':');
    let h: f32 = parts.next()?.trim().parse().ok()?;
    let m: f32 = parts.next()?.trim().parse().ok()?;
    let s: f32 = parts.next()?.trim().parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + s)
}

/// 从空解码（`-f null -`）的进度输出里取最后一个 `frame= N`。
pub fn parse_last_frame_count(text: &str) -> Option<u32> {
    let mut last = None;
    let mut rest = text;
    while let Some(pos) = rest.find("frame=") {
        let after = rest[pos + "frame=".len()..].trim_start();
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<u32>() {
            last = Some(n);
        }
        rest = &rest[pos + "frame=".len()..];
    }
    last
}

fn count_frames(ffmpeg: &str, source: &Path) -> Option<u32> {
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(source)
        .args(["-map", "0:v:0", "-f", "null", "-"])
        .output()
        .ok()?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    parse_last_frame_count(&text).filter(|n| *n > 0)
}

/// 图集网格：列数取 `ceil(sqrt(n))`，行数取 `ceil(n / cols)`，行优先排帧。
pub fn grid_for(frame_count: u32) -> (u32, u32) {
    let n = frame_count.max(1);
    let cols = (n as f64).sqrt().ceil() as u32;
    let cols = cols.max(1);
    let rows = n.div_ceil(cols);
    (cols, rows)
}

fn source_fingerprint(path: &Path) -> Result<(u64, u64), String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Ok((meta.len(), mtime))
}

/// 读取某个视频源的清单（不存在或坏 JSON 都返回 `None`）。
pub fn load_manifest(root: &Path, stem: &str) -> Option<VideoManifest> {
    let text = std::fs::read_to_string(root.join(media_manifest_rel(stem))).ok()?;
    serde_json::from_str(&text).ok()
}

/// 清单是否仍与磁盘上的源视频 / 参数一致（图集与音频文件也都还在）。
pub fn manifest_fresh(root: &Path, source_rel: &str, cell_width: u32, m: &VideoManifest) -> bool {
    let source = root.join(source_rel);
    let Ok((bytes, mtime)) = source_fingerprint(&source) else {
        return false;
    };
    m.source == source_rel
        && m.source_bytes == bytes
        && m.source_mtime == mtime
        && m.cell_width == cell_width
        && !m.atlas.is_empty()
        && root.join(&m.atlas).is_file()
        && (m.audio.is_empty() || root.join(&m.audio).is_file())
}

/// 准备单个视频源（新鲜则复用旧清单）。
pub fn prepare_video(
    root: &Path,
    source_rel: &str,
    cell_width: u32,
    ffmpeg: Option<&str>,
    force: bool,
) -> Result<VideoManifest, String> {
    let stem = media_stem(source_rel);
    let source = root.join(source_rel);
    if !source.is_file() {
        return Err(format!("视频源不存在: {}", source.display()));
    }
    let (source_bytes, source_mtime) = source_fingerprint(&source)?;
    if !force {
        if let Some(old) = load_manifest(root, &stem) {
            if manifest_fresh(root, source_rel, cell_width, &old) {
                return Ok(old);
            }
        }
    }
    let ffmpeg = find_ffmpeg(ffmpeg)?;
    let probe = probe_video(&ffmpeg, &source)?;
    let cell_height = ((cell_width as f32) * (probe.height as f32) / (probe.width as f32))
        .round()
        .max(2.0) as u32;
    let (grid_cols, grid_rows) = grid_for(probe.frame_count);

    let out_dir = root.join(MEDIA_DIR);
    std::fs::create_dir_all(&out_dir)
        .map_err(|e| format!("创建目录 {} 失败: {e}", out_dir.display()))?;

    // 图集：先抽帧到目标帧率，再按 cols×rows 拼成一张图（-frames:v 1 只留拼好的那帧）。
    let atlas_rel = media_atlas_rel(&stem);
    let atlas_path = root.join(&atlas_rel);
    let filter = format!(
        "fps={},scale={}:{}:flags=lanczos,tile={}x{}",
        fmt_ff_num(probe.fps),
        cell_width,
        cell_height,
        grid_cols,
        grid_rows
    );
    let atlas_out = Command::new(&ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&source)
        .args(["-an", "-vf", &filter, "-frames:v", "1", "-q:v", "3"])
        .arg(&atlas_path)
        .output()
        .map_err(|e| format!("启动 ffmpeg 生成图集失败: {e}"))?;
    if !atlas_out.status.success() || !atlas_path.is_file() {
        let _ = std::fs::remove_file(&atlas_path);
        return Err(format!(
            "ffmpeg 生成图集失败: {}",
            String::from_utf8_lossy(&atlas_out.stderr).trim()
        ));
    }

    // 音轨：抽成 44.1kHz 立体声 16-bit PCM WAV（rodio 直接能播）；没有音轨就留空。
    let audio_rel = media_audio_rel(&stem);
    let audio_path = root.join(&audio_rel);
    let audio_out = Command::new(&ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&source)
        .args(["-vn", "-ac", "2", "-ar", "44100", "-c:a", "pcm_s16le"])
        .arg(&audio_path)
        .output()
        .map_err(|e| format!("启动 ffmpeg 抽取音轨失败: {e}"))?;
    let has_audio =
        audio_out.status.success() && audio_path.metadata().map(|m| m.len() > 0).unwrap_or(false);
    if !has_audio {
        let _ = std::fs::remove_file(&audio_path);
    }

    let manifest = VideoManifest {
        stem: stem.clone(),
        source: source_rel.to_string(),
        source_bytes,
        source_mtime,
        fps: probe.fps,
        duration: probe.duration,
        frame_count: probe.frame_count,
        video_width: probe.width,
        video_height: probe.height,
        cell_width,
        cell_height,
        grid_cols,
        grid_rows,
        atlas: atlas_rel,
        atlas_bytes: atlas_path.metadata().map(|m| m.len()).unwrap_or(0),
        audio: if has_audio { audio_rel } else { String::new() },
        audio_bytes: if has_audio {
            audio_path.metadata().map(|m| m.len()).unwrap_or(0)
        } else {
            0
        },
    };
    let manifest_path = root.join(media_manifest_rel(&stem));
    let json =
        serde_json::to_string_pretty(&manifest).map_err(|e| format!("序列化视频清单失败: {e}"))?;
    std::fs::write(&manifest_path, format!("{json}\n"))
        .map_err(|e| format!("写入 {} 失败: {e}", manifest_path.display()))?;
    Ok(manifest)
}

/// 准备流程里所有 `video` 节点引用的视频（同一源只转一次）。
pub fn prepare_flow(
    root: &Path,
    flow: &Flow,
    ffmpeg: Option<&str>,
    force: bool,
) -> Result<Vec<VideoManifest>, String> {
    let mut done: Vec<VideoManifest> = Vec::new();
    for node in &flow.nodes {
        if node.kind != NodeKind::Video {
            continue;
        }
        let stem = media_stem(&node.source);
        if done.iter().any(|m| m.stem == stem) {
            continue;
        }
        let manifest = prepare_video(root, &node.source, node.cell_width, ffmpeg, force)?;
        done.push(manifest);
    }
    Ok(done)
}

/// ffmpeg 滤镜参数里的数字：整帧率写成整数，非整数保留小数。
pub fn fmt_ff_num(v: f32) -> String {
    if (v - v.round()).abs() < 1e-3 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.3}")
    }
}
