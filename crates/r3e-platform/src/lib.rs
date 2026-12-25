//! 平台适配层（PAL）：全仓「操作系统差异」的唯一收口处。
//!
//! 这一层只回答**平台问题**，不含任何业务逻辑：
//! 入口句柄怎么交给 winit、事件循环怎么建、外壳命令怎么调（打开文件 / 目录）、
//! 子进程怎么脱离父控制台、Android 的原生手柄事件怎么进来、APK 里的字体怎么找。
//!
//! 上层（`r3e-runtime` / `r3e-render` / `r3e-launcher`）因此**不再出现**
//! `cfg(target_os = ...)`：需要平台行为就调本层，需要平台身份就用 [`Platform`]。
//!
//! 唯一例外是 `r3e-app/src/lib.rs` 的 `android_main`：它是 Android OS 的入口符号，
//! 只能由最终产物 crate 导出，那一行 `#[cfg(target_os = "android")]` 不属于平台行为
//! 分叉。这条边界由 `crates/r3e-platform/tests/platform_cfg_guard.rs` 扫描源码看守。
//!
//! # 平台清单
//! | 平台 | 文件 | 状态 |
//! |---|---|---|
//! | Android | [`os::android`] | 完整：`run_entry` 入口驱动 + NativeActivity 句柄交接 + JNI 项目根 + 包内字体 + 手柄事件桥 |
//! | iOS | [`os::ios`] | 占位：签名齐全，实现显式返回「未支持」并写明缺口 |
//! | macOS | [`os::macos`] | 完整 |
//! | Windows | [`os::windows`] | 完整 |
//! | Linux | [`os::linux`] | 完整 |
//! | 其他 / Web | [`os::other`] | 兜底：不支持的能力一律显式失败，不静默降级 |
//!
//! # 新增一个平台
//! 1. 在 `os/` 加一个文件，实现 `os` 暴露的那组同名函数（少一个就编译不过）；
//! 2. 在 `os/mod.rs` 的 cfg 表里加一行；
//! 3. 给 [`Platform`] 加一个变体，并补 `current()` / `name()` 各一行。
//!
//! 上层一行都不用改。这也是「主循环不认识手机」那条约束的延伸：
//! **认识平台的只有本 crate**。
//!
//! # 刻意不放在这里的
//! - 字体候选路径表：那是纯路径数据（没有 OS API 调用），真源在 `r3e_core::text_fonts`，
//!   是一张**全平台合并**的候选表——不存在的路径由调用方 `exists()` 跳过，所以表里
//!   没有 `cfg`；本层只负责需要文件系统与平台约定的部分（APK 解压目录里的字体 +
//!   系统拉丁兜底，见 [`os::android::bundled_fonts`]）。
//! - 图形后端偏好：那是渲染策略（`r3e_render::GfxPlatform`），本层只提供
//!   [`Platform`] 这一份平台身份，渲染层自行映射。

/// 运行平台身份。
///
/// `#[non_exhaustive]`：新增平台不算破坏性改动——外部 `match` 必须带 `_` 分支。
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    Android,
    Ios,
    MacOs,
    Windows,
    Linux,
    Web,
    Other,
}

impl Platform {
    /// 当前编译目标所在平台。
    pub const fn current() -> Self {
        if cfg!(target_arch = "wasm32") {
            Self::Web
        } else if cfg!(target_os = "android") {
            Self::Android
        } else if cfg!(target_os = "ios") {
            Self::Ios
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else {
            Self::Other
        }
    }

    /// 稳定的小写名字（日志 / 诊断用）。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Android => "android",
            Self::Ios => "ios",
            Self::MacOs => "macos",
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::Web => "web",
            Self::Other => "other",
        }
    }

    /// [`Platform::name`] 的逆（大小写与首尾空白不敏感）。
    pub fn from_name(name: &str) -> Option<Self> {
        let token = name.trim().to_ascii_lowercase();
        Some(match token.as_str() {
            "android" => Self::Android,
            "ios" => Self::Ios,
            "macos" | "mac" | "osx" => Self::MacOs,
            "windows" | "win" => Self::Windows,
            "linux" => Self::Linux,
            "web" | "wasm" => Self::Web,
            "other" => Self::Other,
            _ => return None,
        })
    }

    /// 移动端（触屏为主、应用生命周期由系统托管）。
    pub const fn is_mobile(self) -> bool {
        matches!(self, Self::Android | Self::Ios)
    }

    /// 桌面端（有窗口系统、可拉起外部进程）。
    pub const fn is_desktop(self) -> bool {
        matches!(self, Self::Windows | Self::MacOs | Self::Linux)
    }
}

impl std::fmt::Display for Platform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

pub mod eventloop;
pub mod shell;

#[cfg(target_os = "android")]
pub use os::android;
pub use os::{gamepad, has_native_gamepad};

mod os;

#[cfg(test)]
mod tests {
    use super::Platform;

    #[test]
    fn current_platform_is_recognizable() {
        let platform = Platform::current();
        assert!(!platform.name().is_empty());
        // 跑测试的机器必然是桌面三选一，这里顺带盯住 `current()` 的判定顺序。
        assert!(platform.is_desktop(), "测试机应为桌面平台，实为 {platform}");
        assert!(!platform.is_mobile());
    }

    #[test]
    fn names_roundtrip_and_accept_aliases() {
        for platform in [
            Platform::Android,
            Platform::Ios,
            Platform::MacOs,
            Platform::Windows,
            Platform::Linux,
            Platform::Web,
            Platform::Other,
        ] {
            assert_eq!(Platform::from_name(platform.name()), Some(platform));
        }
        assert_eq!(Platform::from_name("  Windows "), Some(Platform::Windows));
        assert_eq!(Platform::from_name("osx"), Some(Platform::MacOs));
        assert_eq!(Platform::from_name("wasm"), Some(Platform::Web));
        assert_eq!(Platform::from_name("solaris"), None);
    }
}
