//! G4-P2：运行时 cubemap 捕获。
//!
//! 六面 render pass 渲染到一个 `Rgba16Float` cube render target，读回像素后在
//! CPU 侧复用 `envprobe` 已有的余弦幂卷积生成 mip 链（避免再写一套 GPU compute）。
//! capture 是低频操作（每 N 帧一次），读回同步的代价可接受。
//!
//! 反馈循环防护：捕获时把 `env_probe.x = 0` 且 `probe_meta.x = 0`，
//! 让所有材质在捕获 pass 里都走解析天空，**不采样正在被写入的 cube array**。

use super::*;
use crate::envprobe;
use crate::mesh::InstanceRaw;
use r3e_core::Camera;

/// 六面捕获的朝向：+X -X +Y -Y +Z -Z，与 WebGPU cube face 顺序一致。
const FACE_DIRS: [[f32; 3]; 6] = [
    [1.0, 0.0, 0.0],
    [-1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, -1.0, 0.0],
    [0.0, 0.0, 1.0],
    [0.0, 0.0, -1.0],
];
/// 每面的 up 向量：±Y 面用 ±Z 避免 look-at 退化。
const FACE_UPS: [[f32; 3]; 6] = [
    [0.0, 1.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.0, -1.0],
    [0.0, 0.0, 1.0],
    [0.0, 1.0, 0.0],
    [0.0, 1.0, 0.0],
];

/// 一套固定 face_size 的捕获资源。尺寸变化时整体重建。
pub(crate) struct ProbeCapturePass {
    face_size: u32,
    pipeline: wgpu::RenderPipeline,
    _camera_layout: wgpu::BindGroupLayout,
    camera_buffers: Vec<wgpu::Buffer>,
    camera_bind_groups: Vec<wgpu::BindGroup>,
    /// 六面捕获源（D2Array，6 层，每层一面）。compute 按 face 索引采样。
    _src_texture: wgpu::Texture,
    src_views: Vec<wgpu::TextureView>,
    src_array_view: wgpu::TextureView,
    _depth_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
    /// G4-P2 GPU 卷积：compute pipeline + 参数 buffer + bind group 布局。
    conv_pipeline: wgpu::ComputePipeline,
    conv_layout: wgpu::BindGroupLayout,
    conv_params: wgpu::Buffer,
    conv_sampler: wgpu::Sampler,
}

impl ProbeCapturePass {
    pub(crate) fn new(
        device: &wgpu::Device,
        pipeline_layout: &wgpu::PipelineLayout,
        camera_layout: &wgpu::BindGroupLayout,
        shader: &wgpu::ShaderModule,
        vertex_layout_fn: fn() -> wgpu::VertexBufferLayout<'static>,
        face_size: u32,
    ) -> Self {
        let face_size = face_size
            .clamp(4, r3e_core::MAX_CUBE_FACE_SIZE as u32)
            .next_power_of_two();
        // 非 MSAA 版本：cube face 是单采样渲染目标。
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("r3e-probe-capture-pipeline"),
            layout: Some(pipeline_layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_layout_fn()), Some(InstanceRaw::layout())],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: 1,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::postfx::HDR_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        // G4-P2 GPU 卷积：源是单张 D2Array（6 层 = 6 面）。六面 RTT 写各层，
        // compute 用 texture_2d_array 按 face 索引采样，避免额外 cubemap view。
        let src_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-probe-capture-src"),
            size: wgpu::Extent3d {
                width: face_size,
                height: face_size,
                depth_or_array_layers: envprobe::CUBE_FACES as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::postfx::HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
        let src_views = (0..envprobe::CUBE_FACES)
            .map(|face| {
                src_texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: face as u32,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let src_array_view = src_texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });

        let depth_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-probe-capture-depth"),
            size: wgpu::Extent3d {
                width: face_size,
                height: face_size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // G4-P2 GPU 卷积管线。bind group 布局固定 4 个 binding：
        // 0=源 D2Array, 1=线性采样器, 2=目标 D2 storage, 3=ConvParams uniform。
        let conv_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-probe-conv-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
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
        let conv_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("r3e-probe-conv-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../probe_conv.wgsl").into()),
        });
        let conv_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("r3e-probe-conv-layout"),
            bind_group_layouts: &[Some(&conv_layout)],
            immediate_size: 0,
        });
        let conv_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("r3e-probe-conv-pipeline"),
            layout: Some(&conv_pipeline_layout),
            module: &conv_shader,
            entry_point: Some("conv"),
            compilation_options: Default::default(),
            cache: None,
        });
        let conv_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-probe-conv-params"),
            size: 32, // 2 × vec4<f32>
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let conv_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("r3e-probe-conv-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let mut camera_buffers = Vec::new();
        let mut camera_bind_groups = Vec::new();
        for _face in 0..envprobe::CUBE_FACES {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("r3e-probe-capture-camera"),
                size: std::mem::size_of::<CameraUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("r3e-probe-capture-camera-bg"),
                layout: camera_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            camera_buffers.push(buffer);
            camera_bind_groups.push(bind_group);
        }

        Self {
            face_size,
            pipeline,
            _camera_layout: camera_layout.clone(),
            camera_buffers,
            camera_bind_groups,
            _src_texture: src_texture,
            src_views,
            src_array_view,
            _depth_texture: depth_texture,
            depth_view,
            conv_pipeline,
            conv_layout,
            conv_params,
            conv_sampler,
        }
    }

    pub(crate) fn size(&self) -> u32 {
        self.face_size
    }

    /// 用主 uniform 副本派生六面相机 uniform：只换 view_proj / camera_pos / env_probe.x。
    fn write_face_uniforms(&self, queue: &wgpu::Queue, base: &CameraUniform, position: glam::Vec3) {
        for face in 0..envprobe::CUBE_FACES {
            let dir = FACE_DIRS[face];
            let up = FACE_UPS[face];
            let cam = Camera {
                position,
                target: position + glam::Vec3::new(dir[0], dir[1], dir[2]),
                up: glam::Vec3::new(up[0], up[1], up[2]),
                fov_deg: 90.0,
                znear: 0.05,
                zfar: 1000.0,
                aspect: 1.0,
                // 立方体捕获永远是 90° 透视：环境图是「从一点向四面八方看」，
                // 与主相机是不是正交无关（正交主相机下沿用这里的透视才是对的）。
                projection: r3e_core::Projection::Perspective,
            };
            let mut uniform = *base;
            uniform.view_proj = cam.view_projection().to_cols_array_2d();
            uniform.camera_pos = [position.x, position.y, position.z, 1.0];
            // 关键：关闭探针采样，避免采样正在被写入的 cube array（反馈循环）。
            uniform.env_probe[0] = 0.0;
            uniform.probe_meta[0] = 0.0;
            queue.write_buffer(&self.camera_buffers[face], 0, bytemuck::bytes_of(&uniform));
        }
    }

    /// 编码六面 RTT 到源 D2Array（6 层）。卷积由 `encode_conv` 在同一 encoder 内追加。
    pub(crate) fn encode(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        renderer: &Renderer,
        groups: &[DrawGroup],
        base_uniform: &CameraUniform,
        position: glam::Vec3,
    ) {
        self.write_face_uniforms(queue, base_uniform, position);
        for face in 0..envprobe::CUBE_FACES {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("r3e-probe-capture-face"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.src_views[face],
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.camera_bind_groups[face], &[]);
            pass.set_bind_group(2, &renderer.joint_bind_group, &[]);
            pass.set_bind_group(3, &renderer.shadow_bind_group, &[]);
            renderer.draw_group_range(&mut pass, groups, false, false, false, PartFilter::Visible);
        }
    }

    /// G4-P2 GPU 卷积：把六面源逐 (mip, face) dispatch 到目标 cube array 的指定探针层。
    ///
    /// `target_layer` 是探针在 cube array 里的 cube 索引（1..N），每层占 6 个 array layer。
    // clippy::too_many_arguments：卷积编码显式接收设备/队列/源纹理/目标视图/参数缓冲，参数多是有意的依赖注入
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_conv(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        target_layer: u32,
        mip_levels: u32,
        samples: u32,
    ) {
        for mip in 0..mip_levels {
            let size = (self.face_size >> mip).max(1);
            let roughness = if mip_levels > 1 {
                mip as f32 / (mip_levels - 1) as f32
            } else {
                0.0
            };
            let alpha = (roughness * roughness).max(1e-4);
            let a2 = alpha * alpha;

            for face in 0..envprobe::CUBE_FACES {
                // 目标 view 锁定单层单 mip（wgpu 要求 storage view 只有 1 个 mip level）。
                let dst_view = target.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_mip_level: mip,
                    mip_level_count: Some(1),
                    base_array_layer: target_layer * envprobe::CUBE_FACES as u32 + face as u32,
                    array_layer_count: Some(1),
                    ..Default::default()
                });
                // ConvParams: 2 × vec4<f32> = 32B
                // face_src.x = 输出 face 索引；face_src.y = 源 D2Array 的 layer。
                // 两者相同（源就是 6 面 RTT 的 6 层）——y 漏传会永远采样 layer 0。
                let params = [
                    roughness,
                    a2,
                    size as f32,
                    samples as f32,
                    face as f32,
                    face as f32,
                    0.0,
                    0.0,
                ];
                queue.write_buffer(&self.conv_params, 0, bytemuck::cast_slice(&params));
                let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("r3e-probe-conv-bg"),
                    layout: &self.conv_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&self.src_array_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.conv_sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&dst_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: self.conv_params.as_entire_binding(),
                        },
                    ],
                });
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("r3e-probe-conv-pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.conv_pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                let groups = size.div_ceil(8);
                pass.dispatch_workgroups(groups, groups, 1);
            }
        }
    }
}

impl Renderer {
    /// G4-P2 第一步：把六面捕获编码进**主 encoder**（与 staging.record 同一编码器，
    /// 保证实例数据已在队列中）。返回是否有捕获被编码。
    pub(crate) fn begin_capture(
        &mut self,
        groups: &[DrawGroup],
        frame: u64,
        encoder: &mut wgpu::CommandEncoder,
    ) -> bool {
        self.probe_frame_counter = self.probe_frame_counter.wrapping_add(1);
        let _ = frame;
        // 每个 capture 探针独立计帧；refresh=0 的探针只在 tick==0 时捕获一次。
        for (i, d) in self.probe_data.iter().enumerate() {
            if d[6] < 0.5 {
                continue;
            }
            if let Some(tick) = self.probe_capture_ticks.get_mut(i) {
                *tick = tick.wrapping_add(1);
            }
        }
        // 轮转：从游标之后扫描一圈，避免第一个探针永远抢占、后面的探针饥饿。
        // 每帧最多捕获一个探针，开销可控。
        let n = self.probe_data.len();
        if n == 0 {
            return false;
        }
        let start = self.probe_capture_cursor % n;
        let mut target = None;
        for step in 0..n {
            let i = (start + step) % n;
            let d = self.probe_data[i];
            if d[6] < 0.5 {
                continue;
            }
            let refresh = d[7] as u64;
            let tick = self.probe_capture_ticks[i];
            let due = if refresh == 0 {
                tick == 1 // 仅首帧：tick 从 1 开始，捕获后不再 due
            } else {
                // G4-P4 时序稳定：temporal_alpha > 0 时给每个探针一个稳定的相位偏移，
                // 让多探针捕获分散到不同帧，避免同帧刷新造成画面跳变。
                let alpha = self.last_camera_uniform.reflection_enhance[2];
                let phase = if alpha > 0.0 {
                    (i * 37 + 11) as u64 % refresh
                } else {
                    0
                };
                (tick + phase) % refresh == 0
            };
            if due {
                target = Some((i, d));
                break;
            }
        }
        let Some((slot, data)) = target else {
            return false;
        };
        self.probe_capture_cursor = (slot + 1) % n;
        self.pending_capture_slot = Some(slot);

        let (face_size, mip_levels) = self
            .probe_envs
            .first()
            .and_then(|e| e.as_ref())
            .map(|e| (e.base().face_size() as u32, e.mip_levels()))
            .unwrap_or((64, 1));
        let need_recreate = self
            .probe_capture
            .as_ref()
            .map_or(true, |p| p.size() != face_size);
        if need_recreate {
            let Some((pipeline_layout, camera_layout, shader)) =
                self.probe_capture_resources.clone()
            else {
                return false;
            };
            self.probe_capture = Some(ProbeCapturePass::new(
                &self.device,
                &pipeline_layout,
                &camera_layout,
                &shader,
                crate::mesh::vertex_layout,
                face_size,
            ));
        }
        let position = glam::Vec3::new(data[0], data[1], data[2]);
        let base_uniform = self.last_camera_uniform;
        let mut pass = self.probe_capture.take().unwrap();
        // 六面 RTT 编码（复用本帧实例与材质）。
        pass.encode(
            &self.queue,
            encoder,
            &*self,
            groups,
            &base_uniform,
            position,
        );
        // GPU 卷积写入目标 cube array 的对应探针层（同 encoder，零读回）。
        let Some(target_texture) = self.probe_array_texture.take() else {
            self.probe_capture = Some(pass);
            return false;
        };
        let target_layer = (slot + 1) as u32;
        pass.encode_conv(
            &self.device,
            &self.queue,
            encoder,
            &target_texture,
            target_layer,
            mip_levels,
            r3e_core::PREFILTER_SAMPLES as u32,
        );
        self.probe_array_texture = Some(target_texture);
        self.probe_capture = Some(pass);
        self.probe_captures += 1;
        log::info!(
            "G4-P2：探针 #{} GPU 卷积已编码（{}², {} mip, 第 {} 次）",
            target_layer,
            face_size,
            mip_levels,
            self.probe_captures
        );
        true
    }

    /// G4-P2 第二步：GPU 卷积已随主 encoder 提交，无需读回。
    pub(crate) fn finish_capture(&mut self) {
        self.pending_capture_slot = None;
    }
}
