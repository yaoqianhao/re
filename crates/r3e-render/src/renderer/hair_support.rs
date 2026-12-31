//! H0/H1 毛发渲染辅助：显式毛发契约检测 + 独立管线 / 材质绑定创建。
//!
//! 单独成文件是为了避免继续膨胀既有接近门禁的渲染器大文件。

use std::sync::Arc;

use r3e_core::mesh::MeshProvider;
use r3e_core::MeshRef;

/// 单个材质分区的透明度类别（与 UE/Unity 的材质渲染模式同构）。
///
/// 渲染分段必须按**分区自己的材质**判定：同一网格里一个 `alphaMode=MASK` 且
/// `baseColorFactor.a = 0` 的退化分区，若按整网格取 alpha 最小值，会把整张网格
/// 拖进 BLEND 段 —— 双面不透明皮肤在无深度写的混合管线里前后表面互相覆盖，
/// 表现为块状暗斑。这里把分区类别独立出来，每个分区只进属于自己的段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PartClass {
    /// 完全不产生片元（MASK/BLEND 且 alpha 因子为 0）：颜色 / 阴影 / 深度都不画。
    Invisible,
    /// 不透明（含 MASK：片元按阈值丢弃，仍写深度）。
    Opaque,
    /// 普通混合（`alphaMode=BLEND` 或非 MASK 材质的 base alpha < 1）。
    Blend,
    /// 独立毛发管线（H0 显式契约）。
    Hair,
    /// `KHR_materials_transmission` 透射段。
    Transmission,
}

/// 由解析后的材质标量判定分区类别。
///
/// 判据与着色器同源：
/// * `alpha_cutoff > 0` 是 MASK，片元在着色器里 discard，**不混合**；
/// * `alpha_blend` 或（非 MASK 时）`base_color.a < 1` 走混合；
/// * 只有真的不产生片元的「因子 alpha = 0」才归 Invisible。
pub(crate) fn classify_material(
    base_alpha: f32,
    alpha_cutoff: f32,
    alpha_blend: bool,
    transmission: bool,
    hair: bool,
) -> PartClass {
    if transmission {
        return PartClass::Transmission;
    }
    if hair {
        return PartClass::Hair;
    }
    if (alpha_blend || alpha_cutoff > 0.0) && base_alpha <= 0.0 {
        return PartClass::Invisible;
    }
    if alpha_blend || (alpha_cutoff <= 0.0 && crate::transparency::is_transparent(base_alpha)) {
        return PartClass::Blend;
    }
    PartClass::Opaque
}

/// 从解析后的材质数据（含场景材质覆盖）得到分区类别。
pub(crate) fn part_class_of(
    data: &r3e_core::mesh::MaterialData,
    scene_material: Option<crate::pbr::SceneMaterialKey>,
) -> PartClass {
    let transmission = match scene_material {
        Some(m) => m.has_transmission(),
        None => data.pbr_extras.transmission > 0.0,
    };
    classify_material(
        data.base_color[3],
        data.alpha_cutoff,
        data.alpha_blend,
        transmission,
        data.hair.is_some(),
    )
}

/// 网格的可见分区会落在哪些绘制段（位图）。
#[derive(Debug, Clone, Copy)]
pub(crate) struct MeshSegments {
    mask: u8,
}

impl MeshSegments {
    fn add(&mut self, segment: super::instancing::Segment) {
        self.mask |= 1 << segment as u8;
    }

    /// 按固定顺序（不透明 → 毛发 → 混合 → 透射）返回段列表。
    pub(crate) fn iter(self) -> impl Iterator<Item = super::instancing::Segment> {
        use super::instancing::Segment;
        [
            Segment::Opaque,
            Segment::Hair,
            Segment::Blend,
            Segment::Transmission,
        ]
        .into_iter()
        .filter(move |segment| self.mask & (1 << *segment as u8) != 0)
    }
}

/// 按材质分区给出该网格实例要进入的全部绘制段。
///
/// 与旧的整网格三分口径的差别：分区各归各段（一张网格可同时出现在不透明 +
/// 混合 + 毛发 + 透射段）；不可见分区直接排除，一个桶都不入。
/// 节点色 alpha（`factor_alpha`）只把该实例的不透明分区提升为混合，与旧行为一致。
pub(crate) fn classify_segments(
    provider: &Arc<dyn MeshProvider>,
    mesh: MeshRef,
    scene_material: Option<crate::pbr::SceneMaterialKey>,
    material_transmission: bool,
    factor_alpha: bool,
) -> MeshSegments {
    use super::instancing::Segment;
    let parts = provider.mesh_parts(mesh);
    let mut out = MeshSegments { mask: 0 };
    if parts.is_empty() {
        // 内置图元 / 无材质分区：整网格按默认材质（不透明；节点色透明时走混合）。
        out.add(if factor_alpha {
            Segment::Blend
        } else {
            Segment::Opaque
        });
        return out;
    }
    for part in parts {
        let class = if let Some(scene) = scene_material {
            // 场景材质覆盖统一走透射口径（旧三分：else if material_transmission 归透射段）。
            let scene_transmission = scene.has_transmission() || material_transmission;
            classify_material(1.0, 0.0, false, scene_transmission, false)
        } else {
            match part.material.and_then(|(a, i)| provider.material(a, i)) {
                Some(m) => classify_material(
                    m.base_color[3],
                    m.alpha_cutoff,
                    m.alpha_blend,
                    m.pbr_extras.transmission > 0.0,
                    m.hair.is_some(),
                ),
                None => PartClass::Opaque,
            }
        };
        let segment = match class {
            PartClass::Invisible => continue,
            PartClass::Hair => Segment::Hair,
            PartClass::Transmission => Segment::Transmission,
            PartClass::Blend => Segment::Blend,
            PartClass::Opaque if factor_alpha => Segment::Blend,
            PartClass::Opaque => Segment::Opaque,
        };
        out.add(segment);
    }
    out
}

/// 网格是否含静态混合分区（决定「节点色透明时整网格走混合」的绘制策略）。
pub(crate) fn mesh_has_blend_part(provider: &Arc<dyn MeshProvider>, mesh: MeshRef) -> bool {
    provider.mesh_parts(mesh).into_iter().any(|part| {
        part.material
            .and_then(|(a, i)| provider.material(a, i))
            .is_some_and(|m| {
                classify_material(
                    m.base_color[3],
                    m.alpha_cutoff,
                    m.alpha_blend,
                    m.pbr_extras.transmission > 0.0,
                    m.hair.is_some(),
                ) == PartClass::Blend
            })
    })
}

/// H1：毛发材质独立 bind group 布局（uniform + baseColor / normal / specular + 采样器）。
pub(crate) fn material_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let tex = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("r3e-hair-material-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            tex(1),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            tex(3),
            tex(4),
            tex(5),
            tex(6),
            tex(7),
        ],
    })
}

/// 为一个材质创建毛发专用 bind group。
#[allow(clippy::too_many_arguments)]
pub(crate) struct HairMaps<'a> {
    pub(crate) base_color: &'a wgpu::TextureView,
    pub(crate) normal: &'a wgpu::TextureView,
    pub(crate) specular: &'a wgpu::TextureView,
    /// 深度 / 发根 / 发束 ID（缺省时由调用方传白图，着色器里是恒等因子）。
    pub(crate) depth: &'a wgpu::TextureView,
    pub(crate) root: &'a wgpu::TextureView,
    pub(crate) id: &'a wgpu::TextureView,
}

/// 为一个材质创建毛发专用 bind group。
pub(crate) fn material_bind_group(
    device: &wgpu::Device,
    uniform: &wgpu::Buffer,
    maps: HairMaps<'_>,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    let layout = material_layout(device);
    // 逐条列出（闭包返回带借用期的 BindGroupEntry 会触发生命周期推断失败）。
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("r3e-hair-material-bg"),
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(maps.base_color),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(maps.normal),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(maps.specular),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(maps.depth),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(maps.root),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(maps.id),
            },
        ],
    })
}

fn pipeline_layout(
    device: &wgpu::Device,
    label: &str,
    camera_layout: &wgpu::BindGroupLayout,
    hair_material_layout: &wgpu::BindGroupLayout,
    joint_layout: &wgpu::BindGroupLayout,
    tail_layout: &wgpu::BindGroupLayout,
) -> wgpu::PipelineLayout {
    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[
            Some(camera_layout),
            Some(hair_material_layout),
            Some(joint_layout),
            Some(tail_layout),
        ],
        immediate_size: 0,
    })
}

/// 创建 H1 独立前向毛发管线（专用 `hair.wgsl`，A2C + 深度写）。
pub(crate) fn create_pipeline(
    device: &wgpu::Device,
    camera_layout: &wgpu::BindGroupLayout,
    hair_material_layout: &wgpu::BindGroupLayout,
    joint_layout: &wgpu::BindGroupLayout,
    shadow_layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let layout = pipeline_layout(
        device,
        "r3e-hair-pipeline-layout",
        camera_layout,
        hair_material_layout,
        joint_layout,
        shadow_layout,
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("r3e-hair-shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("../hair.wgsl").into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("r3e-hair-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[
                Some(crate::mesh::vertex_layout()),
                Some(crate::mesh::InstanceRaw::layout()),
            ],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: crate::renderer::DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: crate::MSAA_SAMPLE_COUNT,
            alpha_to_coverage_enabled: true,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: crate::postfx::HDR_FORMAT,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// 毛发管线三件套（主前向 / 阴影 / 深度预通道），供 `init_new` 一次创建。
pub(crate) struct HairPipelines {
    pub(crate) main: wgpu::RenderPipeline,
    pub(crate) shadow: wgpu::RenderPipeline,
    pub(crate) depth_prepass: wgpu::RenderPipeline,
}

/// 一次性创建毛发三条管线：复用同一份材质布局。
pub(crate) fn create_pipelines(
    device: &wgpu::Device,
    camera_layout: &wgpu::BindGroupLayout,
    joint_layout: &wgpu::BindGroupLayout,
    shadow_layout: &wgpu::BindGroupLayout,
    shadow_pass_layout: &wgpu::BindGroupLayout,
) -> HairPipelines {
    let hair_layout = material_layout(device);
    HairPipelines {
        main: create_pipeline(
            device,
            camera_layout,
            &hair_layout,
            joint_layout,
            shadow_layout,
        ),
        shadow: create_shadow_pipeline(
            device,
            camera_layout,
            &hair_layout,
            joint_layout,
            shadow_pass_layout,
        ),
        depth_prepass: create_depth_prepass_pipeline(
            device,
            camera_layout,
            &hair_layout,
            joint_layout,
            shadow_layout,
        ),
    }
}

/// 毛发阴影管线：`vs_shadow` 走光源正交矩阵，片元按 baseColor alpha 做裁剪。
pub(crate) fn create_shadow_pipeline(
    device: &wgpu::Device,
    camera_layout: &wgpu::BindGroupLayout,
    hair_material_layout: &wgpu::BindGroupLayout,
    joint_layout: &wgpu::BindGroupLayout,
    shadow_pass_layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let layout = pipeline_layout(
        device,
        "r3e-hair-shadow-pipeline-layout",
        camera_layout,
        hair_material_layout,
        joint_layout,
        shadow_pass_layout,
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("r3e-hair-shadow-shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("../hair_shadow.wgsl").into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("r3e-hair-shadow-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_shadow"),
            compilation_options: Default::default(),
            buffers: &[
                Some(crate::mesh::vertex_layout()),
                Some(crate::mesh::InstanceRaw::layout()),
            ],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: crate::renderer::DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: wgpu::DepthBiasState {
                constant: 1,
                slope_scale: 1.0,
                clamp: 0.0,
            },
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_cutout"),
            compilation_options: Default::default(),
            targets: &[],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// 毛发深度预通道管线：主相机投影 + alpha 裁剪，供 SSAO / 体积雾 / god rays 使用。
pub(crate) fn create_depth_prepass_pipeline(
    device: &wgpu::Device,
    camera_layout: &wgpu::BindGroupLayout,
    hair_material_layout: &wgpu::BindGroupLayout,
    joint_layout: &wgpu::BindGroupLayout,
    shadow_layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let layout = pipeline_layout(
        device,
        "r3e-hair-depth-prepass-pipeline-layout",
        camera_layout,
        hair_material_layout,
        joint_layout,
        shadow_layout,
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("r3e-hair-depth-prepass-shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("../hair.wgsl").into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("r3e-hair-depth-prepass-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[
                Some(crate::mesh::vertex_layout()),
                Some(crate::mesh::InstanceRaw::layout()),
            ],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: crate::renderer::DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_cutout"),
            compilation_options: Default::default(),
            targets: &[],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod part_class_tests {
    use super::*;

    #[test]
    fn mask_zero_alpha_is_invisible_not_blended() {
        // Tifa Eyes 这类 MASK + baseColorFactor.a=0 的分区不得把网格拖进 BLEND。
        assert_eq!(
            classify_material(0.0, 0.5, false, false, false),
            PartClass::Invisible
        );
        assert_eq!(
            classify_material(0.5, 0.5, false, false, false),
            PartClass::Opaque,
            "MASK 有片元时仍走不透明（深度写 + 阈值裁剪）"
        );
        assert_eq!(
            classify_material(0.0, 0.0, true, false, false),
            PartClass::Invisible
        );
        assert_eq!(
            classify_material(1.0, 0.0, true, false, false),
            PartClass::Blend
        );
        assert_eq!(
            classify_material(0.0, 0.0, false, false, false),
            PartClass::Blend,
            "非 MASK 的 base alpha < 1 沿用旧口径进混合"
        );
        assert_eq!(
            classify_material(1.0, 0.0, false, true, true),
            PartClass::Transmission,
            "透射优先于毛发"
        );
    }
}
