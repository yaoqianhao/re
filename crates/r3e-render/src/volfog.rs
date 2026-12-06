//! L4 程序噪声密度场（B7a）的 GPU 侧：半分辨率 raymarch → 散射图 → HDR 混合。
//!
//! 位置与 SSAO 同构，夹在「主通道画完」与 `postfx.render` 之间：
//!
//! ```text
//! 主通道(HDR 颜色 + 深度预通道) → [本模块] → SSAO → composite → surface
//! ```
//!
//! 两个 pass：
//! 1. 半分辨率 raymarch，读深度终止射线，输出 `vec4(scatter.rgb, coverage)`；
//! 2. 全屏放大，以 `color=(One, OneMinusSrcAlpha)` 混合进 HDR 目标，
//!    得到 `dst = scatter + hdr·(1-coverage)`（在曝光/tonemap 之前的线性空间）。
//!
//! 关闭态（`density=0`）两个 pass 都不提交，HDR 不动，旧场景逐像素一致。
//! 数值公式的权威实现在 `r3e_core::volumetric_fog`，`volfog.wgsl` 逐字搬运。

use bytemuck::{Pod, Zeroable};
use r3e_core::VolumetricFogSettings;

/// 半分辨率相对 HDR 的尺寸除数。1/2 是方案 §6 的「半分辨率」口径。
pub const VOLFOG_DIVISOR: u32 = 2;
/// 每帧提交的 pass 数：raymarch 1 + HDR 混合 1。
pub const VOLFOG_PASSES_PER_FRAME: u32 = 2;

/// 散射图格式。16 位浮点线性 HDR：scatter 可能 >1（累加散射），8 位会切平。
pub const SCATTER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// 与 `volfog.wgsl` 的 `struct VolFogParams` 逐字段一致（320 字节，16 对齐）。
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct VolFogParams {
    inv_view_proj: [f32; 16],
    camera_pos_time: [f32; 4],
    // B13: right.xyz + tan(fov/2)，up.xyz，forward.xyz。
    cam_basis0: [f32; 4],
    cam_basis1: [f32; 4],
    cam_basis2: [f32; 4],
    fog0: [f32; 4],
    fog1: [f32; 4],
    scatter: [f32; 4],
    screen: [f32; 4],
    // B7f: xyz = froxel 包围盒最小角, w = 每轴格数
    froxel0: [f32; 4],
    // B7f: xyz = froxel 包围盒最大角, w = 每粒子密度贡献
    froxel1: [f32; 4],
    // B11: xyz = 指向光源的单位方向, w = 散射强度（0 = 关闭）
    beam0: [f32; 4],
    // B11: rgb = 入射光色, w = HG 各向异性 g
    beam1: [f32; 4],
    // B11: x = 朝光遮挡步进数, y = 遮挡射线长度
    beam2: [f32; 4],
    // B13: xyz = 流体包围盒最小角, w = 每轴格数（0 = 关闭）
    fluid0: [f32; 4],
    // B13: xyz = 流体包围盒最大角, w = 密度显示倍率
    fluid1: [f32; 4],
    // B13: x = 密度区在 field 中的 vec4 偏移
    fluid2: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<VolFogParams>() == 320);
const _: () = assert!(std::mem::size_of::<VolFogParams>() % 16 == 0);

/// 本帧实际提交的 L4 统计，供探针打印与测试。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VolFogStats {
    /// 是否真的跑了（场景开了 volumetric_fog 且非零）。
    pub enabled: bool,
    /// 本帧提交的 pass 数（raymarch + HDR 混合）。0 = 整段跳过。
    pub passes: u32,
    /// 散射图分辨率（= 全尺寸 / 2，最小 1×1）。
    pub size: (u32, u32),
    /// 实际步进数。
    pub steps: u32,
    /// B11：本帧是否提交方向光单散射项。
    pub beam: bool,
    /// B13：本帧是否采样 NS 流体密度场。
    pub fluid: bool,
}

pub struct VolFogPass {
    full_size: (u32, u32),
    half_size: (u32, u32),
    params_buffer: wgpu::Buffer,
    params_bind_group: wgpu::BindGroup,
    /// raymarch pass 的输入绑定组（binding 0 = 深度；1/2 绑占位散射图）。
    raymarch_bind_group: wgpu::BindGroup,
    /// blend pass 的输入绑定组（binding 1 = 散射图；0 绑占位深度）。
    blend_bind_group: wgpu::BindGroup,
    source_layout: wgpu::BindGroupLayout,
    /// B7f/B13: group(2) 的 froxel + fluid 密度布局（fragment 只读 storage ×2）。
    fields_layout: wgpu::BindGroupLayout,
    _placeholder_grid: wgpu::Buffer,
    _placeholder_fluid: wgpu::Buffer,
    placeholder_fields_bind_group: wgpu::BindGroup,
    _scatter_texture: wgpu::Texture,
    scatter_view: wgpu::TextureView,
    /// 1×1 占位散射图：关闭态不进这里（整段跳过），仅给两个 pass 的布局填空。
    _placeholder_texture: wgpu::Texture,
    placeholder_view: wgpu::TextureView,
    _placeholder_depth: wgpu::Texture,
    placeholder_depth_view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    raymarch_pipeline: wgpu::RenderPipeline,
    blend_pipeline: wgpu::RenderPipeline,
    stats: VolFogStats,
    applied: VolumetricFogSettings,
}

impl VolFogPass {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: (u32, u32),
        depth_view: &wgpu::TextureView,
    ) -> Self {
        let full_size = (size.0.max(1), size.1.max(1));
        let half_size = (
            (full_size.0 / VOLFOG_DIVISOR).max(1),
            (full_size.1 / VOLFOG_DIVISOR).max(1),
        );

        let params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-volfog-params"),
            size: std::mem::size_of::<VolFogParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let params_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-volfog-params-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let params_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r3e-volfog-params-bg"),
            layout: &params_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: params_buffer.as_entire_binding(),
            }],
        });

        // group(1) 0=深度 1=散射图 2=采样器。两个 pass 用各自的绑定组，
        // 布局统一：raymarch 读深度（散射图绑占位），blend 读散射图（深度绑占位）。
        let source_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-volfog-source-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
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

        // B7f/B13 group(2)：binding0 = froxel 格 (array<u32>)，
        // binding1 = NS field (array<vec4<f32>>)，都是 fragment 只读 storage。
        let fields_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-volfog-fields-bgl"),
            entries: &[0u32, 1u32]
                .iter()
                .map(|&b| wgpu::BindGroupLayoutEntry {
                    binding: b,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                })
                .collect::<Vec<_>>(),
        });
        let placeholder_grid = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-volfog-grid-placeholder"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&placeholder_grid, 0, &0u32.to_le_bytes());
        // 占位 fluid field：1 个 vec4 全 0，供流体关闭时填布局。
        let placeholder_fluid = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-volfog-fluid-placeholder"),
            size: 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&placeholder_fluid, 0, &[0u8; 16]);
        let placeholder_fields_bind_group = make_fields_bind_group(
            device,
            &fields_layout,
            &placeholder_grid,
            &placeholder_fluid,
            "r3e-volfog-fields-placeholder-bg",
        );

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("r3e-volfog-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("volfog.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("r3e-volfog-pipeline-layout"),
            bind_group_layouts: &[
                Some(&params_layout),
                Some(&source_layout),
                Some(&fields_layout),
            ],
            immediate_size: 0,
        });

        let raymarch_pipeline = fullscreen_pipeline(
            device,
            "r3e-volfog-raymarch",
            &pipeline_layout,
            &shader,
            "fs_raymarch",
            SCATTER_FORMAT,
            wgpu::BlendState::REPLACE,
        );
        // blend：dst = src.rgb·1 + dst·(1-src.a)。alpha 通道 REPLACE 保留 src.a，
        // 但 HDR 的 alpha 后续 composite 不读，取什么值都不影响画面。
        let blend_pipeline = fullscreen_pipeline(
            device,
            "r3e-volfog-blend",
            &pipeline_layout,
            &shader,
            "fs_blend",
            crate::postfx::HDR_FORMAT,
            wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::REPLACE,
            },
        );

        let (scatter_texture, scatter_view) =
            create_scatter_target(device, half_size, "r3e-volfog-scatter");
        // RGBA16Float 占位：4 个半精度 0 = 8 字节，必须给足 write_texture 的源长度。
        let (placeholder_texture, placeholder_view) =
            create_placeholder(device, queue, SCATTER_FORMAT, &[0u8; 8]);
        // 占位深度图：blend pass 的 shader 不读 depth_tex，只需一个合法的 D2 视图填布局。
        // Depth32Float 禁止 write_texture（wgpu 校验），故创建时不写内容、也不声明 COPY_DST。
        let placeholder_depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-volfog-depth-placeholder"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let placeholder_depth_view =
            placeholder_depth.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("r3e-volfog-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let raymarch_bind_group = make_source_bind_group(
            device,
            &source_layout,
            depth_view,
            &placeholder_view,
            &sampler,
        );
        let blend_bind_group = make_source_bind_group(
            device,
            &source_layout,
            &placeholder_depth_view,
            &scatter_view,
            &sampler,
        );

        Self {
            full_size,
            half_size,
            params_buffer,
            params_bind_group,
            raymarch_bind_group,
            blend_bind_group,
            source_layout,
            fields_layout,
            _placeholder_grid: placeholder_grid,
            _placeholder_fluid: placeholder_fluid,
            placeholder_fields_bind_group,
            _scatter_texture: scatter_texture,
            scatter_view,
            _placeholder_texture: placeholder_texture,
            placeholder_view,
            _placeholder_depth: placeholder_depth,
            placeholder_depth_view,
            sampler,
            raymarch_pipeline,
            blend_pipeline,
            stats: VolFogStats::default(),
            applied: VolumetricFogSettings::default(),
        }
    }

    pub fn stats(&self) -> VolFogStats {
        self.stats
    }

    pub fn applied(&self) -> VolumetricFogSettings {
        self.applied
    }

    pub fn half_size(&self) -> (u32, u32) {
        self.half_size
    }

    /// 窗口尺寸变化后重建散射图与两个绑定组。深度视图换了新句柄也要重绑。
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        depth_view: &wgpu::TextureView,
    ) {
        let full_size = (width.max(1), height.max(1));
        let half_size = (
            (full_size.0 / VOLFOG_DIVISOR).max(1),
            (full_size.1 / VOLFOG_DIVISOR).max(1),
        );
        self.full_size = full_size;
        // 深度视图即使尺寸相同也可能是新句柄，两个绑定组都重建。
        self.raymarch_bind_group = make_source_bind_group(
            device,
            &self.source_layout,
            depth_view,
            &self.placeholder_view,
            &self.sampler,
        );
        if half_size == self.half_size {
            return;
        }
        self.half_size = half_size;
        let (texture, view) = create_scatter_target(device, half_size, "r3e-volfog-scatter");
        self._scatter_texture = texture;
        self.scatter_view = view;
        self.blend_bind_group = make_source_bind_group(
            device,
            &self.source_layout,
            &self.placeholder_depth_view,
            &self.scatter_view,
            &self.sampler,
        );
    }

    /// 本帧要提交的 pass 数（不改状态，探针可先问再渲）。
    pub fn planned_passes(settings: &VolumetricFogSettings) -> u32 {
        if settings.is_neutral() {
            0
        } else {
            VOLFOG_PASSES_PER_FRAME
        }
    }

    /// 记录本帧的 raymarch + HDR 混合。必须在主通道之后、`postfx.render` 之前调用。
    ///
    /// `hdr_view` 是 `postfx.hdr_view()`（主通道 resolve 的线性 HDR 目标）。
    /// 关闭时一个 GPU 命令都不发，HDR 逐像素不变。
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        hdr_view: &wgpu::TextureView,
        camera: &r3e_core::Camera,
        time: f32,
        settings: &VolumetricFogSettings,
        froxel_grid: &wgpu::Buffer,
        fluid_field: &wgpu::Buffer,
        fluid_offset: u32,
    ) {
        let s = settings.sanitized();
        self.applied = s;
        if s.is_neutral() {
            self.stats = VolFogStats {
                enabled: false,
                passes: 0,
                size: self.half_size,
                steps: s.steps as u32,
                beam: false,
                fluid: false,
            };
            return;
        }

        // 相机 aspect 必须与本帧实际尺寸一致，否则射线方向与画面有偏移。
        let mut cam = *camera;
        cam.aspect = self.full_size.0 as f32 / self.full_size.1.max(1) as f32;
        let inv = cam.view_projection().inverse().to_cols_array();
        let mut forward = (cam.target - cam.position).normalize_or_zero();
        if forward.length_squared() < 0.5 {
            forward = glam::Vec3::NEG_Z;
        }
        let right = forward.cross(cam.up).normalize_or_zero();
        let up = right.cross(forward).normalize_or_zero();
        let tan_half = (cam.fov_deg * 0.5).to_radians().tan();
        let params = VolFogParams {
            inv_view_proj: inv,
            camera_pos_time: [cam.position.x, cam.position.y, cam.position.z, time],
            cam_basis0: [right.x, right.y, right.z, tan_half],
            cam_basis1: [up.x, up.y, up.z, 0.0],
            cam_basis2: [forward.x, forward.y, forward.z, 0.0],
            fog0: [s.density, s.noise_scale, s.time_scale, s.absorption],
            fog1: [
                s.height_top,
                s.height_falloff,
                s.max_distance,
                s.steps as f32,
            ],
            scatter: [
                s.scatter_color[0],
                s.scatter_color[1],
                s.scatter_color[2],
                0.0,
            ],
            screen: [
                1.0 / self.full_size.0 as f32,
                1.0 / self.full_size.1 as f32,
                self.full_size.0 as f32,
                self.full_size.1 as f32,
            ],
            froxel0: [
                s.froxel.bounds_min[0],
                s.froxel.bounds_min[1],
                s.froxel.bounds_min[2],
                if s.froxel.is_neutral() {
                    0.0
                } else {
                    s.froxel.resolution as f32
                },
            ],
            froxel1: [
                s.froxel.bounds_max[0],
                s.froxel.bounds_max[1],
                s.froxel.bounds_max[2],
                if s.froxel.is_neutral() {
                    0.0
                } else {
                    s.froxel.strength
                },
            ],
            // B11：关闭时强度写 0，shader 的 beam_inscatter 早退（方向/颜色无关紧要）。
            beam0: [
                s.beam.direction[0],
                s.beam.direction[1],
                s.beam.direction[2],
                if s.beam.is_neutral() {
                    0.0
                } else {
                    s.beam.intensity
                },
            ],
            beam1: [
                s.beam.light_color[0],
                s.beam.light_color[1],
                s.beam.light_color[2],
                s.beam.anisotropy,
            ],
            beam2: [
                if s.beam.is_neutral() {
                    0.0
                } else {
                    s.beam.shadow_steps as f32
                },
                s.beam.shadow_length,
                0.0,
                0.0,
            ],
            fluid0: [
                s.fluid.bounds_min[0],
                s.fluid.bounds_min[1],
                s.fluid.bounds_min[2],
                if s.fluid.is_neutral() {
                    0.0
                } else {
                    s.fluid.resolution as f32
                },
            ],
            fluid1: [
                s.fluid.bounds_max[0],
                s.fluid.bounds_max[1],
                s.fluid.bounds_max[2],
                if s.fluid.is_neutral() {
                    0.0
                } else {
                    s.fluid.density_scale
                },
            ],
            fluid2: [fluid_offset as f32, 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.params_buffer, 0, bytemuck::bytes_of(&params));

        // B7f/B13：关闭任一场时对应 binding 绑 1×1 占位（strength=0 让 shader 早退）。
        let fields_bg_owned;
        let froxel_bg = if s.froxel.is_neutral() && s.fluid.is_neutral() {
            &self.placeholder_fields_bind_group
        } else {
            let froxel_buf = if s.froxel.is_neutral() {
                &self._placeholder_grid
            } else {
                froxel_grid
            };
            let fluid_buf = if s.fluid.is_neutral() {
                &self._placeholder_fluid
            } else {
                fluid_field
            };
            fields_bg_owned = make_fields_bind_group(
                device,
                &self.fields_layout,
                froxel_buf,
                fluid_buf,
                "r3e-volfog-fields-bg",
            );
            &fields_bg_owned
        };

        // pass 1：半分辨率 raymarch → 散射图
        self.fullscreen(
            encoder,
            "r3e-volfog-raymarch",
            &self.raymarch_pipeline,
            &self.raymarch_bind_group,
            froxel_bg,
            &self.scatter_view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        // pass 2：放大并以 alpha 混合进 HDR（Load：保留主通道已 resolve 的颜色）
        self.fullscreen(
            encoder,
            "r3e-volfog-blend",
            &self.blend_pipeline,
            &self.blend_bind_group,
            froxel_bg,
            hdr_view,
            wgpu::LoadOp::Load,
        );

        self.stats = VolFogStats {
            enabled: true,
            passes: VOLFOG_PASSES_PER_FRAME,
            size: self.half_size,
            steps: s.steps as u32,
            beam: !s.beam.is_neutral(),
            fluid: !s.fluid.is_neutral(),
        };
        let _ = device; // 保留参数位以便未来接入 timestamp 查询
    }

    fn fullscreen(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        label: &str,
        pipeline: &wgpu::RenderPipeline,
        source: &wgpu::BindGroup,
        froxel: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        load: wgpu::LoadOp<wgpu::Color>,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.params_bind_group, &[]);
        pass.set_bind_group(1, source, &[]);
        pass.set_bind_group(2, froxel, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn create_scatter_target(
    device: &wgpu::Device,
    size: (u32, u32),
    label: &str,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size.0.max(1),
            height: size.1.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SCATTER_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_placeholder(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    bytes: &[u8],
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("r3e-volfog-placeholder"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: None,
            rows_per_image: None,
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn make_source_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    depth: &wgpu::TextureView,
    scatter: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("r3e-volfog-source-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(scatter),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// B7f/B13 group(2) 绑定：froxel 格 (array<u32>) + NS field (array<vec4<f32>>)。
fn make_fields_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    froxel: &wgpu::Buffer,
    fluid: &wgpu::Buffer,
    label: &str,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: froxel.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: fluid.as_entire_binding(),
            },
        ],
    })
}

fn fullscreen_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fragment_entry: &str,
    format: wgpu::TextureFormat,
    blend: wgpu::BlendState,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_fullscreen"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment_entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(blend),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volfog_params_layout_matches_wgsl() {
        // 64 (mat4) + 16×16 = 320 字节（B11 后 224，B13 场参数 272 + 相机基 48）
        assert_eq!(std::mem::size_of::<VolFogParams>(), 320);
        assert_eq!(std::mem::size_of::<VolFogParams>() % 16, 0);
    }

    #[test]
    fn shader_has_both_passes_and_blend_formula() {
        let wgsl = include_str!("volfog.wgsl");
        for token in [
            "fn hash3",
            "fn value_noise3",
            "fn fbm3",
            "fn fog_density_at",
            "fn raymarch_fog",
            "fn fs_raymarch",
            "fn fs_blend",
            "textureLoad(depth_tex",
            "fn froxel_density_at",
            "var<storage, read> froxel_grid",
            "params.fog0.x * shaped * hw + froxel_density_at(wp)",
            "fn hg_phase",
            "fn light_visibility",
            "fn beam_inscatter",
            "params.scatter.rgb + beam_inscatter(rd, p)",
            "fn fluid_density_at",
            "var<storage, read> fluid_field",
            "froxel_density_at(wp) + fluid_density_at(wp)",
        ] {
            assert!(wgsl.contains(token), "WGSL 缺少契约片段: {token}");
        }
    }

    #[test]
    fn planned_passes_is_zero_when_neutral() {
        assert_eq!(
            VolFogPass::planned_passes(&VolumetricFogSettings::default()),
            0
        );
        let on = VolumetricFogSettings {
            density: 0.5,
            ..VolumetricFogSettings::default()
        };
        assert_eq!(VolFogPass::planned_passes(&on), VOLFOG_PASSES_PER_FRAME);
    }
}
