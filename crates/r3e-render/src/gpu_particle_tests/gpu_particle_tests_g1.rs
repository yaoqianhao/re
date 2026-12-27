use super::*;

#[test]
fn sprite_shader_validates() {
    let module = naga::front::wgsl::parse_str(include_str!("../gpu_particle.wgsl")).unwrap();
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap();
}

#[test]
fn b3_shader_has_noise_pulse_and_anim_uniforms() {
    let src = include_str!("../gpu_particle.wgsl");
    // NoiseCarved 分支 + 呼吸脉动 + 时间 varying + B3 uniform 字段齐全。
    for token in [
        "fog_mode == 8u",
        "fog_noise_alpha",
        "fog_pulse_brightness",
        "fog4: vec4<f32>",
        "anim: vec4<f32>",
        "@location(4) age: f32",
    ] {
        assert!(src.contains(token), "WGSL 缺少 B3 标记: {token}");
    }
    // DrawParams 布局仍满足 16 字节对齐。
    assert_eq!(std::mem::size_of::<DrawParams>() % 16, 0);
}

#[test]
fn b4_shader_has_lighting_uniforms_and_apply() {
    let src = include_str!("../gpu_particle.wgsl");
    // 受光函数 + 两个新 uniform + 乘进 rgb（不进 alpha）。
    for token in [
        "fn fog_lighting_rgb",
        "light: vec4<f32>",
        "light_tint: vec4<f32>",
        "* pulse * lighting",
    ] {
        assert!(src.contains(token), "WGSL 缺少 B4 标记: {token}");
    }
    // 受光只出现在 rgb 行，alpha 行不得包含 lighting。
    let alpha_line = src
        .lines()
        .find(|l| l.contains("input.color.a * params.tint.a"));
    assert!(alpha_line.is_some(), "未找到 alpha 组合行");
    assert!(
        !alpha_line.unwrap().contains("lighting"),
        "受光不得调制 alpha"
    );
    assert_eq!(std::mem::size_of::<DrawParams>() % 16, 0);
}

#[test]
fn b6_shader_has_shadow_map_uniforms_and_alpha_apply() {
    let src = include_str!("../gpu_particle.wgsl");
    for token in [
        "@group(0) @binding(7) var fog_shadow_map: texture_depth_2d_array",
        "sampler_comparison",
        "fn fog_shadow_alpha",
        "fn fog_shadow_visibility",
        "fog_shadow_visibility(input.world_position)",
        "@location(5) world_position: vec3<f32>",
    ] {
        assert!(src.contains(token), "WGSL 缺少 B6 阴影标记: {token}");
    }
    // 阴影只出现在 alpha 行，rgb 行不得包含 shadow。
    let rgb_line = src.lines().find(|l| l.contains("* pulse * lighting"));
    assert!(rgb_line.is_some(), "未找到 rgb 组合行");
    assert!(!rgb_line.unwrap().contains("shadow"), "阴影不得调制 rgb");
    let alpha_block = src.lines().find(|l| l.contains("* distance_fade * shadow"));
    assert!(alpha_block.is_some(), "阴影必须乘进 alpha");
    assert_eq!(std::mem::size_of::<DrawParams>() % 16, 0);
}

#[test]
fn b6_shader_has_fog_volume_uniform_and_particle_apply() {
    let src = include_str!("../gpu_particle.wgsl");
    for token in [
        "@group(0) @binding(10) var<uniform> fog_volume_uniform: FogVolumeUniform",
        "struct FogVolumeUniform",
        "fn fog_volume_one",
        "fn fog_volume_at",
        "let fog_volume = fog_volume_at(input.world_position)",
        "mix(rgb_base, fog_volume.rgb, fog_volume.w * 0.85)",
        "* shadow * volume_alpha",
    ] {
        assert!(src.contains(token), "WGSL 缺少 B6 体积标记: {token}");
    }
    assert_eq!(std::mem::size_of::<FogVolumeUniform>(), 208);
}

#[test]
fn b7b_shader_has_gobo_projection_and_rgb_only_apply() {
    let src = include_str!("../gpu_particle.wgsl");
    for token in [
        "gobo: vec4<f32>",
        "fn fog_gobo_pattern",
        "fn fog_gobo_rgb",
        "fn fog_gobo_light_uv",
        "fog_shadow.light_view_proj[0]",
        "params.gobo.x > 0.0",
        "* lighting * gobo_rgb",
    ] {
        assert!(src.contains(token), "WGSL 缺少 B7b gobo 标记: {token}");
    }
    // gobo 只出现在 rgb 行，alpha 行不得包含 gobo。
    let rgb_line = src.lines().find(|l| l.contains("* lighting * gobo_rgb"));
    assert!(rgb_line.is_some(), "未找到带 gobo 的 rgb 组合行");
    let alpha_block = src.lines().find(|l| l.contains("* distance_fade * shadow"));
    assert!(alpha_block.is_some(), "未找到 alpha 组合行");
    assert!(
        !alpha_block.unwrap().contains("gobo"),
        "gobo 不得调制 alpha"
    );
    assert_eq!(std::mem::size_of::<DrawParams>() % 16, 0);
}

#[test]
fn b12_shader_has_density_budget_and_overlap_suppression() {
    let src = include_str!("../gpu_particle.wgsl");
    for token in [
        "density: vec4<f32>",
        "fn fog_density_alpha(alpha: f32, density: f32, suppression: f32) -> f32",
        "let raw = clamp(alpha, 0.0, 1.0) * max(density, 0.0);",
        "return clamp(raw / (1.0 + s * raw), 0.0, 1.0);",
        "fog_density_alpha(base_alpha, params.density.x, params.density.y)",
    ] {
        assert!(src.contains(token), "WGSL 缺少 B12 密度预算标记: {token}");
    }
    // 公式必须作用在最终 alpha 上，不能误挂到 rgb。
    let alpha_line = src
        .lines()
        .find(|l| l.contains("fog_density_alpha(base_alpha"))
        .expect("alpha 应用行");
    assert!(!alpha_line.contains("rgb"), "密度预算不得调制 RGB");
    assert_eq!(std::mem::size_of::<DrawParams>() % 16, 0);
    // 与 core 同源数值：默认恒等、高密无抑制饱和、带抑制回落。
    assert_eq!(particle_core::fog_density_alpha(0.4, 1.0, 0.0), 0.4);
    assert_eq!(particle_core::fog_density_alpha(0.8, 2.5, 0.0), 1.0);
    assert!(particle_core::fog_density_alpha(0.4, 2.5, 0.8) < 1.0);
}

#[test]
fn blend_mode_parsing_accepts_supported_and_rejects_unsupported() {
    assert_eq!(ParticleBlend::from_str("alpha"), Ok(ParticleBlend::Alpha));
    assert_eq!(
        ParticleBlend::from_str("Additive"),
        Ok(ParticleBlend::Additive)
    );
    assert_eq!(
        ParticleBlend::from_str("premultiplied_alpha"),
        Ok(ParticleBlend::Premultiplied)
    );
    assert_eq!(
        ParticleBlend::from_str("premultiplied"),
        Ok(ParticleBlend::Premultiplied)
    );
    assert!(ParticleBlend::from_str("multiply").is_err());
}

#[test]
#[ignore = "requires a wgpu-capable GPU"]
fn instances_remain_independent_across_pause_reset_and_removal() {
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
    let (_depth_tex, depth_view) = crate::renderer::create_depth_target(&device, 64, 64);
    let mut effect = EffectAsset::default();
    effect.emitters[0].capacity = 32;
    let effect = Arc::new(effect);
    let frame = |id, generation, dt, rate| GpuParticleFrame {
        id,
        generation,
        dt,
        time: 0.0,
        effect: Arc::clone(&effect),
        schedules: vec![GpuEmitterSchedule {
            emitter_index: 0,
            rate,
            burst_count: 0,
        }],
        transform: glam::Mat4::IDENTITY,
        visible: true,
        channels: Vec::new(),
    };
    let step = |pass: &mut GpuParticlePass, frames: Vec<GpuParticleFrame>| {
        assert!(pass.set_frames(&device, frames).is_empty());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        assert!(pass
            .encode(
                &device,
                &queue,
                &mut encoder,
                &Camera::default(),
                &depth_view,
                &crate::view::ViewFilter::default(),
            )
            .is_empty());
        let ids: Vec<_> = pass.instances.keys().copied().collect();
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu-particle-instance-test"),
            size: (ids.len() * 16) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        for (index, id) in ids.iter().enumerate() {
            encoder.copy_buffer_to_buffer(
                pass.instances[id].simulator.draw_buffer(),
                0,
                &readback,
                (index * 16) as u64,
                16,
            );
        }
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                sender.send(result).unwrap()
            });
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        receiver.recv().unwrap().unwrap();
        let data = readback.slice(..).get_mapped_range().unwrap();
        ids.iter()
            .enumerate()
            .map(|(index, id)| {
                let offset = index * 16 + 4;
                (
                    *id,
                    bytemuck::pod_read_unaligned::<u32>(&data[offset..offset + 4]),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        step(
            &mut pass,
            vec![frame(1, 0, Some(0.1), 10.0), frame(2, 0, Some(0.1), 20.0)]
        ),
        vec![(1, 1), (2, 2)]
    );
    assert_eq!(
        step(
            &mut pass,
            vec![frame(1, 0, None, 10.0), frame(2, 0, Some(0.1), 20.0)]
        ),
        vec![(1, 1), (2, 4)]
    );
    assert_eq!(
        step(
            &mut pass,
            vec![frame(1, 1, None, 10.0), frame(2, 0, None, 20.0)]
        ),
        vec![(1, 0), (2, 4)]
    );
    assert_eq!(
        step(&mut pass, vec![frame(1, 1, Some(0.1), 10.0)]),
        vec![(1, 1)]
    );
}

#[test]
#[ignore = "requires a wgpu-capable GPU"]
fn sprite_material_soft_particle_and_missing_texture_errors() {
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
    let (_depth_tex, depth_view) = crate::renderer::create_depth_target(&device, 64, 64);

    let mut effect = EffectAsset::default();
    effect.emitters[0].capacity = 16;
    effect.emitters[0].renderers[0].sprite_material = Some(particle_core::MaterialAsset {
        texture_path: None,
        tint: [1.0, 0.8, 0.4, 1.0],
        blend_mode: "additive".to_owned(),
        soft_particle: true,
        fog_mode: FogMode::Soft,
        fog_axis: [0.0, 1.0],
        fog_aspect: 1.0,
        fog_inner_radius: 0.5,
        fog_exponent: 2.0,
        distance_fade: [0.0, 0.0],
        fog_bottom: 0.0,
        fog_top: 3.0,
        fog_feather: 0.35,
        fog_cone_angle: 30.0,
        fog_noise_scale: 4.0,
        fog_noise_strength: 0.6,
        fog_pulse_amplitude: 0.0,
        fog_pulse_frequency: 1.0,
        fog_pulse_speed: 1.0,
        fog_light_dir: [0.0, 0.0, 1.0],
        fog_light_color: [1.0, 1.0, 1.0],
        fog_light_strength: 0.0,
        fog_light_ambient: 1.0,
        fog_shadow_strength: 0.0,
        fog_gobo_strength: 0.0,
        fog_gobo_scale: 3.0,
        fog_gobo_scroll: [0.0, 0.0],
        fog_density: 1.0,
        fog_overlap_suppression: 0.0,
        emissive_intensity: 3.0,
        soft_distance: 0.75,
        sub_uv_tiles: [2, 2],
        uv_scroll: [0.1, 0.0],
        dissolve_amount: 0.2,
        dissolve_edge: 0.05,
    });
    let frame_ok = GpuParticleFrame {
        id: 1,
        generation: 0,
        effect: Arc::new(effect),
        schedules: vec![GpuEmitterSchedule {
            emitter_index: 0,
            rate: 10.0,
            burst_count: 0,
        }],
        dt: Some(0.1),
        time: 0.0,
        transform: glam::Mat4::IDENTITY,
        visible: true,
        channels: Vec::new(),
    };

    let mut bad_tex = EffectAsset::default();
    bad_tex.emitters[0].capacity = 16;
    bad_tex.emitters[0].renderers[0].sprite_material = Some(particle_core::MaterialAsset {
        texture_path: Some("nonexistent/missing.png".to_owned()),
        ..Default::default()
    });
    let frame_bad_tex = GpuParticleFrame {
        id: 2,
        generation: 0,
        effect: Arc::new(bad_tex),
        schedules: vec![GpuEmitterSchedule {
            emitter_index: 0,
            rate: 10.0,
            burst_count: 0,
        }],
        dt: Some(0.1),
        time: 0.0,
        transform: glam::Mat4::IDENTITY,
        visible: true,
        channels: Vec::new(),
    };

    let mut bad_blend = EffectAsset::default();
    bad_blend.emitters[0].capacity = 16;
    bad_blend.emitters[0].renderers[0].sprite_material = Some(particle_core::MaterialAsset {
        blend_mode: "multiply".to_owned(),
        ..Default::default()
    });
    let frame_bad_blend = GpuParticleFrame {
        id: 3,
        generation: 0,
        effect: Arc::new(bad_blend),
        schedules: vec![GpuEmitterSchedule {
            emitter_index: 0,
            rate: 10.0,
            burst_count: 0,
        }],
        dt: Some(0.1),
        time: 0.0,
        transform: glam::Mat4::IDENTITY,
        visible: true,
        channels: Vec::new(),
    };

    assert!(pass
        .set_frames(&device, vec![frame_ok, frame_bad_tex, frame_bad_blend])
        .is_empty());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let errors = pass.encode(
        &device,
        &queue,
        &mut encoder,
        &Camera::default(),
        &depth_view,
        &crate::view::ViewFilter::default(),
    );
    assert_eq!(errors.len(), 2);
    assert_eq!(errors[0].0, 2);
    assert!(errors[0].1.contains("texture"));
    assert_eq!(errors[1].0, 3);
    assert!(errors[1].1.contains("blend_mode"));
    assert_eq!(pass.instances[&1].draws.len(), 1);
    assert_eq!(pass.instances[&1].draws[0].blend, ParticleBlend::Additive);
}
