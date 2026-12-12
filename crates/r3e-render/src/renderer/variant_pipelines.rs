//! 扩展贴图 shader 变体的 pipeline/layout 缓存。
//!
//! 每个 [`VariantKey`] 对应一套独立的：
//! - WGSL 变体源码（由 `shader_variants::generate_variant` 生成）
//! - ShaderModule
//! - material group1 BindGroupLayout（只含该变体用到的 binding）
//! - PipelineLayout（group0/2/3 复用主 layout，group1 换成变体 layout）
//! - RenderPipeline（主通道 + 半透明通道）
//!
//! 懒创建：只有场景实际用到的变体才会建，避免 512 种全建。
//! mask=NONE 的变体**不走这里**——draw 时用原主 pipeline，保证零迁移。
//!
//! 注：`#![allow(dead_code)]` 是分步实施中间态——结构已接入 Renderer 字段，
//! 但要等 MaterialCache mask + draw 切换完成后才有生产调用点，届时移除。

use std::collections::HashMap;

use crate::mesh::{vertex_layout, InstanceRaw};
use crate::postfx::HDR_FORMAT;
use crate::shader_variants::{generate_variant, VariantKey};

use super::*;

/// 变体 pipeline 的面剔除/深度写法组合。
///
/// 半透明通道关掉背面剔除且**不写深度**；双面不透明通道同样关剔除，但写深度 ——
/// 两者不能合并，所以这里是三态而不是一个 bool。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cull {
    /// 单面不透明（默认）。
    Back,
    /// 半透明：不剔除、不写深度。
    None,
    /// 双面不透明：不剔除、写深度。
    NoneAndWriteDepth,
}

/// 一个变体的 GPU 资源集合。
struct VariantEntry {
    /// 主通道 pipeline。
    pipeline: wgpu::RenderPipeline,
    /// 半透明通道 pipeline（depth_write_enabled=false）。
    transparent_pipeline: wgpu::RenderPipeline,
    /// 双面不透明 pipeline（cull=None，其余同主通道）。
    ///
    /// B1 补：`doubleSided` 与「要不要变体」是两件独立的事。原实现把
    /// `want.is_some()` 当作「不用双面管线」的条件，于是**双面 + 扩展贴图**
    /// 的材质退回背面剔除 —— `DiffuseTransmissionTest` 的 20 块薄板全是
    /// `doubleSided: true` 且背面朝向相机，因子 > 0 的那几列直接消失。
    double_sided_pipeline: wgpu::RenderPipeline,
}

/// 变体 pipeline 缓存。
pub(crate) struct VariantPipelines {
    entries: HashMap<VariantKey, VariantEntry>,
    /// 创建变体所需的共享资源（都是主 layout/pipeline 的同源 clone）。
    camera_layout: wgpu::BindGroupLayout,
    joint_layout: wgpu::BindGroupLayout,
    shadow_layout: wgpu::BindGroupLayout,
    vertex_layouts: Vec<wgpu::VertexBufferLayout<'static>>,
}

impl VariantPipelines {
    pub(crate) fn new(
        camera_layout: &wgpu::BindGroupLayout,
        joint_layout: &wgpu::BindGroupLayout,
        shadow_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        Self {
            entries: HashMap::new(),
            camera_layout: camera_layout.clone(),
            joint_layout: joint_layout.clone(),
            shadow_layout: shadow_layout.clone(),
            vertex_layouts: vec![vertex_layout(), InstanceRaw::layout()],
        }
    }

    /// 只读查已预热的变体 pipeline（draw 阶段用，签名 &self）。
    pub(crate) fn get_pipeline(&self, key: VariantKey) -> Option<&wgpu::RenderPipeline> {
        self.entries.get(&key).map(|e| &e.pipeline)
    }

    /// 只读查已预热的半透明变体 pipeline。
    pub(crate) fn get_transparent_pipeline(
        &self,
        key: VariantKey,
    ) -> Option<&wgpu::RenderPipeline> {
        self.entries.get(&key).map(|e| &e.transparent_pipeline)
    }

    /// 取变体 pipeline（主通道）。
    pub(crate) fn pipeline(
        &mut self,
        device: &wgpu::Device,
        key: VariantKey,
        material_layout: &wgpu::BindGroupLayout,
    ) -> &wgpu::RenderPipeline {
        &self.get_or_create(device, key, material_layout).pipeline
    }

    /// 只读查已预热的双面变体 pipeline。
    pub(crate) fn get_double_sided_pipeline(
        &self,
        key: VariantKey,
    ) -> Option<&wgpu::RenderPipeline> {
        self.entries.get(&key).map(|e| &e.double_sided_pipeline)
    }

    /// 取变体半透明 pipeline。
    pub(crate) fn transparent_pipeline(
        &mut self,
        device: &wgpu::Device,
        key: VariantKey,
        material_layout: &wgpu::BindGroupLayout,
    ) -> &wgpu::RenderPipeline {
        &self
            .get_or_create(device, key, material_layout)
            .transparent_pipeline
    }

    fn get_or_create(
        &mut self,
        device: &wgpu::Device,
        key: VariantKey,
        material_layout: &wgpu::BindGroupLayout,
    ) -> &VariantEntry {
        if !self.entries.contains_key(&key) {
            let entry = self.create(device, key, material_layout);
            self.entries.insert(key, entry);
        }
        self.entries.get(&key).unwrap()
    }

    fn create(
        &self,
        device: &wgpu::Device,
        key: VariantKey,
        material_layout: &wgpu::BindGroupLayout,
    ) -> VariantEntry {
        // 1. 变体源码 + shader module
        let source = generate_variant(key);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(&format!("r3e-variant-{:09b}", key.bits())),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });

        // 2. material layout 由 MaterialCache 持有并传入，共享同一实例。
        // 3. pipeline layout：group1 换成变体 layout
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(&format!("r3e-variant-pipeline-layout-{:09b}", key.bits())),
            bind_group_layouts: &[
                Some(&self.camera_layout),
                Some(material_layout),
                Some(&self.joint_layout),
                Some(&self.shadow_layout),
            ],
            immediate_size: 0,
        });

        // 4. 主 pipeline / 半透明 / 双面不透明
        let pipeline = self.make_pipeline(device, &module, &pipeline_layout, Cull::Back);
        let transparent_pipeline =
            self.make_pipeline(device, &module, &pipeline_layout, Cull::None);
        let double_sided_pipeline =
            self.make_pipeline_double_sided(device, &module, &pipeline_layout);

        VariantEntry {
            pipeline,
            transparent_pipeline,
            double_sided_pipeline,
        }
    }

    /// 双面不透明 pipeline：背面剔除关掉，其余与主通道一致（写深度）。
    fn make_pipeline_double_sided(
        &self,
        device: &wgpu::Device,
        module: &wgpu::ShaderModule,
        layout: &wgpu::PipelineLayout,
    ) -> wgpu::RenderPipeline {
        self.make_pipeline(device, module, layout, Cull::NoneAndWriteDepth)
    }

    fn make_pipeline(
        &self,
        device: &wgpu::Device,
        module: &wgpu::ShaderModule,
        layout: &wgpu::PipelineLayout,
        cull: Cull,
    ) -> wgpu::RenderPipeline {
        let buffers: Vec<Option<wgpu::VertexBufferLayout<'static>>> =
            self.vertex_layouts.iter().cloned().map(Some).collect();
        let transparent = matches!(cull, Cull::None);
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(match cull {
                Cull::Back => "r3e-variant-opaque",
                Cull::None => "r3e-variant-transparent",
                Cull::NoneAndWriteDepth => "r3e-variant-double-sided",
            }),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &buffers,
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: match cull {
                    Cull::Back => Some(wgpu::Face::Back),
                    Cull::None | Cull::NoneAndWriteDepth => None,
                },
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(!transparent),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: MSAA_SAMPLE_COUNT,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }
}
