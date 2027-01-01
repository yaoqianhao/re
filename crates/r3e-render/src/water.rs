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
use r3e_core::{Camera, FluidKind, FluidOpticalSample, FluidVolume, FogVolumeShape, Light, Scene};

use crate::view::ViewFilter;

/// 单帧送进 shader 的水体上限（与 uniform 里的数组长度一致）。
pub(crate) const MAX_WATER_VOLUMES: usize = 8;
/// 水面网格分段数（每边 GRID_SEGMENTS 格）。
const GRID_SEGMENTS: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct WaterUniform {
    view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    resolution: [f32; 4],
    ambient: [f32; 4],
    sun_dir: [f32; 4],
    sun_color: [f32; 4],
    underwater: [f32; 4],
    underwater_fog: [f32; 4],
    counts: [f32; 4],
    volume_a: [[f32; 4]; MAX_WATER_VOLUMES],
    volume_b: [[f32; 4]; MAX_WATER_VOLUMES],
    volume_c: [[f32; 4]; MAX_WATER_VOLUMES],
    volume_d: [[f32; 4]; MAX_WATER_VOLUMES],
    volume_e: [[f32; 4]; MAX_WATER_VOLUMES],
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

/// 收集当前视图可见的水体体积（最多 [`MAX_WATER_VOLUMES`] 个，已收敛非法值）。
pub(crate) fn collect_visible_water(scene: &Scene, filter: &ViewFilter) -> Vec<FluidVolume> {
    scene
        .fluids
        .iter()
        .filter(|f| {
            f.kind == FluidKind::Water && !f.is_neutral() && filter.channels_visible(&f.channels)
        })
        .take(MAX_WATER_VOLUMES)
        .map(|f| f.clone().sanitized())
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
    ) {
        if self.water_pass.is_none() && !has_visible_water(scene, filter) {
            return;
        }
        let volumes = collect_visible_water(scene, filter);
        if self.water_pass.is_none() {
            self.water_pass = Some(WaterPass::new(&self.device, &self.queue));
        }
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
                &volumes,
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
        Self {
            surface_pipeline,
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
        }
    }

    /// 写入本帧 uniform 与绑定组。`volumes` 为空时退化为「本帧不画」。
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
        volumes: &[FluidVolume],
        underwater: Option<FluidOpticalSample>,
    ) {
        let count = volumes.len().min(MAX_WATER_VOLUMES);
        self.surface_instances = count as u32;
        let mut uniform = WaterUniform::zeroed();
        uniform.view_proj = camera.view_projection().to_cols_array_2d();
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
                uniform.underwater_fog = [sample.underwater_fog, 0.0, 0.0, 0.0];
            }
        }
        for (i, volume) in volumes.iter().take(count).enumerate() {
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
        // mat4（64）+ 8 个 vec4（128）+ 5 组体积数组（5 × 8 × 16 = 640）
        assert_eq!(std::mem::size_of::<WaterUniform>(), 64 + 128 + 640);
        assert_eq!(std::mem::size_of::<WaterUniform>() % 16, 0);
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
