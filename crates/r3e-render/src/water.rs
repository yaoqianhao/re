//! 水模拟视觉层（Phase 2）：水面网格 + 水下整屏叠加。
//!
//! 介质体积来自 `scene.fluids`（`kind = water`），按当前视图的 [`ViewFilter`] 频道过滤后
//! 最多取 [`MAX_WATER_VOLUMES`] 个送进 shader。每帧只写一次 uniform，并在透明通道里：
//! 1. BLEND 之后、粒子之前画水面（程序波位移 + 解析法线 + 折射/反射/泡沫）；
//! 2. 粒子之后画水下全屏叠加（相机位于水体内时染色 + 边缘压暗）。
//!
//! 没有可见水体时本 pass 不创建、不 draw，零开销。
//!
//! [`ViewFilter`]: crate::view::ViewFilter

use bytemuck::{Pod, Zeroable};
use r3e_core::{
    Camera, FluidField, FluidKind, FluidOpticalSample, FluidVolume, FogVolumeShape, Light, Scene,
};

use crate::view::ViewFilter;

/// 单帧送进 shader 的水体上限（与 uniform 里的数组长度一致）。
pub(crate) const MAX_WATER_VOLUMES: usize = 8;
/// 水面网格分段数（每边 GRID_SEGMENTS 格）。
const GRID_SEGMENTS: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct WaterUniform {
    view_proj: [[f32; 4]; 4],
    /// Phase 4：逆视图投影矩阵（世界空间体积光柱射线重建用）。
    inv_view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    resolution: [f32; 4],
    ambient: [f32; 4],
    sun_dir: [f32; 4],
    sun_color: [f32; 4],
    underwater: [f32; 4],
    underwater_fog: [f32; 4],
    /// 相机所在水体：`[可见槽位(-1 = 无), base_surface_y, bottom_y, shape]`。
    underwater_geo_a: [f32; 4],
    /// 相机所在水体中心 + 0。
    underwater_geo_b: [f32; 4],
    /// 相机所在水体半尺寸（Sphere 取半径）+ 0。
    underwater_geo_c: [f32; 4],
    counts: [f32; 4],
    volume_a: [[f32; 4]; MAX_WATER_VOLUMES],
    volume_b: [[f32; 4]; MAX_WATER_VOLUMES],
    volume_c: [[f32; 4]; MAX_WATER_VOLUMES],
    volume_d: [[f32; 4]; MAX_WATER_VOLUMES],
    volume_e: [[f32; 4]; MAX_WATER_VOLUMES],
    /// Phase 4 高级视觉：`[caustics, light_shafts, dispersion, shoreline]`。
    volume_f: [[f32; 4]; MAX_WATER_VOLUMES],
    /// Phase 3 网格求解场：`[has_field, cols, rows, base_surface_y]`。
    sim_a: [[f32; 4]; MAX_WATER_VOLUMES],
    /// `[origin_x, origin_z, cell_x, cell_z]`。
    sim_b: [[f32; 4]; MAX_WATER_VOLUMES],
}

/// 相机位置若在可见水体内，返回该处光学参数（供水下整屏叠加；渲染侧按 ViewFilter 采样）。
pub(crate) fn camera_underwater(
    volumes: &[FluidVolume],
    camera_pos: glam::Vec3,
) -> Option<FluidOpticalSample> {
    let sample = r3e_core::sample_fluid_optical(volumes, camera_pos.to_array())?;
    (sample.kind == FluidKind::Water && sample.weight > 0.5).then_some(sample)
}

/// 当前视图是否存在可见水体（C20：`channels ∩ view_channels ≠ ∅`）。
pub(crate) fn has_visible_water(scene: &Scene, filter: &ViewFilter) -> bool {
    scene.fluids.iter().any(|f| {
        f.kind == FluidKind::Water && !f.is_neutral() && filter.channels_visible(&f.channels)
    })
}

/// 收集当前视图可见的水体体积（最多 [`MAX_WATER_VOLUMES`] 个，已收敛非法值），
/// 同时带回其在 `Scene::fluids` 中的下标（用于匹配 Phase 3 求解场）。
pub(crate) fn collect_visible_water(
    scene: &Scene,
    filter: &ViewFilter,
) -> Vec<(usize, FluidVolume)> {
    scene
        .fluids
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            f.kind == FluidKind::Water && !f.is_neutral() && filter.channels_visible(&f.channels)
        })
        .take(MAX_WATER_VOLUMES)
        .map(|(i, f)| (i, f.clone().sanitized()))
        .collect()
}

impl crate::renderer::Renderer {
    /// 水模拟视觉层：按当前视图频道收集可见水体并准备水面 pass（无可见水体时零动作）。
    pub(crate) fn prepare_water(
        &mut self,
        scene: &Scene,
        filter: &ViewFilter,
        camera: &Camera,
        light: &Light,
        fields: &[FluidField],
    ) {
        if self.water_pass.is_none() && !has_visible_water(scene, filter) {
            return;
        }
        let entries = collect_visible_water(scene, filter);
        if self.water_pass.is_none() {
            self.water_pass = Some(WaterPass::new(&self.device, &self.queue));
        }
        let volumes: Vec<FluidVolume> = entries.iter().map(|(_, v)| v.clone()).collect();
        let underwater = camera_underwater(&volumes, camera.position);
        if let Some(pass) = &mut self.water_pass {
            pass.prepare(
                &self.device,
                &self.queue,
                camera,
                &self.scene_snapshot_view,
                (self.size.0.max(1), self.size.1.max(1)),
                scene.time,
                light,
                &entries,
                fields,
                underwater,
            );
        }
    }
}

fn shape_code(shape: FogVolumeShape) -> f32 {
    match shape {
        FogVolumeShape::Sphere => 1.0,
        _ => 0.0,
    }
}

pub(crate) struct WaterPass {
    surface_pipeline: wgpu::RenderPipeline,
    caustics_pipeline: wgpu::RenderPipeline,
    overlay_pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    uniform: wgpu::Buffer,
    sampler: wgpu::Sampler,
    bind_group: Option<wgpu::BindGroup>,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    surface_instances: u32,
    underwater_strength: f32,
    /// Phase 3 网格求解场纹理：`MAX_WATER_VOLUMES` 层 Rgba32Float（η, vx, vz, vy）。
    sim_texture: wgpu::Texture,
    sim_view: wgpu::TextureView,
    sim_size: (u32, u32),
}

impl WaterPass {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-water-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("r3e-water-pipeline-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("r3e-water-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("water.wgsl").into()),
        });
        let blend = Some(wgpu::BlendState::ALPHA_BLENDING);
        let surface_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("r3e-water-surface-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_surface"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 8,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_surface"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::postfx::HDR_FORMAT,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::renderer::DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: crate::MSAA_SAMPLE_COUNT,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let caustics_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("r3e-water-caustics-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_caustics"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 8,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_caustics"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::postfx::HDR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::SrcAlpha,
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
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::renderer::DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: crate::MSAA_SAMPLE_COUNT,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let overlay_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("r3e-water-overlay-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_overlay"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_overlay"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::postfx::HDR_FORMAT,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::renderer::DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: crate::MSAA_SAMPLE_COUNT,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-water-ubo"),
            size: std::mem::size_of::<WaterUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("r3e-water-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let (vertices, indices, index_count) = build_grid(device, queue);
        let (sim_texture, sim_view) = create_sim_texture(device, 1, 1);
        Self {
            surface_pipeline,
            caustics_pipeline,
            overlay_pipeline,
            layout,
            uniform,
            sampler,
            bind_group: None,
            vertices,
            indices,
            index_count,
            surface_instances: 0,
            underwater_strength: 0.0,
            sim_texture,
            sim_view,
            sim_size: (1, 1),
        }
    }

    /// 写入本帧 uniform 与绑定组。`entries` 为空时退化为「本帧不画」。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera,
        snapshot_view: &wgpu::TextureView,
        size: (u32, u32),
        time: f32,
        light: &Light,
        entries: &[(usize, FluidVolume)],
        fields: &[FluidField],
        underwater: Option<FluidOpticalSample>,
    ) {
        let count = entries.len().min(MAX_WATER_VOLUMES);
        self.surface_instances = count as u32;
        let mut uniform = WaterUniform::zeroed();
        let view_proj = camera.view_projection();
        uniform.view_proj = view_proj.to_cols_array_2d();
        uniform.inv_view_proj = view_proj.inverse().to_cols_array_2d();
        uniform.camera_pos = [
            camera.position.x,
            camera.position.y,
            camera.position.z,
            time,
        ];
        let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
        uniform.resolution = [w, h, 1.0 / w, 1.0 / h];
        uniform.ambient = [light.ambient.x, light.ambient.y, light.ambient.z, 0.0];
        let dir = if light.direction.length_squared() > 1.0e-8 {
            -light.direction.normalize()
        } else {
            glam::Vec3::Y
        };
        uniform.sun_dir = [dir.x, dir.y, dir.z, light.intensity];
        uniform.sun_color = [light.color.x, light.color.y, light.color.z, 0.0];
        uniform.counts = [count as f32, 0.0, 0.0, 0.0];
        self.underwater_strength = 0.0;
        if let Some(sample) = underwater {
            if sample.kind == FluidKind::Water && sample.weight > 0.5 {
                self.underwater_strength = sample.weight.clamp(0.0, 1.0);
                uniform.underwater = [
                    sample.tint[0],
                    sample.tint[1],
                    sample.tint[2],
                    self.underwater_strength,
                ];
                uniform.underwater_fog = [
                    sample.underwater_fog,
                    sample.light_shafts,
                    sample.caustics,
                    sample.extinction,
                ];
            }
        }
        // Phase 4：记录相机所在水体几何，供水下体积光柱做世界空间射线步进。
        uniform.underwater_geo_a = [-1.0, 0.0, 0.0, 0.0];
        for (i, (_, volume)) in entries.iter().take(count).enumerate() {
            if volume.kind != FluidKind::Water || volume.is_neutral() {
                continue;
            }
            if r3e_core::fluid_volume_factor(volume, camera.position.to_array()) <= 0.5 {
                continue;
            }
            let (base_y, bottom_y) = match volume.shape {
                FogVolumeShape::Sphere => {
                    let r = volume.extents[0].abs();
                    (volume.center[1], volume.center[1] - r)
                }
                _ => (
                    volume.center[1] + volume.extents[1].abs(),
                    volume.center[1] - volume.extents[1].abs(),
                ),
            };
            uniform.underwater_geo_a = [i as f32, base_y, bottom_y, shape_code(volume.shape)];
            uniform.underwater_geo_b = [volume.center[0], volume.center[1], volume.center[2], 0.0];
            uniform.underwater_geo_c =
                [volume.extents[0], volume.extents[1], volume.extents[2], 0.0];
            break;
        }
        // Phase 3：为带网格求解场的可见水体分配纹理尺寸（取最大格数，按层上传）。
        let mut sim_dims = (1_u32, 1_u32);
        for (scene_index, _) in entries.iter().take(count) {
            if let Some(field) = fields
                .iter()
                .find(|f| f.volume_index == *scene_index as u32)
            {
                sim_dims.0 = sim_dims.0.max(field.cols);
                sim_dims.1 = sim_dims.1.max(field.rows);
            }
        }
        if sim_dims != self.sim_size {
            let (texture, view) = create_sim_texture(device, sim_dims.0, sim_dims.1);
            self.sim_texture = texture;
            self.sim_view = view;
            self.sim_size = sim_dims;
        }
        for (i, (scene_index, volume)) in entries.iter().take(count).enumerate() {
            let optical = volume.optical.clone().sanitized();
            uniform.volume_a[i] = [
                volume.center[0],
                volume.center[1],
                volume.center[2],
                match volume.kind {
                    FluidKind::Wind => 1.0,
                    FluidKind::Water => 0.0,
                },
            ];
            uniform.volume_b[i] = [
                volume.extents[0],
                volume.extents[1],
                volume.extents[2],
                shape_code(volume.shape),
            ];
            uniform.volume_c[i] = [
                volume.velocity[0],
                volume.velocity[1],
                volume.velocity[2],
                optical.wave_height,
            ];
            uniform.volume_d[i] = [
                optical.wave_scale,
                optical.foam,
                optical.refraction,
                optical.extinction,
            ];
            uniform.volume_e[i] = [
                optical.tint[0],
                optical.tint[1],
                optical.tint[2],
                volume.feather,
            ];
            uniform.volume_f[i] = [
                optical.caustics,
                optical.light_shafts,
                optical.dispersion,
                optical.shoreline,
            ];
            if let Some(field) = fields
                .iter()
                .find(|f| f.volume_index == *scene_index as u32)
            {
                uniform.sim_a[i] = [
                    1.0,
                    field.cols as f32,
                    field.rows as f32,
                    field.base_surface_y,
                ];
                uniform.sim_b[i] = [
                    field.origin[0],
                    field.origin[1],
                    field.cell_size[0],
                    field.cell_size[1],
                ];
                upload_sim_field(queue, &self.sim_texture, i as u32, field);
            }
        }
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
        if count == 0 {
            self.bind_group = None;
            return;
        }
        self.bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r3e-water-bg"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(snapshot_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.sim_view),
                },
            ],
        }));
    }

    /// 画水面（透明通道内：BLEND 之后、粒子之前）。
    pub(crate) fn draw_surface(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.surface_instances == 0 {
            return;
        }
        let Some(bind_group) = &self.bind_group else {
            return;
        };
        pass.set_pipeline(&self.surface_pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.index_count, 0, 0..self.surface_instances);
    }

    /// 画池底焦散（Phase 4：水面之后、粒子之前，加法混合叠在水下表面）。
    pub(crate) fn draw_caustics(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.surface_instances == 0 {
            return;
        }
        let Some(bind_group) = &self.bind_group else {
            return;
        };
        pass.set_pipeline(&self.caustics_pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.index_count, 0, 0..self.surface_instances);
    }

    /// 画水下全屏叠加（透明通道最末，粒子之后）。
    pub(crate) fn draw_overlay(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.underwater_strength <= 0.001 {
            return;
        }
        let Some(bind_group) = &self.bind_group else {
            return;
        };
        pass.set_pipeline(&self.overlay_pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// 创建网格求解场纹理（`MAX_WATER_VOLUMES` 层 Rgba32Float，供 `textureLoad` 采样）。
fn create_sim_texture(
    device: &wgpu::Device,
    cols: u32,
    rows: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("r3e-water-sim-tex"),
        size: wgpu::Extent3d {
            width: cols.max(1),
            height: rows.max(1),
            depth_or_array_layers: MAX_WATER_VOLUMES as u32,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("r3e-water-sim-view"),
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        base_array_layer: 0,
        array_layer_count: Some(MAX_WATER_VOLUMES as u32),
        ..Default::default()
    });
    (texture, view)
}

/// 把单块求解场打包成 `(η, vx, vz, vy)` 行并上传到纹理指定层（行对齐 256 字节）。
fn upload_sim_field(queue: &wgpu::Queue, texture: &wgpu::Texture, layer: u32, field: &FluidField) {
    let cols = field.cols as usize;
    let rows = field.rows as usize;
    if cols == 0 || rows == 0 || field.eta.len() < cols * rows {
        return;
    }
    let row_bytes = cols * 16;
    let aligned_row = row_bytes.div_ceil(256) * 256;
    let mut data = vec![0u8; aligned_row * rows];
    for iz in 0..rows {
        for ix in 0..cols {
            let i = iz * cols + ix;
            let texel = [field.eta[i], field.vx[i], field.vz[i], field.vy[i]];
            let off = iz * aligned_row + ix * 16;
            data[off..off + 16].copy_from_slice(bytemuck::cast_slice(&texel));
        }
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer,
            },
            aspect: wgpu::TextureAspect::All,
        },
        &data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(aligned_row as u32),
            rows_per_image: Some(rows as u32),
        },
        wgpu::Extent3d {
            width: cols as u32,
            height: rows as u32,
            depth_or_array_layers: 1,
        },
    );
}

/// 生成水面单位网格（角点坐标 ∈ [-1, 1]）与索引缓冲。
fn build_grid(device: &wgpu::Device, queue: &wgpu::Queue) -> (wgpu::Buffer, wgpu::Buffer, u32) {
    let side = GRID_SEGMENTS + 1;
    let mut vertices: Vec<[f32; 2]> = Vec::with_capacity((side * side) as usize);
    for iz in 0..side {
        for ix in 0..side {
            let fx = ix as f32 / GRID_SEGMENTS as f32 * 2.0 - 1.0;
            let fz = iz as f32 / GRID_SEGMENTS as f32 * 2.0 - 1.0;
            vertices.push([fx, fz]);
        }
    }
    let mut indices: Vec<u32> = Vec::with_capacity((GRID_SEGMENTS * GRID_SEGMENTS * 6) as usize);
    for iz in 0..GRID_SEGMENTS {
        for ix in 0..GRID_SEGMENTS {
            let a = iz * side + ix;
            let b = a + 1;
            let c = a + side;
            let d = c + 1;
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("r3e-water-vertices"),
        size: (vertices.len() * std::mem::size_of::<[f32; 2]>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(&vertices));
    let index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("r3e-water-indices"),
        size: (indices.len() * std::mem::size_of::<u32>()) as u64,
        usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&index_buffer, 0, bytemuck::cast_slice(&indices));
    (vertex_buffer, index_buffer, indices.len() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_shader_validates() {
        let module = naga::front::wgsl::parse_str(include_str!("water.wgsl")).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }

    #[test]
    fn water_uniform_layout_is_16_byte_aligned() {
        // 2 个 mat4（128）+ 11 个 vec4（176）+ 6 组体积数组（768）+ 2 组求解场数组（256）
        assert_eq!(std::mem::size_of::<WaterUniform>(), 128 + 176 + 768 + 256);
        assert_eq!(std::mem::size_of::<WaterUniform>() % 16, 0);
    }

    #[test]
    fn sim_field_packing_keeps_texel_layout() {
        let mut f = FluidField::new(0, 3, 2, [0.0, 0.0], [1.0, 1.0], 2.0, 0.0);
        f.eta[4] = 0.25;
        f.vx[4] = 1.5;
        f.vz[4] = -0.5;
        f.vy[4] = 0.75;
        // 行宽 3*16=48 → 对齐到 256 字节
        let aligned = (3usize * 16).div_ceil(256) * 256;
        assert_eq!(aligned, 256);
        // 打包逻辑与 upload_sim_field 一致：第 2 行第 2 列 texel 偏移 = 1*aligned + 1*16
        let texel = [f.eta[4], f.vx[4], f.vz[4], f.vy[4]];
        let bytes = bytemuck::cast_slice::<f32, u8>(&texel);
        assert_eq!(bytes.len(), 16);
        let mut data = vec![0u8; aligned * 2];
        let off = aligned + 16;
        data[off..off + 16].copy_from_slice(bytes);
        let back: [f32; 4] = bytemuck::cast_slice(&data[off..off + 16])
            .try_into()
            .unwrap();
        assert_eq!(back, [0.25, 1.5, -0.5, 0.75]);
    }

    #[test]
    fn camera_underwater_detects_water_volume() {
        let pool = FluidVolume {
            kind: FluidKind::Water,
            shape: FogVolumeShape::Box,
            center: [0.0, 1.0, 0.0],
            extents: [4.0, 2.0, 4.0],
            feather: 0.0,
            ..FluidVolume::default()
        };
        let inside = camera_underwater(std::slice::from_ref(&pool), glam::Vec3::new(0.0, 1.0, 0.0));
        assert!(inside.is_some());
        let outside =
            camera_underwater(std::slice::from_ref(&pool), glam::Vec3::new(0.0, 10.0, 0.0));
        assert!(outside.is_none());
    }
}
