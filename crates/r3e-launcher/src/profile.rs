use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const VIEW_NAMES: [&str; 5] = ["front", "iso", "top", "side", "back"];

/// 单边像素上限：GPU 的 `max_texture_dimension_2d` 普遍是 16384，
/// 这也正好容得下 8K 竖屏（4320×7680）。超出这个数没有意义——显存先炸。
pub const MAX_PIXEL_SIDE: u32 = 16384;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum SizePreset {
    Small,
    Hd,
    FullHd,
    Qhd,
    Uhd4K,
    Uhd8K,
    /// 手机竖屏（16:9）。
    PhonePortrait,
    /// 手机横屏（19.5:9，现代机型的主流比例）。
    PhoneLandscape,
    /// 平板横屏（4:3，iPad / Surface 一类）。
    TabletLandscape,
    /// 平板竖屏（3:4）。
    TabletPortrait,
    Custom,
}

impl SizePreset {
    /// 下拉框的展示顺序：桌面从小到大 → 移动端 → 自定义。
    pub const ALL: [SizePreset; 11] = [
        Self::Small,
        Self::Hd,
        Self::FullHd,
        Self::Qhd,
        Self::Uhd4K,
        Self::Uhd8K,
        Self::PhonePortrait,
        Self::PhoneLandscape,
        Self::TabletLandscape,
        Self::TabletPortrait,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "960x540（540p）",
            Self::Hd => "1280x720（720p）",
            Self::FullHd => "1920x1080（1080p）",
            Self::Qhd => "2560x1440（1440p）",
            Self::Uhd4K => "3840x2160（4K）",
            Self::Uhd8K => "7680x4320（8K）",
            Self::PhonePortrait => "手机竖屏 1080x1920",
            Self::PhoneLandscape => "手机横屏 2340x1080",
            Self::TabletLandscape => "平板横屏 2048x1536",
            Self::TabletPortrait => "平板竖屏 1536x2048",
            Self::Custom => "自定义",
        }
    }

    pub fn resolution(self) -> Option<(u32, u32)> {
        match self {
            Self::Small => Some((960, 540)),
            Self::Hd => Some((1280, 720)),
            Self::FullHd => Some((1920, 1080)),
            Self::Qhd => Some((2560, 1440)),
            Self::Uhd4K => Some((3840, 2160)),
            Self::Uhd8K => Some((7680, 4320)),
            Self::PhonePortrait => Some((1080, 1920)),
            Self::PhoneLandscape => Some((2340, 1080)),
            Self::TabletLandscape => Some((2048, 1536)),
            Self::TabletPortrait => Some((1536, 2048)),
            Self::Custom => None,
        }
    }

    /// 竖屏比例（高 > 宽）。界面据此提示「这是竖屏出图」。
    pub fn is_portrait(self) -> bool {
        matches!(self, Self::PhonePortrait | Self::TabletPortrait)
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

impl PostFxSettings {
    /// 面板参数 → 场景 `postfx` 段（内嵌预览实时生效用）。
    ///
    /// 与抓图链路同源不同道：那条把参数写成 `_launcher_postfx.json` 交给 r1_capture
    /// 注入场景文件，这条直接写进预览场景的内存副本，所以拖滑块能立刻看到画面变化。
    /// 未知色调映射名回落到 `none`（与引擎 `TonemapMode::from_name` 的容忍口径一致），
    /// `samples` 越界由引擎侧 `sanitized()` 夹紧。
    pub fn to_scene(&self) -> r3e_runtime::preview_host::ScenePostFx {
        use r3e_runtime::preview_host as engine;
        engine::ScenePostFx {
            exposure: self.exposure,
            tonemap: engine::TonemapMode::from_name(&self.tonemap)
                .unwrap_or(engine::TonemapMode::None),
            bloom: engine::BloomSettings {
                enabled: self.bloom.enabled,
                threshold: self.bloom.threshold,
                knee: self.bloom.knee,
                intensity: self.bloom.intensity,
            },
            fxaa: self.fxaa,
            ssao: engine::SsaoSettings {
                enabled: self.ssao.enabled,
                radius: self.ssao.radius,
                bias: self.ssao.bias,
                intensity: self.ssao.intensity,
                samples: self.ssao.samples.min(255) as u8,
            },
            edge: Default::default(),
        }
    }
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
    /// 内嵌预览的光源旋钮。老参数档里没有这一段，`default` 保证照样能读。
    #[serde(default)]
    pub lights: LightSettings,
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
            lights: LightSettings::default(),
        }
    }
}

/// 内嵌预览的光源旋钮（右栏「光源」折叠区），随参数档一起存。
///
/// 只覆盖平行光与环境项：局部点光 / 聚光属于场景内容，由 `scene.light.upsert` 管，
/// 不该被一个预览旋钮盖掉。字段逐个 `#[serde(default)]`，坏值只坏一格、不整档失败。
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct LightSettings {
    /// 太阳方位角（度，绕 +Y）。
    #[serde(default = "default_light_yaw")]
    pub yaw_deg: f32,
    /// 太阳高度角（度）：90 = 正上方。
    #[serde(default = "default_light_pitch")]
    pub pitch_deg: f32,
    /// 太阳强度：0 = 阴天（只剩天空）。
    #[serde(default = "default_light_sun")]
    pub sun_intensity: f32,
    /// 色温：0 = 冷、0.5 = 中性、1 = 暖。
    #[serde(default = "default_light_warmth")]
    pub warmth: f32,
    /// 环境（IBL）总强度。
    #[serde(default = "default_light_env")]
    pub env_intensity: f32,
    /// 常数环境光。
    #[serde(default = "default_light_ambient")]
    pub ambient: f32,
}

fn default_light_yaw() -> f32 {
    35.0
}

fn default_light_pitch() -> f32 {
    45.0
}

fn default_light_sun() -> f32 {
    1.5
}

fn default_light_warmth() -> f32 {
    0.5
}

fn default_light_env() -> f32 {
    1.0
}

fn default_light_ambient() -> f32 {
    0.3
}

impl Default for LightSettings {
    fn default() -> Self {
        Self {
            yaw_deg: default_light_yaw(),
            pitch_deg: default_light_pitch(),
            sun_intensity: default_light_sun(),
            warmth: default_light_warmth(),
            env_intensity: default_light_env(),
            ambient: default_light_ambient(),
        }
    }
}

impl LightSettings {
    /// 面板值 → 预览侧类型（本模块不认识 `r3e-runtime` 的渲染细节，只做搬运）。
    pub fn to_preview(self) -> r3e_runtime::preview_host::PreviewLights {
        r3e_runtime::preview_host::PreviewLights {
            yaw_deg: self.yaw_deg,
            pitch_deg: self.pitch_deg,
            sun_intensity: self.sun_intensity,
            warmth: self.warmth,
            env_intensity: self.env_intensity,
            ambient: self.ambient,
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
    pub has_fbx: bool,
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

/// 动作运动模板写回模式（P2 契约 §8.1，C2：先 A 保留 B）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionWriteback {
    /// 脚本写视觉根（默认，模板/宿主不写节点）。
    #[default]
    Script,
    /// 运行时每帧 `step` 后写绑定节点 `Transform`（仅 yaw）。
    Host,
}

impl MotionWriteback {
    /// 传给引擎 `--motion-writeback` 的文本。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Host => "host",
        }
    }
}

/// 启动器自己的设置（模型库根目录 + P2 动作运动模板的两个开关）。
///
/// 存 `<仓库根>/_ref/launcher_settings.json`：和 `launcher_profiles` 同域——都是
/// 「本机习惯」而不是项目配置，所以跟着仓库根走、不进库。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LauncherSettings {
    /// 模型库根目录（绝对路径，或相对仓库根）。空 = 用默认的
    /// [`default_models_root`]。
    #[serde(default)]
    pub models_root: String,
    /// 动作运动模板写回模式（默认 script）。
    #[serde(default)]
    pub motion_writeback: MotionWriteback,
    /// 是否开启接触旋转（默认关，C8）。
    #[serde(default)]
    pub motion_contact_rotation: bool,
}

pub fn settings_path(root: &Path) -> PathBuf {
    root.join("_ref").join("launcher_settings.json")
}

/// 读设置。文件不存在 / 解析失败一律回默认——配置写坏了不该让启动器打不开。
pub fn load_settings(root: &Path) -> LauncherSettings {
    fs::read_to_string(settings_path(root))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save_settings(root: &Path, settings: &LauncherSettings) -> Result<(), String> {
    let path = settings_path(root);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("创建 {} 失败：{error}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(settings)
        .map_err(|error| format!("序列化启动器设置失败：{error}"))?;
    fs::write(&path, text).map_err(|error| format!("写设置 {} 失败：{error}", path.display()))
}

/// 默认模型库目录（Khronos 样例资产的排布：`<模型>/<变体>/`；支持 glb/gltf/fbx）。
///
/// 「可配置」不是要换掉它，而是**允许**换掉：样例资产之外，常常还需要看自己导出的
/// 一两个模型目录。
pub fn default_models_root(root: &Path) -> PathBuf {
    root.join("glTF-Sample-Assets").join("Models")
}

/// 模型库根目录的落盘形态：相对仓库根时存相对路径，换机器也能用。
pub fn models_root_text(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .map(|rest| rest.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string_lossy().replace('\\', "/"))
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

/// 只登记变体目录中直接存在 glb/gltf/fbx 的模型，截图目录不会被当成变体。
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
            let (has_glb, has_gltf, has_fbx) = asset_presence(&directory);
            if has_glb || has_gltf || has_fbx {
                variants.push(VariantAsset {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    has_glb,
                    has_fbx,
                });
            }
        }
    }
    variants.sort_by(|left, right| left.name.cmp(&right.name));
    variants
}

fn asset_presence(directory: &Path) -> (bool, bool, bool) {
    let mut has_glb = false;
    let mut has_gltf = false;
    let mut has_fbx = false;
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
                Some("fbx") => has_fbx = true,
                _ => {}
            }
        }
    }
    (has_glb, has_gltf, has_fbx)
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

    /// 老参数档没有 `lights` 段：必须能读出来（缺省 = 默认打光），否则升级即坏档。
    #[test]
    fn profile_without_lights_section_falls_back_to_default() {
        let json = r#"{
            "size_preset": "Hd",
            "width": 1280,
            "height": 720,
            "views": [true, true, true, true, true],
            "tonemap": "none",
            "exposure": 0.0,
            "bloom": {"enabled": false, "threshold": 1.0, "knee": 0.5, "intensity": 0.18},
            "fxaa": false,
            "ssao": {"enabled": false, "radius": 0.5, "bias": 0.025, "intensity": 1.0, "samples": 16}
        }"#;
        let profile: RenderProfile = serde_json::from_str(json).expect("老档应能读");
        let lights = LightSettings::default();
        assert_eq!(profile.lights.sun_intensity, lights.sun_intensity);
        assert_eq!(profile.lights.yaw_deg, lights.yaw_deg);
        assert_eq!(lights.pitch_deg, 45.0, "默认是从侧上方打光");
    }

    /// 光源旋钮 → 预览类型：逐字段搬运，漏一个就是「拖动没反应」。
    #[test]
    fn light_settings_map_to_preview_lights() {
        let lights = LightSettings {
            yaw_deg: -120.0,
            pitch_deg: 8.0,
            sun_intensity: 2.5,
            warmth: 0.9,
            env_intensity: 0.6,
            ambient: 0.15,
        };
        let preview = lights.to_preview();
        assert_eq!(preview.yaw_deg, -120.0);
        assert_eq!(preview.pitch_deg, 8.0);
        assert_eq!(preview.sun_intensity, 2.5);
        assert_eq!(preview.warmth, 0.9);
        assert_eq!(preview.env_intensity, 0.6);
        assert_eq!(preview.ambient, 0.15);
    }

    /// 面板参数 → 场景 `postfx` 段：内嵌预览靠这条映射实时生效，字段错了就是静默不生效。
    #[test]
    fn panel_postfx_maps_to_scene_postfx() {
        let profile = RenderProfile {
            tonemap: "agx".to_owned(),
            exposure: 1.5,
            bloom: BloomSettings {
                enabled: true,
                threshold: 0.9,
                knee: 0.3,
                intensity: 0.5,
            },
            fxaa: true,
            ssao: SsaoSettings {
                enabled: true,
                radius: 0.4,
                bias: 0.02,
                intensity: 0.8,
                samples: 12,
            },
            ..RenderProfile::default()
        };
        let scene = profile.postfx().to_scene();
        assert_eq!(scene.exposure, 1.5);
        assert_eq!(scene.tonemap.name(), "agx");
        assert!(scene.bloom.enabled);
        assert_eq!(scene.bloom.threshold, 0.9);
        assert_eq!(scene.bloom.knee, 0.3);
        assert_eq!(scene.bloom.intensity, 0.5);
        assert!(scene.fxaa);
        assert!(scene.ssao.enabled);
        assert_eq!(scene.ssao.radius, 0.4);
        assert_eq!(scene.ssao.bias, 0.02);
        assert_eq!(scene.ssao.intensity, 0.8);
        assert_eq!(scene.ssao.samples, 12);
        // 未知名字回落 `none`（与引擎 `TonemapMode::from_name` 的容忍口径一致）。
        let bogus = PostFxSettings {
            tonemap: "bogus".to_owned(),
            ..profile.postfx()
        };
        assert_eq!(bogus.to_scene().tonemap.name(), "none");
    }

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
            lights: LightSettings {
                yaw_deg: -60.0,
                ..LightSettings::default()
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
        // 光源也得跟着参数档走：换了机器重新打开，打光不该回到默认。
        assert!((loaded.lights.yaw_deg + 60.0).abs() < 1e-6);
        assert!(loaded.ssao.enabled);
        assert_eq!(loaded.ssao.samples, 32);
        assert_eq!(loaded.size_preset, SizePreset::Custom);

        let _ = fs::remove_file(&path);
    }

    /// 模型库根目录的持久化：仓库根内 → 存相对路径；坏文件 → 回默认（不炸启动器）。
    #[test]
    fn settings_roundtrip_keeps_relative_models_root() {
        let root = std::env::temp_dir().join("r3e_launcher_settings_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("建临时仓库根失败");

        let absolute = root.join("MyModels");
        let text = models_root_text(&root, &absolute);
        assert_eq!(text, "MyModels", "仓库根内的目录应当存相对路径");
        save_settings(
            &root,
            &LauncherSettings {
                models_root: text.clone(),
                ..LauncherSettings::default()
            },
        )
        .expect("写设置失败");
        assert_eq!(load_settings(&root).models_root, text);
        assert_eq!(
            resolve_output_dir(&root, &text),
            absolute,
            "相对路径要拼回仓库根"
        );

        fs::write(settings_path(&root), "not json").expect("写坏文件失败");
        assert_eq!(
            load_settings(&root).models_root,
            "",
            "配置损坏应当回落默认，而不是让启动器打不开"
        );
        let _ = fs::remove_dir_all(&root);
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

    /// 预设表要能覆盖 4K / 8K 与移动端，且没有两档撞同一个分辨率。
    #[test]
    fn size_presets_are_unique_and_cover_4k_mobile() {
        use std::collections::HashSet;
        let mut seen = HashSet::new();
        for preset in SizePreset::ALL {
            match preset.resolution() {
                Some((width, height)) => {
                    assert!(
                        seen.insert((width, height)),
                        "{} 分辨率撞车",
                        preset.label()
                    );
                    assert!(width <= MAX_PIXEL_SIDE && height <= MAX_PIXEL_SIDE);
                    assert!(width >= 16 && height >= 16);
                }
                None => assert_eq!(preset, SizePreset::Custom),
            }
        }
        assert_eq!(SizePreset::Uhd4K.resolution(), Some((3840, 2160)));
        assert_eq!(SizePreset::Uhd8K.resolution(), Some((7680, 4320)));
        // 8K 竖屏（4320×7680）也要在单边上限之内，否则自由输入够不着。
        assert!(SizePreset::Uhd8K.resolution().unwrap().1 <= MAX_PIXEL_SIDE);
        // 移动端：竖屏两档 + 平板横屏，比例判断与分辨率一致。
        assert!(SizePreset::PhonePortrait.is_portrait());
        assert!(SizePreset::TabletPortrait.is_portrait());
        assert!(!SizePreset::PhoneLandscape.is_portrait());
        assert!(!SizePreset::TabletLandscape.is_portrait());
        assert!(!SizePreset::Uhd8K.is_portrait());
    }

    #[test]
    fn model_scan_includes_fbx_variants() {
        let root = std::env::temp_dir().join(format!("r3e_launcher_scan_{}", std::process::id()));
        let variant = root.join("Robot").join("FBX");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&variant).expect("建临时模型目录失败");
        std::fs::write(variant.join("robot.FBX"), b"fixture").expect("写 FBX 夹具失败");
        let models = scan_models(&root).expect("扫描模型库失败");
        assert_eq!(models.len(), 1);
        assert!(models[0].variants[0].has_fbx);
        assert!(!models[0].variants[0].has_glb);
        let _ = std::fs::remove_dir_all(root);
    }
}
