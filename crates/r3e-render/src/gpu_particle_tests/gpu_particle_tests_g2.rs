use super::*;

/// 阶段 2 软粒子验收（契约 §8）：把同一份带 `soft_particle` 材质的粒子
/// 分别画在「场景远于粒子」和「场景近于粒子」的深度上，读回 HDR 像素。
/// 远场景 → `soft_fade = 1`，粒子完全可见；近场景 → `soft_fade = 0`，
/// 粒子完全淡出。深度遮挡淡出必须有像素级梯度，不能只验证无错误。

#[test]
#[ignore = "requires a wgpu-capable GPU"]
fn soft_particle_fades_out_against_nearer_scene_depth() {
    let wgpu_instance = wgpu::Instance::default();
    let adapter =
        pollster::block_on(wgpu_instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("wgpu adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .expect("wgpu device");
    let mut pass = GpuParticlePass::new(&device, &queue).unwrap();

    const W: u32 = 64;
    const H: u32 = 64;
    let (_depth_tex, depth_view) = crate::renderer::create_depth_target(&device, W, H);

    // 点源原点、零初速、无重力：粒子停在原点。大尺寸让中心像素可靠采样。
    let effect = {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 16;
        effect.emitters[0].initial_size = 4.0;
        effect.emitters[0].modules = vec![
            particle_core::ModuleAsset {
                id: "spawn_rate".to_owned(),
                enabled: true,
                stage: particle_core::ModuleStage::EmitterUpdate,
                parameters: std::collections::BTreeMap::from([("rate".to_owned(), 0.0)]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            particle_core::ModuleAsset {
                id: "initialize_particle".to_owned(),
                enabled: true,
                stage: particle_core::ModuleStage::ParticleSpawn,
                parameters: std::collections::BTreeMap::from([
                    ("speed".to_owned(), 0.0),
                    ("life".to_owned(), 10.0),
                    ("direction_x".to_owned(), 0.0),
                    ("direction_y".to_owned(), 0.0),
                    ("direction_z".to_owned(), 0.0),
                    ("cone_angle".to_owned(), 0.0),
                ]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
        ];
        effect.emitters[0].renderers[0].sprite_material = Some(particle_core::MaterialAsset {
            soft_particle: true,
            soft_distance: 0.75,
            blend_mode: "additive".to_owned(),
            emissive_intensity: 1.0,
            ..Default::default()
        });
        Arc::new(effect)
    };
    // 相机在 +Z 看向原点：粒子视深 4m，znear/zfar 填 DrawParams 供线性化。
    let camera = Camera {
        position: glam::Vec3::new(0.0, 0.0, 4.0),
        target: glam::Vec3::ZERO,
        ..Default::default()
    };
    let frame = GpuParticleFrame {
        id: 1,
        generation: 0,
        dt: Some(0.016),
        time: 0.0,
        effect: Arc::clone(&effect),
        schedules: vec![GpuEmitterSchedule {
            emitter_index: 0,
            rate: 60.0,
            burst_count: 0,
        }],
        transform: glam::Mat4::IDENTITY,
        visible: true,
        channels: Vec::new(),
    };
    assert!(pass.set_frames(&device, vec![frame]).is_empty());

    // MSAA 附件复刻帧管线：颜色 4x + 深度 4x，resolve 到单采样 HDR 读回。
    let msaa_color = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("soft-particle-msaa-color"),
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: crate::MSAA_SAMPLE_COUNT,
        dimension: wgpu::TextureDimension::D2,
        format: crate::postfx::HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let msaa_color_view = msaa_color.create_view(&Default::default());
    let resolve = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("soft-particle-resolve"),
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: crate::postfx::HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let resolve_view = resolve.create_view(&Default::default());
    let msaa_depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("soft-particle-msaa-depth"),
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: crate::MSAA_SAMPLE_COUNT,
        dimension: wgpu::TextureDimension::D2,
        format: crate::renderer::DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let msaa_depth_view = msaa_depth.create_view(&Default::default());

    // 模拟步：把粒子的 dt 交给 encode，绘制在同一个渲染 pass 里完成。
    // encode 每帧重传 schedule 与视觉采样；粒子出生需要若干步累积，
    // 先空转几步（只 encode 不画）再画，保证中心像素有粒子。
    let warmup =
        |pass: &mut GpuParticlePass, device: &wgpu::Device, queue: &wgpu::Queue, steps: u32| {
            for _ in 0..steps {
                assert!(pass
                    .set_frames(
                        device,
                        vec![GpuParticleFrame {
                            id: 1,
                            generation: 0,
                            dt: Some(0.016),
                            time: 0.0,
                            effect: Arc::clone(&effect),
                            schedules: vec![GpuEmitterSchedule {
                                emitter_index: 0,
                                rate: 60.0,
                                burst_count: 0,
                            }],
                            transform: glam::Mat4::IDENTITY,
                            visible: true,
                            channels: Vec::new(),
                        }]
                    )
                    .is_empty());
                let mut encoder =
                    device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                assert!(pass
                    .encode(
                        device,
                        queue,
                        &mut encoder,
                        &camera,
                        &depth_view,
                        &crate::view::ViewFilter::default()
                    )
                    .is_empty());
                queue.submit([encoder.finish()]);
            }
        };

    // 画一帧并读回中心 2x2 像素的 HDR 值。
    let render_and_read = |pass: &mut GpuParticlePass,
                           device: &wgpu::Device,
                           queue: &wgpu::Queue,
                           scene_depth_clear: f32|
     -> [f32; 4] {
        assert!(pass
            .set_frames(
                device,
                vec![GpuParticleFrame {
                    id: 1,
                    generation: 0,
                    dt: Some(0.016),
                    time: 0.0,
                    effect: Arc::clone(&effect),
                    schedules: vec![GpuEmitterSchedule {
                        emitter_index: 0,
                        rate: 0.0,
                        burst_count: 1,
                    }],
                    transform: glam::Mat4::IDENTITY,
                    visible: true,
                    channels: Vec::new(),
                }]
            )
            .is_empty());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        assert!(pass
            .encode(
                device,
                queue,
                &mut encoder,
                &camera,
                &depth_view,
                &crate::view::ViewFilter::default()
            )
            .is_empty());
        // 先把绑定的 scene_depth（单采样）清成场景深度：
        // 真实帧管线里它由场景预通道写入；测试里直接清值。
        // 0.999 ≈ 远景（fade=1 全可见），0.001 ≈ 近景（fade=0 全淡出）。
        {
            let depth_clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("soft-particle-scene-depth-clear"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(scene_depth_clear),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            drop(depth_clear);
        }
        {
            let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("soft-particle-verify"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &msaa_color_view,
                    resolve_target: Some(&resolve_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &msaa_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(scene_depth_clear),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.draw(&mut render);
        }
        // Rgba16Float 每像素 8 字节；对齐行宽到 256。
        let bytes_per_row = (W * 8).div_ceil(256) * 256;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("soft-particle-readback"),
            size: (bytes_per_row * H) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &resolve,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(H),
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = readback.slice(..).get_mapped_range().unwrap();
        // 中心 2x2 平均：粒子直径 ~28px，中心像素受 UV 渐变/采样影响最小。
        let mut sum = [0.0f32; 4];
        for dy in 0..2u32 {
            for dx in 0..2u32 {
                let x = W / 2 + dx;
                let y = H / 2 + dy;
                let offset = (y * bytes_per_row + x * 8) as usize;
                let px: [u16; 4] = bytemuck::pod_read_unaligned(&data[offset..offset + 8]);
                for c in 0..4 {
                    sum[c] += half_to_f32(px[c]);
                }
            }
        }
        sum.map(|v| v / 4.0)
    };

    // f16 → f32（Rgba16Float 读回是半精度）。
    fn half_to_f32(half: u16) -> f32 {
        let sign = ((half >> 15) as u32) << 31;
        let exp = (half >> 10) & 0x1f;
        let frac = (half & 0x3ff) as u32;
        let bits = if exp == 0 {
            sign | (127u32 - 15) << 23 | frac << 13
        } else if exp == 0x1f {
            sign | 0xff << 23 | frac << 13
        } else {
            sign | (exp as u32 + 127 - 15) << 23 | frac << 13
        };
        f32::from_bits(bits)
    }

    // 场景远于粒子（NDC ≈ 0.999 → 线性 ~96m）：fade=1，粒子完全可见。
    warmup(&mut pass, &device, &queue, 8);
    let visible = render_and_read(&mut pass, &device, &queue, 0.999);
    // 场景近于粒子（NDC ≈ 0.001 → 线性 ~0.5m < 4m）：fade=0，全淡出。
    let occluded = render_and_read(&mut pass, &device, &queue, 0.001);

    // additive 混合 + 黑底：rgb = particle.rgb * fade。emissive 1.0、tint 1、
    // 初始颜色 (1.0, 0.35, 0.08)。
    assert!(
        visible[0] > 0.5 && visible[1] > 0.1,
        "远场景时粒子必须完全可见（fade=1），读到 {visible:?}"
    );
    assert!(
        occluded[0] < 0.05 && occluded[1] < 0.05,
        "近场景时粒子必须完全淡出（fade=0），读到 {occluded:?}"
    );
    assert!(
        visible[0] > occluded[0] * 10.0,
        "软粒子淡出必须有明显梯度: visible={visible:?} occluded={occluded:?}"
    );
}

/// 阶段 2 UV 动画验收（契约 §5）：像素级验证
/// ① sub-UV 序列帧 —— 2x2 tile 纹理，帧号随粒子 age 推进，中心像素颜色换帧；
/// ② UV 滚动 —— 横向半黑半白纹理 + uv_scroll，随 age 位移采样点。
/// 两者都必须「可见且可控」（参数改 → 像素变）。
#[test]
#[ignore = "requires a wgpu-capable GPU"]
fn uv_animation_subuv_frames_and_scroll_are_visible_and_controllable() {
    let wgpu_instance = wgpu::Instance::default();
    let adapter =
        pollster::block_on(wgpu_instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("wgpu adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .expect("wgpu device");
    let mut pass = GpuParticlePass::new(&device, &queue).unwrap();

    // 测试贴图 provider：按路径返回固定 8x8 图。
    struct StaticProvider(std::collections::HashMap<String, r3e_core::mesh::TextureImage>);
    impl crate::ui::UiImageProvider for StaticProvider {
        fn load_ui_image(&self, path: &str) -> Result<r3e_core::mesh::TextureImage, String> {
            self.0
                .get(path)
                .cloned()
                .ok_or_else(|| format!("测试贴图 {path} 缺失"))
        }
    }
    let image8x8 = |fill: &dyn Fn(u32, u32) -> [u8; 4]| {
        let mut rgba = Vec::new();
        for y in 0..8u32 {
            for x in 0..8u32 {
                rgba.extend_from_slice(&fill(x, y));
            }
        }
        r3e_core::mesh::TextureImage::new(8, 8, rgba)
    };
    // ① 序列帧：4 个 4x4 tile，R 通道 64/128/192/255（帧 0..3）。
    let subuv_tex = image8x8(&|x, y| {
        let frame = (y / 4) * 2 + (x / 4);
        [((frame + 1) * 64) as u8, 0, 0, 255]
    });
    // ② 滚动：左半黑、右半白（R 0/255）。
    let scroll_tex = image8x8(&|x, _| [if x >= 4 { 255 } else { 0 }, 0, 0, 255]);
    let mut images = std::collections::HashMap::new();
    images.insert("test://subuv".to_owned(), subuv_tex);
    images.insert("test://scroll".to_owned(), scroll_tex);
    pass.set_texture_provider(std::sync::Arc::new(StaticProvider(images)));

    const W: u32 = 64;
    const H: u32 = 64;
    let (_depth_tex, depth_view) = crate::renderer::create_depth_target(&device, W, H);
    let camera = Camera {
        position: glam::Vec3::new(0.0, 0.0, 4.0),
        target: glam::Vec3::ZERO,
        ..Default::default()
    };

    // 静止粒子 + 指定材质的效果。life=1.0，dt=0.05/步，帧号 = age*4。
    let effect = |texture: &str, sub_uv: [u32; 2], uv_scroll: [f32; 2]| {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 16;
        effect.emitters[0].initial_size = 2.0;
        effect.emitters[0].modules = vec![
            particle_core::ModuleAsset {
                id: "spawn_rate".to_owned(),
                enabled: true,
                stage: particle_core::ModuleStage::EmitterUpdate,
                parameters: std::collections::BTreeMap::from([("rate".to_owned(), 0.0)]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            particle_core::ModuleAsset {
                id: "initialize_particle".to_owned(),
                enabled: true,
                stage: particle_core::ModuleStage::ParticleSpawn,
                parameters: std::collections::BTreeMap::from([
                    ("speed".to_owned(), 0.0),
                    ("life".to_owned(), 1.0),
                    ("direction_x".to_owned(), 0.0),
                    ("direction_y".to_owned(), 0.0),
                    ("direction_z".to_owned(), 0.0),
                    ("cone_angle".to_owned(), 0.0),
                ]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
        ];
        effect.emitters[0].renderers[0].sprite_material = Some(particle_core::MaterialAsset {
            texture_path: Some(texture.to_owned()),
            sub_uv_tiles: sub_uv,
            uv_scroll,
            blend_mode: "additive".to_owned(),
            emissive_intensity: 1.0,
            ..Default::default()
        });
        Arc::new(effect)
    };

    // 渲染一帧并读回中心 2x2 平均（沿用软粒子测试的附件结构）。
    let msaa_color = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("uv-anim-msaa-color"),
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: crate::MSAA_SAMPLE_COUNT,
        dimension: wgpu::TextureDimension::D2,
        format: crate::postfx::HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let msaa_color_view = msaa_color.create_view(&Default::default());
    let resolve = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("uv-anim-resolve"),
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: crate::postfx::HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let resolve_view = resolve.create_view(&Default::default());
    let msaa_depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("uv-anim-msaa-depth"),
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: crate::MSAA_SAMPLE_COUNT,
        dimension: wgpu::TextureDimension::D2,
        format: crate::renderer::DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let msaa_depth_view = msaa_depth.create_view(&Default::default());

    fn half_to_f32(half: u16) -> f32 {
        let sign = ((half >> 15) as u32) << 31;
        let exp = (half >> 10) & 0x1f;
        let frac = (half & 0x3ff) as u32;
        let bits = if exp == 0 {
            sign | (127u32 - 15) << 23 | frac << 13
        } else if exp == 0x1f {
            sign | 0xff << 23 | frac << 13
        } else {
            sign | (exp as u32 + 127 - 15) << 23 | frac << 13
        };
        f32::from_bits(bits)
    }

    // 渲染 + 读回中心 2x2 平均。steps 决定粒子 age（dt=0.05）。
    let render_and_read = |pass: &mut GpuParticlePass,
                           device: &wgpu::Device,
                           queue: &wgpu::Queue,
                           effect: &Arc<EffectAsset>,
                           steps: u32|
     -> [f32; 4] {
        for _ in 0..steps {
            assert!(pass
                .set_frames(
                    device,
                    vec![GpuParticleFrame {
                        id: 1,
                        generation: 0,
                        dt: Some(0.05),
                        time: 0.0,
                        effect: Arc::clone(effect),
                        // 单粒子 one-shot burst：age 随步数精确可控。
                        schedules: vec![GpuEmitterSchedule {
                            emitter_index: 0,
                            rate: 0.0,
                            burst_count: 1,
                        }],
                        transform: glam::Mat4::IDENTITY,
                        visible: true,
                        channels: Vec::new(),
                    }]
                )
                .is_empty());
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            assert!(pass
                .encode(
                    device,
                    queue,
                    &mut encoder,
                    &camera,
                    &depth_view,
                    &crate::view::ViewFilter::default()
                )
                .is_empty());
            queue.submit([encoder.finish()]);
        }
        // 渲染帧（不再推进 dt）。
        assert!(pass
            .set_frames(
                device,
                vec![GpuParticleFrame {
                    id: 1,
                    generation: 0,
                    dt: None,
                    time: 0.0,
                    effect: Arc::clone(effect),
                    schedules: vec![GpuEmitterSchedule {
                        emitter_index: 0,
                        rate: 0.0,
                        burst_count: 1,
                    }],
                    transform: glam::Mat4::IDENTITY,
                    visible: true,
                    channels: Vec::new(),
                }]
            )
            .is_empty());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        assert!(pass
            .encode(
                device,
                queue,
                &mut encoder,
                &camera,
                &depth_view,
                &crate::view::ViewFilter::default()
            )
            .is_empty());
        {
            let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("uv-anim-verify"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &msaa_color_view,
                    resolve_target: Some(&resolve_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &msaa_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.999),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.draw(&mut render);
        }
        let bytes_per_row = (W * 8).div_ceil(256) * 256;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uv-anim-readback"),
            size: (bytes_per_row * H) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &resolve,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(H),
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = readback.slice(..).get_mapped_range().unwrap();
        let mut sum = [0.0f32; 4];
        for dy in 0..2u32 {
            for dx in 0..2u32 {
                let x = W / 2 + dx;
                let y = H / 2 + dy;
                let offset = (y * bytes_per_row + x * 8) as usize;
                let px: [u16; 4] = bytemuck::pod_read_unaligned(&data[offset..offset + 8]);
                for c in 0..4 {
                    sum[c] += half_to_f32(px[c]);
                }
            }
        }
        sum.map(|v| v / 4.0)
    };

    // ① sub-UV 序列帧：2x2 tile（帧 0..3 的 R = 64/128/192/255）。
    //    单粒子 age = (steps-1)*dt：steps=1 → age 0 → frame 0（R=64→线性 ~0.052）；
    //    steps=7 → age 0.30 → norm 0.3*4=1.2 → frame 1（R=128→线性 ~0.216）。
    let subuv_effect = effect("test://subuv", [2, 2], [0.0, 0.0]);
    let frame0 = render_and_read(&mut pass, &device, &queue, &subuv_effect, 1);
    let frame1 = render_and_read(&mut pass, &device, &queue, &subuv_effect, 7);
    // sRGB(64)≈0.052、sRGB(128)≈0.216；tint 白、additive、emissive 1。
    // additive 的 rgb 乘 srcA（颜色渐变让粒子 alpha 随 age 衰减），
    // 读回的 alpha 通道即粒子 alpha —— 用 r/alpha 归一化后再比对贴图值。
    let texel_of = |px: &[f32; 4]| px[0] / px[3].max(1e-3);
    let texel0 = texel_of(&frame0);
    let texel1 = texel_of(&frame1);
    assert!(
        texel0 > 0.02 && texel0 < 0.12,
        "帧 0 采样应为 tile0（R=64→线性 ~0.052），归一化值 {texel1:.3}（原始 {frame0:?}）"
    );
    assert!(
        texel1 > 0.15 && texel1 < 0.30,
        "帧 1 采样应为 tile1（R=128→线性 ~0.216），归一化值 {texel1:.3}（原始 {frame1:?}）"
    );
    assert!(
        texel1 > texel0 * 1.5,
        "序列帧必须随 age 换帧: tile0 值 {texel0:.3} tile1 值 {texel1:.3}"
    );

    // ② UV 滚动：横向半黑半白 + uv_scroll.x=2。
    //    单粒子 age=(steps-1)*dt：steps=2 → age 0.05 → 偏移 0.1 → 采样 (0.6,0.5) 白半区；
    //    steps=10 → age 0.45 → 偏移 0.9 → 采样 (1.4→wrap 0.4,0.5) 黑半区。
    let scroll_effect = effect("test://scroll", [1, 1], [2.0, 0.0]);
    let scrolled_white = render_and_read(&mut pass, &device, &queue, &scroll_effect, 2);
    let scrolled_black = render_and_read(&mut pass, &device, &queue, &scroll_effect, 10);
    // 同样用 r/alpha 归一化（白半区线性值 1.0，黑半区 0.0）。
    let white_texel = texel_of(&scrolled_white);
    assert!(
        white_texel > 0.8,
        "uv_scroll 起始应采到白半区，归一化值 {white_texel:.3}（原始 {scrolled_white:?}）"
    );
    assert!(
        scrolled_black[0] < 0.25,
        "uv_scroll 位移后应采到黑半区（Repeat 回绕），读到 {scrolled_black:?}"
    );
}
