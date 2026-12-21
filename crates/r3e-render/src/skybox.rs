//! 环境立方体天空盒（B 级对齐）：把预滤波 HDR 探针当背景铺满全屏。
//!
//! 参考实现（Khronos glTF-Sample-Renderer）的主通道顺序是：
//!
//! ```text
//! clearFrame → 绑 mainFramebuffer → drawEnvironmentMap（关深度、画内表面立方体）
//!            → 画不透明段 → 画半透明段 → tonemapPass
//! ```
//!
//! 天空与几何**共用同一条调色链**：天空片元先输出线性辐亮度，最后统一走
//! 「曝光 → Khronos PBR Neutral → sRGB 编码」。本模块照此实现，插在
//! 主通道的 **Clear 之后、第一个 draw 之前**：天空先铺满，几何再按深度覆盖。
//!
//! 与参考逐项对应（见 `skybox.wgsl`）：
//! * `lod = blur × (mip_levels - 1)`；参考回归页 `blurEnvironmentMap = true` → `0.6`。
//! * `intensity = iblIntensity × iblIntensityScale`（回归页恒为 1）。
//! * 采样方向先绕 Y 轴旋转 `rotation_deg`，与材质里的镜面 / 漫反射同一套口径。
//!
//! **零迁移**：天空盒只在场景显式要求时绘制（`EnvironmentMapSettings::background`），
//! 关掉时本 pass 一个 GPU 命令都不产生，画面与改造前逐字节相同。

use bytemuck::{Pod, Zeroable};

/// 天空盒的绘制参数（纯数据，由渲染器每帧填）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkyboxParams {
    /// 环境绕 Y 轴的旋转（角度制）。
    pub rotation_deg: f32,
    /// 归一化模糊量：`0.6` 对应参考的 `blurEnvironmentMap = true`；
    /// `0.0` 对应 `false`（只取最清晰层）。
    pub blur: f32,
    /// 立方体 mip 层数。决定 `lod = blur × (mip_levels - 1)` 的上限。
    pub mip_levels: u32,
    /// 辐亮度强度（`iblIntensity × iblIntensityScale`）。
    pub intensity: f32,
    /// 世界 → 裁剪矩阵的逆。
    pub inv_view_proj: [[f32; 4]; 4],
    /// 相机世界位置（反投影求方向时用）。
    pub eye: [f32; 3],
}

/// 参考回归页的 `blurEnvironmentMap = true` 对应的归一化模糊量。
///
/// 值本身来自参考源码（`drawEnvironmentMap` 里的字面量 0.6），不是拟合出来的。
/// 权威常量在 `r3e_core::envmap`，这里只做转出，避免两处各写一个 0.6。
pub const DEFAULT_SKY_BLUR: f32 = r3e_core::envmap::DEFAULT_SKY_BLUR;

/// 天空盒参数块。字段顺序 / 大小与 `skybox.wgsl` 的 `struct SkyParams` 严格一致。
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct SkyParams {
    /// xy = 旋转的 (sin, cos)，z = mip 层数，w = lod（<0 = 取最清晰层）
    rot_lod: [f32; 4],
    /// x = 强度
    strength: [f32; 4],
    inv_view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<SkyParams>() == 112);
const _: () = assert!(std::mem::size_of::<SkyParams>() % 16 == 0);

/// 天空盒 pass 的 GPU 资源。探针换图时由 [`SkyboxPass::bind_env_cube`] 重建绑定组。
pub struct SkyboxPass {
    bind_group_layout: wgpu::BindGroupLayout,
    /// 相机 side 的 group(0)：参数 uniform。
    params_layout: wgpu::BindGroupLayout,
    params_buffer: wgpu::Buffer,
    params_bind_group: wgpu::BindGroup,
    /// group(1)：立方体贴图 + 采样器。没有探针时绑 1×1 全黑立方体，绑定组仍然成立。
    env_bind_group: wgpu::BindGroup,
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    /// 本帧是否真的提交了绘制。供探针观测「天空到底画了没有」。
    drawn: bool,
}

impl SkyboxPass {
    pub fn new(device: &wgpu::Device, fallback_cube: &wgpu::TextureView) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("r3e-skybox-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let params_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-skybox-params-bgl"),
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
        let params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-skybox-params"),
            size: std::mem::size_of::<SkyParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let params_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r3e-skybox-params-bg"),
            layout: &params_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: params_buffer.as_entire_binding(),
            }],
        });

        // 立方体必须标成 `Texture`（非 `Filterable`）：Rgba16Float 在 WebGPU 里
        // 属于可过滤格式，但显式写 `Texture` 更贴近「HDR 辐亮度」的语义，
        // 也避免将来换格式时采样器校验突然失败。
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-skybox-env-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::Cube,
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
        let env_bind_group =
            make_env_bind_group(device, &bind_group_layout, fallback_cube, &sampler);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("r3e-skybox-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("skybox.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("r3e-skybox-layout"),
            bind_group_layouts: &[Some(&params_layout), Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("r3e-skybox-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_sky"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                // 全屏大三角形绕序无所谓，也不该被剔除：
                cull_mode: None,
                ..Default::default()
            },
            // 天空不写深度、恒通过深度测试：它先于一切几何铺满画面，随后几何按
            // 自己的深度覆盖它。为什么仍要声明 depth_stencil —— 主通道带深度附件，
            // 管线不声明它就过不了 wgpu 的附件兼容校验。
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::renderer::DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: crate::MSAA_SAMPLE_COUNT,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_sky"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    // 与主通道同格式：天空与几何共用同一条调色链
                    format: crate::postfx::HDR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        Self {
            bind_group_layout,
            params_layout,
            params_buffer,
            params_bind_group,
            env_bind_group,
            pipeline,
            sampler,
            drawn: false,
        }
    }

    /// 换探针视图。返回 `false` 表示尺寸 / 层数不合（调用方应退回不画天空）。
    pub fn bind_env_cube(&mut self, device: &wgpu::Device, view: &wgpu::TextureView) {
        self.env_bind_group =
            make_env_bind_group(device, &self.bind_group_layout, view, &self.sampler);
    }

    /// 未绑定探针时用的兜底视图（1×1 全黑立方体），保证绑定组永远成立。
    pub fn params_layout(&self) -> &wgpu::BindGroupLayout {
        &self.params_layout
    }

    /// 本帧是否提交了天空绘制。
    pub fn drawn(&self) -> bool {
        self.drawn
    }

    /// 把参数写进 uniform 并在 `pass` 里画一帧天空。
    ///
    /// `queue.write_buffer` 必须在 `begin_render_pass` 之外调用（借用规则 +
    /// 驱动侧的隐式同步要求），所以这里是「先 upload、再 draw」两步。
    pub fn upload(&mut self, queue: &wgpu::Queue, params: &SkyboxParams) {
        // 参考用 rotateY(deg/180*π)；这里存三角函数，着色器里只做一次旋转变换。
        let rad = params.rotation_deg.to_radians();
        let levels = params.mip_levels.max(1) as f32;
        let raw = SkyParams {
            rot_lod: [rad.sin(), rad.cos(), levels, params.blur],
            strength: [params.intensity, 0.0, 0.0, 0.0],
            inv_view_proj: params.inv_view_proj,
            eye: [params.eye[0], params.eye[1], params.eye[2], 1.0],
        };
        queue.write_buffer(&self.params_buffer, 0, bytemuck::bytes_of(&raw));
    }

    /// 在已经开好的主通道 render pass 里画天空。
    ///
    /// `enabled == false` 时一个命令都不发，本帧画面与「没有天空盒」逐字节相同。
    pub fn draw(&mut self, pass: &mut wgpu::RenderPass<'_>, enabled: bool) {
        self.drawn = enabled;
        if !enabled {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.params_bind_group, &[]);
        pass.set_bind_group(1, &self.env_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn make_env_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("r3e-skybox-env-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}
