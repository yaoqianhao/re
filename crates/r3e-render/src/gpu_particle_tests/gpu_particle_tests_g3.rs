use super::*;

/// 阶段 2 溶解验收（契约 §6）：无贴图软圆点粒子（中心 mask=1、边缘递减），
/// 三个溶解阈值的对照实验——
/// ① dissolve=0：完整圆点；② dissolve=0.5：中心不溶、边缘片元被 discard
/// （覆盖像素收缩）；③ dissolve=0.98：中心 mask 也只以 smoothstep 边缘通过
/// （中心 alpha 显著下降）。溶解必须「可见且可控」（参数 → 像素单调变化）。

#[test]
#[ignore = "requires a wgpu-capable GPU"]
fn dissolve_thresholds_shrink_and_dim_particles_progressively() {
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
    let camera = Camera {
        position: glam::Vec3::new(0.0, 0.0, 4.0),
        target: glam::Vec3::ZERO,
        ..Default::default()
    };

    // 测试贴图：横向渐变（左亮右暗）→ mask 全范围分布，
    // 溶解阈值成为「亮度等高线切割」，覆盖面积随阈值单调阶梯收缩。
    struct StaticProvider(std::collections::HashMap<String, r3e_core::mesh::TextureImage>);
    impl crate::ui::UiImageProvider for StaticProvider {
        fn load_ui_image(&self, path: &str) -> Result<r3e_core::mesh::TextureImage, String> {
            self.0
                .get(path)
                .cloned()
                .ok_or_else(|| format!("测试贴图 {path} 缺失"))
        }
    }
    let gradient = {
        let mut rgba = Vec::new();
        for _y in 0..8u32 {
            for x in 0..8u32 {
                // luma 从 1.0（左）到 0.0（右），alpha 恒 1。
                let luma = 255u32 * (7 - x) / 7;
                rgba.extend_from_slice(&[luma as u8, luma as u8, luma as u8, 255]);
            }
        }
        r3e_core::mesh::TextureImage::new(8, 8, rgba)
    };
    let mut images = std::collections::HashMap::new();
    images.insert("test://dissolve".to_owned(), gradient);
    pass.set_texture_provider(std::sync::Arc::new(StaticProvider(images)));

    // 静止单粒子：渐变贴图、additive、溶解阈值唯一变量。
    let effect = |dissolve: f32| {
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
            texture_path: Some("test://dissolve".to_owned()),
            blend_mode: "additive".to_owned(),
            emissive_intensity: 1.0,
            dissolve_amount: dissolve,
            // 默认边缘宽度 0.08（smoothstep 过渡带）。
            ..Default::default()
        });
        Arc::new(effect)
    };

    // MSAA 附件结构（与软粒子/UV 动画验收一致）。
    let msaa_color = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("dissolve-msaa-color"),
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
        label: Some("dissolve-resolve"),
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
        label: Some("dissolve-msaa-depth"),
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

    // 换 effect 会重建模拟器（burst 重新发射、age 归零），
    // 每个溶解值独立走「1 步模拟 → 渲染 → 读回」。
    let render_and_read = |pass: &mut GpuParticlePass,
                           device: &wgpu::Device,
                           queue: &wgpu::Queue,
                           effect: &Arc<EffectAsset>|
     -> (f32, u32) {
        assert!(pass
            .set_frames(
                device,
                vec![GpuParticleFrame {
                    id: 1,
                    generation: 0,
                    dt: Some(0.05),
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
                label: Some("dissolve-verify"),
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
            label: Some("dissolve-readback"),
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
        // f16 → f32。
        let px_f32 = |x: u32, y: u32| -> [f32; 4] {
            let offset = (y * bytes_per_row + x * 8) as usize;
            let raw: [u16; 4] = bytemuck::pod_read_unaligned(&data[offset..offset + 8]);
            raw.map(|half| {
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
            })
        };
        // 中心 2x2 的 alpha 平均（additive：读回 alpha = 粒子 alpha）。
        let mut center_alpha = 0.0;
        for dy in 0..2u32 {
            for dx in 0..2u32 {
                center_alpha += px_f32(W / 2 + dx, H / 2 + dy)[3];
            }
        }
        center_alpha /= 4.0;
        // 全图非零像素计数（覆盖面积）。
        let mut nonzero = 0u32;
        for y in 0..H {
            for x in 0..W {
                if px_f32(x, y)[3] > 0.01 {
                    nonzero += 1;
                }
            }
        }
        (center_alpha, nonzero)
    };

    // 渐变贴图（左亮右暗）+ 三个阈值的等高线切割。
    // 注意：shader 的 luma 在**线性**空间（sRGB 贴图采样已解码）——
    // 贴图中心（伽马 0.43）线性 luma ≈ 0.157。
    //   threshold 0.08 → 中心（0.157）过阈不溶；
    //   threshold 0.5  → 中心被 discard，只保留贴图左端（线性 > 0.5，≈26% 宽）；
    //   threshold 0.9  → 只剩最左条带（线性 > 0.9，≈4%）。
    let low = effect(0.08);
    let (alpha_low, cover_low) = render_and_read(&mut pass, &device, &queue, &low);
    let medium = effect(0.5);
    let (alpha_medium, cover_medium) = render_and_read(&mut pass, &device, &queue, &medium);
    let heavy = effect(0.9);
    let (alpha_heavy, cover_heavy) = render_and_read(&mut pass, &device, &queue, &heavy);

    assert!(
        alpha_low > 0.8,
        "低阈值（0.08）时中心（线性 luma≈0.157）应不溶，alpha 读到 {alpha_low:.3}"
    );
    assert!(
        alpha_medium < 0.1,
        "中阈值（0.5）时中心（0.157 < 0.5）应被 discard，alpha 读到 {alpha_medium:.3}"
    );
    assert!(
        cover_medium < cover_low * 7 / 10,
        "中阈值应显著切割覆盖（等高线左移）: {cover_medium} vs {cover_low}"
    );
    assert!(
        cover_heavy < cover_medium * 5 / 10,
        "高阈值应进一步切割: {cover_heavy} vs {cover_medium}"
    );
    assert!(
        alpha_heavy < 0.1,
        "高阈值（0.9）时中心应被 discard，alpha 读到 {alpha_heavy:.3}"
    );
}
