//! 屏幕空间 God Rays（B8）的 GPU 侧：半分辨率遮挡图 → 径向累积 → HDR 加法混合。
//!
//! 位置在 volfog 之后、SSAO 与 composite 之前，合入 tonemap 之前的线性 HDR：
//!
//! ```text
//! 主通道 → [B7a volfog] → [B8 godrays] → SSAO → composite → surface
//! ```
//!
//! 两个 pass：
//! 1. 半分辨率遮挡图：程序化太阳盘 × 深度可见性 + HDR 真实高光超出阈值部分；
//! 2. 全屏径向累积，以 `color=(One, One)` 加法写进 HDR。
//!
//! 关闭态（intensity=0）两个 pass 都不提交，HDR 不动，旧场景逐像素一致。
//! 数值公式的权威实现在 `r3e_core::god_rays`，`god_rays.wgsl` 逐字搬运。

use bytemuck::{Pod, Zeroable};
use glam::{Vec3, Vec4};
use r3e_core::{Camera, GodRaysSettings};

/// 把方向光方向投影到屏幕 uv（左上原点）。`sun_dir` 是「从场景指向太阳」的方向：
/// 场景配了 environment.sun_dir 时用原值；否则取 `-light.direction`（light.direction
/// 是光线传播方向，指向地面）。取相机前方 1000 单位的远点做投影，避免近平面裁切。
/// 太阳在相机背后时 clip.w <= 0，退回「屏幕上方中心」——光束从画面顶部灌入，
/// 这是舞台灯的经典落点，不会突然闪到屏幕另一侧。
pub fn project_sun_uv(camera: &Camera, sun_dir: [f32; 3]) -> [f32; 2] {
    let dir = Vec3::from(sun_dir);
    let dir = if dir.length_squared() > 1e-8 {
        dir.normalize()
    } else {
        Vec3::Y
    };
    let far_point = camera.position + dir * (camera.zfar.max(10.0) * 2.0);
    let clip = camera.view_projection() * Vec4::new(far_point.x, far_point.y, far_point.z, 1.0);
    if clip.w <= 1e-6 {
        return [0.5, -0.25];
    }
    let ndc_x = (clip.x / clip.w).clamp(-4.0, 4.0);
    let ndc_y = (clip.y / clip.w).clamp(-4.0, 4.0);
    [(ndc_x * 0.5 + 0.5), (0.5 - ndc_y * 0.5)]
}

/// 遮挡图尺寸除数（半分辨率），与 core 的 `GODRAYS_DIVISOR` 一致。
pub const GODRAYS_DIVISOR: u32 = r3e_core::GODRAYS_DIVISOR;
/// 每帧提交的 pass 数：遮挡图 1 + HDR 混合 1。
pub const GODRAYS_PASSES_PER_FRAME: u32 = 2;

/// 遮挡图格式：Rgba16Float。遮挡值可能叠加到 8（core 上限），8 位会切平。
pub const OCCLUSION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// 与 `god_rays.wgsl` 的 `struct Params` 逐字段一致（80 字节，16 对齐）。
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GodRaysParams {
    light_uv_screen: [f32; 4],
    radial0: [f32; 4],
    radial1: [f32; 4],
    tint: [f32; 4],
    misc: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<GodRaysParams>() == 80);
const _: () = assert!(std::mem::size_of::<GodRaysParams>() % 16 == 0);

/// 本帧实际提交的 B8 统计。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GodRaysStats {
    /// 场景开了 god_rays 且强度非零。
    pub enabled: bool,
    /// 本帧提交的 pass 数（遮挡 + HDR 加法）。0 = 整段跳过。
    pub passes: u32,
    /// 遮挡图分辨率（全尺寸 / 2，最小 1×1）。
    pub size: (u32, u32),
    /// 本帧实际径向采样步数。
    pub samples: u32,
}

pub struct GodRaysPass {
    full_size: (u32, u32),
    half_size: (u32, u32),
    params_buffer: wgpu::Buffer,
    params_bind_group: wgpu::BindGroup,
    /// occlusion pass 的 group(1)：0=HDR 颜色, 1=深度, 2=采样器。
    occlusion_bind_group: wgpu::BindGroup,
    /// radial pass 的 group(1)：0=遮挡图, 1=占位深度, 2=采样器。
    radial_bind_group: wgpu::BindGroup,
    source_layout: wgpu::BindGroupLayout,
    _occlusion_texture: wgpu::Texture,
    occlusion_view: wgpu::TextureView,
    /// 1×1 占位遮挡图：只给 radial 布局填空（关闭态整段跳过，不会采样到）。
    _placeholder_texture: wgpu::Texture,
    /// radial pass 的 shader 不读深度，用 1×1 D2 视图填布局。
    _placeholder_depth: wgpu::Texture,
    placeholder_depth_view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    occlusion_pipeline: wgpu::RenderPipeline,
    radial_pipeline: wgpu::RenderPipeline,
    stats: GodRaysStats,
    applied: GodRaysSettings,
}

impl GodRaysPass {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: (u32, u32),
        hdr_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
    ) -> Self {
        let full_size = (size.0.max(1), size.1.max(1));
        let half_size = (
            (full_size.0 / GODRAYS_DIVISOR).max(1),
            (full_size.1 / GODRAYS_DIVISOR).max(1),
        );

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("r3e-godrays-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-godrays-params"),
            size: std::mem::size_of::<GodRaysParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let params_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-godrays-params-bgl"),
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
            label: Some("r3e-godrays-params-bg"),
            layout: &params_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: params_buffer.as_entire_binding(),
            }],
        });

        let source_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-godrays-source-bgl"),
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
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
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

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("r3e-godrays-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("god_rays.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("r3e-godrays-pipeline-layout"),
            bind_group_layouts: &[Some(&params_layout), Some(&source_layout)],
            immediate_size: 0,
        });
        let occlusion_pipeline = fullscreen_pipeline(
            device,
            "r3e-godrays-occlusion",
            &pipeline_layout,
            &shader,
            "fs_occlusion",
            OCCLUSION_FORMAT,
            wgpu::BlendState::REPLACE,
        );
        // radial：加法写回 HDR。color=(One, One)，alpha=REPLACE 保留 src.a=0。
        let radial_pipeline = fullscreen_pipeline(
            device,
            "r3e-godrays-radial",
            &pipeline_layout,
            &shader,
            "fs_radial",
            crate::postfx::HDR_FORMAT,
            wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::REPLACE,
            },
        );

        let (occlusion_texture, occlusion_view) =
            create_occlusion_target(device, half_size, "r3e-godrays-occlusion");
        let (placeholder_texture, _placeholder_view) =
            create_placeholder_color(device, queue, OCCLUSION_FORMAT, &[0u8; 8]);
        // Depth32Float 禁止 write_texture（wgpu 校验），创建时不声明 COPY_DST、不写内容。
        let placeholder_depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-godrays-depth-placeholder"),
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
            texture_binding_view_dimension: None,
        });
        let placeholder_depth_view =
            placeholder_depth.create_view(&wgpu::TextureViewDescriptor::default());

        let occlusion_bind_group = make_source_bind_group(
            device,
            &source_layout,
            hdr_view,
            depth_view,
            &sampler,
            "r3e-godrays-occlusion-bg",
        );
        let radial_bind_group = make_source_bind_group(
            device,
            &source_layout,
            &occlusion_view,
            &placeholder_depth_view,
            &sampler,
            "r3e-godrays-radial-bg",
        );

        Self {
            full_size,
            half_size,
            params_buffer,
            params_bind_group,
            occlusion_bind_group,
            radial_bind_group,
            source_layout,
            _occlusion_texture: occlusion_texture,
            occlusion_view,
            _placeholder_texture: placeholder_texture,
            _placeholder_depth: placeholder_depth,
            placeholder_depth_view,
            sampler,
            occlusion_pipeline,
            radial_pipeline,
            stats: GodRaysStats::default(),
            applied: GodRaysSettings::default(),
        }
    }

    pub fn stats(&self) -> GodRaysStats {
        self.stats
    }

    pub fn applied(&self) -> GodRaysSettings {
        self.applied
    }

    /// 窗口尺寸变化后重建遮挡图与两个绑定组。句柄整体换新。
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
        hdr_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
    ) {
        let full_size = (size.0.max(1), size.1.max(1));
        let half_size = (
            (full_size.0 / GODRAYS_DIVISOR).max(1),
            (full_size.1 / GODRAYS_DIVISOR).max(1),
        );
        if (full_size, half_size) == (self.full_size, self.half_size) {
            return;
        }
        self.full_size = full_size;
        self.half_size = half_size;
        let (texture, view) = create_occlusion_target(device, half_size, "r3e-godrays-occlusion");
        self._occlusion_texture = texture;
        self.occlusion_view = view;
        self.occlusion_bind_group = make_source_bind_group(
            device,
            &self.source_layout,
            hdr_view,
            depth_view,
            &self.sampler,
            "r3e-godrays-occlusion-bg",
        );
        self.radial_bind_group = make_source_bind_group(
            device,
            &self.source_layout,
            &self.occlusion_view,
            &self.placeholder_depth_view,
            &self.sampler,
            "r3e-godrays-radial-bg",
        );
    }

    /// 记录本帧 god rays 命令。`hdr_view` 是主通道（已混 volfog）的线性 HDR 目标。
    /// 关闭态两个 pass 都不提交，HDR 与旧场景逐像素一致。
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        hdr_view: &wgpu::TextureView,
        settings: Option<&GodRaysSettings>,
        light_uv: [f32; 2],
        aspect: f32,
    ) {
        let Some(settings) = settings else {
            self.stats = GodRaysStats::default();
            self.applied = GodRaysSettings::default();
            return;
        };
        let fx = settings.sanitized();
        self.applied = fx;
        if fx.is_neutral() {
            self.stats = GodRaysStats::default();
            return;
        }

        let params = GodRaysParams {
            light_uv_screen: [
                light_uv[0],
                light_uv[1],
                self.full_size.0 as f32,
                self.full_size.1 as f32,
            ],
            radial0: [fx.density, fx.decay, fx.weight, fx.exposure],
            radial1: [fx.intensity, fx.threshold, fx.sun_radius, fx.samples as f32],
            tint: [fx.tint[0], fx.tint[1], fx.tint[2], fx.disk_strength],
            misc: [aspect.max(1e-4), 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.params_buffer, 0, bytemuck::bytes_of(&params));

        // pass 1：全尺寸 HDR + 深度 → 半分辨率遮挡图
        self.fullscreen(
            encoder,
            "r3e-godrays-occlusion",
            &self.occlusion_pipeline,
            &self.occlusion_bind_group,
            &self.occlusion_view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            device,
        );
        // pass 2：遮挡图 → 径向累积，加法写进 HDR（Load 保留已混 volfog 的颜色）
        self.fullscreen(
            encoder,
            "r3e-godrays-radial",
            &self.radial_pipeline,
            &self.radial_bind_group,
            hdr_view,
            wgpu::LoadOp::Load,
            device,
        );

        self.stats = GodRaysStats {
            enabled: true,
            passes: GODRAYS_PASSES_PER_FRAME,
            size: self.half_size,
            samples: fx.samples,
        };
    }

    // clippy::too_many_arguments：全屏 pass 显式接收编码目标/视口/开关，参数多是有意的依赖注入，避免隐式全局状态
    #[allow(clippy::too_many_arguments)]
    fn fullscreen(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        label: &str,
        pipeline: &wgpu::RenderPipeline,
        source: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        load: wgpu::LoadOp<wgpu::Color>,
        _device: &wgpu::Device,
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
        pass.draw(0..3, 0..1);
    }
}

fn create_occlusion_target(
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
        format: OCCLUSION_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_placeholder_color(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    bytes: &[u8],
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("r3e-godrays-placeholder"),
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
        texture_binding_view_dimension: None,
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
    primary: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    label: &str,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(primary),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(depth),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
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
    fn params_layout_matches_wgsl() {
        // 5 × vec4 = 80 字节，16 对齐
        assert_eq!(std::mem::size_of::<GodRaysParams>(), 80);
        assert_eq!(std::mem::size_of::<GodRaysParams>() % 16, 0);
    }

    #[test]
    fn wgsl_declares_both_passes_and_additive_blend_contract() {
        let src = include_str!("god_rays.wgsl");
        for marker in [
            "fn sun_disk",
            "fn occlusion_value",
            "@fragment\nfn fs_occlusion",
            "@fragment\nfn fs_radial",
            "textureLoad(t_depth",
        ] {
            assert!(src.contains(marker), "WGSL 缺少标记: {marker}");
        }
        assert_eq!(GODRAYS_PASSES_PER_FRAME, 2);
        assert_eq!(GODRAYS_DIVISOR, 2);
    }
}
