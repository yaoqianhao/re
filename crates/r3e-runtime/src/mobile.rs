//! 移动端配置与共用启动编排。
//!
//! 桌面走 `parse(argv)`；移动端没有 `argv`，配置来自包内 `mobile.toml`，资源根与包内
//! 字体由平台层在入口准备阶段交给 [`launch`]（Android 见 `r3e_platform::android::run_entry`）。
//! 两条入口最后汇到同一个 [`crate::run`]，所以**主循环、时间步、渲染、脚本都不认识
//! 「手机」这件事**。
//!
//! 本模块只做**编排**（读配置 → 覆盖 CLI → 调 `run`）；所有平台原语
//! （JNI 取项目根、切工作目录、扫包内字体、建事件循环、原生手柄桥）
//! 都在 `r3e_platform`，这里不出现任何 `cfg(target_os)` 或平台细节。

use std::path::{Path, PathBuf};

/// `mobile.toml` 的最小字段集。
///
/// 刻意只收「打包时定死、运行期不该变」的项：命令行在手机上不存在，环境变量也不可靠。
#[derive(Debug, Clone, PartialEq)]
pub struct MobileConfig {
    /// 相对项目根的场景文件。
    pub scene: String,
    /// 相对项目根的脚本文件。
    pub script: String,
    /// wgpu 后端候选（逗号分隔），写进 `WGPU_BACKEND` 同款语义。
    pub backends: String,
    /// 分辨率缩放（0.5~1.0）：帧率不够时先降这个，而不是降画质项。
    pub render_scale: f32,
    /// 音频开关；设备打开失败一律降级静音，不阻塞启动。
    pub audio: bool,
    /// 内购 SKU 列表（空 = 关掉内购入口）。
    pub skus: Vec<String>,
}

impl Default for MobileConfig {
    fn default() -> Self {
        Self {
            scene: "assets/scene.json".to_string(),
            script: "scripts/main.rhai".to_string(),
            // Android 只钉 Vulkan：wgpu 的 GLES 后端在 Android 上建不出可用的
            // swapchain（Surface::configure 直接报 Invalid surface），实测模拟器与
            // 真机都一样；Vulkan 是 Android 唯一稳定的呈现路径。
            backends: "vulkan".to_string(),
            render_scale: 1.0,
            audio: true,
            skus: Vec::new(),
        }
    }
}

impl MobileConfig {
    /// 从项目根读 `mobile.toml`；文件不存在时用缺省值（首个 APK 可以先不带配置）。
    pub fn load(root: &Path) -> Result<Self, String> {
        let path = root.join("mobile.toml");
        if !path.is_file() {
            log::warn!("未找到 {}，使用移动端缺省配置", path.display());
            return Ok(Self::default());
        }
        let src = std::fs::read_to_string(&path)
            .map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
        Self::parse(&src)
    }

    /// 解析 TOML 子集：`key = "str" | 数字 | true/false | ["a", "b"]`，`#` 起注释。
    ///
    /// 不引入 `toml` 依赖：配置由打包流程生成，格式固定；手写解析能让「字段拼错」
    /// 当场报行号，比反序列化报 `missing field` 更容易定位。
    pub fn parse(src: &str) -> Result<Self, String> {
        let mut cfg = Self::default();
        for (idx, raw) in src.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() || line.starts_with('[') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return Err(format!("第 {} 行不是 `key = value`：{raw}", idx + 1));
            };
            let key = key.trim();
            let value = value.trim();
            match key {
                "scene" => cfg.scene = unquote(value, idx)?,
                "script" => cfg.script = unquote(value, idx)?,
                "backends" => cfg.backends = unquote(value, idx)?,
                "render_scale" => {
                    cfg.render_scale = value
                        .parse()
                        .map_err(|_| format!("第 {} 行 render_scale 不是数字：{value}", idx + 1))?
                }
                "audio" => {
                    cfg.audio = match value {
                        "true" => true,
                        "false" => false,
                        other => {
                            return Err(format!("第 {} 行 audio 应为 true/false：{other}", idx + 1))
                        }
                    }
                }
                "skus" => cfg.skus = parse_str_array(value, idx)?,
                // 未知键直接报错：配置是打包时生成的，拼错就该在出包前暴露。
                other => return Err(format!("第 {} 行未知键 `{other}`", idx + 1)),
            }
        }
        if !(0.3..=1.0).contains(&cfg.render_scale) {
            return Err(format!(
                "render_scale 应在 0.3~1.0，收到 {}",
                cfg.render_scale
            ));
        }
        Ok(cfg)
    }

    /// 场景文件的绝对路径。
    pub fn scene_path(&self, root: &Path) -> PathBuf {
        root.join(&self.scene)
    }

    /// 脚本文件的绝对路径。
    pub fn script_path(&self, root: &Path) -> PathBuf {
        root.join(&self.script)
    }
}

fn unquote(value: &str, idx: usize) -> Result<String, String> {
    let v = value.trim();
    let inner = v
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .ok_or_else(|| format!("第 {} 行应为带引号的字符串：{value}", idx + 1))?;
    Ok(inner.to_string())
}

fn parse_str_array(value: &str, idx: usize) -> Result<Vec<String>, String> {
    let inner = value
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .ok_or_else(|| format!("第 {} 行 skus 应为 [\"a\", \"b\"]：{value}", idx + 1))?;
    let mut out = Vec::new();
    for part in inner.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        out.push(unquote(part, idx)?);
    }
    Ok(out)
}

/// 移动端共用启动：平台层已备好项目根与包内字体，这里做编排后进 [`crate::run`]。
///
/// `root` 是资源根（相对路径资源都相对它解析）；`fonts` 是包内字体列表，空表示由
/// 文本通道回落到 `r3e_core::text::system_font_candidates` 的系统字体。
///
/// 调用链：`r3e-app` 的 `#[no_mangle] android_main` → `r3e_platform::android::run_entry`
/// （取项目根 / 切 cwd / 扫包内字体 / 交接事件循环句柄）→ 本函数。
pub fn launch(root: PathBuf, fonts: Vec<PathBuf>) {
    // 日志：入口壳已初始化时这里是 no-op；直接调用本函数时也能自己兜底。
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();

    let cfg = match MobileConfig::load(&root) {
        Ok(cfg) => cfg,
        Err(e) => {
            log::error!("移动端配置非法: {e}");
            return;
        }
    };
    // 图形后端：必须用 `WGPU_BACKEND`（`r3e_render::gpu_caps::BACKEND_ENV` 读的就是它）。
    // 早期写成 `R3E_WGPU_BACKENDS`，配置静默失效，Android 回落 GL —— 而 wgpu 的
    // GL 后端在 Android 上没有可用的 surface 呈现通道，`Surface::configure`
    // 会直接 abort（"Invalid surface"）。
    std::env::set_var("WGPU_BACKEND", &cfg.backends);

    let mut parsed = crate::cli::parse(Vec::new(), root.clone());
    parsed.scene_path = cfg.scene_path(&root);
    parsed.script_path = cfg.script_path(&root);
    // 字体资产化：包里的 `assets/fonts/*` 优先，一个都没有时由文本通道回落到系统字体。
    parsed.cli.fonts = fonts;
    log::info!("场景: {}", parsed.scene_path.display());
    log::info!("脚本: {}", parsed.script_path.display());
    log::info!("包内字体: {} 个", parsed.cli.fonts.len());

    if let Err(e) = crate::run(parsed, None) {
        log::error!("运行结束: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_usable() {
        let cfg = MobileConfig::default();
        assert_eq!(cfg.render_scale, 1.0);
        assert!(cfg.skus.is_empty());
        assert!(cfg.scene.ends_with("scene.json"));
    }

    #[test]
    fn parses_full_config() {
        let src = r#"
            # 打包生成
            [project]
            scene = "assets/level2.json"
            script = "scripts/game.rhai"

            [gfx]
            backends = "vulkan"
            render_scale = 0.75

            [store]
            audio = false
            skus = ["coins_100", "remove_ads"]
        "#;
        let cfg = MobileConfig::parse(src).expect("应能解析");
        assert_eq!(cfg.scene, "assets/level2.json");
        assert_eq!(cfg.script, "scripts/game.rhai");
        assert_eq!(cfg.backends, "vulkan");
        assert!((cfg.render_scale - 0.75).abs() < 1e-6);
        assert!(!cfg.audio);
        assert_eq!(cfg.skus, vec!["coins_100", "remove_ads"]);
    }

    #[test]
    fn typos_and_out_of_range_are_rejected() {
        assert!(
            MobileConfig::parse("scenne = \"a.json\"").is_err(),
            "键名拼错"
        );
        assert!(
            MobileConfig::parse("render_scale = 3.0").is_err(),
            "缩放越界"
        );
        assert!(MobileConfig::parse("audio = yes").is_err(), "布尔写法错");
        assert!(
            MobileConfig::parse("skus = remove_ads").is_err(),
            "数组写法错"
        );
    }

    #[test]
    fn paths_join_under_root() {
        let cfg = MobileConfig {
            scene: "assets/a.json".into(),
            script: "scripts/a.rhai".into(),
            ..Default::default()
        };
        let root = Path::new("/data/user/0/com.r3e.app/files/r3e");
        assert_eq!(cfg.scene_path(root), root.join("assets/a.json"));
        assert_eq!(cfg.script_path(root), root.join("scripts/a.rhai"));
    }
}
