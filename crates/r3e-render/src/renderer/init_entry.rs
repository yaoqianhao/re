//! Renderer 的构造入口：窗口（`new`）与宿主设备离屏（`new_offscreen`）。
//!
//! 从 `init_new.rs` 拆出：资源装配是近千行的大块，入口只有几十行，
//! 分开之后「多一种构造方式」不再把装配文件往 800 行门禁上推。

use super::*;

impl Renderer {
    pub fn new(window: Arc<Window>) -> Result<Self, String> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);

        // 扩展四十四：设备获取下沉到 `gfx` 抽象层。这里只表达「按选择打开上下文」，
        let selection = gfx::selection()?;
        log::info!("图形 API 选择: {}", selection.describe());
        let context = gfx::create_context(&selection, Arc::clone(&window))?;
        let gfx::GfxContext {
            info: gfx_info,
            device,
            queue,
            surface,
            config,
            ..
        } = context;
        Ok(Self::build(
            device,
            queue,
            gfx_info,
            Some(surface),
            config,
            (width, height),
        ))
    }

    /// 用**宿主已有的 wgpu 设备**构造渲染器（无窗口、无 swapchain）。
    ///
    /// P4 内嵌实时预览走这条路：启动器（eframe 0.38 → vendored egui-wgpu → wgpu 31）
    /// 与引擎共用同一个 `Device`/`Queue`，画面直接渲进宿主给的纹理视图，
    /// 不再需要「子进程渲染 → CPU 读回 → 管道传帧」的折中。
    ///
    /// `surface` 因而是 `None`：`render_report` 的窗口上屏路径在这种构造下
    /// 不可用，调用方应走 [`Self::render_to_texture`]；`capture_frame` 不受影响。
    pub fn new_offscreen(
        device: wgpu::Device,
        queue: wgpu::Queue,
        gfx_info: gfx::GfxInfo,
        format: wgpu::TextureFormat,
        size: (u32, u32),
    ) -> Self {
        // 没有 swapchain 也保留一份配置：后处理按 `config.format` 决定输出格式，
        // `capture_frame` 按它决定 RGBA/BGRA 的 swizzle，口径与窗口路径一致。
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.0.max(1),
            height: size.1.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: vec![],
            // wgpu 31 的色彩空间字段；离屏预览与窗口一致走 sRGB。
            color_space: wgpu::SurfaceColorSpace::Srgb,
        };
        Self::build(device, queue, gfx_info, None, config, size)
    }
}
