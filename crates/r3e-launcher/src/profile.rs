use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const VIEW_NAMES: [&str; 5] = ["front", "iso", "top", "side", "back"];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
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

#[derive(Clone, Serialize, Deserialize)]
pub struct BloomSettings {
    pub enabled: bool,
    pub threshold: f32,
    pub knee: f32,
    pub intensity: f32,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SsaoSettings {
    pub enabled: bool,
    pub radius: f32,
    pub bias: f32,
    pub intensity: f32,
    pub samples: u32,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PostFxSettings {
    pub tonemap: String,
    pub exposure: f32,
    pub bloom: BloomSettings,
    pub fxaa: bool,
    pub ssao: SsaoSettings,
}

#[derive(Clone, Serialize, Deserialize)]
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

/// 参数档（Profile）存档目录：跟着仓库根走，和 `_ref/launcher_runs` 一样不进库。
pub fn profiles_dir(root: &Path) -> PathBuf {
    root.join("_ref").join("launcher_profiles")
}

/// 把面板全部取值存成一份命名档。名字里只保留文件系统安全字符。
pub fn save_profile(root: &Path, name: &str, profile: &RenderProfile) -> Result<PathBuf, String> {
    let safe: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if safe.is_empty() {
        return Err("参数档名称不能为空".to_owned());
    }
    let directory = profiles_dir(root);
    fs::create_dir_all(&directory)
        .map_err(|error| format!("创建参数档目录 {} 失败：{error}", directory.display()))?;
    let path = directory.join(format!("{safe}.json"));
    let json = serde_json::to_string_pretty(profile)
        .map_err(|error| format!("序列化参数档失败：{error}"))?;
    fs::write(&path, json)
        .map_err(|error| format!("写入参数档 {} 失败：{error}", path.display()))?;
    Ok(path)
}

pub fn load_profile(path: &Path) -> Result<RenderProfile, String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("读取参数档 {} 失败：{error}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|error| format!("解析参数档 {} 失败：{error}", path.display()))
}

/// 已存档列表（按文件名排序，界面直接用来填下拉）。
pub fn list_profiles(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(profiles_dir(root))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.ends_with(".json"))
                .map(|name| name.trim_end_matches(".json").to_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 存 → 列 → 载：面板每个开关都必须原样回来，否则「加载参数档」是假的。
    #[test]
    fn profile_roundtrip_keeps_every_switch() {
        let root = std::env::temp_dir().join("r3e_launcher_profile_test");
        let _ = fs::create_dir_all(&root);
        let profile = RenderProfile {
            size_preset: SizePreset::Custom,
            width: 1024,
            height: 576,
            views: [true, false, true, false, true],
            tonemap: "aces".to_owned(),
            exposure: 1.5,
            bloom: BloomSettings {
                enabled: true,
                intensity: 0.42,
                ..RenderProfile::default().bloom
            },
            fxaa: true,
            ssao: SsaoSettings {
                enabled: true,
                samples: 32,
                ..RenderProfile::default().ssao
            },
        };

        let path = save_profile(&root, "unit-test", &profile).expect("保存参数档失败");
        assert!(list_profiles(&root).contains(&"unit-test".to_owned()));

        let loaded = load_profile(&path).expect("加载参数档失败");
        assert_eq!(loaded.width, 1024);
        assert_eq!(loaded.height, 576);
        assert_eq!(loaded.views, [true, false, true, false, true]);
        assert_eq!(loaded.tonemap, "aces");
        assert!((loaded.exposure - 1.5).abs() < 1e-6);
        assert!(loaded.bloom.enabled);
        assert!((loaded.bloom.intensity - 0.42).abs() < 1e-6);
        assert!(loaded.fxaa);
        assert!(loaded.ssao.enabled);
        assert_eq!(loaded.ssao.samples, 32);
        assert_eq!(loaded.size_preset, SizePreset::Custom);

        let _ = fs::remove_file(&path);
    }

    /// 名称里的路径分隔符必须被替换，否则存档会写到自己想去的目录外面。
    #[test]
    fn profile_name_is_sanitized() {
        let root = std::env::temp_dir().join("r3e_launcher_profile_name");
        let _ = fs::create_dir_all(&root);
        let path =
            save_profile(&root, "../evil/name", &RenderProfile::default()).expect("保存参数档失败");
        assert_eq!(
            path.parent(),
            Some(profiles_dir(&root).as_path()),
            "存档必须落在参数档目录里"
        );
        let _ = fs::remove_file(&path);
    }
}
