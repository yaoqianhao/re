//! Renderer::new：设备/资源/管线的一次性构造。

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

        let camera_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-camera-ubo"),
            size: std::mem::size_of::<CameraUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-camera-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r3e-camera-bg"),
            layout: &camera_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            }],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("r3e-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shader.wgsl").into()),
        });

        let material_cache = MaterialCache::new(&device, &queue);
        // 天空盒 pass：用材质缓存的 1×1 全黑立方体做兜底（没有探针时绑定组仍成立）
        let skybox = crate::skybox::SkyboxPass::new(&device, &material_cache.fallback_env_cube);

        // P4：group(2)
        let joint_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-joint-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let joint_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-joint-buffer"),
            size: (r3e_core::MAX_JOINT_MATRICES * 16 * std::mem::size_of::<f32>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // 扩展三十六：形变增量表。容量固定 → 绑定组只建一次，内容变了就整表重写。
        let morph_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-morph-buffer"),
            size: (MAX_MORPH_TABLE_FLOATS * std::mem::size_of::<f32>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let morph_weight_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-morph-weight-buffer"),
            size: (crate::mesh::MAX_MORPH_INSTANCES * 32 * std::mem::size_of::<f32>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let morph_slot_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-morph-slot-buffer"),
            size: (crate::mesh::MAX_MORPH_INSTANCES * 8 * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let joint_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r3e-joint-bg"),
            layout: &joint_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: joint_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: morph_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: morph_weight_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: morph_slot_buffer.as_entire_binding(),
                },
            ],
        });

        let shadow_layout = init_resources::create_shadow_layout(&device);

        let lights_buffer = init_resources::create_lights_buffer(&device);
        let shadow_pass_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("r3e-shadow-pass-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });
        // 每级一份矩阵 uniform / 绑定组：深度 pass 逐级复用同一份管线布局
        let shadow_pass_uniforms: Vec<wgpu::Buffer> = (0..MAX_CASCADES)
            .map(|_| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("r3e-shadow-pass-ubo"),
                    size: std::mem::size_of::<ShadowPassUniform>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();
        let shadow_pass_bind_groups: Vec<wgpu::BindGroup> = shadow_pass_uniforms
            .iter()
            .map(|uniform| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("r3e-shadow-pass-bg"),
                    layout: &shadow_pass_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 3,
                        resource: uniform.as_entire_binding(),
                    }],
                })
            })
            .collect();

        let shadow_size = r3e_core::ShadowSettings::default().size;
        let (shadow_texture, shadow_view, shadow_layer_views) =
            create_shadow_target(&device, shadow_size);
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("r3e-shadow-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            // 比较采样：一次采样即完成硬件 PCF 的「小于等于」深度测试
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let shadow_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-shadow-ubo"),
            size: std::mem::size_of::<ShadowUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // 扩展十八 C：局部光源阴影
        let local_shadow_size = r3e_core::DEFAULT_LOCAL_SHADOW_SIZE;
        let (local_shadow_texture, local_shadow_view, local_shadow_layer_views) =
            create_local_shadow_target(&device, local_shadow_size);
        let local_shadow_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-local-shadow-ubo"),
            size: LOCAL_SHADOW_UNIFORM_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // 每层一份「只含该层投影矩阵」的 uniform / 绑定组：与方向光的深度 pass
        let local_shadow_pass_uniforms: Vec<wgpu::Buffer> = (0..r3e_core::MAX_LOCAL_SHADOW_LAYERS)
            .map(|_| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("r3e-local-shadow-pass-ubo"),
                    size: std::mem::size_of::<ShadowPassUniform>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();
        let local_shadow_pass_bind_groups: Vec<wgpu::BindGroup> = local_shadow_pass_uniforms
            .iter()
            .map(|uniform| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("r3e-local-shadow-pass-bg"),
                    layout: &shadow_pass_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 3,
                        resource: uniform.as_entire_binding(),
                    }],
                })
            })
            .collect();

        // P0：透射采样 placeholder
        let trans_white_view = create_white_texture(&device, &queue);
        let trans_depth_placeholder = create_depth_placeholder(&device);
        let trans_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("r3e-transmission-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        // P1：HDR 场景颜色快照
        let scene_snapshot = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-scene-snapshot"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: crate::renderer::transmission_pass::SNAPSHOT_MIP_LEVELS,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::postfx::HDR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
        });
        let scene_snapshot_view =
            scene_snapshot.create_view(&wgpu::TextureViewDescriptor::default());
        let snapshot_mip_pass = crate::renderer::transmission_pass::SnapshotMipPass::new(
            &device,
            &scene_snapshot,
            (width, height),
        );
        // B 级升级：backface 厚度纹理（只渲染透射物体背面）。
        let backface_depth_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-backface-depth"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let backface_depth_view =
            backface_depth_texture.create_view(&wgpu::TextureViewDescriptor::default());
        // 优化2：backface 深度测试附件（Greater 保留最近背面）。
        let backface_test_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-backface-test-depth"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let backface_test_view =
            backface_test_texture.create_view(&wgpu::TextureViewDescriptor::default());
        // backface pass 专用
        let backface_placeholder = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-backface-placeholder"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let backface_placeholder_view =
            backface_placeholder.create_view(&wgpu::TextureViewDescriptor::default());
        let backface_shadow_bind_group = create_shadow_bind_group(
            &device,
            &shadow_layout,
            ShadowBindInputs {
                view: &shadow_view,
                sampler: &shadow_sampler,
                uniform: &shadow_uniform_buffer,
                lights: &lights_buffer,
                local_view: &local_shadow_view,
                local_uniform: &local_shadow_uniform,
                scene_color: &trans_white_view,
                trans_sampler: &trans_sampler,
                backface_depth: &backface_placeholder_view,
            },
        );
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("r3e-pipeline-layout"),
            bind_group_layouts: &[
                Some(&camera_layout),
                Some(&material_cache.layout),
                Some(&joint_layout),
                Some(&shadow_layout),
            ],
            immediate_size: 0,
        });

        let backface_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("r3e-backface-depth-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(vertex_layout()), Some(InstanceRaw::layout())],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_backface_depth"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rg16Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: Some(wgpu::Face::Front), // 只画背面
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less), // WebGPU NDC z: 近=0 远=1，Less 保留最近背面
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: 1,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            cache: None,
            multiview_mask: None,
        });
        let shadow_bind_group = create_shadow_bind_group(
            &device,
            &shadow_layout,
            ShadowBindInputs {
                view: &shadow_view,
                sampler: &shadow_sampler,
                uniform: &shadow_uniform_buffer,
                lights: &lights_buffer,
                local_view: &local_shadow_view,
                local_uniform: &local_shadow_uniform,
                scene_color: &trans_white_view,
                trans_sampler: &trans_sampler,
                backface_depth: &backface_depth_view,
            },
        );

        // 阴影通道专用布局：group(3) 换成 `shadow_pass_layout`
        let shadow_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("r3e-shadow-pipeline-layout"),
                bind_group_layouts: &[
                    Some(&camera_layout),
                    Some(&material_cache.layout),
                    Some(&joint_layout),
                    Some(&shadow_pass_layout),
                ],
                immediate_size: 0,
            });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("r3e-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_layout()), Some(InstanceRaw::layout())],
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
                // 扩展十九：主通道开通 MSAA。光栅化在 4× 附件上进行，
                count: MSAA_SAMPLE_COUNT,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    // 扩展十三：主通道不再直接写 surface，目标换成后处理的
                    format: crate::postfx::HDR_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        // 双面不透明管线（构造逻辑见 double_sided_pipeline.rs）。
        let double_sided_pipeline = super::double_sided_pipeline::create_double_sided_pipeline(
            &device,
            &pipeline_layout,
            &shader,
        );

        // 阶段 C：点/线图元 pipeline（构造逻辑见 nontri_pipeline.rs）。
        let point_pipeline = super::nontri_pipeline::create_nontri_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            wgpu::PrimitiveTopology::PointList,
            "r3e-point-pipeline",
        );
        let line_pipeline = super::nontri_pipeline::create_nontri_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            wgpu::PrimitiveTopology::LineList,
            "r3e-line-pipeline",
        );

        let (depth_texture, depth_view) = create_depth_target(&device, width, height);
        // 扩展十九：MSAA 附件。颜色附件由硬件 resolve 进 HDR 目标，
        let (msaa_color, msaa_color_view, msaa_depth, msaa_depth_view) =
            create_msaa_targets(&device, width, height);
        // KHR_materials_unlit 掩码目标（与 HDR 同尺寸，单采样 R8Unorm）。
        let (unlit_mask_texture, unlit_mask_view) =
            create_unlit_mask_target(&device, width, height);

        // unlit 掩码通道：与主管线同布局/同顶点输入，只换片元入口与目标格式。
        // 第一（opaque / depth-tested）与第二（半透明 / 双面 / 点线不剔除）两条，
        // 口径与主通道的 `pipeline` / `transparent_pipeline` 一一对应。
        let make_unlit_mask_pipeline =
            |label: &'static str,
             depth_write: bool,
             cull: Option<wgpu::Face>,
             topology: wgpu::PrimitiveTopology| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs_main"),
                        compilation_options: Default::default(),
                        buffers: &[Some(vertex_layout()), Some(InstanceRaw::layout())],
                    },
                    primitive: wgpu::PrimitiveState {
                        topology,
                        front_face: wgpu::FrontFace::Ccw,
                        cull_mode: cull,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(depth_write),
                        // 深度由预通道写好（不透明段与掩码是同一批几何，深度相等）。
                        // 用 LessEqual：相同深度通过、被更近物体挡住的不通过。
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    // 掩码附件是单采样 R8Unorm（不随主通道 MSAA resolve 稀释），
                    // 因此这里的管线必须是 count = 1，不能沿用 MSAA_SAMPLE_COUNT。
                    multisample: wgpu::MultisampleState::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("fs_unlit_mask"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: wgpu::TextureFormat::R8Unorm,
                            blend: Some(wgpu::BlendState::REPLACE),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let unlit_mask_pipeline = make_unlit_mask_pipeline(
            "r3e-unlit-mask",
            true,
            Some(wgpu::Face::Back),
            wgpu::PrimitiveTopology::TriangleList,
        );
        let unlit_mask_any_pipeline = make_unlit_mask_pipeline(
            "r3e-unlit-mask-any",
            false,
            None,
            wgpu::PrimitiveTopology::TriangleList,
        );

        // 扩展十九：半透明管线。除「不写深度」外与主管线逐字段一致——
        let transparent_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("r3e-transparent-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_layout()), Some(InstanceRaw::layout())],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                // 半透明面片多半是单层薄面（玻璃 / 树叶 / 水面），
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: MSAA_SAMPLE_COUNT,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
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

        // 半透明段的单面管线：与上面逐字段相同，只把 `cull_mode` 收回 `Back`。
        // 参考渲染器 `renderer.js:2282` 的剔除只认 `material.doubleSided`，
        // 与「是不是透射段」无关；没有声明 `doubleSided` 的透射玻璃必须只画正面，
        // 否则背面片元会覆盖正面，`uv` / `baseColor` 采样点整体偏到另一层几何上。
        let transparent_culled_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("r3e-transparent-culled-pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(vertex_layout()), Some(InstanceRaw::layout())],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: Some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: MSAA_SAMPLE_COUNT,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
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

        // 扩展十九：深度预通道。主通道的深度挂在 4× 附件上，无法给遮蔽通道
        let depth_prepass_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("r3e-depth-prepass-pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(vertex_layout()), Some(InstanceRaw::layout())],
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
                // 单样本：目标就是 `depth_view`，与主通道的多重采样附件互不相干
                multisample: wgpu::MultisampleState::default(),
                fragment: None,
                multiview_mask: None,
                cache: None,
            });

        // 阶段 D：阴影通道管线 —— 无颜色目标，只写深度。
        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("r3e-shadow-pipeline"),
            layout: Some(&shadow_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_shadow"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_layout()), Some(InstanceRaw::layout())],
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
                // 斜率相关偏移：斜射面最容易出 acne，硬件斜率偏移比纯常数偏移稳
                bias: wgpu::DepthBiasState {
                    constant: 1,
                    slope_scale: 1.0,
                    clamp: 0.0,
                },
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });

        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-instance-buffer"),
            size: INITIAL_INSTANCE_CAPACITY * std::mem::size_of::<InstanceRaw>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let text = TextPass::new(&device, config.format);
        let ui = UiPass::new(&device, config.format);
        // 后处理链与窗口同级：主通道从此写离屏 HDR 目标，不再直接写 surface
        let postfx = PostFxPass::new(&device, &queue, config.format, (width, height));
        // 遮蔽吃主通道深度、产出与 HDR 同尺寸的 AO 图，所以与窗口同级创建
        let ssao = SsaoPass::new(&device, (width, height), &depth_view);
        // B7a L4：体积雾场吃同一张深度，产出半分辨率散射图混合进 HDR，与窗口同级创建
        let volfog = VolFogPass::new(&device, &queue, (width, height), &depth_view);
        // B8：god rays 吃主通道 HDR + 同一张深度
        let god_rays = crate::god_rays::GodRaysPass::new(
            &device,
            &queue,
            (width, height),
            postfx.hdr_view(),
            &depth_view,
        );
        // P9 造边：吃单采样深度，加法混回 HDR；缺省零命令。
        let mut edge_pass = crate::edge_pass::EdgePass::new(&device, (width, height));
        edge_pass.resize(&device, (width, height), &depth_view);
        let scatter_pass =
            crate::scatter_pass::ScatterPass::new_with_depth(&device, (width, height), &depth_view);
        // B7f：froxel 格 buffer 常驻
        let froxel = crate::froxel::FroxelPass::new(&device);
        // B13：NS 流体场常驻
        let fluid_smoke = crate::fluid_smoke::FluidSmokePass::new(&device);

        // 扩展三十五：暂存环要在 `device` 被 move 进结构体之前建好
        let staging = UploadStaging::new(&device, staging_enabled_from_env());

        Ok(Self {
            particle_sprites: Vec::new(),
            particle_additive_sprites: Vec::new(),
            textured_particle_sprites: Vec::new(),
            particle_pass: None,
            trail_ribbon_pass: None,
            trail_ribbon_vertices: Vec::new(),
            trail_ribbon_indices: Vec::new(),
            splat_pass: None,
            splat_stats: crate::splat::SplatStats::default(),
            gpu_particle_pass: None,
            gpu_particle_errors: Vec::new(),
            particle_texture_provider: None,
            device,
            queue,
            gfx_info,
            surface,
            config,
            size: (width, height),
            pipeline,
            point_pipeline,
            line_pipeline,
            double_sided_pipeline,
            variant_pipelines: crate::renderer::variant_pipelines::VariantPipelines::new(
                &camera_layout,
                &joint_layout,
                &shadow_layout,
            ),
            transparent_pipeline,
            transparent_culled_pipeline,
            depth_prepass_pipeline,
            camera_buffer,
            camera_bind_group,
            depth_view,
            depth_texture,
            occlusion: OcclusionCuller::new(),
            _msaa_color: msaa_color,
            msaa_color_view,
            _msaa_depth: msaa_depth,
            msaa_depth_view,
            mesh_cache: MeshCache::new(),
            material_cache,
            material_variant_selection: std::collections::HashMap::new(),
            instance_buffer,
            instance_capacity: INITIAL_INSTANCE_CAPACITY,
            // 首帧没有影子：第一次上传自然走全量，之后就只传脏段
            instance_shadow: Vec::new(),
            instance_upload: InstanceUploadStats::default(),
            instance_upload_resets: 0,
            joint_buffer,
            joint_bind_group,
            morph_buffer,
            morph_weight_buffer,
            morph_slot_buffer,
            morph_instance_weights: Vec::new(),
            morph_instance_slots: Vec::new(),
            // 0 = 与空缓存同版本：首帧没有形变表可传，等第一个带 morph 的网格出现再传
            morph_uploaded_version: 0,
            morph_scratch: Vec::new(),
            morph_uploads: 0,
            morph_floats: 0,
            joint_scratch: Vec::new(),
            // 首帧没有关节影子：第一次有蒙皮时自然走全量
            joint_shadow: Vec::new(),
            joint_upload: InstanceUploadStats::default(),
            staging,
            shadow_size,
            _shadow_texture: shadow_texture,
            shadow_view,
            shadow_layer_views,
            shadow_sampler,
            shadow_layout,
            shadow_bind_group,
            shadow_uniform: shadow_uniform_buffer,
            trans_white_view,
            trans_depth_placeholder,
            trans_sampler,
            scene_snapshot,
            scene_snapshot_view,
            snapshot_mip_pass,
            backface_depth_texture,
            backface_depth_view,
            backface_test_texture,
            backface_test_view,
            backface_pipeline,
            backface_shadow_bind_group,
            unlit_mask_texture,
            unlit_mask_view,
            unlit_mask_pipeline,
            unlit_mask_any_pipeline,
            lights_buffer,
            shadow_pass_bind_groups,
            shadow_pass_uniforms,
            local_shadow_size,
            _local_shadow_texture: local_shadow_texture,
            local_shadow_view,
            local_shadow_layer_views,
            local_shadow_uniform,
            local_shadow_pass_uniforms,
            local_shadow_pass_bind_groups,
            shadow_pipeline,
            text,
            ui,
            postfx,
            ssao,
            volfog,
            god_rays,
            edge_pass,
            scatter_pass,
            froxel,
            fluid_smoke,
            env_cache: None,
            env_sh: Sh9::default(),
            env_builds: 0,
            env_probe: None,
            skybox,
            probe_array_texture: None,
            brdf_lut_texture: None,
            brdf_lut_cache: None,
            lambertian_texture: None,
            sheen_env_texture: None,
            probe_data: Vec::new(),
            last_camera_uniform: CameraUniform::default(),
            probe_capture: None,
            probe_envs: Vec::new(),
            probe_captures: 0,
            probe_frame_counter: 0,
            probe_capture_ticks: Vec::new(),
            probe_capture_cursor: 0,
            pending_capture_slot: None,
            planar_pass: None,
            planar_sizes: Vec::new(),
            probe_capture_resources: Some((
                pipeline_layout.clone(),
                camera_layout.clone(),
                std::sync::Arc::new(shader.clone()),
            )),
            caster_tree: None,
            caster_slots: HashMap::new(),
            caster_layout: 0,
            caster_node_bounds: Vec::new(),
            caster_node_casts: Vec::new(),
            caster_instance_nodes: Vec::new(),
            caster_tree_builds: 0,
            cull_tree: None,
            cull_slots: HashMap::new(),
            cull_layout: 0,
            cull_node_bounds: Vec::new(),
            cull_node_casts: Vec::new(),
            cull_tree_builds: 0,
            terrain: None,
            terrain_dirty: None,
            terrain_layers: crate::terrain::TerrainLayersUniform::default(),
            stats: RenderStats::default(),
        })
    }
}

#[path = "init_resources.rs"]
mod init_resources;
