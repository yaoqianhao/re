//! 移动端入口与配置。
//!
//! 桌面走 `parse(argv)`；Android 没有 `argv`，配置来自 APK 内 `assets/mobile.toml`，
//! 资源根由 Java 层解压后回传（见 `android/` 工程）。两条入口最后汇到同一个
//! [`crate::run`]，所以**主循环、时间步、渲染、脚本都不认识「手机」这件事**。
//!
//! 本模块的非 Android 部分（配置解析、路径拼接）在任何平台都编译、都可单测；
//! 只有 `android` 子模块是 `cfg(target_os = "android")` 隔离的，桌面构建不解析它。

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
    /// wgpu 后端候选（逗号分隔），写进 `R3E_WGPU_BACKENDS` 同款语义。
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

/// Android 真正的入口：拿 Java 层回传的项目根 → 读配置 → 走同一条 `run`。
///
/// Java 侧（`android/app/src/main/java/.../MainActivity.java`）在 `onCreate` 里把 APK
/// 内的 `assets/` 解压到 `filesDir/r3e`，再通过静态方法 `projectRoot()` 把路径交给这里。
/// 解压放在 Java 是刻意的：`AssetManager` 只有 Java 侧用起来最省事，Rust 侧继续用
/// `std::fs`，与桌面路径完全一致。
#[cfg(target_os = "android")]
mod android {
    use std::path::PathBuf;

    pub use winit::platform::android::activity::AndroidApp;

    use super::MobileConfig;

    /// 调 Java 静态方法 `MainActivity.projectRoot()`。
    fn java_project_root(app: &AndroidApp) -> Result<PathBuf, String> {
        use jni::objects::{JObject, JString};

        // SAFETY: 指针由 `android-activity` 保证在 `android_main` 期间有效。
        let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }
            .map_err(|e| format!("取 JavaVM 失败: {e}"))?;
        let mut env = vm
            .attach_current_thread()
            .map_err(|e| format!("attach 到 JVM 失败: {e}"))?;
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        let class = env
            .get_object_class(&activity)
            .map_err(|e| format!("取 Activity 类失败: {e}"))?;
        let value = env
            .call_static_method(class, "projectRoot", "()Ljava/lang/String;", &[])
            .map_err(|e| format!("调用 projectRoot() 失败: {e}"))?;
        let text: JString = value
            .l()
            .map_err(|e| format!("projectRoot() 返回值不是字符串: {e}"))?
            .into();
        let root: String = env
            .get_string(&text)
            .map_err(|e| format!("读 projectRoot() 字符串失败: {e}"))?
            .into();
        Ok(PathBuf::from(root))
    }

    /// APK 里自带的字体：`assets/fonts/*.{ttf,otf,ttc}`，解压后就在项目根下。
    ///
    /// 一个都没有是正常状态（回落到 `r3e_render::text` 的系统中文字体），所以这里
    /// 不报错、不告警 —— 只是「打包方放了字体就优先用包的」。
    fn bundled_fonts(root: &std::path::Path) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(root.join("assets/fonts")) else {
            return Vec::new();
        };
        let mut out: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .map(|ext| {
                            matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc")
                        })
                        .unwrap_or(false)
            })
            .collect();
        // 排序保证「同一份包在任何设备上字体顺序一致」，字形匹配不会因目录遍历顺序漂移。
        out.sort();
        if out.is_empty() {
            return out;
        }
        // 包内通常只放 CJK 字体（如 Droid Sans Fallback 只有汉字，没有拉丁），
        // 拉丁字形从系统字体补齐：这两条自 Android 5.0 起一直存在，且都是 TrueType
        // 轮廓 —— 系统 Noto CJK 是 CFF 轮廓，fontdue 栅格化不出位图（实测 0 字形）。
        for latin in [
            "/system/fonts/DroidSans.ttf",
            "/system/fonts/Roboto-Regular.ttf",
        ] {
            let path = PathBuf::from(latin);
            if path.is_file() {
                out.push(path);
            }
        }
        out
    }

    /// Android 入口（由 `r3e-app` 的 `#[no_mangle] android_main` 转调）。
    pub fn android_main(app: AndroidApp) {
        // 日志：Android 把 stderr 收进 logcat，先沿用桌面同一套；release 可换 android_logger。
        let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
            .try_init();

        let root = match java_project_root(&app) {
            Ok(root) => root,
            Err(e) => {
                log::error!("{e}");
                return;
            }
        };
        log::info!("Android 项目根: {}", root.display());

        // 资源加载约定「相对路径相对项目根」，但 Android 进程的 cwd 是 `/`（部分设备是
        // `/sdcard`），与桌面不同 —— 这正是 UI 图片退成纯色块、音频 `No such file` 的共同根因。
        // 显式切到项目根，让音频 / UI 图片 / 场景资源全链路沿用桌面同一条 std::fs 代码，
        // 不必给每个加载点单独塞一个根路径。
        if let Err(e) = std::env::set_current_dir(&root) {
            log::warn!("切换工作目录到项目根失败（{e}），相对路径资源将依赖显式项目根兜底");
        }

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
        // 字体资产化：包里的 `assets/fonts/*` 优先，一个都没有时由文本通道回落到
        // Android 系统 Noto CJK（见 `r3e_core::text::system_font_candidates`）。
        parsed.cli.fonts = bundled_fonts(&root);
        log::info!("场景: {}", parsed.scene_path.display());
        log::info!("脚本: {}", parsed.script_path.display());
        log::info!("包内字体: {} 个", parsed.cli.fonts.len());

        // 关键一步：winit 在 Android 上不允许 `EventLoop::new()`，必须把
        // `android_main` 收到的句柄交给 builder，否则直接 abort：
        // "An `AndroidApp` as passed to android_main() is required to create an `EventLoop`"。
        super::set_android_app(app);

        if let Err(e) = crate::run(parsed, None) {
            log::error!("运行结束: {e}");
        }
    }
}

#[cfg(target_os = "android")]
pub use android::{android_main, AndroidApp};

// `android_main` 收到的 `AndroidApp` 要先交给 `winit`，但 `run()` 在另一个模块里
// 创建事件循环。用线程局部做一次交接：`android_main` 与 `run()` 同线程，
// `set` 之后 `run()` 立刻 `take`，不存在跨线程或多实例问题。
//
// 不用函数参数一层层传，是因为 `run()` 是桌面与 Android 共用的入口，为它加一个
// 只有 Android 才有的参数会把桌面签名也污染掉。
#[cfg(target_os = "android")]
thread_local! {
    static ANDROID_APP: std::cell::RefCell<Option<AndroidApp>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(target_os = "android")]
pub(crate) fn set_android_app(app: AndroidApp) {
    ANDROID_APP.with(|slot| *slot.borrow_mut() = Some(app));
}

/// 取走 `android_main` 交接的句柄；`run()` 里的 Android 分支只调用一次。
#[cfg(target_os = "android")]
pub(crate) fn take_android_app() -> Option<AndroidApp> {
    ANDROID_APP.with(|slot| slot.borrow_mut().take())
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
