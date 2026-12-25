//! Android 适配：`NativeActivity` 入口句柄、JNI 项目根、包内字体、原生手柄事件。
//!
//! # 入口链
//! `MainActivity extends NativeActivity` → `android.app.lib_name = r3e_app`
//! → `libr3e_app.so` 的 `android_main` → [`run_entry`]（取项目根 / 切 cwd / 扫包内字体 /
//! [`set_app`]）→ 回调 `r3e_runtime::mobile::launch` → `r3e_runtime::run` 里
//! [`create_event_loop`] 取走句柄并交给 winit。
//!
//! 句柄必须经 `EventLoop::builder().with_android_app(app)` 传入：winit 在 Android 上
//! 不允许 `EventLoop::new()`，否则直接 abort
//! （`An AndroidApp as passed to android_main() is required ...`）。

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use winit::event_loop::EventLoop;

pub mod gamepad;

pub use winit::platform::android::activity::AndroidApp;

thread_local! {
    // `android_main` 与 `run()` 同线程：`set` 之后 `create_event_loop` 立刻 `take`，
    // 不存在跨线程或多实例问题。用线程局部而不是加函数参数，是为了不让桌面入口
    // 也跟着多出一个「只有 Android 才有」的形参。
    static APP: RefCell<Option<AndroidApp>> = const { RefCell::new(None) };
}

/// 暂存 `android_main` 收到的句柄，等 `run()` 建事件循环时取走。
pub fn set_app(app: AndroidApp) {
    APP.with(|slot| *slot.borrow_mut() = Some(app));
}

fn take_app() -> Option<AndroidApp> {
    APP.with(|slot| slot.borrow_mut().take())
}

/// 调 Java 静态方法 `MainActivity.projectRoot()`，拿到 APK 资产解压后的项目根。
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

/// 取项目根：优先问 Java 层；拿不到就退回应用私有目录的推断（便于调试）。
pub fn project_root(app: &AndroidApp) -> Result<PathBuf, String> {
    java_project_root(app)
}

/// 把进程工作目录切到项目根。
///
/// 引擎的资源加载约定是「相对路径相对项目根」，桌面 cwd 恰好就是项目根所以从未暴露；
/// Android 进程 cwd 是 `/`（部分设备 `/sdcard`），不改这一步的话 UI 图片会退成纯色块、
/// 音频会报 `No such file`。切完之后全链路沿用桌面同一条 `std::fs` 代码。
pub fn enter_project_root(root: &Path) {
    if let Err(e) = std::env::set_current_dir(root) {
        log::warn!("切换工作目录到项目根失败（{e}），相对路径资源将依赖显式项目根兜底");
    }
}

/// APK 里自带的字体：`assets/fonts/*.{ttf,otf,ttc}`，解压后就在项目根下。
///
/// 一个都没有是正常状态（回落到 `r3e_core::text::system_font_candidates` 的系统字体），
/// 所以不报错、不告警 —— 「打包方放了字体就用包里的」。
pub fn bundled_fonts(root: &Path) -> Vec<PathBuf> {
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
                    .map(|ext| matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc"))
                    .unwrap_or(false)
        })
        .collect();
    // 排序保证「同一份包在任何设备上字体顺序一致」，字形匹配不因目录遍历顺序漂移。
    out.sort();
    if out.is_empty() {
        return out;
    }
    // 包内通常只放 CJK 字体（如 Droid Sans Fallback 只有汉字、没有拉丁），拉丁字形
    // 从系统字体补齐：这两条自 Android 5.0 起一直存在且都是 TrueType 轮廓 —— 系统
    // Noto CJK 是 CFF 轮廓，fontdue 栅格化不出位图（实测 0 字形）。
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

/// Android 入口驱动：做完平台专属准备，再把资源根与包内字体交给上层启动。
///
/// 顺序：问 Java 层要项目根 → 切 cwd → 扫包内字体 → 交接事件循环句柄 → 调 `launch`。
/// 回调由最终产物 crate 传入（`r3e-app` 的 `android_main` 传 `r3e_runtime::mobile::launch`），
/// 本层不认识 runtime，只通过回调把平台事实交出去。
pub fn run_entry<F>(app: AndroidApp, launch: F)
where
    F: FnOnce(PathBuf, Vec<PathBuf>),
{
    let root = match project_root(&app) {
        Ok(root) => root,
        Err(e) => {
            log::error!("{e}");
            return;
        }
    };
    log::info!("Android 项目根: {}", root.display());

    // 资源加载约定「相对路径相对项目根」，但 Android 进程 cwd 是 `/`（部分设备 `/sdcard`）。
    // 切到项目根后，音频 / UI 图片 / 场景资源全链路沿用桌面同一条 `std::fs` 代码。
    enter_project_root(&root);
    let fonts = bundled_fonts(&root);
    // 句柄必须在 `run()` 建事件循环之前放好：winit 在 Android 上只认 `with_android_app`。
    set_app(app);
    launch(root, fonts);
}

/// 建事件循环：取 `android_main` 交接的句柄，交给 winit 的 Android 构建器。
pub fn create_event_loop() -> Result<EventLoop<()>, String> {
    use winit::platform::android::EventLoopBuilderExtAndroid;

    let app = take_app().ok_or_else(|| "Android 入口未提供 AndroidApp".to_string())?;
    EventLoop::builder()
        .with_android_app(app)
        .build()
        .map_err(|e| format!("创建 Android 事件循环失败: {e}"))
}

/// Android 没有「用系统程序打开文件」这条命令：文件永远在应用私有目录里，
/// 对外分享要走 `Intent` / `FileProvider`（需要清单声明，尚未接）。
pub fn open_with_system(path: &Path) -> Result<(), String> {
    Err(format!(
        "Android 不支持用系统程序打开文件（{}）：需接入 Intent + FileProvider",
        path.display()
    ))
}

/// 同 [`open_with_system`]：Android 没有桌面意义上的「文件管理器打开目录」。
pub fn open_directory(path: &Path) -> Result<(), String> {
    Err(format!(
        "Android 不支持打开目录（{}）：需接入 Intent + FileProvider",
        path.display()
    ))
}

/// Android 没有「脱离父控制台」的概念（进程由系统拉起），空实现。
pub fn detach_process(_command: &mut std::process::Command) {}
