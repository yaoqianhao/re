//! R1 回归比对：冻结基线树 ↔ 本次抓图树，逐文件做像素级对比。
//!
//! 用法：
//!   cargo run -p r3e-asset --example r1_compare -- \
//!       --base  glTF-Sample-Assets/screenshot/snapshot \
//!       --actual glTF-Sample-Assets/screenshot/runs/<ts>/R1 \
//!       --out   glTF-Sample-Assets/screenshot/runs/<ts>/diff \
//!       [--stamp 20261211-195852] [--delta 2] [--ratio 0.001] [--unstable-list FILE]
//!
//! 口径与 L1 像素回归**完全一致**（直接复用 [`r3e_asset::visual_regression`]）：
//! 单像素差取四通道绝对值最大者，超过 `--delta` 判坏点，坏点比例不超过 `--ratio` 才算通过。
//!
//! PNG 一图一判；GIF 解码后**逐帧**比对，任一帧不通过则整个 GIF 不通过，
//! 聚合统计按帧累加（总像素 = 帧数 × 帧面积）。
//!
//! 产物：
//!   * `report.json` —— 机器可读，逐项含坏点数 / 比例 / 最大差 / 差异包围盒；
//!   * `report.md`   —— 人读摘要，按坏点比例降序；
//!   * `{stem}.diff.png` / `{stem}.diff.txt` —— 未通过项的差异图（坏点品红）与明细。
//!
//! 分类（`status`）：
//!   * `identical` —— 最大差 0，逐字节一致；
//!   * `pass`      —— 有差异但在容差内；
//!   * `fail`      —— 超出容差；
//!   * `new`       —— 本次新增、基线没有（如新开 GIF 口径）；
//!   * `missing`   —— 基线有、本次没产出；
//!   * `error`     —— 读图/尺寸不一致等硬错误；
//!   * `baseline-unstable` —— 见 `--unstable-list`。
//!
//! `--unstable-list`：一行一个模型目录名。命中模型**且为 PNG** 的项，比对数字照算，
//! 但状态改判成 `baseline-unstable` 并单列一节。用途：基线是在抓图工具还没锁动画
//! 相位时产出的，那批动画模型的静态图每个都是墙钟决定的随机姿态——差异再大也说明
//! 不了代码回归。GIF 不受影响（一直是锁相位抓的）。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use image::AnimationDecoder;
use r3e_asset::visual_regression::{compare, DiffReport, RgbaFrame, Tolerance};

#[derive(Debug, Clone, serde::Serialize)]
struct ItemResult {
    /// 相对树根的路径（正斜杠），两张树用同一套 key 对齐。
    path: String,
    kind: &'static str,
    status: &'static str,
    /// GIF 帧数；PNG 为 None。
    #[serde(skip_serializing_if = "Option::is_none")]
    frames: Option<usize>,
    /// 未通过的 GIF 帧下标（从 0 起）。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    bad_frames: Vec<usize>,
    bad_pixels: usize,
    total_pixels: usize,
    bad_ratio: f32,
    max_delta: u8,
    mean_delta: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
struct Report {
    stamp: String,
    base: String,
    actual: String,
    channel_delta: u8,
    bad_pixel_ratio: f32,
    total: usize,
    identical: usize,
    passed: usize,
    failed: usize,
    baseline_unstable: usize,
    new: usize,
    missing: usize,
    errors: usize,
    items: Vec<ItemResult>,
}

fn arg(args: &[String], key: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == key).map(|w| w[1].clone())
}

fn parse_tolerance(args: &[String]) -> Tolerance {
    let delta = arg(args, "--delta")
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(Tolerance::default().channel_delta);
    let ratio = arg(args, "--ratio")
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(Tolerance::default().bad_pixel_ratio);
    Tolerance::new(delta, ratio).sanitized()
}

/// 收集树内所有 `.png` / `.gif` 的相对路径。
fn collect(root: &Path) -> BTreeSet<String> {
    fn walk(dir: &Path, base: &Path, out: &mut BTreeSet<String>) {
        let Ok(rd) = fs::read_dir(dir) else {
            return;
        };
        for entry in rd.filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.is_dir() {
                // `_frames` 是抓图期的临时序列帧目录，不参与比对。
                if path.file_name().and_then(|n| n.to_str()) != Some("_frames") {
                    walk(&path, base, out);
                }
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());
            if !matches!(ext.as_deref(), Some("png") | Some("gif")) {
                continue;
            }
            if let Ok(rel) = path.strip_prefix(base) {
                out.insert(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(root, root, &mut out);
    out
}

/// 把单帧比对报告折进累加器（GIF 多帧共用）。
struct Acc {
    bad_pixels: usize,
    total_pixels: usize,
    max_delta: u8,
    weighted_mean: f64,
    worst: Option<DiffReport>,
    worst_frame: usize,
    bad_frames: Vec<usize>,
}

impl Acc {
    fn new() -> Self {
        Self {
            bad_pixels: 0,
            total_pixels: 0,
            max_delta: 0,
            weighted_mean: 0.0,
            worst: None,
            worst_frame: 0,
            bad_frames: Vec::new(),
        }
    }

    fn push(&mut self, frame: usize, report: &DiffReport) {
        self.bad_pixels += report.bad_pixels;
        self.total_pixels += report.total_pixels;
        self.max_delta = self.max_delta.max(report.max_delta);
        self.weighted_mean += report.mean_delta as f64 * report.total_pixels as f64;
        if !report.passed() {
            self.bad_frames.push(frame);
        }
        // 「最差帧」用坏点比例挑：面积相同的帧里比例就等价于坏点数。
        let worse = self
            .worst
            .as_ref()
            .map(|w| report.bad_ratio > w.bad_ratio)
            .unwrap_or(true);
        if worse {
            self.worst_frame = frame;
            self.worst = Some(report.clone());
        }
    }

    fn ratio(&self) -> f32 {
        if self.total_pixels == 0 {
            0.0
        } else {
            self.bad_pixels as f32 / self.total_pixels as f32
        }
    }

    fn mean(&self) -> f32 {
        if self.total_pixels == 0 {
            0.0
        } else {
            (self.weighted_mean / self.total_pixels as f64) as f32
        }
    }
}

/// 解出 GIF 的全部帧（已由解码器合成为整幅画布尺寸）。
fn gif_frames(path: &Path) -> Result<Vec<RgbaFrame>, String> {
    // `GifDecoder` 的 `AnimationDecoder` 实现要求底层 `BufRead`，套一层 BufReader。
    let file = fs::File::open(path).map_err(|e| format!("打开失败: {e}"))?;
    let reader = std::io::BufReader::new(file);
    let decoder =
        image::codecs::gif::GifDecoder::new(reader).map_err(|e| format!("GIF 解码失败: {e}"))?;
    let frames: Vec<image::Frame> = decoder
        .into_frames()
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("GIF 取帧失败: {e}"))?;
    let mut out = Vec::with_capacity(frames.len());
    for (i, frame) in frames.into_iter().enumerate() {
        let img = frame.into_buffer();
        let (w, h) = img.dimensions();
        out.push(
            RgbaFrame::from_slice(w, h, img.as_raw()).map_err(|e| format!("第 {i} 帧无效: {e}"))?,
        );
    }
    Ok(out)
}

/// 把一个相对路径落成绝对路径（树根 + 相对段）。
fn join(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |acc, seg| acc.join(seg))
}

/// 未通过项落盘差异图与明细；返回附加说明。
fn write_artifacts(
    out_dir: &Path,
    rel: &str,
    worst: &DiffReport,
    worst_frame: Option<usize>,
    base_frame: &RgbaFrame,
    acc: &Acc,
    frames: usize,
) -> String {
    let stem = rel.rsplit('/').next().unwrap_or(rel);
    let stem = stem.rsplit_once('.').map(|(s, _)| s).unwrap_or(stem);
    let tag = match worst_frame {
        Some(i) => format!("{stem}.frame{i:03}"),
        None => stem.to_string(),
    };
    let mut notes = Vec::new();
    let img_path = out_dir.join(format!("{tag}.diff.png"));
    match worst.diff_image(base_frame).save_png(&img_path) {
        Ok(()) => notes.push(format!("差异图 {}", img_path.display())),
        Err(e) => notes.push(format!("差异图写入失败: {e}")),
    }
    let txt_path = out_dir.join(format!("{tag}.diff.txt"));
    let mut text = format!("文件: {rel}\n帧数: {frames}\n\n");
    text.push_str(&worst.summary());
    if frames > 1 {
        text.push_str(&format!(
            "\n逐帧汇总：坏点 {} / 总像素 {}（{:.4}%），未通过帧 {:?}\n",
            acc.bad_pixels,
            acc.total_pixels,
            acc.ratio() * 100.0,
            acc.bad_frames
        ));
    }
    if fs::write(&txt_path, text).is_ok() {
        notes.push(format!("明细 {}", txt_path.display()));
    }
    notes.join("；")
}

fn compare_one(
    base_root: &Path,
    actual_root: &Path,
    out_dir: &Path,
    rel: &str,
    tol: Tolerance,
) -> ItemResult {
    let base_path = join(base_root, rel);
    let actual_path = join(actual_root, rel);
    let is_gif = rel.to_ascii_lowercase().ends_with(".gif");
    let kind = if is_gif { "gif" } else { "png" };

    let empty = |status: &'static str, note: String| ItemResult {
        path: rel.to_string(),
        kind,
        status,
        frames: None,
        bad_frames: Vec::new(),
        bad_pixels: 0,
        total_pixels: 0,
        bad_ratio: 0.0,
        max_delta: 0,
        mean_delta: 0.0,
        note: Some(note),
    };

    let mut acc = Acc::new();
    let mut frames_count = 1usize;
    // 最差帧的基线帧，用于画差异图（PNG 就是整张图）。
    let base_worst_frame_img: Option<RgbaFrame> = if is_gif {
        let (base_frames, actual_frames) = match (gif_frames(&base_path), gif_frames(&actual_path))
        {
            (Ok(b), Ok(a)) => (b, a),
            (Err(e), _) => return empty("error", format!("基线 GIF 读取失败：{e}")),
            (_, Err(e)) => return empty("error", format!("实际 GIF 读取失败：{e}")),
        };
        if base_frames.is_empty() || actual_frames.is_empty() {
            return empty("error", "GIF 没有可解码的帧".to_string());
        }
        frames_count = base_frames.len().min(actual_frames.len());
        let mut frame_note = None;
        if base_frames.len() != actual_frames.len() {
            // 帧数不同不直接判错：逐帧比到公共长度。这样「多/少了帧」不会掩盖
            // 已有帧上的像素回归，但也必须在报告里显式说明，否则会被误读成一致。
            frame_note = Some(format!(
                "帧数不一致：基线 {} / 实际 {}，只比前 {frames_count} 帧",
                base_frames.len(),
                actual_frames.len()
            ));
        }
        for i in 0..frames_count {
            match compare(&base_frames[i], &actual_frames[i], tol) {
                Ok(r) => acc.push(i, &r),
                Err(e) => return empty("error", format!("第 {i} 帧尺寸不一致：{e}")),
            }
        }
        let worst = base_frames.get(acc.worst_frame).cloned();
        if frame_note.is_some() {
            // 帧数不一致的项一并落产物，便于人眼确认是哪几帧变了。
            let mut item = finish(rel, kind, &acc, frames_count, None);
            item.note = frame_note;
            if !acc.bad_frames.is_empty() {
                if let (Some(w), Some(img)) = (acc.worst.clone(), worst.clone()) {
                    item.note = Some(format!(
                        "{}；{}",
                        item.note.unwrap_or_default(),
                        write_artifacts(
                            out_dir,
                            rel,
                            &w,
                            Some(acc.worst_frame),
                            &img,
                            &acc,
                            frames_count
                        )
                    ));
                }
            }
            return item;
        }
        worst
    } else {
        let (base_img, actual_img) = match (
            RgbaFrame::load_png(&base_path),
            RgbaFrame::load_png(&actual_path),
        ) {
            (Ok(b), Ok(a)) => (b, a),
            (Err(e), _) => return empty("error", format!("基线 PNG 读取失败：{e}")),
            (_, Err(e)) => return empty("error", format!("实际 PNG 读取失败：{e}")),
        };
        match compare(&base_img, &actual_img, tol) {
            Ok(r) => acc.push(0, &r),
            Err(e) => return empty("error", format!("尺寸不一致：{e}")),
        }
        Some(base_img)
    };

    // 未通过则落差异产物（GIF 用最差帧的基线帧画）。
    let mut note = None;
    if !acc.bad_frames.is_empty() {
        if let (Some(worst), Some(base_img)) = (acc.worst.clone(), base_worst_frame_img) {
            note = Some(write_artifacts(
                out_dir,
                rel,
                &worst,
                is_gif.then_some(acc.worst_frame),
                &base_img,
                &acc,
                frames_count,
            ));
        }
    }
    finish(rel, kind, &acc, frames_count, note)
}

fn finish(
    rel: &str,
    kind: &'static str,
    acc: &Acc,
    frames_count: usize,
    note: Option<String>,
) -> ItemResult {
    let ratio = acc.ratio();
    let status = if !acc.bad_frames.is_empty() {
        "fail"
    } else if acc.max_delta == 0 {
        "identical"
    } else {
        "pass"
    };
    ItemResult {
        path: rel.to_string(),
        kind,
        status,
        frames: (kind == "gif").then_some(frames_count),
        bad_frames: acc.bad_frames.clone(),
        bad_pixels: acc.bad_pixels,
        total_pixels: acc.total_pixels,
        bad_ratio: ratio,
        max_delta: acc.max_delta,
        mean_delta: acc.mean(),
        note,
    }
}

fn pct(v: f32) -> String {
    format!("{:.4}%", v * 100.0)
}

fn write_markdown(report: &Report, path: &Path) {
    let mut md = String::new();
    md.push_str(&format!("# R1 回归比对 {}\n\n", report.stamp));
    md.push_str(&format!(
        "- 基线：`{}`\n- 实际：`{}`\n- 容差：单通道 {} / 坏点比例 {}\n\n",
        report.base,
        report.actual,
        report.channel_delta,
        pct(report.bad_pixel_ratio)
    ));
    md.push_str(&format!(
        "| 总计 | 逐字节一致 | 容差内 | 超差 | 基线不可复现 | 新增 | 缺失 | 错误 |\n|---|---|---|---|---|---|---|---|\n| {} | {} | {} | {} | {} | {} | {} | {} |\n\n",
        report.total,
        report.identical,
        report.passed,
        report.failed,
        report.baseline_unstable,
        report.new,
        report.missing,
        report.errors
    ));

    let mut fail: Vec<&ItemResult> = report.items.iter().filter(|i| i.status == "fail").collect();
    fail.sort_by(|a, b| {
        b.bad_ratio
            .partial_cmp(&a.bad_ratio)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    md.push_str(&format!("## 超差项（{}）\n\n", fail.len()));
    if fail.is_empty() {
        md.push_str("无。\n\n");
    } else {
        md.push_str("| 文件 | 类型 | 坏点 | 比例 | 最大差 | 平均差 | 帧数 | 未通过帧 |\n|---|---|---|---|---|---|---|---|\n");
        for i in fail {
            let bad_frames = if i.bad_frames.is_empty() {
                String::from("-")
            } else {
                let shown: Vec<String> =
                    i.bad_frames.iter().take(6).map(|v| v.to_string()).collect();
                let more = if i.bad_frames.len() > 6 {
                    format!(" 等 {} 帧", i.bad_frames.len())
                } else {
                    String::new()
                };
                format!("{}{}", shown.join(","), more)
            };
            md.push_str(&format!(
                "| `{}` | {} | {} | {} | {} | {:.3} | {} | {} |\n",
                i.path,
                i.kind,
                i.bad_pixels,
                pct(i.bad_ratio),
                i.max_delta,
                i.mean_delta,
                i.frames
                    .map(|f| f.to_string())
                    .unwrap_or_else(|| "-".into()),
                bad_frames
            ));
        }
        md.push('\n');
    }

    // 基线不可复现项：数字照列，但不作为回归依据。
    let mut unstable: Vec<&ItemResult> = report
        .items
        .iter()
        .filter(|i| i.status == "baseline-unstable")
        .collect();
    unstable.sort_by(|a, b| {
        b.bad_ratio
            .partial_cmp(&a.bad_ratio)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    md.push_str(&format!(
        "## 基线不可复现（{}，不计入回归判定）\n\n\
         这些是动画模型的**静态图**：基线是用还没锁动画相位的旧版抓图工具产出的，\n\
         每张都是墙钟决定的随机姿态，差异大小与代码改动无关。GIF 不受影响。\n\
         \n",
        unstable.len()
    ));
    if unstable.is_empty() {
        md.push_str("无。\n\n");
    } else {
        md.push_str("| 文件 | 坏点 | 比例 | 最大差 |\n|---|---|---|---|\n");
        for i in unstable.iter().take(60) {
            md.push_str(&format!(
                "| `{}` | {} | {} | {} |\n",
                i.path,
                i.bad_pixels,
                pct(i.bad_ratio),
                i.max_delta
            ));
        }
        if unstable.len() > 60 {
            md.push_str(&format!(
                "\n其余 {} 项见 report.json。\n",
                unstable.len() - 60
            ));
        }
        md.push('\n');
    }

    // 容差内但有差异的项也列出来：这些是「没超阈值但画面确实变了」的信号。
    let mut pass: Vec<&ItemResult> = report
        .items
        .iter()
        .filter(|i| i.status == "pass" && i.max_delta > 0)
        .collect();
    pass.sort_by_key(|i| std::cmp::Reverse(i.max_delta));
    md.push_str(&format!("## 容差内有差异（{}）\n\n", pass.len()));
    if pass.is_empty() {
        md.push_str("无。\n\n");
    } else {
        md.push_str("| 文件 | 类型 | 坏点 | 比例 | 最大差 |\n|---|---|---|---|---|\n");
        for i in pass.iter().take(40) {
            md.push_str(&format!(
                "| `{}` | {} | {} | {} | {} |\n",
                i.path,
                i.kind,
                i.bad_pixels,
                pct(i.bad_ratio),
                i.max_delta
            ));
        }
        if pass.len() > 40 {
            md.push_str(&format!("\n其余 {} 项见 report.json。\n", pass.len() - 40));
        }
        md.push('\n');
    }

    let mut new_items: Vec<&ItemResult> =
        report.items.iter().filter(|i| i.status == "new").collect();
    new_items.sort_by(|a, b| a.path.cmp(&b.path));
    md.push_str(&format!("## 本次新增（基线没有，{}）\n\n", new_items.len()));
    if new_items.is_empty() {
        md.push_str("无。\n\n");
    } else {
        for i in &new_items {
            md.push_str(&format!("- `{}`\n", i.path));
        }
        md.push('\n');
    }

    let mut missing: Vec<&ItemResult> = report
        .items
        .iter()
        .filter(|i| i.status == "missing")
        .collect();
    missing.sort_by(|a, b| a.path.cmp(&b.path));
    md.push_str(&format!("## 基线有但本次缺失（{}）\n\n", missing.len()));
    if missing.is_empty() {
        md.push_str("无。\n\n");
    } else {
        for i in &missing {
            md.push_str(&format!("- `{}`\n", i.path));
        }
        md.push('\n');
    }

    let mut errors: Vec<&ItemResult> = report
        .items
        .iter()
        .filter(|i| i.status == "error")
        .collect();
    errors.sort_by(|a, b| a.path.cmp(&b.path));
    md.push_str(&format!("## 读取错误（{}）\n\n", errors.len()));
    if errors.is_empty() {
        md.push_str("无。\n\n");
    } else {
        for i in &errors {
            md.push_str(&format!(
                "- `{}`：{}\n",
                i.path,
                i.note.as_deref().unwrap_or("未知")
            ));
        }
    }

    let _ = fs::write(path, md);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let base_root = PathBuf::from(arg(&args, "--base").expect("缺少 --base"));
    let actual_root = PathBuf::from(arg(&args, "--actual").expect("缺少 --actual"));
    let out_dir = PathBuf::from(arg(&args, "--out").expect("缺少 --out"));
    let stamp = arg(&args, "--stamp").unwrap_or_else(|| "未标注".to_string());
    let tol = parse_tolerance(&args);
    // 基线不可复现清单：一行一个模型目录名。
    let unstable: BTreeSet<String> = arg(&args, "--unstable-list")
        .and_then(|p| fs::read_to_string(p).ok())
        .map(|text| {
            text.lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .collect()
        })
        .unwrap_or_default();

    fs::create_dir_all(&out_dir).expect("创建输出目录失败");
    let base_set = collect(&base_root);
    let actual_set = collect(&actual_root);

    let mut keys: BTreeSet<String> = BTreeSet::new();
    keys.extend(base_set.iter().cloned());
    keys.extend(actual_set.iter().cloned());

    let mut items: Vec<ItemResult> = Vec::with_capacity(keys.len());
    let mut done = 0usize;
    for rel in &keys {
        done += 1;
        if done % 25 == 0 || done == keys.len() {
            eprintln!("[{done}/{}] 比对中…", keys.len());
        }
        let in_base = base_set.contains(rel);
        let in_actual = actual_set.contains(rel);
        match (in_base, in_actual) {
            (true, true) => items.push(compare_one(&base_root, &actual_root, &out_dir, rel, tol)),
            (false, true) => items.push(ItemResult {
                path: rel.clone(),
                kind: if rel.to_ascii_lowercase().ends_with(".gif") {
                    "gif"
                } else {
                    "png"
                },
                status: "new",
                frames: None,
                bad_frames: Vec::new(),
                bad_pixels: 0,
                total_pixels: 0,
                bad_ratio: 0.0,
                max_delta: 0,
                mean_delta: 0.0,
                note: None,
            }),
            _ => items.push(ItemResult {
                path: rel.clone(),
                kind: if rel.to_ascii_lowercase().ends_with(".gif") {
                    "gif"
                } else {
                    "png"
                },
                status: "missing",
                frames: None,
                bad_frames: Vec::new(),
                bad_pixels: 0,
                total_pixels: 0,
                bad_ratio: 0.0,
                max_delta: 0,
                mean_delta: 0.0,
                note: None,
            }),
        }
    }

    // 基线不可复现的静态图改判：数字保留，但不计入通过/超差。
    if !unstable.is_empty() {
        for item in items.iter_mut() {
            if item.kind != "png" {
                continue;
            }
            let model = item.path.split('/').next().unwrap_or("");
            if !unstable.contains(model) {
                continue;
            }
            if matches!(item.status, "fail" | "pass" | "identical") {
                item.status = "baseline-unstable";
                item.note = Some("基线静态图为随机动画相位，差异不代表回归".into());
            }
        }
    }

    let count = |s: &str| items.iter().filter(|i| i.status == s).count();
    let report = Report {
        stamp: stamp.clone(),
        base: base_root.display().to_string(),
        actual: actual_root.display().to_string(),
        channel_delta: tol.channel_delta,
        bad_pixel_ratio: tol.bad_pixel_ratio,
        total: items.len(),
        identical: count("identical"),
        passed: count("pass"),
        failed: count("fail"),
        baseline_unstable: count("baseline-unstable"),
        new: count("new"),
        missing: count("missing"),
        errors: count("error"),
        items,
    };

    let json_path = out_dir.join("report.json");
    match serde_json::to_string_pretty(&report) {
        Ok(json) => {
            if let Err(e) = fs::write(&json_path, json) {
                eprintln!("写 report.json 失败: {e}");
            }
        }
        Err(e) => eprintln!("序列化报告失败: {e}"),
    }
    let md_path = out_dir.join("report.md");
    write_markdown(&report, &md_path);

    eprintln!("\n=== R1 比对完成 ===");
    eprintln!(
        "总计 {} | 逐字节一致 {} | 容差内 {} | 超差 {} | 基线不可复现 {} | 新增 {} | 缺失 {} | 错误 {}",
        report.total,
        report.identical,
        report.passed,
        report.failed,
        report.baseline_unstable,
        report.new,
        report.missing,
        report.errors
    );
    eprintln!("报告: {}", md_path.display());
}
