//! G4-P2：运行时 cubemap 捕获。
//!
//! 六面 render pass 渲染到一个 `Rgba16Float` cube render target，读回像素后在
//! CPU 侧复用 `envprobe` 已有的余弦幂卷积生成 mip 链（避免再写一套 GPU compute）。
//! capture 是低频操作（每 N 帧一次），读回同步的代价可接受。
//!
//! 反馈循环防护：捕获时把 `env_probe.x = 0` 且 `probe_meta.x = 0`，
//! 让所有材质在捕获 pass 里都走解析天空，**不采样正在被写入的 cube array**。

use super::*;
use crate::envprobe::EnvProbeSource;
use crate::mesh::InstanceRaw;
use r3e_core::Scene;
use crate::envprobe::{self, EnvProbeFaceUpload};
use r3e_core::{Camera, EnvironmentMapSettings, PrefilteredEnv};

/// 六面捕获的朝向：+X -X +Y -Y +Z -Z，与 WebGPU cube face 顺序一致。
const FACE_DIRS: [[f32; 3]; 6] = [
    [1.0, 0.0, 0.0],
    [-1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, -1.0, 0.0],
    [0.0, 0.0, 1.0],
    [0.0, 0.0, -1.0],
];
/// 每面的 up 向量：±Y 面用 ±Z 避免 look-at 退化。
const FACE_UPS: [[f32; 3]; 6] = [
    [0.0, 1.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.0, -1.0],
    [0.0, 0.0, 1.0],
    [0.0, 1.0, 0.0],
    [0.0, 1.0, 0.0],
];

/// wgpu `copy_texture_to_buffer` 要求每行字节数 256 对齐。
fn aligned_bytes_per_row(width: u32) -> u32 {
    let raw = width * 8; // Rgba16Float
    (raw + 255) / 256 * 256
}

/// 一套固定 face_size 的捕获资源。尺寸变化时整体重建。
pub(crate) struct ProbeCapturePass {
    face_size: u32,
    pipeline: wgpu::RenderPipeline,
    camera_layout: wgpu::BindGroupLayout,
    camera_buffers: Vec<wgpu::Buffer>,
    camera_bind_groups: Vec<wgpu::BindGroup>,
    color_textures: Vec<wgpu::Texture>,
    color_views: Vec<wgpu::TextureView>,
    depth_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
    readback: wgpu::Buffer,
    /// 上一次 encode 后是否已提交、等待读回。
    pending: bool,
}

impl ProbeCapturePass {
    pub(crate) fn new(
        device: &wgpu::Device,
        pipeline_layout: &wgpu::PipelineLayout,
        camera_layout: &wgpu::BindGroupLayout,
        shader: &wgpu::ShaderModule,
        vertex_layout_fn: fn() -> wgpu::VertexBufferLayout<'static>,
        face_size: u32,
    ) -> Self {
        let face_size = face_size.clamp(4, r3e_core::MAX_CUBE_FACE_SIZE as u32).next_power_of_two();
        // 非 MSAA 版本：cube face 是单采样渲染目标。
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("r3e-probe-capture-pipeline"),
            layout: Some(pipeline_layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_layout_fn()), Some(InstanceRaw::layout())],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState { count: 1, ..Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::postfx::HDR_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let mut color_textures = Vec::new();
        let mut color_views = Vec::new();
        for face in 0..envprobe::CUBE_FACES {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("r3e-probe-capture-color"),
                size: wgpu::Extent3d {
                    width: face_size,
                    height: face_size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: crate::postfx::HDR_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            color_views.push(tex.create_view(&wgpu::TextureViewDescriptor::default()));
            color_textures.push(tex);
        }

        let depth_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-probe-capture-depth"),
            size: wgpu::Extent3d {
                width: face_size,
                height: face_size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let mut camera_buffers = Vec::new();
        let mut camera_bind_groups = Vec::new();
        for face in 0..envprobe::CUBE_FACES {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("r3e-probe-capture-camera"),
                size: std::mem::size_of::<CameraUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("r3e-probe-capture-camera-bg"),
                layout: camera_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            camera_buffers.push(buffer);
            camera_bind_groups.push(bind_group);
        }

        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-probe-capture-readback"),
            size: (aligned_bytes_per_row(face_size) * face_size * envprobe::CUBE_FACES as u32) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        Self {
            face_size,
            pipeline,
            camera_layout: camera_layout.clone(),
            camera_buffers,
            camera_bind_groups,
            color_textures,
            color_views,
            depth_texture,
            depth_view,
            readback,
            pending: false,
        }
    }

    pub(crate) fn size(&self) -> u32 {
        self.face_size
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.pending
    }

    /// 用主 uniform 副本派生六面相机 uniform：只换 view_proj / camera_pos / env_probe.x。
    fn write_face_uniforms(&self, queue: &wgpu::Queue, base: &CameraUniform, position: glam::Vec3) {
        for face in 0..envprobe::CUBE_FACES {
            let dir = FACE_DIRS[face];
            let up = FACE_UPS[face];
            let cam = Camera {
                position,
                target: position + glam::Vec3::new(dir[0], dir[1], dir[2]),
                up: glam::Vec3::new(up[0], up[1], up[2]),
                fov_deg: 90.0,
                znear: 0.05,
                zfar: 1000.0,
                aspect: 1.0,
            };
            let mut uniform = *base;
            uniform.view_proj = cam.view_projection().to_cols_array_2d();
            uniform.camera_pos = [position.x, position.y, position.z, 1.0];
            // 关键：关闭探针采样，避免采样正在被写入的 cube array（反馈循环）。
            uniform.env_probe[0] = 0.0;
            uniform.probe_meta[0] = 0.0;
            queue.write_buffer(
                &self.camera_buffers[face],
                0,
                bytemuck::bytes_of(&uniform),
            );
        }
    }

    /// 编码六面 pass，并把 color 纹理拷到 readback buffer。返回是否新发起了一次捕获。
    pub(crate) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        renderer: &Renderer,
        groups: &[DrawGroup],
        base_uniform: &CameraUniform,
        position: glam::Vec3,
    ) -> bool {
        if self.pending {
            return false;
        }
        self.write_face_uniforms(queue, base_uniform, position);
        for face in 0..envprobe::CUBE_FACES {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("r3e-probe-capture-face"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.color_views[face],
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.camera_bind_groups[face], &[]);
            pass.set_bind_group(2, &renderer.joint_bind_group, &[]);
            pass.set_bind_group(3, &renderer.shadow_bind_group, &[]);
            let (dc, ic) = renderer.draw_group_range(&mut pass, groups);
        }
        // 六面逐面拷进 readback buffer 的连续段。
        let bpr = aligned_bytes_per_row(self.face_size);
        for face in 0..envprobe::CUBE_FACES {
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.color_textures[face],
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &self.readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: (face as u64 * self.face_size as u64 * bpr as u64),
                        bytes_per_row: Some(bpr),
                        rows_per_image: Some(self.face_size),
                    },
                },
                wgpu::Extent3d {
                    width: self.face_size,
                    height: self.face_size,
                    depth_or_array_layers: 1,
                },
            );
        }
        self.pending = true;
        let _ = device; // 保留参数以对齐调用方习惯（实际 poll 在 finish 里）。
        true
    }

    /// 同步等待读回 + CPU 预滤波，产出可上传的 `PrefilteredEnv`。
    /// 必须在 submit 之后调用；`pending` 时返回 None。
    pub(crate) fn finish(&mut self, device: &wgpu::Device, mip_levels: u32) -> Option<PrefilteredEnv> {
        if !self.pending {
            return None;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        rx.recv().ok()?.ok()?;
        let map = self.readback.slice(..).get_mapped_range().ok()?;
        let bpr = aligned_bytes_per_row(self.face_size) as usize;
        let n = self.face_size as usize;
        let mut faces = Vec::with_capacity(envprobe::CUBE_FACES);
        for face in 0..envprobe::CUBE_FACES {
            let base = face * n * bpr;
            let mut pixels = Vec::with_capacity(n * n);
            for y in 0..n {
                let row = &map[base + y * bpr..base + y * bpr + n * 4 * 2];
                for x in 0..n {
                    let o = x * 8;
                    pixels.push([
                        envprobe::f16_to_f32(row[o] as u16 | ((row[o + 1] as u16) << 8)),
                        envprobe::f16_to_f32(row[o + 2] as u16 | ((row[o + 3] as u16) << 8)),
                        envprobe::f16_to_f32(row[o + 4] as u16 | ((row[o + 5] as u16) << 8)),
                    ]);
                }
            }
            faces.push(r3e_core::HdrImage::new(n, n, pixels).unwrap());
        }
        drop(map);
        self.readback.unmap();
        self.pending = false;

        let cube = r3e_core::Cubemap::new(n, faces)?;
        Some(r3e_core::prefilter_specular(&cube, mip_levels))
    }
}

impl Renderer {
    /// 从缓存的 `probe_envs` + `probe_data` 重建整个 cube array。
    /// 任一探针 capture 刷新后调用；代价是一次全量重传（探针数 ≤ 9，低频可接受）。
    fn rebuild_probe_array(&mut self) {
        if self.probe_envs.is_empty() {
            self.clear_probe_array();
            return;
        }
        let sources: Vec<EnvProbeSource> = self
            .probe_envs
            .iter()
            .zip(self.probe_data.iter().chain(std::iter::once(&[0.0_f32; 8])))
            .filter_map(|(env, data)| {
                env.as_ref().map(|e| {
                    EnvProbeSource::new(
                        e.clone(),
                        data[4],
                        "runtime-capture",
                    )
                })
            })
            .collect();
        if sources.len() != self.probe_envs.len() {
            self.clear_probe_array();
            return;
        }
        let mut data = Vec::with_capacity(sources.len());
        data.push([0.0_f32; 8]); // layer 0 全局探针不参与混合
        data.extend_from_slice(&self.probe_data);
        self.set_probe_array(&sources, &data);
    }

    /// G4-P2 第一步：把六面捕获编码进**主 encoder**（与 staging.record 同一编码器，
    /// 保证实例数据已在队列中）。返回是否有捕获被编码。
    pub(crate) fn begin_capture(
        &mut self,
        groups: &[DrawGroup],
        frame: u64,
        encoder: &mut wgpu::CommandEncoder,
    ) -> bool {
        self.probe_frame_counter = self.probe_frame_counter.wrapping_add(1);
        let _ = frame;
        let mut target = None;
        for (i, d) in self.probe_data.iter().enumerate() {
            if d[6] < 0.5 { continue; }
            let refresh = d[7] as u64;
            let due = if refresh == 0 {
                self.probe_captures == 0 && self.probe_envs.get(i + 1).is_some()
            } else {
                self.probe_frame_counter % refresh == 0
            };
            if due { target = Some((i, d)); break; }
        }
        let Some((slot, data)) = target else { return false };
        if self.probe_capture.as_ref().map_or(false, |p| p.is_pending()) { return false; }
        self.pending_capture_slot = Some(slot);

        let face_size = self
            .probe_envs.first().and_then(|e| e.as_ref())
            .map(|e| e.base().face_size() as u32).unwrap_or(64);
        let need_recreate = self.probe_capture.as_ref().map_or(true, |p| p.size() != face_size);
        if need_recreate {
            let Some((pipeline_layout, camera_layout, shader)) = self.probe_capture_resources.clone()
            else { return false; };
            self.probe_capture = Some(ProbeCapturePass::new(
                &self.device, &pipeline_layout, &camera_layout, &shader,
                crate::mesh::vertex_layout, face_size,
            ));
        }
        let position = glam::Vec3::new(data[0], data[1], data[2]);
        let base_uniform = self.last_camera_uniform;
        let mut pass = self.probe_capture.take().unwrap();
        pass.encode(&self.device, &self.queue, encoder, &*self, groups, &base_uniform, position);
        self.probe_capture = Some(pass);
        true
    }

    /// G4-P2 第二步：主 submit 之后读回 + CPU 卷积 + 重建 cube array。
    pub(crate) fn finish_capture(&mut self) {
        let Some(slot) = self.pending_capture_slot.take() else { return };
        let face_size = self.probe_capture.as_ref().map(|p| p.size()).unwrap_or(64);
        let mip_levels = self
            .probe_envs.first().and_then(|e| e.as_ref())
            .map(|e| e.mip_levels()).unwrap_or(1);
        let mut pass = self.probe_capture.take().unwrap();
        let captured = pass.finish(&self.device, mip_levels);
        self.probe_capture = Some(pass);
        if let Some(env) = captured {
            if let Some(s) = self.probe_envs.get_mut(slot + 1) { *s = Some(env); }
            self.probe_captures += 1;
            self.rebuild_probe_array();
            log::info!("G4-P2：探针 #{} 捕获完成（{}², {} mip, 第 {} 次）",
                slot + 1, face_size, mip_levels, self.probe_captures);
        }
    }

}
