//! 截图：离屏渲染一帧并把像素读回 CPU（P0-4）。
//!
//! 从 `frame.rs` 拆出来的理由只有一条：`render_to_view` 已经贴着 800 行门禁，
//! 而 B8-b 的 splat pass 要在主链路里加几行。截图这段是**独立职责**
//! （离屏目标 + 行填充处理 + map_async 读回），拆走最干净。

use r3e_core::Scene;

use super::*;

impl Renderer {
    /// 离屏渲染入口：把场景画进**调用方给的纹理视图**（内嵌实时预览用）。
    ///
    /// 与窗口上屏共用 [`Self::render_to_view`]，阴影 / 后处理 / 文本逐像素同源，
    /// 唯一差别是结尾不做 `queue.present`——画面的所有权在调用方手里。
    pub fn render_to_texture(&mut self, scene: &Scene, view: &wgpu::TextureView) {
        self.render_to_view(scene, view);
    }

    /// 取一帧 swapchain 纹理。`None` = 本帧应跳过（surface 失效 / 非致命错误）。
    /// 供 `render` / `render_report` / `capture_frame` 共用同一段错误处理。
    pub(crate) fn acquire_surface_frame(&mut self) -> Option<wgpu::SurfaceTexture> {
        // 离屏构造（启动器内嵌预览）没有 swapchain，直接走上屏跳过路径。
        let surface = self.surface.as_ref()?;
        match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) => Some(f),
            wgpu::CurrentSurfaceTexture::Suboptimal(f) => {
                surface.configure(&self.device, &self.config);
                Some(f)
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                log::warn!("surface 已失效，重新配置");
                surface.configure(&self.device, &self.config);
                None
            }
            other => {
                log::debug!("跳帧: {other:?}");
                None
            }
        }
    }

    /// 离屏渲染一帧并把像素读回 CPU（P0-4 截图）。
    /// 走 [`Self::render_to_view`]，画面与窗口同源；区别是目标为普通纹理、读回 alpha 置 255。
    /// 本方法会推进一帧（frame_index / 阴影 / 后处理历史各前进一格）。
    pub fn capture_frame(&mut self, scene: &Scene) -> Result<CapturedFrame, String> {
        let (width, height) = self.size;
        if width == 0 || height == 0 {
            return Err(format!("绘制尺寸异常（{width}x{height}），无法截图"));
        }
        let format = self.config.format;
        // 复制粒度决定了读回的排布，非 8bit RGBA/BGRA 的 surface 这里直接拒绝，
        // 而不是给出一张被解读错位的花屏图。
        let swizzle_bgra = match format {
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => true,
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => false,
            other => {
                return Err(format!(
                    "surface 格式 {other:?} 不是 8bit RGBA/BGRA，暂不支持截图"
                ))
            }
        };

        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-capture-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.render_to_view(scene, &view);

        // copy_texture_to_buffer 要求每行按 256 字节对齐：行尾填充必须自己丢掉，
        // 否则图像会沿对角线逐行倾斜。
        let unpadded_row = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_row = unpadded_row.div_ceil(align) * align;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-capture-readback"),
            size: u64::from(padded_row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("r3e-capture-blit"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));

        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|err| format!("等待 GPU 读回失败: {err:?}"))?;
        match receiver.recv() {
            Ok(Ok(())) => {}
            Ok(Err(err)) => return Err(format!("映射截图缓冲失败: {err:?}")),
            Err(err) => return Err(format!("截图回调未送达: {err}")),
        }

        let mapped = slice
            .get_mapped_range()
            .map_err(|err| format!("读取截图缓冲失败: {err:?}"))?;
        let mut rgba8 = Vec::with_capacity((unpadded_row * height) as usize);
        for row in 0..height {
            let start = (row * padded_row) as usize;
            let line = &mapped[start..start + unpadded_row as usize];
            for px in line.chunks_exact(4) {
                if swizzle_bgra {
                    rgba8.extend_from_slice(&[px[2], px[1], px[0], 255]);
                } else {
                    rgba8.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
        }
        drop(mapped);
        buffer.unmap();

        Ok(CapturedFrame {
            width,
            height,
            rgba8,
            format,
        })
    }
}
