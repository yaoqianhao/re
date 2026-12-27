//! splat 的 GPU 侧（`KHR_gaussian_splatting`，B8）：三条管线 + 两张自己的目标。
//!
//! 为什么单独一个文件：这里是「声明空间里合成 → 解码 → 显示域 over」的落地，
//! 与 `splat.rs` 的纯 CPU 收集逻辑没有共享状态；拆开两边都离 800 行门禁有余量。
//!
//! 四个必须记住的点：
//! 1. splat 目标**每段清零一次**：`Load` 会把上一段的结果带进来（段间可能是不同
//!    颜色空间，混在一起等于在两个空间里各解码一半）；
//! 2. 显示域目标**本帧第一段清零**，其余段 `Load` 累加 —— 段的先后就是全局远→近
//!    顺序，所以段间 over 的顺序天然正确（见 `splat.rs` 的结合律论证）；
//! 3. resolve 用**动态偏移**区分两种颜色空间：`queue.write_buffer` 是全帧一次性的，
//!    两段的 uniform 若共用一个偏移，后写的那份会覆盖先写的；
//! 4. 最后的 over 发生在 composite **之后**（A-1）：splat 是显示域图层，
//!    场景的 exposure / tonemap 不该乘到它头上（见 `splat_overlay.wgsl`）。

use bytemuck::{Pod, Zeroable};
use r3e_core::splat::SplatColorSpace;
use r3e_core::Scene;

use crate::splat::{collect_splats_in_view, SplatInstance, SplatSegment, SplatStats};

/// 视口 uniform（16 字节，`vec4` 对齐）。
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SplatViewUniform {
    size: [f32; 4],
}

/// resolve 的配置：`params.x` = 0 表示要解码 sRGB，1 表示已是线性。
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ResolveUniform {
    params: [u32; 4],
}

/// resolve 的 uniform 槽位步长。
///
/// `min_uniform_buffer_offset_alignment` 的下限是 256，这里直接用规范值 ——
/// 两种颜色空间各占一槽，用动态偏移区分，避免「每帧写两次同一份 uniform」这
/// 种在 queue 上必然互相覆盖的写法。
const RESOLVE_SLOT: u64 = 256;

/// 动态偏移的单位是 `u32`（`set_bind_group` 的入参），与 buffer 偏移的 `u64` 不同。
const RESOLVE_SLOT_U32: u32 = 256;

// 槽步长必须满足 `min_uniform_buffer_offset_alignment` 的下限（256），
// 否则动态偏移会被 wgpu 校验直接拒掉。编译期钉住，省一条永远会过的运行期判据。
const _: () = assert!(RESOLVE_SLOT >= 256 && RESOLVE_SLOT % 256 == 0);

const ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
    0 => Float32x2,
    1 => Float32,
    2 => Float32,
    3 => Float32x3,
    4 => Float32x3
];

/// 一段要画的实例：颜色空间 + 在实例缓冲里的连续区间。
#[derive(Clone, Copy)]
struct Run {
    space: SplatColorSpace,
    start: u32,
    count: u32,
}

/// splat 的 GPU 侧：两条管线（画 / resolve）+ 一份目标 + 实例缓冲。
pub struct SplatPass {
    /// 画 splat 的管线（输出声明空间里预乘的颜色）。
    pipeline: wgpu::RenderPipeline,
    view_buffer: wgpu::Buffer,
    view_group: wgpu::BindGroup,
    /// 把 splat 目标解码成线性并 over 到显示域目标。
    resolve_pipeline: wgpu::RenderPipeline,
    resolve_layout: wgpu::BindGroupLayout,
    resolve_uniform: wgpu::Buffer,
    resolve_group: wgpu::BindGroup,
    /// splat 自己的目标（与视口同尺寸）；`Load` 语义与主通道无关。
    target: wgpu::Texture,
    target_view: wgpu::TextureView,
    /// 显示域目标：解码后、**未经场景曝光 / 色调映射**的预乘颜色（线性、钳到 [0,1]）。
    ///
    /// 为什么不直接写进场景 HDR：splat 是 display-referred 的，场景的 exposure /
    /// tonemap 是给三维几何用的；混在一起就再也分不出「哪些像素该被曝光乘」。
    display: wgpu::Texture,
    display_view: wgpu::TextureView,
    /// composite **之后**把显示域 splat over 到最终 LDR 视图。
    overlay_pipeline: wgpu::RenderPipeline,
    overlay_layout: wgpu::BindGroupLayout,
    overlay_group: wgpu::BindGroup,
    size: (u32, u32),
    instances: wgpu::Buffer,
    capacity: usize,
    runs: Vec<Run>,
}

impl SplatPass {
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let view_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("splat-view-uniform"),
            size: std::mem::size_of::<SplatViewUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("splat-view-layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let view_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("splat-view-group"),
            layout: &view_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: view_buffer.as_entire_binding(),
            }],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("splat"),
            source: wgpu::ShaderSource::Wgsl(include_str!("splat.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("splat-pipeline-layout"),
            bind_group_layouts: &[Some(&view_layout)],
            immediate_size: 0,
        });
        // 预乘前向合成：src = (c·α, α)，dst = 1 − α。规范的合成式
        // `C = Σ c_i·α_i·Π_{j<i}(1−α_j)` 正是这条混合态按绘制顺序累加的结果。
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("splat-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<SplatInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &ATTRIBUTES,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            // 无深度附件：splat 之间靠排序，不靠 z。这条也决定了本 pass 必须
            // 单独开（主通道的深度附件是 MSAA 的，splat 不需要）。
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::postfx::HDR_FORMAT,
                    blend: Some(premultiplied_blend()),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        // ---- resolve：读 splat 目标，解码后 over 到 HDR ----
        let resolve_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("splat-resolve-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<ResolveUniform>() as u64,
                        ),
                    },
                    count: None,
                },
            ],
        });
        let resolve_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("splat-resolve-uniform"),
            size: RESOLVE_SLOT * 2,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let resolve_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("splat-resolve"),
            source: wgpu::ShaderSource::Wgsl(include_str!("splat_resolve.wgsl").into()),
        });
        let resolve_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("splat-resolve-pipeline-layout"),
                bind_group_layouts: &[Some(&resolve_layout)],
                immediate_size: 0,
            });
        let resolve_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("splat-resolve-pipeline"),
            layout: Some(&resolve_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &resolve_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &resolve_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::postfx::HDR_FORMAT,
                    blend: Some(premultiplied_blend()),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let (target, target_view) = Self::target_texture(device, (1, 1));
        let resolve_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("splat-resolve-group"),
            layout: &resolve_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&target_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &resolve_uniform,
                        offset: 0,
                        size: wgpu::BufferSize::new(std::mem::size_of::<ResolveUniform>() as u64),
                    }),
                },
            ],
        });

        // ---- overlay：composite 之后把显示域 splat over 到最终视图 ----
        //
        // 这一步是 A-1 的落点：splat 的颜色已经在声明空间里合成、解码、钳到 [0,1]，
        // 到这里它是一张**显示域的图层**（跟 UI 同性质）。放到 composite 之后就
        // 意味着场景的 exposure / tonemap 一个都不会乘到它头上 —— 规范允许最终 C
        // 被 clamp 或 tonemap，这里选 clamp，且是「在声明空间里」钳的。
        let overlay_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("splat-overlay-layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let overlay_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("splat-overlay"),
            source: wgpu::ShaderSource::Wgsl(include_str!("splat_overlay.wgsl").into()),
        });
        let overlay_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("splat-overlay-pipeline-layout"),
                bind_group_layouts: &[Some(&overlay_layout)],
                immediate_size: 0,
            });
        // 目标格式必须由调用方给：composite 的目标是 surface / 截图的离屏视图，
        // 两者共用 `config.format`，不能在 pass 里猜。
        let overlay_pipeline = overlay_render_pipeline(
            device,
            &overlay_pipeline_layout,
            &overlay_shader,
            target_format,
        );
        let (display, display_view) = Self::target_texture(device, (1, 1));
        let overlay_group = Self::overlay_group(device, &overlay_layout, &display_view);

        let instances = Self::instance_buffer(device, 1);
        Self {
            pipeline,
            view_buffer,
            view_group,
            resolve_pipeline,
            resolve_layout,
            resolve_uniform,
            resolve_group,
            target,
            target_view,
            display,
            display_view,
            overlay_pipeline,
            overlay_layout,
            overlay_group,
            size: (1, 1),
            instances,
            capacity: 1,
            runs: Vec::new(),
        }
    }

    fn overlay_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        source: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("splat-overlay-group"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(source),
            }],
        })
    }

    fn instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("splat-instances"),
            size: (capacity * std::mem::size_of::<SplatInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn target_texture(
        device: &wgpu::Device,
        size: (u32, u32),
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("splat-target"),
            size: wgpu::Extent3d {
                width: size.0.max(1),
                height: size.1.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::postfx::HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }

    /// 上传本帧的实例与视口尺寸。空表时把计数清零（`encode` 随即零命令）。
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: (u32, u32),
        segments: &[SplatSegment],
    ) {
        self.runs.clear();
        let total: usize = segments.iter().map(|s| s.screens.len()).sum();
        if total == 0 {
            return;
        }
        if size != self.size {
            let (texture, view) = Self::target_texture(device, size);
            self.target = texture;
            self.target_view = view;
            let (display, display_view) = Self::target_texture(device, size);
            self.display = display;
            self.display_view = display_view;
            self.overlay_group =
                Self::overlay_group(device, &self.overlay_layout, &self.display_view);
            self.size = size;
            self.resolve_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("splat-resolve-group"),
                layout: &self.resolve_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&self.target_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.resolve_uniform,
                            offset: 0,
                            size: wgpu::BufferSize::new(
                                std::mem::size_of::<ResolveUniform>() as u64
                            ),
                        }),
                    },
                ],
            });
        }
        if total > self.capacity {
            self.capacity = total.next_power_of_two();
            self.instances = Self::instance_buffer(device, self.capacity);
        }
        let uniform = SplatViewUniform {
            size: [size.0.max(1) as f32, size.1.max(1) as f32, 0.0, 0.0],
        };
        queue.write_buffer(&self.view_buffer, 0, bytemuck::bytes_of(&uniform));
        // 两个槽位都写满：动态偏移的读取范围必须落在 buffer 内，缺一槽会越界
        for (slot, space) in [
            SplatColorSpace::SrgbRec709Display,
            SplatColorSpace::LinRec709Display,
        ]
        .into_iter()
        .enumerate()
        {
            let decoded = match space {
                SplatColorSpace::SrgbRec709Display => 0u32,
                SplatColorSpace::LinRec709Display => 1,
            };
            let config = ResolveUniform {
                params: [decoded, 0, 0, 0],
            };
            queue.write_buffer(
                &self.resolve_uniform,
                slot as u64 * RESOLVE_SLOT,
                bytemuck::bytes_of(&config),
            );
        }
        let mut instances: Vec<SplatInstance> = Vec::with_capacity(total);
        for segment in segments {
            if segment.screens.is_empty() {
                continue;
            }
            self.runs.push(Run {
                space: segment.color_space,
                start: instances.len() as u32,
                count: segment.screens.len() as u32,
            });
            instances.extend(segment.screens.iter().map(SplatInstance::new));
        }
        queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&instances));
    }

    /// 每段两个 pass：先在声明空间里合成（`target`），再解码进**显示域目标**
    /// （`display`）；最后一步把显示域结果 over 到调用方给的视图上。
    ///
    /// 为什么不是「解码后直接 over 到场景 HDR」：那样 splat 会被 composite 的
    /// 曝光与色调映射一起乘掉，而规范说的是 splat 的颜色值本身就是**显示空间的
    /// 最终值**（`colorSpace` 只有 `*_display` 两种）。这里把「显示域」做成一张
    /// 独立图层，等 composite 画完再叠 —— 色值不受场景曝光影响，语义上也与 UI 同层。
    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
        if self.runs.is_empty() {
            return;
        }
        let stride = std::mem::size_of::<SplatInstance>() as u64;
        for (index, run) in self.runs.iter().enumerate() {
            {
                // 目标清零：本段只画自己的 splat。`Load` 会读到上一段的结果，
                // 那等于把两个颜色空间混在同一张图上。
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("r3e-splat-draw"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.target_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.view_group, &[]);
                pass.set_vertex_buffer(0, self.instances.slice(run.start as u64 * stride..));
                pass.draw(0..6, 0..run.count);
            }
            {
                // 显示域侧：第一段清零（本帧的图层从这里开始），后续段用 `Load`
                // 把各自的结果 over 上去 —— 段的先后就是全局远→近顺序，因此
                // 跨颜色空间的顺序也正确（over 满足结合律，见 `splat.rs`）。
                let load = if index == 0 {
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                } else {
                    wgpu::LoadOp::Load
                };
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("r3e-splat-resolve"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.display_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                let slot = match run.space {
                    SplatColorSpace::SrgbRec709Display => 0u32,
                    SplatColorSpace::LinRec709Display => 1,
                };
                pass.set_pipeline(&self.resolve_pipeline);
                pass.set_bind_group(0, &self.resolve_group, &[slot * RESOLVE_SLOT_U32]);
                pass.draw(0..3, 0..1);
            }
        }
        {
            // 显示域图层 over 到最终视图：`Load` 保住已经画好的场景（含色调映射），
            // 预乘 over 让 splat 的 alpha 成为「盖住多少背景」。
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("r3e-splat-overlay"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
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
            pass.set_pipeline(&self.overlay_pipeline);
            pass.set_bind_group(0, &self.overlay_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// 本帧将画的 splat 条数（0 = 本帧 `encode` 不产生任何命令）。
    pub fn count(&self) -> u32 {
        self.runs.iter().map(|r| r.count).sum()
    }

    /// splat 自己的目标纹理（声明空间里的预乘结果，解码前）。
    ///
    /// 留成公开访问器有两个用处：判据要量它的尺寸；以及纹理必须活到 pass 结束
    /// （只写不读的私有字段会让它看起来可以丢）。
    pub fn target(&self) -> &wgpu::Texture {
        &self.target
    }

    /// 显示域目标（解码后、未经场景曝光 / 色调映射的预乘颜色）。
    pub fn display(&self) -> &wgpu::Texture {
        &self.display
    }
}

/// 显示域叠加用的全屏管线。
fn overlay_render_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("splat-overlay-pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_fullscreen"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_overlay"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(premultiplied_blend()),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// 预乘前向合成：`src = One, dst = OneMinusSrcAlpha`。
fn premultiplied_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

impl crate::renderer::Renderer {
    /// 收集本帧的 splat 并上传。没有 splat 时**不创建 pass**，零开销。
    pub(crate) fn prepare_splats(&mut self, scene: &Scene, view: &crate::view::ViewFilter) {
        let camera = self.active_camera(scene);
        let batch = collect_splats_in_view(
            scene,
            self.mesh_cache.provider().as_ref(),
            &camera,
            self.size,
            view,
        );
        let splats = batch.len() as u32;
        let segments = batch.segments.len() as u32;
        self.splat_stats = SplatStats {
            // 真实的 render pass 数：每段两个（画 + resolve），最后一次叠加。
            // 段数在 `MAX_SPLAT_SEGMENTS` 之下，所以这个数是有界的。
            passes: if segments == 0 { 0 } else { segments * 2 + 1 },
            splats,
            clouds: batch.clouds,
            segments,
            color_groups: batch.color_spaces() as u32,
            cross_space: batch.cross_space,
            sort: batch.sort,
        };
        if batch.is_empty() {
            if let Some(pass) = &mut self.splat_pass {
                pass.prepare(&self.device, &self.queue, self.size, &[]);
            }
            return;
        }
        if self.splat_pass.is_none() {
            self.splat_pass = Some(SplatPass::new(&self.device, self.config.format));
        }
        if let Some(pass) = &mut self.splat_pass {
            pass.prepare(&self.device, &self.queue, self.size, &batch.segments);
        }
    }

    /// 把本帧的 splat 叠到最终视图上。没有 splat 时零命令。
    pub(crate) fn encode_splats(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
    ) {
        if let Some(pass) = &self.splat_pass {
            pass.encode(encoder, view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splat_shader_validates() {
        let module = naga::front::wgsl::parse_str(include_str!("splat.wgsl")).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }

    #[test]
    fn resolve_shader_validates() {
        let module = naga::front::wgsl::parse_str(include_str!("splat_resolve.wgsl")).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }

    #[test]
    fn overlay_shader_validates() {
        let module = naga::front::wgsl::parse_str(include_str!("splat_overlay.wgsl")).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }

    #[test]
    fn instance_layout_is_forty_bytes_without_padding() {
        assert_eq!(std::mem::size_of::<SplatInstance>(), 40);
        assert_eq!(std::mem::align_of::<SplatInstance>(), 4);
        let instance = SplatInstance {
            center: [1.0, 2.0],
            half_extent: 3.0,
            alpha: 4.0,
            inv_cov: [5.0, 6.0, 7.0],
            color: [8.0, 9.0, 10.0],
        };
        let base = &instance as *const SplatInstance as usize;
        assert_eq!(&instance.inv_cov as *const _ as usize - base, 16);
        assert_eq!(&instance.color as *const _ as usize - base, 28);
    }
}
