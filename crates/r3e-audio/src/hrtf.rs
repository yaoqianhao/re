//! 外部 HRTF 数据集加载与双耳插值（P5）。
//!
//! 支持自描述文本清单 + 每方向左右耳单声道 WAV 脉冲响应：
//!
//! ```text
//! name demo-hrtf
//! rate 48000
//! az -90 -45 0 45 90
//! el -45 0 45
//! entry -90 -45 L.wav R.wav
//! ```
//!
//! 加载后按声源方位 / 仰角在网格上做双线性插值，实时卷积进左右声道；
//! 数据集缺失或加载失败时自动回退到 [`crate::spatial_fx`] 的内置合成 HRIR。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// 数据集共享句柄：门面 / 后端 / 在播处理器共享同一份，切换数据集立即生效。
pub type SharedHrtf = Arc<Mutex<Option<Arc<HrtfDataset>>>>;

/// 单个方向的左右耳 HRIR。
#[derive(Debug, Clone)]
pub struct Hrir {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

/// 外部 HRTF 数据集：方位角 × 仰角网格。
#[derive(Debug, Clone)]
pub struct HrtfDataset {
    pub name: String,
    pub sample_rate: u32,
    /// 升序方位角（度；负 = 左，正 = 右）。
    pub azimuths: Vec<f32>,
    /// 升序仰角（度；负 = 下，正 = 上）。
    pub elevations: Vec<f32>,
    /// 按 `el_idx * azimuths.len() + az_idx` 排列。
    pub entries: Vec<Hrir>,
    pub taps: usize,
}

/// 空共享句柄（内置合成 HRIR 路径）。
pub fn shared_hrtf() -> SharedHrtf {
    Arc::new(Mutex::new(None))
}

/// 默认演示数据集清单路径（相对工作目录）。
pub fn default_demo_manifest() -> PathBuf {
    PathBuf::from("assets/audio/hrtf/hrtf.txt")
}

/// 尝试加载默认数据集：环境变量 `R3E_HRTF_DIR` 或项目内 `assets/audio/hrtf`。
pub fn load_default_dataset() -> Option<Arc<HrtfDataset>> {
    let mut candidates = Vec::new();
    if let Ok(dir) = std::env::var("R3E_HRTF_DIR") {
        candidates.push(PathBuf::from(dir));
    }
    candidates.push(PathBuf::from("assets/audio/hrtf"));
    for dir in candidates {
        let manifest = if dir.is_dir() {
            dir.join("hrtf.txt")
        } else {
            dir
        };
        if manifest.is_file() {
            match HrtfDataset::load(&manifest) {
                Ok(ds) => {
                    log::info!("HRTF 数据集已加载：{}", ds.info());
                    return Some(Arc::new(ds));
                }
                Err(e) => log::warn!("HRTF 数据集加载失败（{}）：{e}", manifest.display()),
            }
        }
    }
    None
}

impl HrtfDataset {
    /// 从清单文件（或目录下的 `hrtf.txt`）加载数据集。
    pub fn load(path: &Path) -> Result<Self, String> {
        let manifest = if path.is_dir() {
            path.join("hrtf.txt")
        } else {
            path.to_path_buf()
        };
        let dir = manifest
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let text = fs::read_to_string(&manifest)
            .map_err(|e| format!("读取清单失败（{}）：{e}", manifest.display()))?;
        let mut name = manifest
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("hrtf")
            .to_string();
        let mut sample_rate = 0u32;
        let mut azimuths: Vec<f32> = Vec::new();
        let mut elevations: Vec<f32> = Vec::new();
        let mut entries: Vec<(f32, f32, PathBuf, PathBuf)> = Vec::new();
        for (lineno, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let toks: Vec<&str> = line.split_whitespace().collect();
            match toks[0] {
                "name" if toks.len() >= 2 => name = toks[1..].join(" "),
                "rate" if toks.len() >= 2 => {
                    sample_rate = toks[1]
                        .parse::<u32>()
                        .map_err(|_| format!("第 {} 行采样率无效", lineno + 1))?;
                }
                "az" => {
                    azimuths = parse_angles(&toks[1..], lineno + 1)?;
                }
                "el" => {
                    elevations = parse_angles(&toks[1..], lineno + 1)?;
                }
                "entry" if toks.len() >= 5 => {
                    let az = toks[1]
                        .parse::<f32>()
                        .map_err(|_| format!("第 {} 行方位角无效", lineno + 1))?;
                    let el = toks[2]
                        .parse::<f32>()
                        .map_err(|_| format!("第 {} 行仰角无效", lineno + 1))?;
                    entries.push((az, el, dir.join(toks[3]), dir.join(toks[4])));
                }
                other => return Err(format!("第 {} 行未知字段 `{other}`", lineno + 1)),
            }
        }
        if sample_rate == 0 {
            return Err("清单缺少 rate".into());
        }
        if azimuths.is_empty() || elevations.is_empty() {
            return Err("清单缺少 az / el 网格".into());
        }
        azimuths.sort_by(|a, b| a.total_cmp(b));
        elevations.sort_by(|a, b| a.total_cmp(b));
        let total = azimuths.len() * elevations.len();
        if entries.len() != total {
            return Err(format!(
                "方向条目数 {} 与网格 {}×{} 不符",
                entries.len(),
                azimuths.len(),
                elevations.len()
            ));
        }
        let mut slots: Vec<Option<Hrir>> = vec![None; total];
        let mut taps = 0usize;
        for (az, el, lp, rp) in entries {
            let ai = azimuths
                .iter()
                .position(|v| (v - az).abs() < 0.01)
                .ok_or_else(|| format!("entry 方位角 {az} 不在 az 网格中"))?;
            let ei = elevations
                .iter()
                .position(|v| (v - el).abs() < 0.01)
                .ok_or_else(|| format!("entry 仰角 {el} 不在 el 网格中"))?;
            let left = read_wav_mono(&lp)?;
            let right = read_wav_mono(&rp)?;
            if left.is_empty() || right.is_empty() {
                return Err(format!("空脉冲响应：{} / {}", lp.display(), rp.display()));
            }
            taps = taps.max(left.len()).max(right.len());
            slots[ei * azimuths.len() + ai] = Some(Hrir { left, right });
        }
        if taps > 256 {
            return Err(format!("脉冲响应 {taps} taps 超过上限 256"));
        }
        let mut out = Vec::with_capacity(total);
        for (i, slot) in slots.into_iter().enumerate() {
            let mut h = slot.ok_or_else(|| format!("网格第 {i} 项缺少 entry"))?;
            h.left.resize(taps, 0.0);
            h.right.resize(taps, 0.0);
            out.push(h);
        }
        Ok(Self {
            name,
            sample_rate,
            azimuths,
            elevations,
            entries: out,
            taps,
        })
    }

    /// 状态摘要（进 `audio_hrtf_info()` 与日志）。
    pub fn info(&self) -> String {
        format!(
            "{}（{}×{} 方向，{} taps，{}Hz）",
            self.name,
            self.azimuths.len(),
            self.elevations.len(),
            self.taps,
            self.sample_rate
        )
    }

    /// 按方位角 / 仰角（度）做双线性插值，并把 HRIR 线性重采样到 `out_rate`。
    pub fn interpolate(
        &self,
        az_deg: f32,
        el_deg: f32,
        out_rate: f32,
        out_l: &mut Vec<f32>,
        out_r: &mut Vec<f32>,
    ) {
        let (i0, i1, ta) = bracket(&self.azimuths, az_deg);
        let (j0, j1, tb) = bracket(&self.elevations, el_deg);
        let na = self.azimuths.len();
        let corners = [
            (j0 * na + i0, (1.0 - ta) * (1.0 - tb)),
            (j0 * na + i1, ta * (1.0 - tb)),
            (j1 * na + i0, (1.0 - ta) * tb),
            (j1 * na + i1, ta * tb),
        ];
        out_l.clear();
        out_r.clear();
        out_l.resize(self.taps, 0.0);
        out_r.resize(self.taps, 0.0);
        for (idx, w) in corners {
            if w <= 0.0 {
                continue;
            }
            let e = &self.entries[idx];
            for k in 0..self.taps {
                out_l[k] += e.left[k] * w;
                out_r[k] += e.right[k] * w;
            }
        }
        let from = self.sample_rate as f32;
        if from > 0.0 && out_rate > 0.0 && (from - out_rate).abs() > 1.0 {
            *out_l = resample(out_l, from, out_rate);
            *out_r = resample(out_r, from, out_rate);
        }
    }
}

fn parse_angles(toks: &[&str], lineno: usize) -> Result<Vec<f32>, String> {
    if toks.is_empty() {
        return Err(format!("第 {lineno} 行网格为空"));
    }
    let mut out = Vec::with_capacity(toks.len());
    for t in toks {
        out.push(
            t.parse::<f32>()
                .map_err(|_| format!("第 {lineno} 行角度 `{t}` 无效"))?,
        );
    }
    Ok(out)
}

/// 找到 `x` 所在区间 `[i0, i1]` 与插值系数 `t`（夹在网格两端）。
fn bracket(vals: &[f32], x: f32) -> (usize, usize, f32) {
    let n = vals.len();
    if n <= 1 {
        return (0, 0, 0.0);
    }
    let x = if x.is_finite() { x } else { 0.0 };
    if x <= vals[0] {
        return (0, 0, 0.0);
    }
    if x >= vals[n - 1] {
        return (n - 1, n - 1, 0.0);
    }
    for i in 0..n - 1 {
        if x >= vals[i] && x <= vals[i + 1] {
            let span = vals[i + 1] - vals[i];
            let t = if span.abs() > 1e-6 {
                (x - vals[i]) / span
            } else {
                0.0
            };
            return (i, i + 1, t.clamp(0.0, 1.0));
        }
    }
    (n - 1, n - 1, 0.0)
}

fn resample(ir: &[f32], from: f32, to: f32) -> Vec<f32> {
    let ratio = from / to;
    let out_len = ((ir.len() as f32 / ratio).ceil() as usize).max(1);
    let mut out = Vec::with_capacity(out_len);
    for k in 0..out_len {
        let pos = k as f32 * ratio;
        let i = pos.floor() as usize;
        let frac = pos - i as f32;
        let a = ir.get(i).copied().unwrap_or(0.0);
        let b = ir.get(i + 1).copied().unwrap_or(0.0);
        out.push(a * (1.0 - frac) + b * frac);
    }
    out
}

/// 读取单声道 WAV（支持 PCM16 与 IEEE float32；多声道取平均）。
pub fn read_wav_mono(path: &Path) -> Result<Vec<f32>, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取 WAV 失败（{}）：{e}", path.display()))?;
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(format!("不是 RIFF/WAVE：{}", path.display()));
    }
    let mut pos = 12usize;
    let mut format = 0u16;
    let mut channels = 0usize;
    let mut bits = 0u16;
    let mut data: Option<&[u8]> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        pos += 8;
        let end = pos.saturating_add(size).min(bytes.len());
        match id {
            b"fmt " if end >= pos + 16 => {
                format = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]);
                channels = u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]) as usize;
                bits = u16::from_le_bytes([bytes[pos + 14], bytes[pos + 15]]);
            }
            b"data" => data = Some(&bytes[pos..end]),
            _ => {}
        }
        pos = end + (size & 1);
    }
    let data = data.ok_or_else(|| format!("WAV 缺少 data 块：{}", path.display()))?;
    if channels == 0 {
        return Err(format!("WAV 声道数为 0：{}", path.display()));
    }
    let mut out = Vec::new();
    match (format, bits) {
        (1, 16) => {
            let frame = channels * 2;
            for chunk in data.chunks_exact(frame) {
                let mut sum = 0.0f32;
                for c in 0..channels {
                    let v = i16::from_le_bytes([chunk[c * 2], chunk[c * 2 + 1]]);
                    sum += v as f32 / 32768.0;
                }
                out.push(sum / channels as f32);
            }
        }
        (3, 32) => {
            let frame = channels * 4;
            for chunk in data.chunks_exact(frame) {
                let mut sum = 0.0f32;
                for c in 0..channels {
                    let b = &chunk[c * 4..c * 4 + 4];
                    sum += f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                }
                out.push(sum / channels as f32);
            }
        }
        _ => {
            return Err(format!(
                "不支持的 WAV 格式（format={format} bits={bits}）：{}",
                path.display()
            ));
        }
    }
    if out.iter().any(|v| !v.is_finite()) {
        return Err(format!("WAV 含非有限样本：{}", path.display()));
    }
    Ok(out)
}

impl crate::Audio {
    /// 加载外部 HRTF 数据集（目录或清单文件）；失败保留原数据集并返回 `false`。
    pub fn load_hrtf_dataset(&mut self, path: &Path) -> bool {
        match HrtfDataset::load(path) {
            Ok(ds) => {
                let info = ds.info();
                log::info!("HRTF 数据集切换：{info}");
                self.hrtf_choice = if ds.name == "demo-hrtf" {
                    "demo".to_string()
                } else {
                    path.to_string_lossy().replace('\\', "/")
                };
                self.backend.set_hrtf_dataset(Some(Arc::new(ds)));
                true
            }
            Err(e) => {
                log::warn!("HRTF 数据集加载失败（{}）：{e}", path.display());
                false
            }
        }
    }

    /// 清除外部数据集，回退到内置合成 HRIR。
    pub fn clear_hrtf_dataset(&mut self) {
        self.backend.set_hrtf_dataset(None);
        self.hrtf_choice = "builtin".to_string();
    }

    /// 当前 HRTF 来源摘要。
    pub fn hrtf_info(&self) -> String {
        self.backend.hrtf_info()
    }

    /// 当前 HRTF 选择（`builtin` / `demo` / 自定义路径）。
    pub fn hrtf_choice(&self) -> String {
        self.hrtf_choice.clone()
    }

    /// 按持久化配置应用 HRTF 选择；演示数据集缺失时回退内置合成 HRIR。
    pub fn apply_hrtf_choice(&mut self, choice: &str) {
        if choice == "builtin" || choice.is_empty() {
            self.clear_hrtf_dataset();
            return;
        }
        let path = if choice == "demo" {
            default_demo_manifest()
        } else {
            PathBuf::from(choice)
        };
        let mut loaded = self.load_hrtf_dataset(&path);
        if !loaded && choice == "demo" {
            let fallback =
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/audio/hrtf/hrtf.txt");
            loaded = self.load_hrtf_dataset(&fallback);
        }
        if !loaded && choice == "demo" {
            self.clear_hrtf_dataset();
        }
    }
}

#[cfg(test)]
#[path = "hrtf_tests.rs"]
mod tests;
