//! 完全版透射辅助 pass：scene_snapshot 的 mip 链生成。
//!
//! copy 完 mip 0 后，逐层用 compute 2x2 downsample 生成 mip 1..N-1。
//! 粗糙透射据此得到模糊背景折射。

/// 按渲染尺寸决定快照 mip 层数（屏幕尺寸自适应）。
///
/// 参考实现的 framebuffer 恒为 1024、4 层够用。层数需求随分辨率增长：
/// 同一物理模糊尺度 `1024 / 2^lod` 换算到 `W` 宽纹理上，需要
/// `lod = log2(W) - 10 + 10·roughness·ior`，8K(7680) 下 roughness=1 时 lod≈13，
/// 实际受层数限制 —— 所以层数必须跟着宽走，否则高分辨率下折射被卡在浅层，
/// 玻璃珠会糊成一片平均色（看起来"不透明"）。
///
/// 公式：`4 + ceil(log2(max(W,H)/1024))`，夹在 `[4, 8]`（8 层足够覆盖 8K 的
/// 需要，也不至于为小窗口白建纹理）。
pub(crate) fn snapshot_mip_levels(size: (u32, u32)) -> u32 {
    let max_dim = size.0.max(size.1).max(1) as f32;
    let extra = (max_dim / 1024.0).log2().ceil().max(0.0) as u32;
    let levels = (4 + extra).clamp(4, 8);
    // 不能超过该尺寸纹理本身能拥有的层数（floor(log2(max))+1）。
    let limit = (max_dim.log2().floor() as u32).saturating_add(1);
    levels.min(limit.max(1))
}

/// 建快照纹理 + 对应 mip pass（层数按尺寸自适应）。
///
/// 初始化与窗口 resize 共用同一条路径：层数依赖尺寸，重建时必须换掉整套
/// （纹理 / 视图 / pass），否则每帧 copy 的 extent 与纹理尺寸不符会撞校验。
pub(crate) fn create_scene_snapshot(
    device: &wgpu::Device,
    size: (u32, u32),
) -> (wgpu::Texture, wgpu::TextureView, SnapshotMipPass) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("r3e-scene-snapshot"),
        size: wgpu::Extent3d {
            width: size.0.max(1),
            height: size.1.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: snapshot_mip_levels(size),
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: crate::postfx::HDR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::STORAGE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let pass = SnapshotMipPass::new(device, &texture, size);
    (texture, view, pass)
}

pub(crate) struct SnapshotMipPass {
    pipeline_h: wgpu::ComputePipeline,
    pipeline_v: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// 本实例的 mip 层数（由 [`snapshot_mip_levels`] 按尺寸算出）。
    levels: u32,
    params_h: Vec<wgpu::Buffer>,
    params_v: Vec<wgpu::Buffer>,
    src_views: Vec<wgpu::TextureView>,
    /// separable 中间纹理：每层一张（尺寸 = 该层目标尺寸）。
    // 纹理句柄：由 tmp_views 引用，保留以维持 view 生命周期（无直接读取点）。
    #[allow(dead_code)]
    tmp_textures: Vec<wgpu::Texture>,
    tmp_views: Vec<wgpu::TextureView>,
    dst_views: Vec<wgpu::TextureView>,
    size: (u32, u32),
}

impl SnapshotMipPass {
    pub(crate) fn new(device: &wgpu::Device, snapshot: &wgpu::Texture, size: (u32, u32)) -> Self {
        let levels = snapshot_mip_levels(size);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-snapshot-mip-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: crate::postfx::HDR_FORMAT,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("r3e-snapshot-mip-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../snapshot_mip.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("r3e-snapshot-mip-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let make_pipeline = |entry: &'static str, label: &'static str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let pipeline_h = make_pipeline("downsample_h", "r3e-snapshot-mip-h");
        let pipeline_v = make_pipeline("downsample_v", "r3e-snapshot-mip-v");
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("r3e-snapshot-mip-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let make_params = |label: &'static str| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        // 每层一组独立参数缓冲。曾经是一层共用一个 `params_h/params_v`，而
        // `encode()` 在**同一次 submit 之前**把三层的参数连续写进同一个缓冲 ——
        // GPU 真正执行时读到的全是最后一层（i=2, sigma=1.5）的参数，前两层
        // 的 `textureStore` 按错误尺寸越界写，mip 1..3 全是垃圾。表现是
        // 「lod>0 的透射一片死黑」而「改 mip 生成算法画面完全不变」。
        let params_h: Vec<_> = (0..levels - 1)
            .map(|_| make_params("r3e-snapshot-mip-params-h"))
            .collect();
        let params_v: Vec<_> = (0..levels - 1)
            .map(|_| make_params("r3e-snapshot-mip-params-v"))
            .collect();
        let level_view = |level: u32| {
            snapshot.create_view(&wgpu::TextureViewDescriptor {
                label: Some("r3e-snapshot-mip-level"),
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let src_views = (0..levels - 1).map(level_view).collect();
        let dst_views = (1..levels).map(level_view).collect();
        let (tmp_textures, tmp_views): (Vec<_>, Vec<_>) = (0..levels - 1)
            .map(|i| {
                let w = (size.0 >> i).max(1) >> 1;
                let h = (size.1 >> i).max(1) >> 1;
                let t = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("r3e-snapshot-mip-tmp"),
                    size: wgpu::Extent3d {
                        width: w.max(1),
                        height: h.max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: crate::postfx::HDR_FORMAT,
                    usage: wgpu::TextureUsages::STORAGE_BINDING
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                let v = t.create_view(&wgpu::TextureViewDescriptor::default());
                (t, v)
            })
            .unzip();

        Self {
            pipeline_h,
            pipeline_v,
            layout,
            sampler,
            levels,
            params_h,
            params_v,
            src_views,
            tmp_textures,
            tmp_views,
            dst_views,
            size,
        }
    }

    pub(crate) fn encode(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        for i in 0..self.levels as usize - 1 {
            let sw = (self.size.0 >> i).max(1);
            let sh = (self.size.1 >> i).max(1);
            let dw = (sw >> 1).max(1);
            let dh = (sh >> 1).max(1);
            let sigma = 0.5 + i as f32 * 0.5;

            // 水平：src mip i → tmp i。
            let bits = [
                sw as f32, sh as f32, dw as f32, dh as f32, sigma, 0.0, 0.0, 0.0,
            ];
            queue.write_buffer(&self.params_h[i], 0, bytemuck::cast_slice(&bits));
            self.dispatch(
                device,
                encoder,
                &self.pipeline_h,
                &self.params_h[i],
                &self.src_views[i],
                &self.tmp_views[i],
                dw,
                dh,
                "r3e-snapshot-mip-h-pass",
            );

            // 垂直：tmp i → dst mip i+1（src 尺寸用 tmp 尺寸 = dw×dh）。
            let bits2 = [
                dw as f32, dh as f32, dw as f32, dh as f32, sigma, 1.0, 0.0, 0.0,
            ];
            queue.write_buffer(&self.params_v[i], 0, bytemuck::cast_slice(&bits2));
            self.dispatch(
                device,
                encoder,
                &self.pipeline_v,
                &self.params_v[i],
                &self.tmp_views[i],
                &self.dst_views[i],
                dw,
                dh,
                "r3e-snapshot-mip-v-pass",
            );
        }
    }

    // clippy::too_many_arguments：mip 生成 dispatch 显式接收每层视图与采样器，参数多是有意的依赖注入
    #[allow(clippy::too_many_arguments)]
    fn dispatch(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::ComputePipeline,
        params: &wgpu::Buffer,
        src: &wgpu::TextureView,
        dst: &wgpu::TextureView,
        dw: u32,
        dh: u32,
        label: &'static str,
    ) {
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r3e-snapshot-mip-bg"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(src),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(dst),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: params.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(label),
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(dw.div_ceil(8), dh.div_ceil(8), 1);
    }
}
