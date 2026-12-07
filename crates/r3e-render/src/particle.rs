use std::collections::BTreeMap;
use std::sync::Arc;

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

/// 一组使用同一张贴图的 CPU sprite（方案 C 逐点雾）。
///
/// 按贴图路径分组是必要的：每次 draw 只能绑定一张贴图，同一贴图的所有
/// sprite 共享一次 draw。alpha/additive 仍分桶（与无贴图路径同口径）。
#[derive(Default)]
pub struct TexturedSpriteGroup {
    pub texture_path: String,
    pub alpha: Vec<ParticleSprite>,
    pub additive: Vec<ParticleSprite>,
}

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
    // ---- CPU sprite 贴图路径 ----
    /// 贴图管线的 bind group 布局：group(0)=camera，group(1)=贴图+采样器。
    textured_layout: wgpu::BindGroupLayout,
    textured_sampler: wgpu::Sampler,
    /// 贴图缓存：路径 → bind group（含已上传贴图视图）。
    textured_groups: BTreeMap<String, wgpu::BindGroup>,
    /// 贴图上传失败的路径集合，避免每帧重复解码。
    textured_failed: BTreeMap<String, String>,
    /// textured alpha 管线（fs_main_textured）。
    textured_pipeline: wgpu::RenderPipeline,
    /// textured additive 管线（fs_main_textured）。
    textured_additive_pipeline: wgpu::RenderPipeline,
    /// 每帧有内容的 textured 贴图路径（按路径对应下列缓冲）。
    textured_draws: Vec<String>,
    /// 按贴图路径缓存的 (alpha 实例缓冲, additive 实例缓冲, 容量)。
    textured_buffers: BTreeMap<String, (wgpu::Buffer, wgpu::Buffer, usize)>,
    /// 本帧每张贴图的 (alpha 数量, additive 数量)。
    textured_counts: BTreeMap<String, (u32, u32)>,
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
        // 贴图管线：group(0)=camera，group(1)=贴图+采样器。
        let textured_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("particle-textured-layout"),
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
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let textured_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("particle-textured-pipeline-layout"),
                bind_group_layouts: &[Some(&layout), Some(&textured_layout)],
                immediate_size: 0,
            });
        let textured_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("particle-textured-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let make_pipeline_with = |label: &'static str,
                                  blend: wgpu::BlendState,
                                  layout: &wgpu::PipelineLayout,
                                  entry_point: &'static str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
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
                    entry_point: Some(entry_point),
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
        let make_pipeline = |label: &'static str, blend: wgpu::BlendState| {
            make_pipeline_with(label, blend, &pipeline_layout, "fs_main")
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
        let textured_pipeline = make_pipeline_with(
            "particle-pipeline-textured",
            wgpu::BlendState::ALPHA_BLENDING,
            &textured_pipeline_layout,
            "fs_main_textured",
        );
        let textured_additive_pipeline = make_pipeline_with(
            "particle-pipeline-textured-additive",
            additive_blend,
            &textured_pipeline_layout,
            "fs_main_textured",
        );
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
            textured_layout,
            textured_sampler,
            textured_groups: BTreeMap::new(),
            textured_failed: BTreeMap::new(),
            textured_pipeline,
            textured_additive_pipeline,
            textured_draws: Vec::new(),
            textured_buffers: BTreeMap::new(),
            textured_counts: BTreeMap::new(),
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
        textured: &[TexturedSpriteGroup],
        provider: Option<&Arc<dyn crate::ui::UiImageProvider>>,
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

        // CPU sprite 贴图路径：按贴图路径解析 bind group，收集本帧 draw。
        // 无 provider / 空分组时 textured_draws 为空，旧路径逐位不变。
        self.textured_draws.clear();
        self.textured_counts.clear();
        for group in textured {
            if group.alpha.is_empty() && group.additive.is_empty() {
                continue;
            }
            if !self.textured_groups.contains_key(&group.texture_path)
                && !self.textured_failed.contains_key(&group.texture_path)
            {
                let resolved = provider
                    .ok_or_else(|| "no texture provider configured".to_owned())
                    .and_then(|p| {
                        let image = p
                            .load_ui_image(&group.texture_path)
                            .map_err(|e| format!("load '{}': {e}", group.texture_path))?;
                        crate::renderer::upload_texture(
                            device,
                            queue,
                            &image,
                            device.limits().max_texture_dimension_2d,
                            crate::renderer::TextureColorSpace::Srgb,
                        )
                        .ok_or_else(|| format!("upload '{}' failed", group.texture_path))
                    });
                match resolved {
                    Ok(view) => {
                        let bind_group =
                            device.create_bind_group(&wgpu::BindGroupDescriptor {
                                label: Some("particle-textured-group"),
                                layout: &self.textured_layout,
                                entries: &[
                                    wgpu::BindGroupEntry {
                                        binding: 0,
                                        resource: wgpu::BindingResource::TextureView(&view),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 1,
                                        resource: wgpu::BindingResource::Sampler(
                                            &self.textured_sampler,
                                        ),
                                    },
                                ],
                            });
                        self.textured_groups
                            .insert(group.texture_path.clone(), bind_group);
                    }
                    Err(error) => {
                        log::warn!("CPU sprite 贴图不可用: {error}");
                        self.textured_failed
                            .insert(group.texture_path.clone(), error);
                    }
                }
            }
            if self.textured_groups.contains_key(&group.texture_path) {
                let mut alpha = group.alpha.clone();
                let mut additive = group.additive.clone();
                sort_by_depth(&mut alpha);
                sort_by_depth(&mut additive);
                let needed = alpha.len().max(additive.len()).max(1);
                let (alpha_buf, additive_buf, capacity) = self
                    .textured_buffers
                    .entry(group.texture_path.clone())
                    .or_insert_with(|| {
                        (
                            Self::instance_buffer(device, 1),
                            Self::instance_buffer(device, 1),
                            1,
                        )
                    });
                if needed > *capacity {
                    let new_capacity = needed.checked_next_power_of_two().unwrap_or(needed);
                    *alpha_buf = Self::instance_buffer(device, new_capacity);
                    *additive_buf = Self::instance_buffer(device, new_capacity);
                    *capacity = new_capacity;
                }
                if !alpha.is_empty() {
                    queue.write_buffer(alpha_buf, 0, bytemuck::cast_slice(&alpha));
                }
                if !additive.is_empty() {
                    queue.write_buffer(additive_buf, 0, bytemuck::cast_slice(&additive));
                }
                // 记录本次 draw 的实际数量，供 draw 阶段使用（与路径一一对应）。
                self.textured_draws.push(group.texture_path.clone());
                self.textured_counts
                    .insert(group.texture_path.clone(), (alpha.len() as u32, additive.len() as u32));
            }
        }
        if sprites.is_empty()
            && additive_sprites.is_empty()
            && self.textured_draws.is_empty()
        {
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
        // 贴图 CPU sprite：每张贴图各一次 alpha + additive draw。
        for path in &self.textured_draws {
            let Some(group) = self.textured_groups.get(path) else {
                continue;
            };
            let Some((alpha_buf, additive_buf, _)) = self.textured_buffers.get(path) else {
                continue;
            };
            let Some(&(alpha_count, additive_count)) = self.textured_counts.get(path) else {
                continue;
            };
            pass.set_bind_group(0, &self.camera_group, &[]);
            pass.set_bind_group(1, group, &[]);
            if alpha_count != 0 {
                pass.set_pipeline(&self.textured_pipeline);
                pass.set_vertex_buffer(0, alpha_buf.slice(..));
                pass.draw(0..6, 0..alpha_count);
            }
            if additive_count != 0 {
                pass.set_pipeline(&self.textured_additive_pipeline);
                pass.set_vertex_buffer(0, additive_buf.slice(..));
                pass.draw(0..6, 0..additive_count);
            }
        }
        if self.count == 0 && self.additive_count == 0 && self.textured_draws.is_empty() {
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
