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

#![allow(dead_code)]

use std::collections::HashMap;

use crate::mesh::{vertex_layout, InstanceRaw};
use crate::postfx::HDR_FORMAT;
use crate::shader_variants::{generate_variant, material_bindings, VariantKey};

use super::material::material_layout_entries;
use super::*;

/// 一个变体的 GPU 资源集合。
struct VariantEntry {
    /// 变体的 material group1 layout，供 bind group 构造复用。
    material_layout: wgpu::BindGroupLayout,
    /// 主通道 pipeline。
    pipeline: wgpu::RenderPipeline,
    /// 半透明通道 pipeline（depth_write_enabled=false）。
    transparent_pipeline: wgpu::RenderPipeline,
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

    /// 取变体的 material layout（不存在则创建整套变体资源）。
    pub(crate) fn material_layout(
        &mut self,
        device: &wgpu::Device,
        key: VariantKey,
    ) -> &wgpu::BindGroupLayout {
        &self.get_or_create(device, key).material_layout
    }

    /// 取变体 pipeline（主通道）。
    pub(crate) fn pipeline(
        &mut self,
        device: &wgpu::Device,
        key: VariantKey,
    ) -> &wgpu::RenderPipeline {
        &self.get_or_create(device, key).pipeline
    }

    /// 取变体半透明 pipeline。
    pub(crate) fn transparent_pipeline(
        &mut self,
        device: &wgpu::Device,
        key: VariantKey,
    ) -> &wgpu::RenderPipeline {
        &self.get_or_create(device, key).transparent_pipeline
    }

    fn get_or_create(&mut self, device: &wgpu::Device, key: VariantKey) -> &VariantEntry {
        if !self.entries.contains_key(&key) {
            let entry = self.create(device, key);
            self.entries.insert(key, entry);
        }
        self.entries.get(&key).unwrap()
    }

    fn create(&self, device: &wgpu::Device, key: VariantKey) -> VariantEntry {
        // 1. 变体源码 + shader module
        let source = generate_variant(key);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(&format!("r3e-variant-{:09b}", key.bits())),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });

        // 2. 变体 material layout：按 key 的 binding 列表过滤主 entry 表
        let bindings = material_bindings(key);
        let entries = material_layout_entries(&bindings);
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(&format!("r3e-variant-material-bgl-{:09b}", key.bits())),
            entries: &entries,
        });

        // 3. pipeline layout：group1 换成变体 layout
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(&format!("r3e-variant-pipeline-layout-{:09b}", key.bits())),
            bind_group_layouts: &[
                Some(&self.camera_layout),
                Some(&material_layout),
                Some(&self.joint_layout),
                Some(&self.shadow_layout),
            ],
            immediate_size: 0,
        });

        // 4. 主 pipeline
        let pipeline = self.make_pipeline(device, &module, &pipeline_layout, false);
        let transparent_pipeline = self.make_pipeline(device, &module, &pipeline_layout, true);

        VariantEntry {
            material_layout,
            pipeline,
            transparent_pipeline,
        }
    }

    fn make_pipeline(
        &self,
        device: &wgpu::Device,
        module: &wgpu::ShaderModule,
        layout: &wgpu::PipelineLayout,
        transparent: bool,
    ) -> wgpu::RenderPipeline {
        let buffers: Vec<Option<wgpu::VertexBufferLayout<'static>>> =
            self.vertex_layouts.iter().cloned().map(Some).collect();
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(if transparent {
                "r3e-variant-transparent"
            } else {
                "r3e-variant-opaque"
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
                cull_mode: if transparent {
                    None
                } else {
                    Some(wgpu::Face::Back)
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
