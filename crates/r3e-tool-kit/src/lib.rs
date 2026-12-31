//! r3e 工具套件共享层：把「打开窗口 / 嵌引擎视口 / 选文件 / 找项目根」收口成一份实现。
//!
//! 四个独立工具（`neohuman-studio` / `particle-editor` / `asset3d-gui` / `anim-editor`）
//! 各自仍是独立 crate + 独立 exe，但 GUI 壳与 GPU 视口只在这里写一次：
//! 统一用 eframe 0.38（vendored egui-wgpu → wgpu 31）与引擎同源设备，
//! 统一经 `r3e_runtime::PreviewHost` 装配模型 / 粒子特效，
//! 再由 `r3e_render::Renderer` 画进原生纹理贴到 egui 上。
//!
//! 这里**不放**任何工具业务：面板、文档模型与命令属于各工具 crate。

pub mod filepick;
pub mod font;
pub mod paths;
pub mod viewport;
mod viewport_focus;

pub use eframe;
pub use r3e_runtime;

pub use filepick::{FilePicker, PickFilter};
pub use font::install_chinese_font;
pub use paths::{default_start_dir, discover_repo_root};
pub use viewport::{ToolViewport, ViewPreset};

/// 以统一窗口配置启动工具 GUI：wgpu 后端、给定窗口尺寸、中文字体已装好。
pub fn run_window<T, F>(
    title: &str,
    inner_size: [f32; 2],
    min_size: [f32; 2],
    build: F,
) -> eframe::Result<()>
where
    T: eframe::App + 'static,
    F: FnOnce(&eframe::CreationContext<'_>) -> T + 'static,
{
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size(inner_size)
            .with_min_inner_size(min_size),
        ..Default::default()
    };
    eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            install_chinese_font(&cc.egui_ctx);
            Ok(Box::new(build(cc)))
        }),
    )
}
