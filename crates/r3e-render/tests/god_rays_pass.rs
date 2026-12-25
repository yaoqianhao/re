//! B8 God Rays 的真实 wgpu device 探针（无窗口 headless）。
//!
//! 验证三件事：
//! 1. `GodRaysPass::new` 能在 headless device 上建出两条管线 + 三张纹理 + 全部绑定组；
//! 2. 开启态提交两个 pass，统计与设置如实回报；
//! 3. 关闭态零命令（无 pass），且 `applied` 归一为缺省强度 0。
//!
//! 数值正确性由 `god_rays_shader.rs` 的 CPU/WGSL 契约与截图统计覆盖，这里只钉 GPU 资源链路。

use r3e_core::GodRaysSettings;
use r3e_render::god_rays::{GodRaysPass, GodRaysStats, GODRAYS_PASSES_PER_FRAME};

fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("god-rays-probe-device"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .ok()?;
    Some((device, queue))
}

fn make_targets(device: &wgpu::Device, w: u32, h: u32) -> (wgpu::TextureView, wgpu::TextureView) {
    let hdr = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("probe-hdr"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: r3e_render::postfx::HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("probe-depth"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    (
        hdr.create_view(&wgpu::TextureViewDescriptor::default()),
        depth.create_view(&wgpu::TextureViewDescriptor::default()),
    )
}

#[test]
fn god_rays_pass_enables_and_disables_on_real_device() {
    let Some((device, queue)) = headless_device() else {
        eprintln!("跳过：无可用 headless wgpu device");
        return;
    };
    let size = (128u32, 96u32);
    let (hdr_view, depth_view) = make_targets(&device, size.0, size.1);
    let mut pass = GodRaysPass::new(&device, &queue, size, &hdr_view, &depth_view);

    // 关闭态：`None` 与强度 0 都不提交命令，统计恒等
    let mut encoder = device.create_command_encoder(&Default::default());
    pass.render(
        &device,
        &queue,
        &mut encoder,
        &hdr_view,
        None,
        [0.5, 0.2],
        16.0 / 9.0,
    );
    assert_eq!(pass.stats(), GodRaysStats::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    pass.render(
        &device,
        &queue,
        &mut encoder,
        &hdr_view,
        Some(&GodRaysSettings::default()),
        [0.5, 0.2],
        16.0 / 9.0,
    );
    assert_eq!(pass.stats(), GodRaysStats::default());
    assert_eq!(pass.applied(), GodRaysSettings::default());

    // 开启态：两个 pass，分辨率半尺寸，采样数如实回报
    let settings = GodRaysSettings {
        intensity: 0.6,
        samples: 24,
        ..Default::default()
    };
    let mut encoder = device.create_command_encoder(&Default::default());
    pass.render(
        &device,
        &queue,
        &mut encoder,
        &hdr_view,
        Some(&settings),
        [0.5, 0.2],
        16.0 / 9.0,
    );
    let stats = pass.stats();
    assert!(stats.enabled);
    assert_eq!(stats.passes, GODRAYS_PASSES_PER_FRAME);
    assert_eq!(stats.size, (64, 48));
    assert_eq!(stats.samples, 24);
    assert_eq!(pass.applied().intensity, 0.6);
    // 真的把命令提交给 GPU，让 naga/wgpu 校验绑定组与管线一致性
    queue.submit(Some(encoder.finish()));
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("GPU 应能完成 god rays 命令");
}
