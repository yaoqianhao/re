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
    /// 光学可见性频道（C21）：缺省 `["default"]`，`"*"` = 全频道共享。
    pub channels: Vec<String>,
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
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Self, String> {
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
        let white_texture = crate::renderer::create_white_texture(device, queue);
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
        view: &crate::view::ViewFilter,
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
                // 阶段 2 透明排序首版：把相机视深行传给模拟层，render 索引按「远在前」
                // 分桶重排（排序 shader 在粒子库仓库，由 encode_step_with_sort_view 编码）。
                // view 矩阵第 3 行（glam 列主序：[m2, m6, m10, m14]），右手系 -Z 朝前。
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
            if !instance.frame.visible || !view.channels_visible(&instance.frame.channels) {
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
                    density: [mat.fog_density, mat.fog_overlap_suppression, 0.0, 0.0],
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
    pub(crate) fn froxel_sources(
        &self,
        view: &crate::view::ViewFilter,
    ) -> Vec<crate::froxel::FroxelSource> {
        self.instances
            .values()
            .filter(|instance| {
                !instance.failed
                    && instance.frame.visible
                    && view.channels_visible(&instance.frame.channels)
            })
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
#[path = "gpu_particle_tests.rs"]
mod tests;
