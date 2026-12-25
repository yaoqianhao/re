//! UI 通道的贴图对象：建纹理 + 绑定组 + 写入像素。
//!
//! 从 `ui.rs` 拆出来的理由只有一条：那边贴着 800 行门禁，而修「整条 UI 通道看不见」
//! 需要在这里补上像素上传（wgpu 纹理默认零初始化，不写就是全 0 → alpha 0）。
//!
//! 一个 `UiTexture` 绑死一组 `(texture layout, sampler)`，因此「纯色回退用的 1×1 白图」
//! 与「按路径缓存的图片」走同一条创建路径，只有 `TextureImage` 的内容不同。

use r3e_core::mesh::TextureImage;

/// 一个已上传的 UI 纹理。
pub(crate) struct UiTexture {
    pub(crate) bind_group: wgpu::BindGroup,
    _texture: wgpu::Texture,
    _view: wgpu::TextureView,
}

impl UiTexture {
    /// 建纹理、写像素、建绑定组。尺寸非法 / 超上限返回 `None`（调用方回退白图）。
    pub(crate) fn create(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        image: &TextureImage,
    ) -> Option<Self> {
        if !image.is_valid() || image.width == 0 || image.height == 0 {
            return None;
        }
        if image.width > super::ui::MAX_UI_TEXTURE_DIM
            || image.height > super::ui::MAX_UI_TEXTURE_DIM
        {
            log::warn!(
                "UI 图片 {}x{} 超过上限 {}，按加载失败处理",
                image.width,
                image.height,
                super::ui::MAX_UI_TEXTURE_DIM
            );
            return None;
        }
        let size = wgpu::Extent3d {
            width: image.width,
            height: image.height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-ui-texture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        // 必须真的写入像素：wgpu 纹理默认零初始化，采样回来 (0,0,0,0) 乘上颜色后
        // alpha 恒为 0 —— 四边形都画了，整条 UI 通道却什么都看不见。
        queue.write_texture(
            texture.as_image_copy(),
            &image.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(image.width * 4),
                rows_per_image: Some(image.height),
            },
            size,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r3e-ui-texture-bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        Some(Self {
            bind_group,
            _texture: texture,
            _view: view,
        })
    }
}
