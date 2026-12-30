//! G4-P3：平面反射 RTT 通道。
//!
//! 对每个 `PlanarReflection`：镜像主相机位置与朝向，用 obliqueness 修改投影矩阵
//! 让近裁剪面贴合反射平面（避免平面下方几何污染 RTT），渲染到独立 Rgba16Float
//! 纹理。主 pass 按屏幕坐标采样这些纹理，与 IBL 镜面混合。
//!
//! 防递归：反射 pass 的 camera uniform 里 `planar_meta.x = 0`，着色器因此不会
//! 在 RTT 内再次采样平面反射纹理。

use super::*;
use crate::mesh::InstanceRaw;
use glam::Vec4;
use r3e_core::{oblique_projection, reflection_matrix, Camera, PlanarReflection, Scene, Vec4Plane};

/// 与 `pbr::fnv1a_64` 逐字同源的材质名 hash（8 位掩码口径）。
/// 契约测试会锁定两处实现一致，避免材质名与反射过滤位对不上。
fn material_name_mask(name: &str) -> u32 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in name.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    ((h & 0xff) as u32).max(1)
}

/// 单个平面反射的 GPU 资源（尺寸变化时重建）。
///
/// `view` 是共用数组纹理上**这一层**的单层视图（渲染目标），`depth_view` 是它自己的深度图。
// RTT 资源：texture/depth 由 view 间接使用，size 供调试与未来 LOD；字段保留但不逐字段读取。
#[allow(dead_code)]
struct PlanarSlot {
    size: u32,
    view: wgpu::TextureView,
    depth: wgpu::Texture,
    depth_view: wgpu::TextureView,
    camera_buffer: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
}

/// 平面反射 pass 集合（最多 4 个）。
///
/// G4-P3 合并：4 个反射共用**一张 4 层 `texture_2d_array`**（layer i = 第 i 个反射），
/// 每层一个单层视图作为渲染目标、一个独立深度图。相比「4 张独立纹理」省下
/// 3 个常驻 sampled texture 名额（实测所有场景只用到 1–2 张）。
pub(crate) struct PlanarReflectionPass {
    slots: Vec<PlanarSlot>,
    /// 共用纹理 + 它的阵列视图（主 pass 采样用）。
    /// `array_texture` 本身不直接读，但必须持有：`wgpu::TextureView` 是轻量句柄，
    /// 视图存活期间纹理一般也被保活，但显式持有一份能保证「视图被 clone 出去后
    /// 纹理不会提前释放」这个语义在换后端时仍然成立。
    _array_texture: wgpu::Texture,
    array_view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    // 布局句柄：由 pipeline_layout 持有，字段保留便于后续解绑/重建。
    #[allow(dead_code)]
    camera_layout: wgpu::BindGroupLayout,
}

impl PlanarReflectionPass {
    pub(crate) fn new(
        device: &wgpu::Device,
        pipeline_layout: &wgpu::PipelineLayout,
        camera_layout: &wgpu::BindGroupLayout,
        shader: &wgpu::ShaderModule,
        reflections: &[PlanarReflection],
    ) -> Self {
        let camera_layout = camera_layout.clone();
        // 非 MSAA 版本（与主 pass 同 shader，仅采样数不同）。
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("r3e-planar-reflection-pipeline"),
            layout: Some(pipeline_layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(crate::mesh::vertex_layout()),
                    Some(InstanceRaw::layout()),
                ],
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
            multisample: wgpu::MultisampleState {
                count: 1,
                ..Default::default()
            },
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

        // G4-P3 合并：所有反射共用一张 4 层数组纹理，因此每层必须是同一尺寸。
        // 取各反射声明尺寸的**最大值**（小的那个相当于被上采样，视觉损失可忽略），
        // 并夹到设备上限。
        let count = reflections.len().min(r3e_core::MAX_PLANAR_REFLECTIONS);
        let layer_size = reflections
            .iter()
            .take(count)
            .map(|r| r.size)
            .max()
            .unwrap_or(256)
            .clamp(16, device.limits().max_texture_dimension_2d);

        let array_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-planar-reflection-array"),
            size: wgpu::Extent3d {
                width: layer_size,
                height: layer_size,
                depth_or_array_layers: r3e_core::MAX_PLANAR_REFLECTIONS as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::postfx::HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
        let array_view = array_texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("r3e-planar-reflection-array-view"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });

        let slots = (0..count)
            .map(|i| Self::create_slot(device, &camera_layout, &array_texture, layer_size, i))
            .collect();
        Self {
            slots,
            _array_texture: array_texture,
            array_view,
            pipeline,
            camera_layout,
        }
    }

    fn create_slot(
        device: &wgpu::Device,
        camera_layout: &wgpu::BindGroupLayout,
        array_texture: &wgpu::Texture,
        size: u32,
        layer: usize,
    ) -> PlanarSlot {
        // 共用数组纹理上这一层的单层视图 = 本次反射的渲染目标。
        let view = array_texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("r3e-planar-reflection-layer"),
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: layer as u32,
            array_layer_count: Some(1),
            ..Default::default()
        });
        // 深度图仍是每层独立：oblique 近裁剪面逐反射不同，共用一张会互相踩。
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-planar-reflection-depth"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        let camera_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-planar-reflection-camera"),
            size: std::mem::size_of::<CameraUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r3e-planar-reflection-camera-bg"),
            layout: camera_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            }],
        });
        PlanarSlot {
            size,
            view,
            depth,
            depth_view,
            camera_buffer,
            camera_bind_group,
        }
    }

    /// 主 pass 采样用的阵列视图（4 层，层 i = 第 i 个反射）。
    pub(crate) fn array_view(&self) -> &wgpu::TextureView {
        &self.array_view
    }

    // 尺寸查询 API：供反射调试与外部统计预留，当前无调用点。
    #[allow(dead_code)]
    pub(crate) fn sizes(&self) -> Vec<u32> {
        self.slots.iter().map(|s| s.size).collect()
    }

    /// 编码所有平面反射 RTT。返回 `(draw_calls, instances)` 统计。
    // clippy::too_many_arguments：平面反射 RTT 编码显式接收设备/队列/编码器/相机/几何组，参数多是有意的依赖注入
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        renderer: &Renderer,
        groups: &[DrawGroup],
        main_camera: &Camera,
        base_uniform: &CameraUniform,
        reflections: &[PlanarReflection],
    ) -> (u32, u32) {
        let mut total_draws = 0u32;
        let mut total_instances = 0u32;
        for (i, r) in reflections.iter().take(self.slots.len()).enumerate() {
            let slot = &self.slots[i];
            // 镜像相机：位置与朝向都关于平面反射。
            let rmat = reflection_matrix(r.normal, r.distance);
            let mirrored_pos = rmat
                * Vec4::new(
                    main_camera.position.x,
                    main_camera.position.y,
                    main_camera.position.z,
                    1.0,
                );
            let mirrored_target = rmat
                * Vec4::new(
                    main_camera.target.x,
                    main_camera.target.y,
                    main_camera.target.z,
                    1.0,
                );
            let mirrored_up = (rmat
                * Vec4::new(main_camera.up.x, main_camera.up.y, main_camera.up.z, 0.0))
            .truncate()
            .normalize();
            let reflect_camera = Camera {
                position: mirrored_pos.truncate(),
                target: mirrored_target.truncate(),
                up: mirrored_up,
                fov_deg: main_camera.fov_deg,
                znear: main_camera.znear.max(0.1),
                zfar: main_camera.zfar.min(100.0), // 收紧远平面，避免深度精度不足
                aspect: 1.0,
                // 镜像只改位置 / 朝向，投影方式跟着主相机走（正交下倒影仍是正交）。
                projection: main_camera.projection,
            };
            // obliqueness：近裁剪面贴合反射平面，剔除平面下方几何污染。
            // core::planar::oblique_projection 用 DirectX [0,1] 的 Lengyel 形式，
            // 回归测试锁定「球保留、平面下方被裁」。
            let plane = Vec4Plane::from_normal_distance(r.normal, r.distance);
            // 注意：oblique_projection 的第一个参数必须是**纯投影矩阵**，
            // 不是 view_proj（projection*view）——否则 row2 被错误地当成投影行，
            // 会让全部物体被裁、RTT 全黑。
            // oblique 修改的是**投影矩阵**（作用于 view 空间点），必须再乘 view
            // 才是 shader 用的 view_proj。之前直接把 oblique(P) 当 view_proj 存，
            // 跳过了 view 变换 → RTT 全黑。
            let view_proj =
                oblique_projection(reflect_camera.projection(), reflect_camera.view(), plane)
                    * reflect_camera.view();

            let mut uniform = *base_uniform;
            uniform.view_proj = view_proj.to_cols_array_2d();
            uniform.camera_pos = [mirrored_pos.x, mirrored_pos.y, mirrored_pos.z, 1.0];
            // 防递归：RTT 内不再采样平面反射。
            uniform.planar_meta = [0.0; 4];
            queue.write_buffer(&slot.camera_buffer, 0, bytemuck::bytes_of(&uniform));

            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("r3e-planar-reflection-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &slot.view,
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
                    view: &slot.depth_view,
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
            pass.set_bind_group(0, &slot.camera_bind_group, &[]);
            pass.set_bind_group(2, &renderer.joint_bind_group, &[]);
            pass.set_bind_group(3, &renderer.shadow_bind_group, &[]);
            let (draws, instances) = renderer.draw_group_range(
                &mut pass,
                groups,
                false,
                false,
                false,
                PartFilter::Visible,
            );
            total_draws += draws;
            total_instances += instances;
        }
        let _ = device;
        (total_draws, total_instances)
    }
}

impl Renderer {
    /// G4-P3：在 prepare_instances 之前调用——把材质反射视图重置为白图，
    /// 这样随后 prepare 阶段创建的材质 bind group 在 RTT pass 里不会绑定
    /// 正在被写入的反射纹理（wgpu usage 冲突）。
    pub(crate) fn prepare_planar_reflections(&mut self, scene: &Scene) {
        let has = scene.planar_reflections.iter().any(|r| {
            let s = r.sanitized();
            s.intensity > 0.0
        });
        if has {
            self.material_cache.reset_planar_views();
        }
    }

    /// G4-P3：每帧同步平面反射配置并编码 RTT（主 pass 之前调用）。
    ///
    /// 配置变化时重建 pass 与材质视图；未配置时整段空转，画面与旧版逐像素一致。
    pub(crate) fn encode_planar_reflections(
        &mut self,
        scene: &Scene,
        groups: &[DrawGroup],
        encoder: &mut wgpu::CommandEncoder,
    ) -> (u32, u32) {
        let refs: Vec<PlanarReflection> = scene
            .planar_reflections
            .iter()
            .take(r3e_core::MAX_PLANAR_REFLECTIONS)
            .map(|r| r.sanitized())
            .filter(|r| r.intensity > 0.0)
            .collect();
        if refs.is_empty() {
            if self.planar_pass.take().is_some() {
                self.material_cache.reset_planar_views();
                self.planar_sizes.clear();
            }
            return (0, 0);
        }
        let sizes: Vec<u32> = refs.iter().map(|r| r.size).collect();
        if self.planar_sizes != sizes || self.planar_pass.is_none() {
            let Some((pipeline_layout, camera_layout, shader)) =
                self.probe_capture_resources.clone()
            else {
                return (0, 0);
            };
            let pass = PlanarReflectionPass::new(
                &self.device,
                &pipeline_layout,
                &camera_layout,
                &shader,
                &refs,
            );
            // 注意：RTT 编码期间材质不能采样正在被写入的 RTT（usage 冲突），
            // 因此 views 在编码之后才设给主 pass 用。
            self.planar_pass = Some(pass);
            self.planar_sizes = sizes;
        }

        // 填主 uniform 的 planar 字段（反射相机 view_proj 与平面参数）。
        let source_camera = self.active_camera(scene);
        let mut uniform = self.last_camera_uniform;
        uniform.planar_meta = [refs.len() as f32, 0.0, 0.0, 0.0];
        for (i, r) in refs.iter().enumerate() {
            uniform.planar_params[i] = [r.normal[0], r.normal[1], r.normal[2], r.distance];
            // materials 为空 = 所有材质（掩码 0）；非空 = 各材质名 8 位掩码 OR。
            let material_mask = r
                .materials
                .iter()
                .fold(0u32, |m, name| m | material_name_mask(name));
            uniform.planar_extra[i] = [r.intensity, r.size as f32, material_mask as f32, 0.0];
            let rmat = reflection_matrix(r.normal, r.distance);
            let mp = rmat
                * Vec4::new(
                    source_camera.position.x,
                    source_camera.position.y,
                    source_camera.position.z,
                    1.0,
                );
            let mt = rmat
                * Vec4::new(
                    source_camera.target.x,
                    source_camera.target.y,
                    source_camera.target.z,
                    1.0,
                );
            let mu = (rmat
                * Vec4::new(
                    source_camera.up.x,
                    source_camera.up.y,
                    source_camera.up.z,
                    0.0,
                ))
            .truncate()
            .normalize();
            let rc = Camera {
                position: mp.truncate(),
                target: mt.truncate(),
                up: mu,
                fov_deg: source_camera.fov_deg,
                znear: source_camera.znear,
                zfar: source_camera.zfar.min(100.0),
                aspect: 1.0, // RTT 是正方形，必须与 encode 同口径
                projection: source_camera.projection,
            };
            let plane = Vec4Plane::from_normal_distance(r.normal, r.distance);
            let vp = oblique_projection(rc.projection(), rc.view(), plane) * rc.view();
            uniform.planar_view_proj[i] = vp
                .to_cols_array_2d()
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();
        }
        self.queue
            .write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&uniform));
        self.last_camera_uniform = uniform;

        let Some(pass) = self.planar_pass.take() else {
            return (0, 0);
        };
        let stats = pass.encode(
            &self.device,
            &self.queue,
            encoder,
            &*self,
            groups,
            &source_camera,
            &uniform,
            &refs,
        );
        self.planar_pass = Some(pass);
        // RTT 编码完成后，把反射视图交给主 pass 的材质（此时不再有 writing 冲突）。
        if let Some(pass) = self.planar_pass.as_ref() {
            self.material_cache
                .set_planar_array(pass.array_view().clone());
            // set_planar_array 清空了材质缓存；必须重建**所有**本帧材质，
            // 否则主 pass 会回退到 Default（mask=0），材质名过滤把全部片元挡掉。
            self.prepare_materials(groups);
        }
        stats
    }
}
