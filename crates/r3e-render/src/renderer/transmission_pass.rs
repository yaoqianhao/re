//! 完全版透射辅助 pass：scene_snapshot 的 mip 链生成。
//!
//! copy 完 mip 0 后，逐层用 compute 2x2 downsample 生成 mip 1..N-1。
//! 粗糙透射（`trans_lod = roughness × (levels-1)`）据此得到模糊背景折射。

use super::*;

/// mip 层数：mip 0 全分辨率 + 3 层降采样（roughness 1 → mip 3）。
pub(crate) const SNAPSHOT_MIP_LEVELS: u32 = 4;

pub(crate) struct SnapshotMipPass {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    src_views: Vec<wgpu::TextureView>,
    dst_views: Vec<wgpu::TextureView>,
    size: (u32, u32),
}

impl SnapshotMipPass {
    pub(crate) fn new(
        device: &wgpu::Device,
        snapshot: &wgpu::Texture,
        size: (u32, u32),
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-snapshot-mip-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: crate::postfx::HDR_FORMAT,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("r3e-snapshot-mip-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../snapshot_mip.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("r3e-snapshot-mip-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("r3e-snapshot-mip-pipeline"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("downsample"),
            compilation_options: Default::default(),
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("r3e-snapshot-mip-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-snapshot-mip-params"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let level_view = |level: u32| snapshot.create_view(&wgpu::TextureViewDescriptor {
            label: Some("r3e-snapshot-mip-level"),
            base_mip_level: level,
            mip_level_count: Some(1),
            ..Default::default()
        });
        let src_views = (0..SNAPSHOT_MIP_LEVELS - 1).map(level_view).collect();
        let dst_views = (1..SNAPSHOT_MIP_LEVELS).map(level_view).collect();

        Self { pipeline, layout, sampler, params, src_views, dst_views, size }
    }

    pub(crate) fn encode(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        for (i, (src, dst)) in self.src_views.iter().zip(self.dst_views.iter()).enumerate() {
            let sw = (self.size.0 >> i).max(1);
            let sh = (self.size.1 >> i).max(1);
            let dw = (sw >> 1).max(1);
            let dh = (sh >> 1).max(1);
            // sigma 随 mip 层增长：0.5 + level × 0.5。
            let sigma = 0.5 + i as f32 * 0.5;
            let bits = [sw as f32, sh as f32, dw as f32, dh as f32,
                        sigma, 0.0, 0.0, 0.0];
            queue.write_buffer(&self.params, 0, bytemuck::cast_slice(&bits));

            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("r3e-snapshot-mip-bg"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(src),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(dst),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: self.params.as_entire_binding(),
                    },
                ],
            });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("r3e-snapshot-mip-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(dw.div_ceil(8), dh.div_ceil(8), 1);
        }
    }
}
