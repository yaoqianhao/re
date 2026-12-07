//! 方案 C：连续三角带拖尾（ribbon mesh）。
//!
//! 与 `particle.rs` 的「拉伸胶囊 sprite 串」不同：这里把一条轨迹的采样点
//! 按时间顺序连成一条连续三角带，相邻段共享顶点、没有端部衰减，彻底消除
//! 「串珠感」。缺省（无 ribbon 数据）时本 pass 不创建、不 draw，零开销。
//!
//! 顶点格式（每点两片：side=-1/+1）：
//! - `position_size`: xyz = 世界位置，w = 半宽（世界单位）
//! - `color`: 已按 age/pulse/height_glow 调制的 RGBA（core 侧同源）
//! - `tangent_side`: xyz = 轨迹切向（相邻点差分），w = side（-1/+1）
//!
//! 每两个相邻采样点组成 2 个三角形（6 个索引）。切向在 vertex shader 里
//! 经 Gram-Schmidt 去掉视线分量，横向 = 切向 × 视线，保证带宽在屏幕平面内、
//! 不随相机角度塌成一条线。

use bytemuck::{Pod, Zeroable};
use r3e_core::Camera;

/// 单个 ribbon 顶点（repr C，直接上传顶点缓冲）。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct RibbonVertex {
    pub position_size: [f32; 4],
    pub color: [f32; 4],
    pub tangent_side: [f32; 4],
}

impl RibbonVertex {
    pub fn new(
        position: [f32; 3],
        half_width: f32,
        color: [f32; 4],
        tangent: [f32; 3],
        side: f32,
    ) -> Self {
        Self {
            position_size: [position[0], position[1], position[2], half_width],
            color,
            tangent_side: [tangent[0], tangent[1], tangent[2], side],
        }
    }
}

/// 一条 ribbon 的 GPU 数据：顶点 + 索引（索引指向 `vertices` 的全局下标）。
#[derive(Clone, Debug, Default)]
pub struct RibbonMesh {
    pub vertices: Vec<RibbonVertex>,
    pub indices: Vec<u32>,
}

/// 从 core 的 ribbon 采样点构建一条带：两点一片、相邻段连成两个三角形。
///
/// 切向用中心差分（内部点取前后点差，端点取单侧差），再归一化；静止
/// （前后点重合）时切向为 ZERO，shader 退化为固定横向（各向同性）。
pub fn build_ribbon_mesh(points: &[particle_core::RibbonPoint], vertex_base: u32) -> RibbonMesh {
    let n = points.len();
    if n < 2 {
        return RibbonMesh::default();
    }
    let mut vertices = Vec::with_capacity(n * 2);
    let mut indices = Vec::with_capacity((n - 1) * 6);
    for i in 0..n {
        let prev = points[i.saturating_sub(1)].position;
        let next = points[(i + 1).min(n - 1)].position;
        let delta = next - prev;
        let tangent = if delta.length_squared() > 1.0e-10 {
            delta.normalize()
        } else {
            glam::Vec3::ZERO
        };
        let p = points[i];
        let pos = [p.position.x, p.position.y, p.position.z];
        let tan = [tangent.x, tangent.y, tangent.z];
        vertices.push(RibbonVertex::new(pos, p.half_width, p.color, tan, -1.0));
        vertices.push(RibbonVertex::new(pos, p.half_width, p.color, tan, 1.0));
    }
    for i in 0..(n as u32 - 1) {
        let a = vertex_base + i * 2; // 当前点 two sides
        let b = a + 1;
        let c = a + 2; // 下一点
        let d = a + 3;
        // 两个三角形绕序一致（cullMode none，绕序只影响插值不影可见性）
        indices.extend_from_slice(&[a, b, c, b, d, c]);
    }
    RibbonMesh { vertices, indices }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    view_projection: [[f32; 4]; 4],
    right: [f32; 4],
    up: [f32; 4],
    position: [f32; 4],
}

const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
    wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4];

pub(crate) struct TrailRibbonPass {
    pipeline: wgpu::RenderPipeline,
    camera: wgpu::Buffer,
    camera_group: wgpu::BindGroup,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    vertex_capacity: usize,
    index_capacity: usize,
    index_count: u32,
}

impl TrailRibbonPass {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trail-ribbon-camera"),
            size: std::mem::size_of::<CameraUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("trail-ribbon-camera-layout"),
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
        let camera_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("trail-ribbon-camera-group"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            }],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("trail-ribbon"),
            source: wgpu::ShaderSource::Wgsl(include_str!("trail_ribbon.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trail-ribbon-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        // 加法混合：能量丝光晕互融，与粒子 additive 通道同口径。
        let additive_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("trail-ribbon-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<RibbonVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &ATTRIBUTES,
                })],
            },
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
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::HDR_FORMAT,
                    blend: Some(additive_blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let vertices = Self::vertex_buffer(device, 1);
        let indices = Self::index_buffer(device, 1);
        Self {
            pipeline,
            camera,
            camera_group,
            vertices,
            indices,
            vertex_capacity: 1,
            index_capacity: 1,
            index_count: 0,
        }
    }

    fn vertex_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trail-ribbon-vertices"),
            size: (capacity * std::mem::size_of::<RibbonVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn index_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trail-ribbon-indices"),
            size: (capacity * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera,
        vertices: &[RibbonVertex],
        indices: &[u32],
    ) {
        self.index_count = u32::try_from(indices.len()).unwrap_or(0);
        if vertices.is_empty() || indices.is_empty() || self.index_count == 0 {
            return;
        }
        if vertices.len() > self.vertex_capacity {
            self.vertex_capacity = vertices.len().next_power_of_two();
            self.vertices = Self::vertex_buffer(device, self.vertex_capacity);
        }
        if indices.len() > self.index_capacity {
            self.index_capacity = indices.len().next_power_of_two();
            self.indices = Self::index_buffer(device, self.index_capacity);
        }
        let inverse = camera.view().inverse();
        let uniform = CameraUniform {
            view_projection: camera.view_projection().to_cols_array_2d(),
            right: inverse.x_axis.to_array(),
            up: inverse.y_axis.to_array(),
            position: [camera.position.x, camera.position.y, camera.position.z, 0.0],
        };
        queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(&uniform));
        queue.write_buffer(&self.vertices, 0, bytemuck::cast_slice(vertices));
        queue.write_buffer(&self.indices, 0, bytemuck::cast_slice(indices));
    }

    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.index_count == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.camera_group, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.index_count, 0, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ribbon_shader_validates() {
        let module = naga::front::wgsl::parse_str(include_str!("trail_ribbon.wgsl")).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }

    #[test]
    fn build_ribbon_mesh_two_points_yields_six_indices() {
        let pts = vec![
            particle_core::RibbonPoint {
                position: glam::Vec3::new(0.0, 0.0, 0.0),
                half_width: 0.1,
                color: [1.0; 4],
            },
            particle_core::RibbonPoint {
                position: glam::Vec3::new(1.0, 0.0, 0.0),
                half_width: 0.1,
                color: [1.0; 4],
            },
        ];
        let mesh = build_ribbon_mesh(&pts, 0);
        assert_eq!(mesh.vertices.len(), 4);
        assert_eq!(mesh.indices.len(), 6);
        assert_eq!(mesh.indices, vec![0, 1, 2, 1, 3, 2]);
        // 切向 = +X（中心差分）
        assert!((mesh.vertices[0].tangent_side[0] - 1.0).abs() < 1e-6);
        assert_eq!(mesh.vertices[0].tangent_side[3], -1.0);
        assert_eq!(mesh.vertices[1].tangent_side[3], 1.0);
    }

    #[test]
    fn build_ribbon_mesh_respects_vertex_base() {
        let pts = vec![
            particle_core::RibbonPoint {
                position: glam::Vec3::ZERO,
                half_width: 0.1,
                color: [1.0; 4],
            },
            particle_core::RibbonPoint {
                position: glam::Vec3::X,
                half_width: 0.1,
                color: [1.0; 4],
            },
        ];
        let mesh = build_ribbon_mesh(&pts, 10);
        assert_eq!(mesh.indices, vec![10, 11, 12, 11, 13, 12]);
    }

    #[test]
    fn build_ribbon_mesh_single_point_is_empty() {
        let pts = vec![particle_core::RibbonPoint {
            position: glam::Vec3::ZERO,
            half_width: 0.1,
            color: [1.0; 4],
        }];
        assert!(build_ribbon_mesh(&pts, 0).vertices.is_empty());
    }
}
