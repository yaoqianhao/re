use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

pub const VIEW_NAMES: [&str; 5] = ["front", "iso", "top", "side", "back"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SizePreset {
    Small,
    Hd,
    FullHd,
    Custom,
}

impl SizePreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "960x540",
            Self::Hd => "1280x720",
            Self::FullHd => "1920x1080",
            Self::Custom => "自定义",
        }
    }

    pub fn resolution(self) -> Option<(u32, u32)> {
        match self {
            Self::Small => Some((960, 540)),
            Self::Hd => Some((1280, 720)),
            Self::FullHd => Some((1920, 1080)),
            Self::Custom => None,
        }
    }
}

#[derive(Clone, Serialize)]
pub struct BloomSettings {
    pub enabled: bool,
    pub threshold: f32,
    pub knee: f32,
    pub intensity: f32,
}

#[derive(Clone, Serialize)]
pub struct SsaoSettings {
    pub enabled: bool,
    pub radius: f32,
    pub bias: f32,
    pub intensity: f32,
    pub samples: u32,
}

#[derive(Clone, Serialize)]
pub struct PostFxSettings {
    pub tonemap: String,
    pub exposure: f32,
    pub bloom: BloomSettings,
    pub fxaa: bool,
    pub ssao: SsaoSettings,
}

#[derive(Clone)]
pub struct RenderProfile {
    pub size_preset: SizePreset,
    pub width: u32,
    pub height: u32,
    pub views: [bool; 5],
    pub tonemap: String,
    pub exposure: f32,
    pub bloom: BloomSettings,
    pub fxaa: bool,
    pub ssao: SsaoSettings,
}

impl Default for RenderProfile {
    fn default() -> Self {
        Self {
            size_preset: SizePreset::Hd,
            width: 1280,
            height: 720,
            views: [true; 5],
            tonemap: "none".to_owned(),
            exposure: 0.0,
            bloom: BloomSettings {
                enabled: false,
                threshold: 1.0,
                knee: 0.5,
                intensity: 0.18,
            },
            fxaa: false,
            ssao: SsaoSettings {
                enabled: false,
                radius: 0.5,
                bias: 0.025,
                intensity: 1.0,
                samples: 16,
            },
        }
    }
}

impl RenderProfile {
    pub fn selected_views(&self) -> Vec<String> {
        VIEW_NAMES
            .iter()
            .zip(self.views)
            .filter(|(_, enabled)| *enabled)
            .map(|(name, _)| (*name).to_owned())
            .collect()
    }

    pub fn postfx(&self) -> PostFxSettings {
        PostFxSettings {
            tonemap: self.tonemap.clone(),
            exposure: self.exposure,
            bloom: self.bloom.clone(),
            fxaa: self.fxaa,
            ssao: self.ssao.clone(),
        }
    }
}

#[derive(Clone)]
pub struct VariantAsset {
    pub name: String,
    pub has_glb: bool,
}

#[derive(Clone)]
pub struct ModelAsset {
    pub name: String,
    pub variants: Vec<VariantAsset>,
}

impl ModelAsset {
    pub fn default_variant(&self) -> usize {
        self.variants
            .iter()
            .position(|variant| variant.has_glb)
            .unwrap_or(0)
    }
}

/// 优先使用当前目录；从目标目录直接运行 exe 时，再向上三级定位仓库根。
pub fn discover_repo_root() -> Result<PathBuf, String> {
    if let Ok(current) = std::env::current_dir() {
        if current.join("assets").is_dir() {
            return Ok(current);
        }
    }
    let executable =
        std::env::current_exe().map_err(|error| format!("无法定位启动器 exe：{error}"))?;
    executable
        .ancestors()
        .skip(1)
        .take(3)
        .find(|directory| directory.join("assets").is_dir())
        .map(Path::to_path_buf)
        .ok_or_else(|| "未找到仓库根目录（需要 assets/ 子目录）".to_owned())
}

pub fn default_output_dir(root: &Path) -> PathBuf {
    // 毫秒时间戳既能标识本次启动，也降低连续启动时目录重用的概率。
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    root.join("_ref")
        .join("launcher_runs")
        .join(timestamp.to_string())
}

pub fn resolve_output_dir(root: &Path, text: &str) -> PathBuf {
    let path = PathBuf::from(text.trim());
    if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

/// 只登记变体目录中直接存在 glb/gltf 的模型，截图目录不会被当成变体。
pub fn scan_models(models_dir: &Path) -> Result<Vec<ModelAsset>, String> {
    let entries = fs::read_dir(models_dir)
        .map_err(|error| format!("读取模型库 {} 失败：{error}", models_dir.display()))?;
    let mut models = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let model_dir = entry.path();
        if !model_dir.is_dir() {
            continue;
        }
        let variants = scan_variants(&model_dir);
        if variants.is_empty() {
            continue;
        }
        models.push(ModelAsset {
            name: entry.file_name().to_string_lossy().into_owned(),
            variants,
        });
    }
    models.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(models)
}

fn scan_variants(model_dir: &Path) -> Vec<VariantAsset> {
    let mut variants = Vec::new();
    if let Ok(entries) = fs::read_dir(model_dir) {
        for entry in entries.filter_map(Result::ok) {
            let directory = entry.path();
            if !directory.is_dir() {
                continue;
            }
            let (has_glb, has_gltf) = asset_presence(&directory);
            if has_glb || has_gltf {
                variants.push(VariantAsset {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    has_glb,
                });
            }
        }
    }
    variants.sort_by(|left, right| left.name.cmp(&right.name));
    variants
}

fn asset_presence(directory: &Path) -> (bool, bool) {
    let mut has_glb = false;
    let mut has_gltf = false;
    if let Ok(entries) = fs::read_dir(directory) {
        for entry in entries.filter_map(Result::ok) {
            if !entry.path().is_file() {
                continue;
            }
            match entry
                .path()
                .extension()
                .and_then(|extension| extension.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("glb") => has_glb = true,
                Some("gltf") => has_gltf = true,
                _ => {}
            }
        }
    }
    (has_glb, has_gltf)
}

/// serde_json 输出不带 BOM，直接满足场景加载器的 UTF-8 JSON 输入约定。
pub fn write_postfx(out_dir: &Path, settings: &PostFxSettings) -> Result<PathBuf, String> {
    fs::create_dir_all(out_dir)
        .map_err(|error| format!("创建输出目录 {} 失败：{error}", out_dir.display()))?;
    let path = out_dir.join("_launcher_postfx.json");
    let json = serde_json::to_string(settings)
        .map_err(|error| format!("序列化后处理参数失败：{error}"))?;
    fs::write(&path, json)
        .map_err(|error| format!("写入后处理参数 {} 失败：{error}", path.display()))?;
    Ok(path)
}
