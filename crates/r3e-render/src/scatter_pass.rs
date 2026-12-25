//! C-4：KHR_materials_scatter 体积模式屏幕空间扩散 pass。
//!
//! 两段式：
//! 1. **LUT pre-pass**（宿主在 frame.rs 编排，本文件只提供纹理与 draw 过滤）
//!    ——主管线把散射材质分区画进 [`ScatterPass::lut_view`]；
//! 2. **卷积 pass**（[`ScatterPass::render`]）——全屏三角形对 LUT 做
//!    Burley 剖面卷积，加法混合写回 HDR（与 [`crate::edge_pass`] 同口径）。
//!
//! 无散射材质时宿主跳过两段（零迁移）：LUT 不清屏、卷积零命令，
//! HDR 与历史基线逐像素一致。半径由场景材质的 attenuationDistance 与
//! scatter_strength 换算，材质不带散射参数时半径 = 0，卷积同样零输出。

use bytemuck::{Pod, Zeroable};

/// 与 `scatter.wgsl` 的 `struct Params` 逐字段一致（32 字节，16 对齐）。
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct ScatterParams {
    /// xy = 屏幕尺寸（像素），z = 世界半径，w = 遮挡判据 NDC 深度差。
    screen_radius: [f32; 4],
    /// x = znear，y = zfar，z = tan(fov/2)，w = LUT alpha 门限。
    proj: [f32; 4],
}

/// 本帧散射 pass 的读数（供探针 / 测试）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScatterStats {
    /// LUT pre-pass 是否执行（有散射材质才执行）。
    pub prepass: bool,
    /// 卷积 pass 是否提交（prepass 且半径 ≥ 1 像素才提交）。
    pub convolve: bool,
    /// 卷积半径（像素）。
    pub radius_px: f32,
}

/// 屏幕空间次表面散射 pass。
pub struct ScatterPass {
    /// LUT pre-pass 的 4× 颜色目标（主/变体管线都是 MSAA 口径）。
    lut_msaa_texture: wgpu::Texture,
    lut_msaa_view: wgpu::TextureView,
    /// LUT pre-pass 专用 4× 深度（只含散射几何）：重画同一批几何不能用预通道深度
    /// （Less 对等深全灭），独立深度让散射材质自遮挡正确；被遮挡物盖住的
    /// 区域由卷积端「主深度 vs LUT 深度一致性」判据剔除。
    lut_depth_texture: wgpu::Texture,
    lut_depth_view: wgpu::TextureView,
    /// LUT 的 1× resolve 目标（卷积 pass 读它）。
    lut_texture: wgpu::Texture,
    /// LUT pre-pass 的颜色目标（宿主把散射材质画进来）。
    lut_view: wgpu::TextureView,
    params_buffer: wgpu::Buffer,
    #[allow(dead_code)]
    params_layout: wgpu::BindGroupLayout,
    params_bind_group: wgpu::BindGroup,
    source_layout: wgpu::BindGroupLayout,
    source_bind_group: Option<wgpu::BindGroup>,
    /// NonFiltering 占位 sampler：LUT 读取走 textureLoad，不实际采样。
    _sampler: wgpu::Sampler,
    pipeline: wgpu::RenderPipeline,
    size: (u32, u32),
    stats: ScatterStats,
}

impl ScatterPass {
    /// [`Self::new`] + [`Self::resize`] 一步到位（初始化期一次性建齐）。
    pub fn new_with_depth(
        device: &wgpu::Device,
        size: (u32, u32),
        depth_view: &wgpu::TextureView,
    ) -> Self {
        let mut pass = Self::new(device, size);
        pass.resize(device, size, depth_view);
        pass
    }

    pub fn new(device: &wgpu::Device, size: (u32, u32)) -> Self {
        let (lut_msaa_texture, lut_msaa_view, lut_texture, lut_view) =
            Self::create_lut_targets(device, size);
        let params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-scatter-params"),
            size: std::mem::size_of::<ScatterParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let params_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-scatter-params-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let params_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r3e-scatter-params-bg"),
            layout: &params_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: params_buffer.as_entire_binding(),
            }],
        });
        let source_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-scatter-source-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        // LUT 深度是 4× MSAA（与主管线同口径），shader 端
                        // texture_depth_multisampled_2d 取 sample 0。
                        multisampled: true,
                    },
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("r3e-scatter-sampler"),
            ..Default::default()
        });
        let (lut_depth_texture, lut_depth_view) = Self::create_lut_depth(device, size);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("r3e-scatter-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("scatter.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("r3e-scatter-layout"),
            bind_group_layouts: &[Some(&params_layout), Some(&source_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("r3e-scatter-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::postfx::HDR_FORMAT,
                    // 加法混合：shader 只输出增量，alpha 不改目标。
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            lut_msaa_texture,
            lut_msaa_view,
            lut_depth_texture,
            lut_depth_view,
            lut_texture,
            lut_view,
            params_buffer,
            params_layout,
            params_bind_group,
            source_layout,
            source_bind_group: None,
            _sampler: sampler,
            pipeline,
            size,
            stats: ScatterStats::default(),
        }
    }

    /// LUT 三件套：4× MSAA 颜色 + 4× 深度 + 1× resolve 目标。
    ///
    /// 颜色/深度必须是 4×：主/变体管线的 attachment 全是 MSAA 口径，单采样
    /// 目标会被 wgpu 判 sample count 不兼容（实测 R1 崩在 set_pipeline）。
    fn create_lut_targets(
        device: &wgpu::Device,
        size: (u32, u32),
    ) -> (
        wgpu::Texture,
        wgpu::TextureView,
        wgpu::Texture,
        wgpu::TextureView,
    ) {
        let extent = wgpu::Extent3d {
            width: size.0.max(1),
            height: size.1.max(1),
            depth_or_array_layers: 1,
        };
        let msaa = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-scatter-lut-msaa"),
            size: extent,
            mip_level_count: 1,
            sample_count: crate::MSAA_SAMPLE_COUNT,
            dimension: wgpu::TextureDimension::D2,
            format: crate::postfx::HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let msaa_view = msaa.create_view(&wgpu::TextureViewDescriptor::default());
        let resolve = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-scatter-lut"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::postfx::HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let resolve_view = resolve.create_view(&wgpu::TextureViewDescriptor::default());
        (msaa, msaa_view, resolve, resolve_view)
    }

    fn create_lut_depth(
        device: &wgpu::Device,
        size: (u32, u32),
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-scatter-lut-depth"),
            size: wgpu::Extent3d {
                width: size.0.max(1),
                height: size.1.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: crate::MSAA_SAMPLE_COUNT,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }

    /// 窗口尺寸变化后重建 LUT 与源绑定组。
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
        depth_view: &wgpu::TextureView,
    ) {
        if size == self.size && self.source_bind_group.is_some() {
            return;
        }
        self.size = size;
        let (msaa_texture, msaa_view, lut_texture, lut_view) =
            Self::create_lut_targets(device, size);
        self.lut_msaa_texture = msaa_texture;
        self.lut_msaa_view = msaa_view;
        self.lut_texture = lut_texture;
        self.lut_view = lut_view;
        let (depth_texture, lut_depth_view) = Self::create_lut_depth(device, size);
        self.lut_depth_texture = depth_texture;
        self.lut_depth_view = lut_depth_view;
        self.source_bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r3e-scatter-source-bg"),
            layout: &self.source_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&self.lut_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self._sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.lut_depth_view),
                },
            ],
        }));
    }

    /// LUT pre-pass 的颜色/深度附件与 resolve 目标（宿主在主 pass 编排里调用）。
    /// 返回 (4× 颜色视图, 4× 深度视图, 1× resolve 视图, 清屏值)。
    pub(crate) fn lut_target(
        &self,
    ) -> (
        &wgpu::TextureView,
        &wgpu::TextureView,
        &wgpu::TextureView,
        wgpu::Color,
    ) {
        // 清屏 alpha = 0：非散射像素门控判据（shader 端 gate 检查）。
        (
            &self.lut_msaa_view,
            &self.lut_depth_view,
            &self.lut_view,
            wgpu::Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            },
        )
    }

    /// 记录本帧卷积命令。半径（世界）不足触发阈值时零命令。
    ///
    /// `radius_world` = attenuationDistance × scatter_strength（世界单位），
    /// `depth_band` = 遮挡判据的 NDC 深度差阈值；`camera` 提供投影参数
    /// （半径换算逐像素进行，近处扩散大、远处扩散小）。
    ///
    /// 参考 `punctual.glsl:206-267` 的幅度是 `multiscatterColor`，卷积端不再乘
    /// 任何强度 —— `scatterStrength` 已经折进半径（`mesh_cache::asset_scatter_params`），
    /// 颜色折进 LUT（见 `shader_variants_inject::scatter`）。
    pub fn render(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        radius_world: f32,
        depth_band: f32,
        camera: &r3e_core::Camera,
    ) {
        if self.source_bind_group.is_none() || radius_world <= 0.0 {
            self.stats = ScatterStats {
                prepass: false,
                convolve: false,
                radius_px: 0.0,
            };
            return;
        }
        let params = ScatterParams {
            screen_radius: [
                self.size.0.max(1) as f32,
                self.size.1.max(1) as f32,
                radius_world,
                depth_band,
            ],
            proj: [
                camera.znear.max(1e-6),
                camera.zfar.max(camera.znear + 1e-6),
                (camera.fov_deg.to_radians() * 0.5).tan(),
                0.5,
            ],
        };
        queue.write_buffer(&self.params_buffer, 0, bytemuck::bytes_of(&params));
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("r3e-scatter-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.params_bind_group, &[]);
            pass.set_bind_group(1, self.source_bind_group.as_ref().unwrap(), &[]);
            pass.draw(0..3, 0..1);
        }
        self.stats = ScatterStats {
            prepass: true,
            convolve: true,
            radius_px: radius_world,
        };
    }

    pub fn stats(&self) -> ScatterStats {
        self.stats
    }
}
