use bytemuck::{Pod, Zeroable};
use r3e_core::Camera;

/// 粒子 sprite 的混合模式。
///
/// - `Alpha`：标准 alpha 混合（默认，向后兼容）；
/// - `Additive`：自发光叠加（SrcAlpha, One）——能量丝/火焰等 HDR 发光体，
///   相邻 sprite 光晕相互融合成连续介质（"体积雾"观感），并且把 HDR 亮度
///   （RGB > 1.0）送进 bloom 链产生辉光。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ParticleBlend {
    #[default]
    Alpha,
    Additive,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct ParticleSprite {
    pub position: [f32; 3],
    pub size: f32,
    pub color: [f32; 4],
    /// 拉伸方向（单位向量，世界空间）与拉伸长度：`[dir.xyz, length]`。
    /// length <= 0 表示不拉伸（各向同性圆片）。拖尾样本沿运动切向拉伸成
    /// 胶囊段，相邻样本互相补空——丝体呈连续带状而非串珠。
    pub stretch: [f32; 4],
}

impl ParticleSprite {
    pub fn point(position: [f32; 3], size: f32, color: [f32; 4]) -> Self {
        Self {
            position,
            size,
            color,
            stretch: [0.0, 0.0, 0.0, 0.0],
        }
    }
}

/// 发光 sprite 通道桶：additive 管线只吃这里的实例。
///
/// CPU 粒子路径按 sprite 分桶而不是按实例混合模式 —— 单管线单 draw 的
/// 结构不动，只多一次 additive draw。
#[derive(Default)]
pub(crate) struct ParticleBuckets {
    pub alpha: Vec<ParticleSprite>,
    pub additive: Vec<ParticleSprite>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    view_projection: [[f32; 4]; 4],
    right: [f32; 4],
    up: [f32; 4],
    /// 相机世界位置：胶囊拉伸的 Gram-Schmidt 视线投影需要。
    position: [f32; 4],
}

const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
    wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4];

pub(crate) struct ParticlePass {
    pipeline: wgpu::RenderPipeline,
    /// additive 自发光管线（与 alpha 管线共享 shader/布局，仅混合不同）。
    additive_pipeline: wgpu::RenderPipeline,
    camera: wgpu::Buffer,
    camera_group: wgpu::BindGroup,
    instances: wgpu::Buffer,
    /// additive 桶实例缓冲。
    additive_instances: wgpu::Buffer,
    capacity: usize,
    count: u32,
    additive_count: u32,
}

impl ParticlePass {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("particle-camera"),
            size: std::mem::size_of::<CameraUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("particle-camera-layout"),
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
            label: Some("particle-camera-group"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            }],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("particle-sprite"),
            source: wgpu::ShaderSource::Wgsl(include_str!("particle.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("particle-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let make_pipeline = |label: &'static str,
                             blend: wgpu::BlendState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<ParticleSprite>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &ATTRIBUTES,
                    })],
                },
                primitive: wgpu::PrimitiveState::default(),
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
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = make_pipeline("particle-pipeline", wgpu::BlendState::ALPHA_BLENDING);
        // 自发光叠加：SrcAlpha, One —— RGB 与 alpha 都做加法融合，能量丝的
        // 光晕相互累积成连续介质，HDR 亮度进入 bloom 链。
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
        let additive_pipeline =
            make_pipeline("particle-pipeline-additive", additive_blend);
        let instances = Self::instance_buffer(device, 1);
        let additive_instances = Self::instance_buffer(device, 1);
        Self {
            pipeline,
            additive_pipeline,
            camera,
            camera_group,
            instances,
            additive_instances,
            capacity: 1,
            count: 0,
            additive_count: 0,
        }
    }

    fn instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("particle-instances"),
            size: (capacity * std::mem::size_of::<ParticleSprite>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera,
        sprites: &mut [ParticleSprite],
        additive_sprites: &mut [ParticleSprite],
    ) {
        let forward = (camera.target - camera.position).normalize_or_zero();
        let sort_by_depth = |slice: &mut [ParticleSprite]| {
            slice.sort_by(|a, b| {
                let depth = |p: &ParticleSprite| {
                    (glam::Vec3::from_array(p.position) - camera.position).dot(forward)
                };
                depth(b).total_cmp(&depth(a))
            });
        };
        sort_by_depth(sprites);
        // additive 加法融合与顺序无关，但排序保持一致便于调试对照。
        sort_by_depth(additive_sprites);
        let Ok(count) = u32::try_from(sprites.len()) else {
            self.count = 0;
            log::error!("particle sprite count exceeds the GPU draw limit");
            return;
        };
        let Ok(additive_count) = u32::try_from(additive_sprites.len()) else {
            self.additive_count = 0;
            log::error!("additive particle sprite count exceeds the GPU draw limit");
            return;
        };
        self.count = count;
        self.additive_count = additive_count;
        if sprites.is_empty() && additive_sprites.is_empty() {
            return;
        }
        let total = sprites.len().max(additive_sprites.len());
        if total > self.capacity {
            let requested = total
                .checked_next_power_of_two()
                .unwrap_or(total);
            let max_capacity =
                device.limits().max_buffer_size / std::mem::size_of::<ParticleSprite>() as u64;
            if total as u64 > max_capacity {
                self.count = 0;
                self.additive_count = 0;
                log::error!("particle sprite buffer exceeds the GPU buffer limit");
                return;
            }
            self.capacity = if requested as u64 <= max_capacity {
                requested
            } else {
                total
            };
            self.instances = Self::instance_buffer(device, self.capacity);
            self.additive_instances = Self::instance_buffer(device, self.capacity);
        }
        let inverse = camera.view().inverse();
        let uniform = CameraUniform {
            view_projection: camera.view_projection().to_cols_array_2d(),
            right: inverse.x_axis.to_array(),
            up: inverse.y_axis.to_array(),
            position: [
                camera.position.x,
                camera.position.y,
                camera.position.z,
                0.0,
            ],
        };
        queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(&uniform));
        queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(sprites));
        queue.write_buffer(
            &self.additive_instances,
            0,
            bytemuck::cast_slice(additive_sprites),
        );
    }

    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.count != 0 {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.camera_group, &[]);
            pass.set_vertex_buffer(0, self.instances.slice(..));
            pass.draw(0..6, 0..self.count);
        }
        if self.additive_count != 0 {
            pass.set_pipeline(&self.additive_pipeline);
            pass.set_bind_group(0, &self.camera_group, &[]);
            pass.set_vertex_buffer(0, self.additive_instances.slice(..));
            pass.draw(0..6, 0..self.additive_count);
        }
        if self.count == 0 && self.additive_count == 0 {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sprite_shader_validates() {
        let module = naga::front::wgsl::parse_str(include_str!("particle.wgsl")).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }
}
