use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use particle_core::{EffectAsset, EmitterTrack, FogMode};
use particle_runtime::gpu::wgpu_backend::ResidentSimulator;
use particle_runtime::GpuEmitterSchedule;
use r3e_core::{Camera, FogVolume, MAX_FOG_VOLUMES};
use wgpu::util::DeviceExt;

pub struct GpuParticleFrame {
    pub id: u64,
    pub generation: u64,
    pub effect: Arc<EffectAsset>,
    pub schedules: Vec<GpuEmitterSchedule>,
    pub dt: Option<f32>,
    /// 全局仿真时间（秒），驱动呼吸脉动与噪声翻涌。
    pub time: f32,
    pub transform: glam::Mat4,
    pub visible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParticleBlend {
    Alpha,
    Additive,
    Premultiplied,
}

impl ParticleBlend {
    fn from_str(mode: &str) -> Result<Self, String> {
        match mode.to_ascii_lowercase().as_str() {
            "alpha" => Ok(Self::Alpha),
            "additive" => Ok(Self::Additive),
            "premultiplied" | "premultiplied_alpha" => Ok(Self::Premultiplied),
            other => Err(format!(
                "GPU sprite renderer does not support blend_mode '{other}' (supported: alpha, additive, premultiplied_alpha)"
            )),
        }
    }

    fn wgpu_blend(self) -> wgpu::BlendState {
        match self {
            Self::Alpha => wgpu::BlendState::ALPHA_BLENDING,
            Self::Additive => wgpu::BlendState {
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
            },
            Self::Premultiplied => wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DrawParams {
    view_projection: [[f32; 4]; 4],
    world: [[f32; 4]; 4],
    right: [f32; 4],
    up: [f32; 4],
    tint: [f32; 4],
    material: [f32; 4],
    uv_anim: [f32; 4],
    depth_flags: [f32; 4],
    // x = FogMode index, y/z = fog_axis, w = fog_exponent
    fog: [f32; 4],
    // x = fog_aspect, y = fog_inner_radius, zw = distance_fade (near, far)
    fog2: [f32; 4],
    // x = fog_bottom, y = fog_top, z = fog_feather, w = fog_cone_angle(deg)
    fog3: [f32; 4],
    // B3: x = fog_noise_scale, y = fog_noise_strength, z = time
    // B6 L2: w = fog_shadow_strength（0 = off），占用原 spare 槽
    fog4: [f32; 4],
    // B3: x = pulse_amplitude, y = pulse_frequency, z = pulse_speed, w = spare
    anim: [f32; 4],
    // B4: xyz = light_dir (billboard local), w = light_strength (0 = off)
    light: [f32; 4],
    // B4: rgb = light_color, a = light_ambient
    light_tint: [f32; 4],
    // B7b: x = gobo_strength (0 = off), y = gobo_scale, zw = gobo_scroll
    gobo: [f32; 4],
    // B12: x = fog_density, y = fog_overlap_suppression
    density: [f32; 4],
    emitter_index: u32,
    emitter_count: u32,
    size_multiplier: f32,
    world_scale: f32,
}

const _: () = assert!(std::mem::size_of::<DrawParams>() % 16 == 0);

/// B6 L3：粒子 pass 的场景雾体积表，布局与 `gpu_particle.wgsl::FogVolumeUniform` 一致。
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FogVolumeUniform {
    count: [f32; 4],
    volumes: [[f32; 4]; MAX_FOG_VOLUMES * 3],
}

impl Default for FogVolumeUniform {
    fn default() -> Self {
        Self {
            count: [0.0; 4],
            volumes: [[0.0; 4]; MAX_FOG_VOLUMES * 3],
        }
    }
}

const _: () = assert!(std::mem::size_of::<FogVolumeUniform>() == 208);

struct Draw {
    group: wgpu::BindGroup,
    emitter_index: usize,
    blend: ParticleBlend,
}

struct Instance {
    simulator: ResidentSimulator,
    frame: GpuParticleFrame,
    draws: Vec<Draw>,
    failed: bool,
}

pub(crate) struct GpuParticlePass {
    bind_group_layout: wgpu::BindGroupLayout,
    alpha_pipeline: wgpu::RenderPipeline,
    additive_pipeline: wgpu::RenderPipeline,
    premultiplied_pipeline: wgpu::RenderPipeline,
    white_texture: wgpu::TextureView,
    sampler: wgpu::Sampler,
    textures: BTreeMap<String, Result<wgpu::TextureView, String>>,
    texture_provider: Option<Arc<dyn crate::ui::UiImageProvider>>,
    instances: BTreeMap<u64, Instance>,
    rejected: BTreeMap<u64, u64>,
    // B6 L2 阴影：Renderer 每帧把方向光级联阴影资源推入；缺省为禁用的 1×1 dummy，
    // 使独立 GPU 测试无需阴影上下文也能画（uniform.params.z=0 → shader 早退恒 1）。
    shadow_view: wgpu::TextureView,
    shadow_sampler: wgpu::Sampler,
    shadow_uniform: wgpu::Buffer,
    shadow_dummy_view: wgpu::TextureView,
    shadow_dummy_sampler: wgpu::Sampler,
    shadow_dummy_uniform: wgpu::Buffer,
    _shadow_dummy_texture: wgpu::Texture,
    // B6 L3 雾体积：Renderer 每帧把场景体积表写入；空表 = 旧画面逐像素不变。
    fog_volume_uniform: wgpu::Buffer,
}

impl GpuParticlePass {
    pub fn new(device: &wgpu::Device) -> Result<Self, String> {
        let limits = device.limits();
        if limits.max_storage_buffers_per_shader_stage < 6
            || limits.max_compute_invocations_per_workgroup < 128
            || limits.max_compute_workgroup_size_x < 128
        {
            return Err("device does not support GPU particle compute requirements".into());
        }
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gpu-particle-sprite"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gpu_particle.wgsl").into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gpu-particle-sprite-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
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
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // B6 L2 阴影：方向光级联阴影图（D2Array depth）+ 比较采样器 + uniform。
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 9,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                // B6 L3：场景雾体积表（count + 4×3 vec4），缺省空表。
                wgpu::BindGroupLayoutEntry {
                    binding: 10,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gpu-particle-sprite-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let create_pipeline = |label: &str, blend: ParticleBlend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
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
                        blend: Some(blend.wgpu_blend()),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let white_texture = crate::renderer::create_white_texture(device);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("gpu-particle-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        // B6 dummy 阴影：1×1×4 层深度数组（永远不采样，uniform 禁用）+ 比较采样器。
        let (_shadow_dummy_texture, shadow_view, _shadow_dummy_layers) =
            crate::renderer::create_shadow_target(device, 1);
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("gpu-particle-shadow-sampler"),
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let shadow_uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("gpu-particle-shadow-uniform-disabled"),
            contents: bytemuck::bytes_of(&crate::renderer::ShadowUniform::default()),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let fog_volume_uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("gpu-particle-fog-volumes-empty"),
            contents: bytemuck::bytes_of(&FogVolumeUniform::default()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        Ok(Self {
            bind_group_layout,
            alpha_pipeline: create_pipeline("gpu-particle-sprite-alpha", ParticleBlend::Alpha),
            additive_pipeline: create_pipeline(
                "gpu-particle-sprite-additive",
                ParticleBlend::Additive,
            ),
            premultiplied_pipeline: create_pipeline(
                "gpu-particle-sprite-premultiplied",
                ParticleBlend::Premultiplied,
            ),
            white_texture,
            sampler,
            textures: BTreeMap::new(),
            texture_provider: None,
            instances: BTreeMap::new(),
            rejected: BTreeMap::new(),
            shadow_view: shadow_view.clone(),
            shadow_sampler: shadow_sampler.clone(),
            shadow_uniform: shadow_uniform.clone(),
            shadow_dummy_view: shadow_view,
            shadow_dummy_sampler: shadow_sampler,
            shadow_dummy_uniform: shadow_uniform,
            _shadow_dummy_texture,
            fog_volume_uniform,
        })
    }

    /// B6 L2：Renderer 每帧把方向光级联阴影资源推入粒子 pass。传 `None` 恢复禁用 dummy。
    pub(crate) fn set_shadow_resources(
        &mut self,
        view: Option<&wgpu::TextureView>,
        sampler: Option<&wgpu::Sampler>,
        uniform: Option<&wgpu::Buffer>,
    ) {
        match (view, sampler, uniform) {
            (Some(v), Some(s), Some(u)) => {
                self.shadow_view = v.clone();
                self.shadow_sampler = s.clone();
                self.shadow_uniform = u.clone();
            }
            _ => {
                // 必须真正恢复 dummy，否则离屏帧 bind group 会继续绑定上一帧的真实阴影贴图。
                self.shadow_view = self.shadow_dummy_view.clone();
                self.shadow_sampler = self.shadow_dummy_sampler.clone();
                self.shadow_uniform = self.shadow_dummy_uniform.clone();
            }
        }
    }

    /// B6 L3：每帧上传场景雾体积表；空切片写 count=0，粒子着色器早退恒等。
    pub(crate) fn set_fog_volumes(&self, queue: &wgpu::Queue, volumes: &[FogVolume]) {
        let (count, packed) = crate::renderer::pack_fog_volumes(volumes);
        queue.write_buffer(
            &self.fog_volume_uniform,
            0,
            bytemuck::bytes_of(&FogVolumeUniform {
                count,
                volumes: packed,
            }),
        );
    }

    pub fn set_texture_provider(&mut self, provider: Arc<dyn crate::ui::UiImageProvider>) {
        self.texture_provider = Some(provider);
    }

    fn resolve_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        path: &str,
    ) -> Result<wgpu::TextureView, String> {
        if let Some(cached) = self.textures.get(path) {
            return cached.clone();
        }
        let result = (|| {
            let provider = self
                .texture_provider
                .as_ref()
                .ok_or_else(|| format!("no texture provider configured to load '{path}'"))?;
            let image = provider.load_ui_image(path)?;
            crate::renderer::upload_texture(
                device,
                queue,
                &image,
                device.limits().max_texture_dimension_2d,
                crate::renderer::TextureColorSpace::Srgb,
            )
            .ok_or_else(|| format!("failed to upload particle texture '{path}'"))
        })();
        self.textures.insert(path.to_owned(), result.clone());
        result
    }

    pub fn set_frames(
        &mut self,
        device: &wgpu::Device,
        frames: Vec<GpuParticleFrame>,
    ) -> Vec<(u64, String)> {
        let ids: BTreeSet<_> = frames.iter().map(|frame| frame.id).collect();
        self.instances.retain(|id, _| ids.contains(id));
        self.rejected.retain(|id, _| ids.contains(id));
        let mut errors = Vec::new();
        for frame in frames {
            if self.rejected.get(&frame.id) == Some(&frame.generation) {
                continue;
            }
            if self
                .instances
                .get(&frame.id)
                .is_some_and(|instance| instance.frame.generation != frame.generation)
            {
                self.instances.remove(&frame.id);
            }
            if let Some(instance) = self.instances.get_mut(&frame.id) {
                instance.frame = frame;
                continue;
            }
            match ResidentSimulator::new(device, &frame.effect, &frame.schedules) {
                Ok(simulator) => {
                    self.rejected.remove(&frame.id);
                    self.instances.insert(
                        frame.id,
                        Instance {
                            simulator,
                            frame,
                            draws: Vec::new(),
                            failed: false,
                        },
                    );
                }
                Err(error) => {
                    self.rejected.insert(frame.id, frame.generation);
                    errors.push((frame.id, error));
                }
            }
        }
        errors
    }

    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        camera: &Camera,
        depth_view: &wgpu::TextureView,
    ) -> Vec<(u64, String)> {
        let mut errors = Vec::new();
        let inverse = camera.view().inverse();
        let instance_ids: Vec<u64> = self.instances.keys().copied().collect();
        for id in instance_ids {
            let Some(instance) = self.instances.get_mut(&id) else {
                continue;
            };
            instance.draws.clear();
            if instance.failed {
                continue;
            }
            if let Some(dt) = instance.frame.dt.take() {
                // 阶段 2 透明排序首版：把相机视深行传给模拟层，
                // render 索引按「远在前」分桶重排。排序 shader 在粒子库仓库：
                // Particle/crates/particle-runtime/src/shaders/particle_sort.wgsl，
                // 由 encode_step_with_sort_view 编码，本 crate 不含该文件。
                // view 矩阵第 3 行（glam 列主序：第 3 行 = [m2, m6, m10, m14]）。
                // view_z = dot(pos, row.xyz) + row.w；右手系相机空间 -Z 朝前。
                let view = camera.view();
                let view_cols = view.to_cols_array();
                let sort_camera = particle_runtime::gpu::SortCamera {
                    view_z_row: [view_cols[2], view_cols[6], view_cols[10], view_cols[14]],
                    znear: camera.znear,
                    zfar: camera.zfar,
                };
                if let Err(error) = instance.simulator.encode_step_with_sort_view(
                    device,
                    encoder,
                    &instance.frame.effect,
                    &instance.frame.schedules,
                    &sort_camera,
                    dt,
                ) {
                    instance.failed = true;
                    errors.push((id, error));
                    continue;
                }
            }
            if !instance.frame.visible {
                continue;
            }
            let transform = instance.frame.transform;
            let scale = transform
                .x_axis
                .truncate()
                .length()
                .max(transform.y_axis.truncate().length())
                .max(transform.z_axis.truncate().length());
            let effect = Arc::clone(&instance.frame.effect);
            let mut emitter_specs = Vec::new();
            for (emitter_index, emitter) in effect.emitters.iter().enumerate() {
                // 混合 effect 里 CPU emitter 的 sprite/trail 由 CPU 路径渲染；
                // GPU pass 只为 GPU track 的 emitter 建 draw，避免空 draw 触发
                // 无谓的纹理解析或材质报错。
                if emitter.track != EmitterTrack::Gpu {
                    continue;
                }
                for renderer in emitter
                    .renderers
                    .iter()
                    .filter(|r| r.enabled && r.kind == "sprite")
                {
                    let mat = effect.resolve_material(renderer);
                    emitter_specs.push((emitter_index, renderer.size_multiplier, mat));
                }
            }
            let mut resolved_draws = Vec::with_capacity(emitter_specs.len());
            let mut material_error = None;
            for (emitter_index, size_multiplier, mat) in emitter_specs {
                let blend = match ParticleBlend::from_str(&mat.blend_mode) {
                    Ok(b) => b,
                    Err(e) => {
                        material_error = Some(e);
                        break;
                    }
                };
                let (tex_view, use_texture) = if let Some(path) = mat.texture_path.as_deref() {
                    match self.resolve_texture(device, queue, path) {
                        Ok(view) => (view, 1.0f32),
                        Err(e) => {
                            material_error = Some(e);
                            break;
                        }
                    }
                } else {
                    (self.white_texture.clone(), 0.0f32)
                };
                resolved_draws.push((
                    emitter_index,
                    size_multiplier,
                    mat,
                    blend,
                    tex_view,
                    use_texture,
                ));
            }
            let Some(instance) = self.instances.get_mut(&id) else {
                continue;
            };
            if let Some(error) = material_error {
                instance.failed = true;
                errors.push((id, error));
                continue;
            }
            let frame_time = instance.frame.time;
            for (emitter_index, size_multiplier, mat, blend, tex_view, use_texture) in
                resolved_draws
            {
                let fog_mode = mat.effective_fog_mode();
                let params = DrawParams {
                    view_projection: camera.view_projection().to_cols_array_2d(),
                    world: transform.to_cols_array_2d(),
                    right: inverse.x_axis.to_array(),
                    up: inverse.y_axis.to_array(),
                    tint: mat.tint,
                    material: [
                        mat.emissive_intensity,
                        mat.soft_distance,
                        mat.dissolve_amount,
                        mat.dissolve_edge,
                    ],
                    uv_anim: [
                        mat.uv_scroll[0],
                        mat.uv_scroll[1],
                        mat.sub_uv_tiles[0] as f32,
                        mat.sub_uv_tiles[1] as f32,
                    ],
                    depth_flags: [
                        camera.znear,
                        camera.zfar,
                        if fog_mode == FogMode::Soft { 1.0 } else { 0.0 },
                        use_texture,
                    ],
                    fog: [
                        fog_mode.as_index() as f32,
                        mat.fog_axis[0],
                        mat.fog_axis[1],
                        mat.fog_exponent,
                    ],
                    fog2: [
                        mat.fog_aspect,
                        mat.fog_inner_radius,
                        mat.distance_fade[0],
                        mat.distance_fade[1],
                    ],
                    fog3: [
                        mat.fog_bottom,
                        mat.fog_top,
                        mat.fog_feather,
                        mat.fog_cone_angle,
                    ],
                    fog4: [
                        mat.fog_noise_scale,
                        mat.fog_noise_strength,
                        frame_time,
                        mat.fog_shadow_strength, // 写入 fog4.w（B6 L2 阴影强度）
                    ],
                    anim: [
                        mat.fog_pulse_amplitude,
                        mat.fog_pulse_frequency,
                        mat.fog_pulse_speed,
                        0.0,
                    ],
                    light: [
                        mat.fog_light_dir[0],
                        mat.fog_light_dir[1],
                        mat.fog_light_dir[2],
                        mat.fog_light_strength,
                    ],
                    light_tint: [
                        mat.fog_light_color[0],
                        mat.fog_light_color[1],
                        mat.fog_light_color[2],
                        mat.fog_light_ambient,
                    ],
                    gobo: [
                        mat.fog_gobo_strength,
                        mat.fog_gobo_scale,
                        mat.fog_gobo_scroll[0],
                        mat.fog_gobo_scroll[1],
                    ],
                    density: [
                        mat.fog_density,
                        mat.fog_overlap_suppression,
                        0.0,
                        0.0,
                    ],
                    emitter_index: emitter_index as u32,
                    emitter_count: effect.emitters.len() as u32,
                    size_multiplier,
                    world_scale: scale,
                };
                let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("gpu-particle-draw-params"),
                    contents: bytemuck::bytes_of(&params),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("gpu-particle-draw-bindings"),
                    layout: &self.bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: uniform.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: instance.simulator.particle_buffer().as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            // 阶段 2 透明排序：绑定排序后的索引数组（远在前）。
                            // 未经排序编码时布局与原始 render 索引一致，行为不变。
                            binding: 2,
                            resource: instance.simulator.sorted_indices().as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: instance.simulator.plan_buffer().as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::TextureView(depth_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::TextureView(&tex_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 6,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                        // B6 L2 阴影：真实资源由 Renderer 每帧推入，缺省 dummy（禁用）。
                        wgpu::BindGroupEntry {
                            binding: 7,
                            resource: wgpu::BindingResource::TextureView(&self.shadow_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 8,
                            resource: wgpu::BindingResource::Sampler(&self.shadow_sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 9,
                            resource: self.shadow_uniform.as_entire_binding(),
                        },
                        // B6 L3 雾体积：真实表由 Renderer 每帧写入，缺省空表。
                        wgpu::BindGroupEntry {
                            binding: 10,
                            resource: self.fog_volume_uniform.as_entire_binding(),
                        },
                    ],
                });
                instance.draws.push(Draw {
                    group,
                    emitter_index,
                    blend,
                });
            }
        }
        errors
    }

    /// B7f froxel 注入源：本帧所有可见 GPU 粒子实例的「当前」buffer 与实例变换。
    /// `ResidentSimulator` 双缓冲的 `current` 在 `encode` 末尾已切换，这里拿到的就是
    /// 本帧刚模拟完的结果；死粒子由 compute 侧按 alive 标记过滤。
    pub(crate) fn froxel_sources(&self) -> Vec<crate::froxel::FroxelSource> {
        self.instances
            .values()
            .filter(|instance| !instance.failed && instance.frame.visible)
            .map(|instance| crate::froxel::FroxelSource {
                buffer: instance.simulator.particle_buffer().clone(),
                capacity: instance.simulator.particle_capacity(),
                world: instance.frame.transform.to_cols_array_2d(),
            })
            .collect()
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        let mut active_blend: Option<ParticleBlend> = None;
        for instance in self.instances.values() {
            for draw in &instance.draws {
                if active_blend != Some(draw.blend) {
                    let pipeline = match draw.blend {
                        ParticleBlend::Alpha => &self.alpha_pipeline,
                        ParticleBlend::Additive => &self.additive_pipeline,
                        ParticleBlend::Premultiplied => &self.premultiplied_pipeline,
                    };
                    pass.set_pipeline(pipeline);
                    active_blend = Some(draw.blend);
                }
                pass.set_bind_group(0, &draw.group, &[]);
                pass.draw_indirect(
                    instance.simulator.draw_buffer(),
                    ((draw.emitter_index + 1) * 16) as u64,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprite_shader_validates() {
        let module = naga::front::wgsl::parse_str(include_str!("gpu_particle.wgsl")).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }

    #[test]
    fn b3_shader_has_noise_pulse_and_anim_uniforms() {
        let src = include_str!("gpu_particle.wgsl");
        // NoiseCarved 分支 + 呼吸脉动 + 时间 varying + B3 uniform 字段齐全。
        for token in [
            "fog_mode == 8u",
            "fog_noise_alpha",
            "fog_pulse_brightness",
            "fog4: vec4<f32>",
            "anim: vec4<f32>",
            "@location(4) age: f32",
        ] {
            assert!(src.contains(token), "WGSL 缺少 B3 标记: {token}");
        }
        // DrawParams 布局仍满足 16 字节对齐。
        assert_eq!(std::mem::size_of::<DrawParams>() % 16, 0);
    }

    #[test]
    fn b4_shader_has_lighting_uniforms_and_apply() {
        let src = include_str!("gpu_particle.wgsl");
        // 受光函数 + 两个新 uniform + 乘进 rgb（不进 alpha）。
        for token in [
            "fn fog_lighting_rgb",
            "light: vec4<f32>",
            "light_tint: vec4<f32>",
            "* pulse * lighting",
        ] {
            assert!(src.contains(token), "WGSL 缺少 B4 标记: {token}");
        }
        // 受光只出现在 rgb 行，alpha 行不得包含 lighting。
        let alpha_line = src
            .lines()
            .find(|l| l.contains("input.color.a * params.tint.a"));
        assert!(alpha_line.is_some(), "未找到 alpha 组合行");
        assert!(
            !alpha_line.unwrap().contains("lighting"),
            "受光不得调制 alpha"
        );
        assert_eq!(std::mem::size_of::<DrawParams>() % 16, 0);
    }

    #[test]
    fn b6_shader_has_shadow_map_uniforms_and_alpha_apply() {
        let src = include_str!("gpu_particle.wgsl");
        for token in [
            "@group(0) @binding(7) var fog_shadow_map: texture_depth_2d_array",
            "sampler_comparison",
            "fn fog_shadow_alpha",
            "fn fog_shadow_visibility",
            "fog_shadow_visibility(input.world_position)",
            "@location(5) world_position: vec3<f32>",
        ] {
            assert!(src.contains(token), "WGSL 缺少 B6 阴影标记: {token}");
        }
        // 阴影只出现在 alpha 行，rgb 行不得包含 shadow。
        let rgb_line = src.lines().find(|l| l.contains("* pulse * lighting"));
        assert!(rgb_line.is_some(), "未找到 rgb 组合行");
        assert!(!rgb_line.unwrap().contains("shadow"), "阴影不得调制 rgb");
        let alpha_block = src.lines().find(|l| l.contains("* distance_fade * shadow"));
        assert!(alpha_block.is_some(), "阴影必须乘进 alpha");
        assert_eq!(std::mem::size_of::<DrawParams>() % 16, 0);
    }

    #[test]
    fn b6_shader_has_fog_volume_uniform_and_particle_apply() {
        let src = include_str!("gpu_particle.wgsl");
        for token in [
            "@group(0) @binding(10) var<uniform> fog_volume_uniform: FogVolumeUniform",
            "struct FogVolumeUniform",
            "fn fog_volume_one",
            "fn fog_volume_at",
            "let fog_volume = fog_volume_at(input.world_position)",
            "mix(rgb_base, fog_volume.rgb, fog_volume.w * 0.85)",
            "* shadow * volume_alpha",
        ] {
            assert!(src.contains(token), "WGSL 缺少 B6 体积标记: {token}");
        }
        assert_eq!(std::mem::size_of::<FogVolumeUniform>(), 208);
    }

    #[test]
    fn b7b_shader_has_gobo_projection_and_rgb_only_apply() {
        let src = include_str!("gpu_particle.wgsl");
        for token in [
            "gobo: vec4<f32>",
            "fn fog_gobo_pattern",
            "fn fog_gobo_rgb",
            "fn fog_gobo_light_uv",
            "fog_shadow.light_view_proj[0]",
            "params.gobo.x > 0.0",
            "* lighting * gobo_rgb",
        ] {
            assert!(src.contains(token), "WGSL 缺少 B7b gobo 标记: {token}");
        }
        // gobo 只出现在 rgb 行，alpha 行不得包含 gobo。
        let rgb_line = src.lines().find(|l| l.contains("* lighting * gobo_rgb"));
        assert!(rgb_line.is_some(), "未找到带 gobo 的 rgb 组合行");
        let alpha_block = src.lines().find(|l| l.contains("* distance_fade * shadow"));
        assert!(alpha_block.is_some(), "未找到 alpha 组合行");
        assert!(!alpha_block.unwrap().contains("gobo"), "gobo 不得调制 alpha");
        assert_eq!(std::mem::size_of::<DrawParams>() % 16, 0);
    }

    #[test]
    fn b12_shader_has_density_budget_and_overlap_suppression() {
        let src = include_str!("gpu_particle.wgsl");
        for token in [
            "density: vec4<f32>",
            "fn fog_density_alpha(alpha: f32, density: f32, suppression: f32) -> f32",
            "let raw = clamp(alpha, 0.0, 1.0) * max(density, 0.0);",
            "return clamp(raw / (1.0 + s * raw), 0.0, 1.0);",
            "fog_density_alpha(base_alpha, params.density.x, params.density.y)",
        ] {
            assert!(src.contains(token), "WGSL 缺少 B12 密度预算标记: {token}");
        }
        // 公式必须作用在最终 alpha 上，不能误挂到 rgb。
        let alpha_line = src
            .lines()
            .find(|l| l.contains("fog_density_alpha(base_alpha"))
            .expect("alpha 应用行");
        assert!(!alpha_line.contains("rgb"), "密度预算不得调制 RGB");
        assert_eq!(std::mem::size_of::<DrawParams>() % 16, 0);
        // 与 core 同源数值：默认恒等、高密无抑制饱和、带抑制回落。
        assert_eq!(particle_core::fog_density_alpha(0.4, 1.0, 0.0), 0.4);
        assert_eq!(particle_core::fog_density_alpha(0.8, 2.5, 0.0), 1.0);
        assert!(particle_core::fog_density_alpha(0.4, 2.5, 0.8) < 1.0);
    }

    #[test]
    fn blend_mode_parsing_accepts_supported_and_rejects_unsupported() {
        assert_eq!(ParticleBlend::from_str("alpha"), Ok(ParticleBlend::Alpha));
        assert_eq!(
            ParticleBlend::from_str("Additive"),
            Ok(ParticleBlend::Additive)
        );
        assert_eq!(
            ParticleBlend::from_str("premultiplied_alpha"),
            Ok(ParticleBlend::Premultiplied)
        );
        assert_eq!(
            ParticleBlend::from_str("premultiplied"),
            Ok(ParticleBlend::Premultiplied)
        );
        assert!(ParticleBlend::from_str("multiply").is_err());
    }

    #[test]
    #[ignore = "requires a wgpu-capable GPU"]
    fn instances_remain_independent_across_pause_reset_and_removal() {
        let wgpu_instance = wgpu::Instance::default();
        let adapter = pollster::block_on(
            wgpu_instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
        )
        .expect("wgpu adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("wgpu device");
        let mut pass = GpuParticlePass::new(&device).unwrap();
        let (_depth_tex, depth_view) = crate::renderer::create_depth_target(&device, 64, 64);
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 32;
        let effect = Arc::new(effect);
        let frame = |id, generation, dt, rate| GpuParticleFrame {
            id,
            generation,
            dt,
            time: 0.0,
            effect: Arc::clone(&effect),
            schedules: vec![GpuEmitterSchedule {
                emitter_index: 0,
                rate,
                burst_count: 0,
            }],
            transform: glam::Mat4::IDENTITY,
            visible: true,
        };
        let step = |pass: &mut GpuParticlePass, frames: Vec<GpuParticleFrame>| {
            assert!(pass.set_frames(&device, frames).is_empty());
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            assert!(pass
                .encode(
                    &device,
                    &queue,
                    &mut encoder,
                    &Camera::default(),
                    &depth_view
                )
                .is_empty());
            let ids: Vec<_> = pass.instances.keys().copied().collect();
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("gpu-particle-instance-test"),
                size: (ids.len() * 16) as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            for (index, id) in ids.iter().enumerate() {
                encoder.copy_buffer_to_buffer(
                    pass.instances[id].simulator.draw_buffer(),
                    0,
                    &readback,
                    (index * 16) as u64,
                    16,
                );
            }
            queue.submit([encoder.finish()]);
            let (sender, receiver) = std::sync::mpsc::channel();
            readback
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    sender.send(result).unwrap()
                });
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            receiver.recv().unwrap().unwrap();
            let data = readback.slice(..).get_mapped_range().unwrap();
            ids.iter()
                .enumerate()
                .map(|(index, id)| {
                    let offset = index * 16 + 4;
                    (
                        *id,
                        bytemuck::pod_read_unaligned::<u32>(&data[offset..offset + 4]),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            step(
                &mut pass,
                vec![frame(1, 0, Some(0.1), 10.0), frame(2, 0, Some(0.1), 20.0)]
            ),
            vec![(1, 1), (2, 2)]
        );
        assert_eq!(
            step(
                &mut pass,
                vec![frame(1, 0, None, 10.0), frame(2, 0, Some(0.1), 20.0)]
            ),
            vec![(1, 1), (2, 4)]
        );
        assert_eq!(
            step(
                &mut pass,
                vec![frame(1, 1, None, 10.0), frame(2, 0, None, 20.0)]
            ),
            vec![(1, 0), (2, 4)]
        );
        assert_eq!(
            step(&mut pass, vec![frame(1, 1, Some(0.1), 10.0)]),
            vec![(1, 1)]
        );
    }

    #[test]
    #[ignore = "requires a wgpu-capable GPU"]
    fn sprite_material_soft_particle_and_missing_texture_errors() {
        let wgpu_instance = wgpu::Instance::default();
        let adapter = pollster::block_on(
            wgpu_instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
        )
        .expect("wgpu adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("wgpu device");
        let mut pass = GpuParticlePass::new(&device).unwrap();
        let (_depth_tex, depth_view) = crate::renderer::create_depth_target(&device, 64, 64);

        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 16;
        effect.emitters[0].renderers[0].sprite_material = Some(particle_core::MaterialAsset {
            texture_path: None,
            tint: [1.0, 0.8, 0.4, 1.0],
            blend_mode: "additive".to_owned(),
            soft_particle: true,
            fog_mode: FogMode::Soft,
            fog_axis: [0.0, 1.0],
            fog_aspect: 1.0,
            fog_inner_radius: 0.5,
            fog_exponent: 2.0,
            distance_fade: [0.0, 0.0],
            fog_bottom: 0.0,
            fog_top: 3.0,
            fog_feather: 0.35,
            fog_cone_angle: 30.0,
            fog_noise_scale: 4.0,
            fog_noise_strength: 0.6,
            fog_pulse_amplitude: 0.0,
            fog_pulse_frequency: 1.0,
            fog_pulse_speed: 1.0,
            fog_light_dir: [0.0, 0.0, 1.0],
            fog_light_color: [1.0, 1.0, 1.0],
            fog_light_strength: 0.0,
            fog_light_ambient: 1.0,
            fog_shadow_strength: 0.0,
            fog_gobo_strength: 0.0,
            fog_gobo_scale: 3.0,
            fog_gobo_scroll: [0.0, 0.0],
            fog_density: 1.0,
            fog_overlap_suppression: 0.0,
            emissive_intensity: 3.0,
            soft_distance: 0.75,
            sub_uv_tiles: [2, 2],
            uv_scroll: [0.1, 0.0],
            dissolve_amount: 0.2,
            dissolve_edge: 0.05,
        });
        let frame_ok = GpuParticleFrame {
            id: 1,
            generation: 0,
            effect: Arc::new(effect),
            schedules: vec![GpuEmitterSchedule {
                emitter_index: 0,
                rate: 10.0,
                burst_count: 0,
            }],
            dt: Some(0.1),
            time: 0.0,
            transform: glam::Mat4::IDENTITY,
            visible: true,
        };

        let mut bad_tex = EffectAsset::default();
        bad_tex.emitters[0].capacity = 16;
        bad_tex.emitters[0].renderers[0].sprite_material = Some(particle_core::MaterialAsset {
            texture_path: Some("nonexistent/missing.png".to_owned()),
            ..Default::default()
        });
        let frame_bad_tex = GpuParticleFrame {
            id: 2,
            generation: 0,
            effect: Arc::new(bad_tex),
            schedules: vec![GpuEmitterSchedule {
                emitter_index: 0,
                rate: 10.0,
                burst_count: 0,
            }],
            dt: Some(0.1),
            time: 0.0,
            transform: glam::Mat4::IDENTITY,
            visible: true,
        };

        let mut bad_blend = EffectAsset::default();
        bad_blend.emitters[0].capacity = 16;
        bad_blend.emitters[0].renderers[0].sprite_material = Some(particle_core::MaterialAsset {
            blend_mode: "multiply".to_owned(),
            ..Default::default()
        });
        let frame_bad_blend = GpuParticleFrame {
            id: 3,
            generation: 0,
            effect: Arc::new(bad_blend),
            schedules: vec![GpuEmitterSchedule {
                emitter_index: 0,
                rate: 10.0,
                burst_count: 0,
            }],
            dt: Some(0.1),
            time: 0.0,
            transform: glam::Mat4::IDENTITY,
            visible: true,
        };

        assert!(pass
            .set_frames(&device, vec![frame_ok, frame_bad_tex, frame_bad_blend])
            .is_empty());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let errors = pass.encode(
            &device,
            &queue,
            &mut encoder,
            &Camera::default(),
            &depth_view,
        );
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].0, 2);
        assert!(errors[0].1.contains("texture"));
        assert_eq!(errors[1].0, 3);
        assert!(errors[1].1.contains("blend_mode"));
        assert_eq!(pass.instances[&1].draws.len(), 1);
        assert_eq!(pass.instances[&1].draws[0].blend, ParticleBlend::Additive);
    }

    /// 阶段 2 软粒子验收（契约 §8）：把同一份带 `soft_particle` 材质的粒子
    /// 分别画在「场景远于粒子」和「场景近于粒子」的深度上，读回 HDR 像素。
    /// 远场景 → `soft_fade = 1`，粒子完全可见；近场景 → `soft_fade = 0`，
    /// 粒子完全淡出。深度遮挡淡出必须有像素级梯度，不能只验证无错误。
    #[test]
    #[ignore = "requires a wgpu-capable GPU"]
    fn soft_particle_fades_out_against_nearer_scene_depth() {
        let wgpu_instance = wgpu::Instance::default();
        let adapter = pollster::block_on(
            wgpu_instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
        )
        .expect("wgpu adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("wgpu device");
        let mut pass = GpuParticlePass::new(&device).unwrap();

        const W: u32 = 64;
        const H: u32 = 64;
        let (_depth_tex, depth_view) = crate::renderer::create_depth_target(&device, W, H);

        // 点源原点、零初速、无重力：粒子停在原点。大尺寸让中心像素可靠采样。
        let effect = {
            let mut effect = EffectAsset::default();
            effect.emitters[0].capacity = 16;
            effect.emitters[0].initial_size = 4.0;
            effect.emitters[0].modules = vec![
                particle_core::ModuleAsset {
                    id: "spawn_rate".to_owned(),
                    enabled: true,
                    stage: particle_core::ModuleStage::EmitterUpdate,
                    parameters: std::collections::BTreeMap::from([("rate".to_owned(), 0.0)]),
                    curve: None,
                    color_gradient: None,
                    curve_is_absolute: false,
                    force_region: None,
                },
                particle_core::ModuleAsset {
                    id: "initialize_particle".to_owned(),
                    enabled: true,
                    stage: particle_core::ModuleStage::ParticleSpawn,
                    parameters: std::collections::BTreeMap::from([
                        ("speed".to_owned(), 0.0),
                        ("life".to_owned(), 10.0),
                        ("direction_x".to_owned(), 0.0),
                        ("direction_y".to_owned(), 0.0),
                        ("direction_z".to_owned(), 0.0),
                        ("cone_angle".to_owned(), 0.0),
                    ]),
                    curve: None,
                    color_gradient: None,
                    curve_is_absolute: false,
                    force_region: None,
                },
            ];
            effect.emitters[0].renderers[0].sprite_material = Some(particle_core::MaterialAsset {
                soft_particle: true,
                soft_distance: 0.75,
                blend_mode: "additive".to_owned(),
                emissive_intensity: 1.0,
                ..Default::default()
            });
            Arc::new(effect)
        };
        // 相机在 +Z 看向原点：粒子视深 4m，znear/zfar 填 DrawParams 供线性化。
        let camera = Camera {
            position: glam::Vec3::new(0.0, 0.0, 4.0),
            target: glam::Vec3::ZERO,
            ..Default::default()
        };
        let frame = GpuParticleFrame {
            id: 1,
            generation: 0,
            dt: Some(0.016),
            time: 0.0,
            effect: Arc::clone(&effect),
            schedules: vec![GpuEmitterSchedule {
                emitter_index: 0,
                rate: 60.0,
                burst_count: 0,
            }],
            transform: glam::Mat4::IDENTITY,
            visible: true,
        };
        assert!(pass.set_frames(&device, vec![frame]).is_empty());

        // MSAA 附件复刻帧管线：颜色 4x + 深度 4x，resolve 到单采样 HDR 读回。
        let msaa_color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("soft-particle-msaa-color"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: crate::MSAA_SAMPLE_COUNT,
            dimension: wgpu::TextureDimension::D2,
            format: crate::postfx::HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let msaa_color_view = msaa_color.create_view(&Default::default());
        let resolve = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("soft-particle-resolve"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::postfx::HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let resolve_view = resolve.create_view(&Default::default());
        let msaa_depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("soft-particle-msaa-depth"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: crate::MSAA_SAMPLE_COUNT,
            dimension: wgpu::TextureDimension::D2,
            format: crate::renderer::DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let msaa_depth_view = msaa_depth.create_view(&Default::default());

        // 模拟步：把粒子的 dt 交给 encode，绘制在同一个渲染 pass 里完成。
        // encode 每帧重传 schedule 与视觉采样；粒子出生需要若干步累积，
        // 先空转几步（只 encode 不画）再画，保证中心像素有粒子。
        let warmup =
            |pass: &mut GpuParticlePass, device: &wgpu::Device, queue: &wgpu::Queue, steps: u32| {
                for _ in 0..steps {
                    assert!(pass
                        .set_frames(
                            &device,
                            vec![GpuParticleFrame {
                                id: 1,
                                generation: 0,
                                dt: Some(0.016),
                                time: 0.0,
                                effect: Arc::clone(&effect),
                                schedules: vec![GpuEmitterSchedule {
                                    emitter_index: 0,
                                    rate: 60.0,
                                    burst_count: 0,
                                }],
                                transform: glam::Mat4::IDENTITY,
                                visible: true,
                            }]
                        )
                        .is_empty());
                    let mut encoder =
                        device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                    assert!(pass
                        .encode(&device, queue, &mut encoder, &camera, &depth_view)
                        .is_empty());
                    queue.submit([encoder.finish()]);
                }
            };

        // 画一帧并读回中心 2x2 像素的 HDR 值。
        let render_and_read = |pass: &mut GpuParticlePass,
                               device: &wgpu::Device,
                               queue: &wgpu::Queue,
                               scene_depth_clear: f32|
         -> [f32; 4] {
            assert!(pass
                .set_frames(
                    &device,
                    vec![GpuParticleFrame {
                        id: 1,
                        generation: 0,
                        dt: Some(0.016),
                        time: 0.0,
                        effect: Arc::clone(&effect),
                        schedules: vec![GpuEmitterSchedule {
                            emitter_index: 0,
                            rate: 0.0,
                            burst_count: 1,
                        }],
                        transform: glam::Mat4::IDENTITY,
                        visible: true,
                    }]
                )
                .is_empty());
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            assert!(pass
                .encode(&device, queue, &mut encoder, &camera, &depth_view)
                .is_empty());
            // 先把绑定的 scene_depth（单采样）清成场景深度：
            // 真实帧管线里它由场景预通道写入；测试里直接清值。
            // 0.999 ≈ 远景（fade=1 全可见），0.001 ≈ 近景（fade=0 全淡出）。
            {
                let mut depth_clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("soft-particle-scene-depth-clear"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(scene_depth_clear),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                drop(depth_clear);
            }
            {
                let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("soft-particle-verify"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &msaa_color_view,
                        resolve_target: Some(&resolve_view),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &msaa_depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(scene_depth_clear),
                            store: wgpu::StoreOp::Discard,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.draw(&mut render);
            }
            // Rgba16Float 每像素 8 字节；对齐行宽到 256。
            let bytes_per_row = ((W * 8) + 255) / 256 * 256;
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("soft-particle-readback"),
                size: (bytes_per_row * H) as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &resolve,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bytes_per_row),
                        rows_per_image: Some(H),
                    },
                },
                wgpu::Extent3d {
                    width: W,
                    height: H,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit([encoder.finish()]);
            readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let data = readback.slice(..).get_mapped_range().unwrap();
            // 中心 2x2 平均：粒子直径 ~28px，中心像素受 UV 渐变/采样影响最小。
            let mut sum = [0.0f32; 4];
            for dy in 0..2u32 {
                for dx in 0..2u32 {
                    let x = W / 2 + dx;
                    let y = H / 2 + dy;
                    let offset = (y * bytes_per_row + x * 8) as usize;
                    let px: [u16; 4] = bytemuck::pod_read_unaligned(&data[offset..offset + 8]);
                    for c in 0..4 {
                        sum[c] += half_to_f32(px[c]);
                    }
                }
            }
            sum.map(|v| v / 4.0)
        };

        // f16 → f32（Rgba16Float 读回是半精度）。
        fn half_to_f32(half: u16) -> f32 {
            let sign = ((half >> 15) as u32) << 31;
            let exp = (half >> 10) & 0x1f;
            let frac = (half & 0x3ff) as u32;
            let bits = if exp == 0 {
                sign | (127u32 - 15) << 23 | frac << 13
            } else if exp == 0x1f {
                sign | 0xff << 23 | frac << 13
            } else {
                sign | (exp as u32 + 127 - 15) << 23 | frac << 13
            };
            f32::from_bits(bits)
        }

        // 场景远于粒子（NDC ≈ 0.999 → 线性 ~96m）：fade=1，粒子完全可见。
        warmup(&mut pass, &device, &queue, 8);
        let visible = render_and_read(&mut pass, &device, &queue, 0.999);
        // 场景近于粒子（NDC ≈ 0.001 → 线性 ~0.5m < 4m）：fade=0，全淡出。
        let occluded = render_and_read(&mut pass, &device, &queue, 0.001);

        // additive 混合 + 黑底：rgb = particle.rgb * fade。emissive 1.0、tint 1、
        // 初始颜色 (1.0, 0.35, 0.08)。
        assert!(
            visible[0] > 0.5 && visible[1] > 0.1,
            "远场景时粒子必须完全可见（fade=1），读到 {visible:?}"
        );
        assert!(
            occluded[0] < 0.05 && occluded[1] < 0.05,
            "近场景时粒子必须完全淡出（fade=0），读到 {occluded:?}"
        );
        assert!(
            visible[0] > occluded[0] * 10.0,
            "软粒子淡出必须有明显梯度: visible={visible:?} occluded={occluded:?}"
        );
    }

    /// 阶段 2 UV 动画验收（契约 §5）：像素级验证
    /// ① sub-UV 序列帧 —— 2x2 tile 纹理，帧号随粒子 age 推进，中心像素颜色换帧；
    /// ② UV 滚动 —— 横向半黑半白纹理 + uv_scroll，随 age 位移采样点。
    /// 两者都必须「可见且可控」（参数改 → 像素变）。
    #[test]
    #[ignore = "requires a wgpu-capable GPU"]
    fn uv_animation_subuv_frames_and_scroll_are_visible_and_controllable() {
        let wgpu_instance = wgpu::Instance::default();
        let adapter = pollster::block_on(
            wgpu_instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
        )
        .expect("wgpu adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("wgpu device");
        let mut pass = GpuParticlePass::new(&device).unwrap();

        // 测试贴图 provider：按路径返回固定 8x8 图。
        struct StaticProvider(std::collections::HashMap<String, r3e_core::mesh::TextureImage>);
        impl crate::ui::UiImageProvider for StaticProvider {
            fn load_ui_image(&self, path: &str) -> Result<r3e_core::mesh::TextureImage, String> {
                self.0
                    .get(path)
                    .cloned()
                    .ok_or_else(|| format!("测试贴图 {path} 缺失"))
            }
        }
        let image8x8 = |fill: &dyn Fn(u32, u32) -> [u8; 4]| {
            let mut rgba = Vec::new();
            for y in 0..8u32 {
                for x in 0..8u32 {
                    rgba.extend_from_slice(&fill(x, y));
                }
            }
            r3e_core::mesh::TextureImage::new(8, 8, rgba)
        };
        // ① 序列帧：4 个 4x4 tile，R 通道 64/128/192/255（帧 0..3）。
        let subuv_tex = image8x8(&|x, y| {
            let frame = (y / 4) * 2 + (x / 4);
            [((frame + 1) * 64) as u8, 0, 0, 255]
        });
        // ② 滚动：左半黑、右半白（R 0/255）。
        let scroll_tex = image8x8(&|x, _| [if x >= 4 { 255 } else { 0 }, 0, 0, 255]);
        let mut images = std::collections::HashMap::new();
        images.insert("test://subuv".to_owned(), subuv_tex);
        images.insert("test://scroll".to_owned(), scroll_tex);
        pass.set_texture_provider(std::sync::Arc::new(StaticProvider(images)));

        const W: u32 = 64;
        const H: u32 = 64;
        let (_depth_tex, depth_view) = crate::renderer::create_depth_target(&device, W, H);
        let camera = Camera {
            position: glam::Vec3::new(0.0, 0.0, 4.0),
            target: glam::Vec3::ZERO,
            ..Default::default()
        };

        // 静止粒子 + 指定材质的效果。life=1.0，dt=0.05/步，帧号 = age*4。
        let effect = |texture: &str, sub_uv: [u32; 2], uv_scroll: [f32; 2]| {
            let mut effect = EffectAsset::default();
            effect.emitters[0].capacity = 16;
            effect.emitters[0].initial_size = 2.0;
            effect.emitters[0].modules = vec![
                particle_core::ModuleAsset {
                    id: "spawn_rate".to_owned(),
                    enabled: true,
                    stage: particle_core::ModuleStage::EmitterUpdate,
                    parameters: std::collections::BTreeMap::from([("rate".to_owned(), 0.0)]),
                    curve: None,
                    color_gradient: None,
                    curve_is_absolute: false,
                    force_region: None,
                },
                particle_core::ModuleAsset {
                    id: "initialize_particle".to_owned(),
                    enabled: true,
                    stage: particle_core::ModuleStage::ParticleSpawn,
                    parameters: std::collections::BTreeMap::from([
                        ("speed".to_owned(), 0.0),
                        ("life".to_owned(), 1.0),
                        ("direction_x".to_owned(), 0.0),
                        ("direction_y".to_owned(), 0.0),
                        ("direction_z".to_owned(), 0.0),
                        ("cone_angle".to_owned(), 0.0),
                    ]),
                    curve: None,
                    color_gradient: None,
                    curve_is_absolute: false,
                    force_region: None,
                },
            ];
            effect.emitters[0].renderers[0].sprite_material = Some(particle_core::MaterialAsset {
                texture_path: Some(texture.to_owned()),
                sub_uv_tiles: sub_uv,
                uv_scroll,
                blend_mode: "additive".to_owned(),
                emissive_intensity: 1.0,
                ..Default::default()
            });
            Arc::new(effect)
        };

        // 渲染一帧并读回中心 2x2 平均（沿用软粒子测试的附件结构）。
        let msaa_color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("uv-anim-msaa-color"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: crate::MSAA_SAMPLE_COUNT,
            dimension: wgpu::TextureDimension::D2,
            format: crate::postfx::HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let msaa_color_view = msaa_color.create_view(&Default::default());
        let resolve = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("uv-anim-resolve"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::postfx::HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let resolve_view = resolve.create_view(&Default::default());
        let msaa_depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("uv-anim-msaa-depth"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: crate::MSAA_SAMPLE_COUNT,
            dimension: wgpu::TextureDimension::D2,
            format: crate::renderer::DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let msaa_depth_view = msaa_depth.create_view(&Default::default());

        fn half_to_f32(half: u16) -> f32 {
            let sign = ((half >> 15) as u32) << 31;
            let exp = (half >> 10) & 0x1f;
            let frac = (half & 0x3ff) as u32;
            let bits = if exp == 0 {
                sign | (127u32 - 15) << 23 | frac << 13
            } else if exp == 0x1f {
                sign | 0xff << 23 | frac << 13
            } else {
                sign | (exp as u32 + 127 - 15) << 23 | frac << 13
            };
            f32::from_bits(bits)
        }

        // 渲染 + 读回中心 2x2 平均。steps 决定粒子 age（dt=0.05）。
        let render_and_read = |pass: &mut GpuParticlePass,
                               device: &wgpu::Device,
                               queue: &wgpu::Queue,
                               effect: &Arc<EffectAsset>,
                               steps: u32|
         -> [f32; 4] {
            for _ in 0..steps {
                assert!(pass
                    .set_frames(
                        device,
                        vec![GpuParticleFrame {
                            id: 1,
                            generation: 0,
                            dt: Some(0.05),
                            time: 0.0,
                            effect: Arc::clone(effect),
                            // 单粒子 one-shot burst：age 随步数精确可控。
                            schedules: vec![GpuEmitterSchedule {
                                emitter_index: 0,
                                rate: 0.0,
                                burst_count: 1,
                            }],
                            transform: glam::Mat4::IDENTITY,
                            visible: true,
                        }]
                    )
                    .is_empty());
                let mut encoder =
                    device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                assert!(pass
                    .encode(&device, queue, &mut encoder, &camera, &depth_view)
                    .is_empty());
                queue.submit([encoder.finish()]);
            }
            // 渲染帧（不再推进 dt）。
            assert!(pass
                .set_frames(
                    device,
                    vec![GpuParticleFrame {
                        id: 1,
                        generation: 0,
                        dt: None,
                        time: 0.0,
                        effect: Arc::clone(effect),
                        schedules: vec![GpuEmitterSchedule {
                            emitter_index: 0,
                            rate: 0.0,
                            burst_count: 1,
                        }],
                        transform: glam::Mat4::IDENTITY,
                        visible: true,
                    }]
                )
                .is_empty());
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            assert!(pass
                .encode(&device, queue, &mut encoder, &camera, &depth_view)
                .is_empty());
            {
                let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("uv-anim-verify"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &msaa_color_view,
                        resolve_target: Some(&resolve_view),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &msaa_depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(0.999),
                            store: wgpu::StoreOp::Discard,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.draw(&mut render);
            }
            let bytes_per_row = ((W * 8) + 255) / 256 * 256;
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("uv-anim-readback"),
                size: (bytes_per_row * H) as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &resolve,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bytes_per_row),
                        rows_per_image: Some(H),
                    },
                },
                wgpu::Extent3d {
                    width: W,
                    height: H,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit([encoder.finish()]);
            readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let data = readback.slice(..).get_mapped_range().unwrap();
            let mut sum = [0.0f32; 4];
            for dy in 0..2u32 {
                for dx in 0..2u32 {
                    let x = W / 2 + dx;
                    let y = H / 2 + dy;
                    let offset = (y * bytes_per_row + x * 8) as usize;
                    let px: [u16; 4] = bytemuck::pod_read_unaligned(&data[offset..offset + 8]);
                    for c in 0..4 {
                        sum[c] += half_to_f32(px[c]);
                    }
                }
            }
            sum.map(|v| v / 4.0)
        };

        // ① sub-UV 序列帧：2x2 tile（帧 0..3 的 R = 64/128/192/255）。
        //    单粒子 age = (steps-1)*dt：steps=1 → age 0 → frame 0（R=64→线性 ~0.052）；
        //    steps=7 → age 0.30 → norm 0.3*4=1.2 → frame 1（R=128→线性 ~0.216）。
        let subuv_effect = effect("test://subuv", [2, 2], [0.0, 0.0]);
        let frame0 = render_and_read(&mut pass, &device, &queue, &subuv_effect, 1);
        let frame1 = render_and_read(&mut pass, &device, &queue, &subuv_effect, 7);
        // sRGB(64)≈0.052、sRGB(128)≈0.216；tint 白、additive、emissive 1。
        // additive 的 rgb 乘 srcA（颜色渐变让粒子 alpha 随 age 衰减），
        // 读回的 alpha 通道即粒子 alpha —— 用 r/alpha 归一化后再比对贴图值。
        let texel_of = |px: &[f32; 4]| px[0] / px[3].max(1e-3);
        let texel0 = texel_of(&frame0);
        let texel1 = texel_of(&frame1);
        assert!(
            texel0 > 0.02 && texel0 < 0.12,
            "帧 0 采样应为 tile0（R=64→线性 ~0.052），归一化值 {texel1:.3}（原始 {frame0:?}）"
        );
        assert!(
            texel1 > 0.15 && texel1 < 0.30,
            "帧 1 采样应为 tile1（R=128→线性 ~0.216），归一化值 {texel1:.3}（原始 {frame1:?}）"
        );
        assert!(
            texel1 > texel0 * 1.5,
            "序列帧必须随 age 换帧: tile0 值 {texel0:.3} tile1 值 {texel1:.3}"
        );

        // ② UV 滚动：横向半黑半白 + uv_scroll.x=2。
        //    单粒子 age=(steps-1)*dt：steps=2 → age 0.05 → 偏移 0.1 → 采样 (0.6,0.5) 白半区；
        //    steps=10 → age 0.45 → 偏移 0.9 → 采样 (1.4→wrap 0.4,0.5) 黑半区。
        let scroll_effect = effect("test://scroll", [1, 1], [2.0, 0.0]);
        let scrolled_white = render_and_read(&mut pass, &device, &queue, &scroll_effect, 2);
        let scrolled_black = render_and_read(&mut pass, &device, &queue, &scroll_effect, 10);
        // 同样用 r/alpha 归一化（白半区线性值 1.0，黑半区 0.0）。
        let white_texel = texel_of(&scrolled_white);
        assert!(
            white_texel > 0.8,
            "uv_scroll 起始应采到白半区，归一化值 {white_texel:.3}（原始 {scrolled_white:?}）"
        );
        assert!(
            scrolled_black[0] < 0.25,
            "uv_scroll 位移后应采到黑半区（Repeat 回绕），读到 {scrolled_black:?}"
        );
    }

    /// 阶段 2 溶解验收（契约 §6）：无贴图软圆点粒子（中心 mask=1、边缘递减），
    /// 三个溶解阈值的对照实验——
    /// ① dissolve=0：完整圆点；② dissolve=0.5：中心不溶、边缘片元被 discard
    /// （覆盖像素收缩）；③ dissolve=0.98：中心 mask 也只以 smoothstep 边缘通过
    /// （中心 alpha 显著下降）。溶解必须「可见且可控」（参数 → 像素单调变化）。
    #[test]
    #[ignore = "requires a wgpu-capable GPU"]
    fn dissolve_thresholds_shrink_and_dim_particles_progressively() {
        let wgpu_instance = wgpu::Instance::default();
        let adapter = pollster::block_on(
            wgpu_instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
        )
        .expect("wgpu adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("wgpu device");
        let mut pass = GpuParticlePass::new(&device).unwrap();

        const W: u32 = 64;
        const H: u32 = 64;
        let (_depth_tex, depth_view) = crate::renderer::create_depth_target(&device, W, H);
        let camera = Camera {
            position: glam::Vec3::new(0.0, 0.0, 4.0),
            target: glam::Vec3::ZERO,
            ..Default::default()
        };

        // 测试贴图：横向渐变（左亮右暗）→ mask 全范围分布，
        // 溶解阈值成为「亮度等高线切割」，覆盖面积随阈值单调阶梯收缩。
        struct StaticProvider(std::collections::HashMap<String, r3e_core::mesh::TextureImage>);
        impl crate::ui::UiImageProvider for StaticProvider {
            fn load_ui_image(&self, path: &str) -> Result<r3e_core::mesh::TextureImage, String> {
                self.0
                    .get(path)
                    .cloned()
                    .ok_or_else(|| format!("测试贴图 {path} 缺失"))
            }
        }
        let gradient = {
            let mut rgba = Vec::new();
            for y in 0..8u32 {
                for x in 0..8u32 {
                    // luma 从 1.0（左）到 0.0（右），alpha 恒 1。
                    let luma = 255u32 * (7 - x) / 7;
                    rgba.extend_from_slice(&[luma as u8, luma as u8, luma as u8, 255]);
                }
            }
            r3e_core::mesh::TextureImage::new(8, 8, rgba)
        };
        let mut images = std::collections::HashMap::new();
        images.insert("test://dissolve".to_owned(), gradient);
        pass.set_texture_provider(std::sync::Arc::new(StaticProvider(images)));

        // 静止单粒子：渐变贴图、additive、溶解阈值唯一变量。
        let effect = |dissolve: f32| {
            let mut effect = EffectAsset::default();
            effect.emitters[0].capacity = 16;
            effect.emitters[0].initial_size = 2.0;
            effect.emitters[0].modules = vec![
                particle_core::ModuleAsset {
                    id: "spawn_rate".to_owned(),
                    enabled: true,
                    stage: particle_core::ModuleStage::EmitterUpdate,
                    parameters: std::collections::BTreeMap::from([("rate".to_owned(), 0.0)]),
                    curve: None,
                    color_gradient: None,
                    curve_is_absolute: false,
                    force_region: None,
                },
                particle_core::ModuleAsset {
                    id: "initialize_particle".to_owned(),
                    enabled: true,
                    stage: particle_core::ModuleStage::ParticleSpawn,
                    parameters: std::collections::BTreeMap::from([
                        ("speed".to_owned(), 0.0),
                        ("life".to_owned(), 10.0),
                        ("direction_x".to_owned(), 0.0),
                        ("direction_y".to_owned(), 0.0),
                        ("direction_z".to_owned(), 0.0),
                        ("cone_angle".to_owned(), 0.0),
                    ]),
                    curve: None,
                    color_gradient: None,
                    curve_is_absolute: false,
                    force_region: None,
                },
            ];
            effect.emitters[0].renderers[0].sprite_material = Some(particle_core::MaterialAsset {
                texture_path: Some("test://dissolve".to_owned()),
                blend_mode: "additive".to_owned(),
                emissive_intensity: 1.0,
                dissolve_amount: dissolve,
                // 默认边缘宽度 0.08（smoothstep 过渡带）。
                ..Default::default()
            });
            Arc::new(effect)
        };

        // MSAA 附件结构（与软粒子/UV 动画验收一致）。
        let msaa_color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dissolve-msaa-color"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: crate::MSAA_SAMPLE_COUNT,
            dimension: wgpu::TextureDimension::D2,
            format: crate::postfx::HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let msaa_color_view = msaa_color.create_view(&Default::default());
        let resolve = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dissolve-resolve"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::postfx::HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let resolve_view = resolve.create_view(&Default::default());
        let msaa_depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dissolve-msaa-depth"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: crate::MSAA_SAMPLE_COUNT,
            dimension: wgpu::TextureDimension::D2,
            format: crate::renderer::DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let msaa_depth_view = msaa_depth.create_view(&Default::default());

        // 换 effect 会重建模拟器（burst 重新发射、age 归零），
        // 每个溶解值独立走「1 步模拟 → 渲染 → 读回」。
        let render_and_read = |pass: &mut GpuParticlePass,
                               device: &wgpu::Device,
                               queue: &wgpu::Queue,
                               effect: &Arc<EffectAsset>|
         -> (f32, u32) {
            assert!(pass
                .set_frames(
                    device,
                    vec![GpuParticleFrame {
                        id: 1,
                        generation: 0,
                        dt: Some(0.05),
                        time: 0.0,
                        effect: Arc::clone(effect),
                        schedules: vec![GpuEmitterSchedule {
                            emitter_index: 0,
                            rate: 0.0,
                            burst_count: 1,
                        }],
                        transform: glam::Mat4::IDENTITY,
                        visible: true,
                    }]
                )
                .is_empty());
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            assert!(pass
                .encode(&device, queue, &mut encoder, &camera, &depth_view)
                .is_empty());
            {
                let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("dissolve-verify"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &msaa_color_view,
                        resolve_target: Some(&resolve_view),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &msaa_depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(0.999),
                            store: wgpu::StoreOp::Discard,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.draw(&mut render);
            }
            let bytes_per_row = ((W * 8) + 255) / 256 * 256;
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("dissolve-readback"),
                size: (bytes_per_row * H) as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &resolve,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bytes_per_row),
                        rows_per_image: Some(H),
                    },
                },
                wgpu::Extent3d {
                    width: W,
                    height: H,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit([encoder.finish()]);
            readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let data = readback.slice(..).get_mapped_range().unwrap();
            // f16 → f32。
            let px_f32 = |x: u32, y: u32| -> [f32; 4] {
                let offset = (y * bytes_per_row + x * 8) as usize;
                let raw: [u16; 4] = bytemuck::pod_read_unaligned(&data[offset..offset + 8]);
                raw.map(|half| {
                    let sign = ((half >> 15) as u32) << 31;
                    let exp = (half >> 10) & 0x1f;
                    let frac = (half & 0x3ff) as u32;
                    let bits = if exp == 0 {
                        sign | (127u32 - 15) << 23 | frac << 13
                    } else if exp == 0x1f {
                        sign | 0xff << 23 | frac << 13
                    } else {
                        sign | (exp as u32 + 127 - 15) << 23 | frac << 13
                    };
                    f32::from_bits(bits)
                })
            };
            // 中心 2x2 的 alpha 平均（additive：读回 alpha = 粒子 alpha）。
            let mut center_alpha = 0.0;
            for dy in 0..2u32 {
                for dx in 0..2u32 {
                    center_alpha += px_f32(W / 2 + dx, H / 2 + dy)[3];
                }
            }
            center_alpha /= 4.0;
            // 全图非零像素计数（覆盖面积）。
            let mut nonzero = 0u32;
            for y in 0..H {
                for x in 0..W {
                    if px_f32(x, y)[3] > 0.01 {
                        nonzero += 1;
                    }
                }
            }
            (center_alpha, nonzero)
        };

        // 渐变贴图（左亮右暗）+ 三个阈值的等高线切割。
        // 注意：shader 的 luma 在**线性**空间（sRGB 贴图采样已解码）——
        // 贴图中心（伽马 0.43）线性 luma ≈ 0.157。
        //   threshold 0.08 → 中心（0.157）过阈不溶；
        //   threshold 0.5  → 中心被 discard，只保留贴图左端（线性 > 0.5，≈26% 宽）；
        //   threshold 0.9  → 只剩最左条带（线性 > 0.9，≈4%）。
        let low = effect(0.08);
        let (alpha_low, cover_low) = render_and_read(&mut pass, &device, &queue, &low);
        let medium = effect(0.5);
        let (alpha_medium, cover_medium) = render_and_read(&mut pass, &device, &queue, &medium);
        let heavy = effect(0.9);
        let (alpha_heavy, cover_heavy) = render_and_read(&mut pass, &device, &queue, &heavy);

        assert!(
            alpha_low > 0.8,
            "低阈值（0.08）时中心（线性 luma≈0.157）应不溶，alpha 读到 {alpha_low:.3}"
        );
        assert!(
            alpha_medium < 0.1,
            "中阈值（0.5）时中心（0.157 < 0.5）应被 discard，alpha 读到 {alpha_medium:.3}"
        );
        assert!(
            cover_medium < cover_low * 7 / 10,
            "中阈值应显著切割覆盖（等高线左移）: {cover_medium} vs {cover_low}"
        );
        assert!(
            cover_heavy < cover_medium * 5 / 10,
            "高阈值应进一步切割: {cover_heavy} vs {cover_medium}"
        );
        assert!(
            alpha_heavy < 0.1,
            "高阈值（0.9）时中心应被 discard，alpha 读到 {alpha_heavy:.3}"
        );
    }
}
