//! B8-b：`KHR_gaussian_splatting` 的渲染 pass（实例化 quad + 片元高斯）。
//!
//! 三段：
//! 1. [`collect_splats`]：把场景里所有 splat 投影到屏幕（**纯 CPU、纯函数**，
//!    判据不需要 GPU），并按到相机原点的距离排成远→近；
//! 2. [`SplatPass::prepare`]：把结果写成实例缓冲；
//! 3. [`SplatPass::encode`]：单独一个 render pass（无深度附件、预乘前向合成）。
//!
//! **为什么不做「与三角形几何交织」**：splat 的合成是顺序相关的（back-to-front），
//! 三角形几何是乱序的（深度测试兜底）。两套假设要在同一个 pass 里共存，就得把
//! 整个通道改成按深度分箱，工程量大一个量级 —— 本批的边界是
//! 「场景里只有 splat 时正确」，见方案文档 §8。
//!
//! 没有 splat 的场景：`prepare_splats` 早退、pass 不建、`encode` 零命令
//! → 零迁移由构造保证。

use bytemuck::{Pod, Zeroable};
use r3e_core::splat::{
    covariance, project_covariance, sort_far_to_near, SplatScreen, SplatSortMode,
};
use r3e_core::{Camera, Mat3, MeshProvider, MeshRef, Scene, Vec3};

/// 一条 splat 的 GPU 实例（40 字节、无隐藏填充）。
///
/// `inv_cov` 是 2×2 对称阵的三个独立分量 `(a, b, c)`，对应
/// `Σ⁻¹ = [[a, b], [b, c]]`，单位 1/px²。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct SplatInstance {
    /// 椭圆中心（像素坐标：左上原点、y 向下）。
    pub center: [f32; 2],
    /// 3σ 正方形的半边（像素）。
    pub half_extent: f32,
    /// 峰值 alpha（椭圆中心处）。
    pub alpha: f32,
    pub inv_cov: [f32; 3],
    /// 线性域基色。
    pub color: [f32; 3],
}

impl SplatInstance {
    /// 从投影结果构造。语义见 [`SplatScreen`]。
    pub fn new(screen: &SplatScreen) -> Self {
        Self {
            center: screen.center,
            half_extent: screen.half_extent,
            alpha: screen.alpha,
            inv_cov: screen.inv_cov,
            color: screen.color,
        }
    }
}

/// 本帧收集结果（CPU 侧）。
#[derive(Debug, Clone, Default)]
pub struct SplatBatch {
    /// 已按远→近排好的屏幕空间结果。
    pub screens: Vec<SplatScreen>,
    /// 参与收集的 splat 团数（统计用：区分「没有 splat」与「有但全在相机后方」）。
    pub clouds: u32,
    /// 本帧走的排序路径。
    pub sort: SplatSortMode,
}

/// 一帧的 splat pass 读数。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SplatStats {
    /// 本帧提交的 splat pass 数（0 = 场景没有 splat，整段跳过）。
    pub passes: u32,
    /// 本帧画出来的 splat 条数（已扣掉落在相机后方的）。
    pub splats: u32,
    /// 参与收集的 splat 团数。
    pub clouds: u32,
    /// 排序路径：`None` / `Full` / `Buckets`。
    pub sort: SplatSortMode,
}

/// 把场景里的 splat 投影成屏幕空间实例，按远→近排序。
///
/// 取数与网格走同一条通道（`MeshProvider::mesh_splats`），因此资产层只要
/// 如实返回切割好的切片，这里就能画对。
///
/// **每个 `MeshRef` 每帧只取一次**：splat 在导入时已经把各自节点的世界变换烘进
/// 位置（与顶点同口径），同一个 mesh 被多个节点引用时资产里就有多团，逐个画即可；
/// 再按节点数乘一遍会画成 N² 份。代价是「同一 splat 资产在场景里放两份只画一份」，
/// 见方案文档 §8 的未做清单。
pub fn collect_splats(
    scene: &Scene,
    provider: &dyn MeshProvider,
    camera: &Camera,
    size: (u32, u32),
) -> SplatBatch {
    let view = camera.view();
    let proj = camera.projection();

    // (世界位置, 世界协方差, 峰值 alpha, 线性基色)
    let mut samples: Vec<(Vec3, Mat3, f32, [f32; 3])> = Vec::new();
    let mut clouds = 0u32;
    let mut seen: Vec<MeshRef> = Vec::new();

    for node in scene.iter() {
        if !node.visible {
            continue;
        }
        let splats = provider.mesh_splats(node.mesh);
        if splats.is_empty() {
            continue;
        }
        if seen.contains(&node.mesh) {
            continue;
        }
        seen.push(node.mesh);
        // 节点变换按协方差传播：Σ = L·R·diag(s²)·Rᵀ·Lᵀ（L = 线性部分），
        // 非等比缩放会让椭球主轴倾斜，逐轴乘缩放是错的。
        let linear = Mat3::from_mat4(node.world);
        for cloud in splats {
            clouds += 1;
            let count = cloud.count.min(
                cloud
                    .positions
                    .len()
                    .min(cloud.rotations.len())
                    .min(cloud.scales.len())
                    .min(cloud.opacities.len()),
            );
            for index in 0..count {
                let position = node
                    .world
                    .transform_point3(Vec3::from(cloud.positions[index]));
                let rotation = r3e_core::Quat::from_array(cloud.rotations[index]);
                let scale = Vec3::from(cloud.scales[index]);
                let cov = linear * covariance(rotation, scale) * linear.transpose();
                samples.push((
                    position,
                    cov,
                    cloud.opacities[index],
                    cloud.base_color(index),
                ));
            }
        }
    }

    if samples.is_empty() {
        return SplatBatch {
            screens: Vec::new(),
            clouds,
            sort: SplatSortMode::None,
        };
    }

    let positions: Vec<[f32; 3]> = samples.iter().map(|s| s.0.to_array()).collect();
    let (order, sort) = sort_far_to_near(&positions, camera.position);
    let mut screens = Vec::with_capacity(samples.len());
    for slot in order {
        let (position, cov, opacity, color) = samples[slot as usize];
        if let Some(screen) = project_covariance(&view, &proj, size, position, cov, opacity, color)
        {
            screens.push(screen);
        }
    }
    SplatBatch {
        screens,
        clouds,
        sort,
    }
}

/// 视口 uniform（16 字节，`vec4` 对齐）。
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SplatViewUniform {
    size: [f32; 4],
}

const ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
    0 => Float32x2,
    1 => Float32,
    2 => Float32,
    3 => Float32x3,
    4 => Float32x3
];

/// splat 的 GPU 侧：一条管线 + 一份 uniform + 实例缓冲。
pub struct SplatPass {
    pipeline: wgpu::RenderPipeline,
    view_buffer: wgpu::Buffer,
    view_group: wgpu::BindGroup,
    instances: wgpu::Buffer,
    capacity: usize,
    count: u32,
}

impl SplatPass {
    pub fn new(device: &wgpu::Device) -> Self {
        let view_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("splat-view-uniform"),
            size: std::mem::size_of::<SplatViewUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("splat-view-layout"),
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
        let view_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("splat-view-group"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: view_buffer.as_entire_binding(),
            }],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("splat"),
            source: wgpu::ShaderSource::Wgsl(include_str!("splat.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("splat-pipeline-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        // 预乘前向合成：src = (c·α, α)，dst = 1 − α。规范的合成式
        // `C = Σ c_i·α_i·Π_{j<i}(1−α_j)` 正是这条混合态按绘制顺序累加的结果。
        let premultiplied = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("splat-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<SplatInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &ATTRIBUTES,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            // 无深度附件：splat 之间靠排序，不靠 z。这条也决定了本 pass 必须
            // 单独开（主通道的深度附件是 MSAA 的，splat 不需要）。
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::postfx::HDR_FORMAT,
                    blend: Some(premultiplied),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let instances = Self::instance_buffer(device, 1);
        Self {
            pipeline,
            view_buffer,
            view_group,
            instances,
            capacity: 1,
            count: 0,
        }
    }

    fn instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("splat-instances"),
            size: (capacity * std::mem::size_of::<SplatInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// 上传本帧的实例与视口尺寸。空表时把计数清零（`encode` 随即零命令）。
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: (u32, u32),
        screens: &[SplatScreen],
    ) {
        self.count = u32::try_from(screens.len()).unwrap_or(0);
        if self.count == 0 {
            return;
        }
        if screens.len() > self.capacity {
            self.capacity = screens.len().next_power_of_two();
            self.instances = Self::instance_buffer(device, self.capacity);
        }
        let uniform = SplatViewUniform {
            size: [size.0.max(1) as f32, size.1.max(1) as f32, 0.0, 0.0],
        };
        queue.write_buffer(&self.view_buffer, 0, bytemuck::bytes_of(&uniform));
        let instances: Vec<SplatInstance> = screens.iter().map(SplatInstance::new).collect();
        queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&instances));
    }

    /// 单独一个 pass：读入已有 HDR（`Load`，不覆盖已画的三角形），只画 splat。
    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
        if self.count == 0 {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("r3e-splat-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.view_group, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        pass.draw(0..6, 0..self.count);
    }

    /// 本帧将画的 splat 条数（0 = 本帧 `encode` 不产生任何命令）。
    pub fn count(&self) -> u32 {
        self.count
    }
}

impl crate::renderer::Renderer {
    /// 收集本帧的 splat 并上传。没有 splat 时**不创建 pass**，零开销。
    pub(crate) fn prepare_splats(&mut self, scene: &Scene) {
        let mut camera = scene.camera;
        camera.aspect = self.size.0 as f32 / self.size.1.max(1) as f32;
        let batch = collect_splats(
            scene,
            self.mesh_cache.provider().as_ref(),
            &camera,
            self.size,
        );
        let splats = batch.screens.len() as u32;
        self.splat_stats = SplatStats {
            // pass 数只在真的上传了实例时才为 1，`encode` 端同口径
            passes: u32::from(splats > 0),
            splats,
            clouds: batch.clouds,
            sort: batch.sort,
        };
        if batch.screens.is_empty() {
            if let Some(pass) = &mut self.splat_pass {
                pass.prepare(&self.device, &self.queue, self.size, &[]);
            }
            return;
        }
        if self.splat_pass.is_none() {
            self.splat_pass = Some(SplatPass::new(&self.device));
        }
        if let Some(pass) = &mut self.splat_pass {
            pass.prepare(&self.device, &self.queue, self.size, &batch.screens);
        }
    }

    /// 把本帧的 splat 画进 HDR。没有 splat 时零命令。
    pub(crate) fn encode_splats(&self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(pass) = &self.splat_pass {
            pass.encode(encoder, self.postfx.hdr_view());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splat_shader_validates() {
        let module = naga::front::wgsl::parse_str(include_str!("splat.wgsl")).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }

    #[test]
    fn instance_layout_is_forty_bytes_without_padding() {
        assert_eq!(std::mem::size_of::<SplatInstance>(), 40);
        assert_eq!(std::mem::align_of::<SplatInstance>(), 4);
        let instance = SplatInstance {
            center: [1.0, 2.0],
            half_extent: 3.0,
            alpha: 4.0,
            inv_cov: [5.0, 6.0, 7.0],
            color: [8.0, 9.0, 10.0],
        };
        let base = &instance as *const SplatInstance as usize;
        assert_eq!(&instance.inv_cov as *const _ as usize - base, 16);
        assert_eq!(&instance.color as *const _ as usize - base, 28);
    }
}
