//! 多视图/分屏真实 GPU 冒烟：左右分屏各有自己的频道掩码与视口。
//!
//! 场景只放一个 `"red"` 频道的立方体；左视图看 `"red"`、右视图看 `"blue"`。
//! 期望：两个视图都走完整独立链路（无 wgpu 校验错误）、逐视图统计隔离
//! （左 1 个可见物体 / 右 0 个），且合成后的左半屏中心有几何、右半屏只有清屏色。
//! 无可用适配器时直接返回（与其它 GPU 探针测试一致）。

use r3e_core::{Camera, ObjectDesc, Scene, Vec3, Vec4};
use r3e_render::{gfx, RenderView, Renderer, Viewport};

fn headless_device() -> Option<(wgpu::Device, wgpu::Queue, wgpu::Adapter)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("multi-view-probe"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .ok()?;
    Some((device, queue, adapter))
}

#[test]
fn split_screen_per_view_channel_filtering_renders_isolated_viewports() {
    let Some((device, queue, adapter)) = headless_device() else {
        return;
    };
    let size = (64u32, 32u32);
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = Renderer::new_offscreen(
        device.clone(),
        queue.clone(),
        gfx::info_from_adapter(&adapter),
        format,
        size,
    );

    let mut scene = Scene::new();
    scene.camera = Camera {
        position: Vec3::new(0.0, 0.0, 3.0),
        target: Vec3::ZERO,
        aspect: 1.0,
        ..Default::default()
    };
    scene.background = Vec4::new(0.0, 0.0, 0.0, 1.0);
    scene.light.channels = vec!["*".to_string()];
    scene.light.intensity = 3.0;
    scene.light.ambient = Vec3::splat(0.4);
    scene.light.shadow.enabled = false;
    let id = scene
        .spawn(ObjectDesc {
            name: "red_cube".to_string(),
            channels: Some(vec!["red".to_string()]),
            ..Default::default()
        })
        .expect("spawn");
    scene.get_mut(id).expect("node").mesh = Default::default();
    scene.update_world_transforms();

    let reg = scene.channel_registry();
    let cam = scene.camera;
    let left = RenderView::new(cam, reg.mask_of("red")).with_viewport(Viewport::left_half());
    let right = RenderView::new(cam, reg.mask_of("blue")).with_viewport(Viewport::right_half());
    renderer.set_views(vec![left, right]);
    assert_eq!(renderer.views().len(), 2);

    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("multi-view-target"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
    renderer.render_to_texture(&scene, &target_view);

    let stats = renderer.view_stats();
    assert_eq!(stats.len(), 2, "逐视图统计应与 views 对齐");
    assert_eq!(stats[0].visible_objects, 1, "左视图只看到 red 立方体");
    assert_eq!(
        stats[1].visible_objects, 0,
        "右视图 blue 频道看不到 red 物体"
    );
    assert_ne!(stats[0].view_channels, stats[1].view_channels);

    let row = size.0 * 4;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("multi-view-readback"),
        size: (row * size.1) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(size.1),
            },
        },
        wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(enc.finish()));
    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let pixels = slice.get_mapped_range().unwrap().to_vec();
    readback.unmap();

    let luma_at = |x: u32, y: u32| -> u32 {
        let i = (y * row + x * 4) as usize;
        pixels[i] as u32 + pixels[i + 1] as u32 + pixels[i + 2] as u32
    };
    // 每个半屏中心（渲染目标全尺寸缩放进各自视口）：左半有立方体、右半只有清屏。
    let left_center = luma_at(size.0 / 4, size.1 / 2);
    let right_center = luma_at(size.0 * 3 / 4, size.1 / 2);
    assert!(
        left_center > 30,
        "左半屏中心应绘制出 red 立方体，实际亮度 {left_center}"
    );
    assert!(
        right_center < 12,
        "右半屏中心应保持清屏色（blue 频道无物体），实际亮度 {right_center}"
    );
}
