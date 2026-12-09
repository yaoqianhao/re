//! 造边后处理（P9）：基于单采样深度的描边与遮挡高亮。
//!
//! 一次全屏 draw 同时处理两个效果，参数全部走一个 64B uniform；
//! 两者强度都为 0 时 `render` 零 GPU 命令，HDR 与旧场景逐像素一致。
//! 深度来自 renderer 已有的单采样 `depth_view`（与 SSAO / god_rays 同源）。

use bytemuck::{Pod, Zeroable};

/// 与 `edge.wgsl` 的 `struct Params` 逐字段一致（64 字节，16 对齐）。
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct EdgeParams {
    outline_tint: [f32; 4],
    edge_params: [f32; 4],
    occlude_tint: [f32; 4],
    screen: [f32; 4],
}

/// 本帧实际提交的效果（供探针 / 测试读取）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgeStats {
    pub outline: bool,
    pub occlude: bool,
    pub passes: u32,
}

pub use r3e_core::edge::EdgeSettings;

pub struct EdgePass {
    _params_buffer: wgpu::Buffer,
    // wgpu 资源句柄：bind group 依赖其布局，持有以维持校验期生命周期；当前无读取点。
    #[allow(dead_code)]
    params_layout: wgpu::BindGroupLayout,
    params_bind_group: wgpu::BindGroup,
    source_layout: wgpu::BindGroupLayout,
    source_bind_group: Option<wgpu::BindGroup>,
    pipeline: wgpu::RenderPipeline,
    size: (u32, u32),
    stats: EdgeStats,
}

impl EdgePass {
    pub fn new(device: &wgpu::Device, size: (u32, u32)) -> Self {
        let params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-edge-params"),
            size: std::mem::size_of::<EdgeParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let params_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-edge-params-bgl"),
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
            label: Some("r3e-edge-params-bg"),
            layout: &params_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: params_buffer.as_entire_binding(),
            }],
        });

        let source_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-edge-source-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("r3e-edge-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("edge.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("r3e-edge-layout"),
            bind_group_layouts: &[Some(&params_layout), Some(&source_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("r3e-edge-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba16Float,
                    // 加法混合：shader 只输出增量，alpha=0 不改目标 alpha。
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
            multiview_mask: None,
            cache: None,
        });

        Self {
            _params_buffer: params_buffer,
            params_layout,
            params_bind_group,
            source_layout,
            source_bind_group: None,
            pipeline,
            size,
            stats: EdgeStats::default(),
        }
    }

    /// 窗口尺寸或 HDR/depth 视图变化后重建源绑定组。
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
        self.source_bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r3e-edge-source-bg"),
            layout: &self.source_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth_view),
            }],
        }));
    }

    /// 记录本帧造边命令。关闭态零命令，HDR 不变。
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        settings: &EdgeSettings,
    ) {
        let settings = settings.sanitized();
        if settings.is_neutral() {
            self.stats = EdgeStats::default();
            return;
        }
        let Some(source) = self.source_bind_group.as_ref() else {
            self.stats = EdgeStats::default();
            return;
        };
        let params = EdgeParams {
            outline_tint: [
                settings.outline_tint[0],
                settings.outline_tint[1],
                settings.outline_tint[2],
                settings.outline_intensity,
            ],
            edge_params: [
                settings.depth_threshold,
                settings.outline_width,
                settings.occlude_intensity,
                settings.occlude_threshold,
            ],
            occlude_tint: [
                settings.occlude_tint[0],
                settings.occlude_tint[1],
                settings.occlude_tint[2],
                0.0,
            ],
            screen: [self.size.0 as f32, self.size.1 as f32, 0.0, 0.0],
        };
        queue.write_buffer(&self._params_buffer, 0, bytemuck::bytes_of(&params));

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("r3e-edge-pass"),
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
            pass.set_bind_group(1, source, &[]);
            pass.draw(0..3, 0..1);
        }
        self.stats = EdgeStats {
            outline: settings.outline_intensity > 0.0,
            occlude: settings.occlude_intensity > 0.0,
            passes: 1,
        };
        let _ = device;
    }

    pub fn stats(&self) -> EdgeStats {
        self.stats
    }
}
