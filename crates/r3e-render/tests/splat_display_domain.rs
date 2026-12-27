//! A-1 的验收：splat 是**显示域图层**，必须在 composite 之后叠加。
//!
//! 为什么需要这一批判据：`KHR_gaussian_splatting` 的 `colorSpace` 只有
//! `srgb_rec709_display` / `lin_rec709_display`，两者都是**显示空间**的读数。
//! 如果把它们先写进场景 HDR、再跟三维几何一起过 `composite`，那么本帧的
//! `exposure` 与 `tonemap` 会把这个 splat 的亮度也乘一遍 —— 同一个 splat 在
//! 换曝光时会自己明暗变化，而它的颜色是资产给定的常量。
//!
//! 这里用**真实的 `PostFxPass`** 跑 composite（不是手算），因此判据能同时钉住：
//! 1. 曝光不同、色调映射不同时，splat 像素**逐 LSB 不变**；
//! 2. 同一帧里背景像素**必须变**（否则「不变」可能只是因为 composite 根本没生效）；
//! 3. 有分辨力：把 splat 颜色按旧顺序送进 composite 会差多少（> 0.2 的读数差）。
//!
//! 前两条走 GPU；第 3 条与结构顺序是纯 CPU / 纯文本，无 adapter 也能跑。

use r3e_core::postfx::{expose, tonemap, PostFxSettings, TonemapMode};
use r3e_core::splat::{project_splat, SplatColorSpace, SplatScreen};
use r3e_core::{Camera, Quat, Vec3};
use r3e_render::postfx::PostFxPass;
use r3e_render::splat::{SplatPass, SplatSegment};

const WIDTH: u32 = 96;
const HEIGHT: u32 = 96;
/// 判据用的**非 sRGB** LDR 格式：读回值就是 composite 的输出值，
/// 不必再反解一次传递函数（本批判的是「谁被曝光乘了」，不是编码）。
const LDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// 背景灰度：0 EV 下是 0.4，+2 EV 下会撞到 clamp 上限 1.0，两者分得开。
const SCENE_GRAY: f64 = 0.4;
const SPLAT_GRAY: f32 = 0.5;

fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()?;
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("splat-display-probe"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .ok()
}

fn camera() -> Camera {
    Camera {
        position: Vec3::new(0.0, 0.0, 5.0),
        target: Vec3::ZERO,
        aspect: WIDTH as f32 / HEIGHT as f32,
        ..Default::default()
    }
}

/// 一个盖住屏幕正中、alpha≈1 的 splat（半宽约 30 px，中心像素权重≈1）。
fn centered_splat() -> SplatScreen {
    let camera = camera();
    project_splat(
        &camera.view(),
        &camera.projection(),
        (WIDTH, HEIGHT),
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::splat(0.6),
        1.0,
        [SPLAT_GRAY; 3],
    )
    .expect("中心 splat 必须投影得出来")
}

/// 跑一帧：HDR 清成背景灰 → 真 composite → splat 叠加 → 读回。
///
/// 返回 `(中心像素, 角落像素)` 的 R 通道（8bit 归一化）。
fn frame_with(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    ev: f32,
    mode: TonemapMode,
) -> (f32, f32) {
    let mut postfx = PostFxPass::new(device, queue, LDR_FORMAT, (WIDTH, HEIGHT));
    let ldr = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("splat-display-probe-target"),
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: LDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let ldr_view = ldr.create_view(&wgpu::TextureViewDescriptor::default());

    let mut splat = SplatPass::new(device, LDR_FORMAT);
    splat.prepare(
        device,
        queue,
        (WIDTH, HEIGHT),
        &[SplatSegment {
            // 线性段：resolve 只做一次恒等搬运，读回值就是 `SPLAT_GRAY`
            color_space: SplatColorSpace::LinRec709Display,
            screens: vec![centered_splat()],
        }],
    );

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("splat-display-probe"),
    });
    // 场景 HDR 只填背景色：本判据不关心几何，只关心 composite 会不会动 splat
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("splat-display-probe-scene"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: postfx.hdr_view(),
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: SCENE_GRAY,
                    g: SCENE_GRAY,
                    b: SCENE_GRAY,
                    a: 1.0,
                }),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    postfx.bind_ao(device, 0, None);
    let settings = PostFxSettings {
        exposure: ev,
        tonemap: mode,
        ..Default::default()
    };
    postfx.render(device, queue, &mut encoder, &ldr_view, &settings);
    splat.encode(&mut encoder, &ldr_view);

    // 读回：4 字节/像素、行按 256 对齐
    let unpadded = WIDTH * 4;
    let padded =
        unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("splat-display-readback"),
        size: u64::from(padded) * u64::from(HEIGHT),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &ldr,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(HEIGHT),
            },
        },
        wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(encoder.finish()));

    let slice = buffer.slice(..);
    let (sender, receiver) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll 失败");
    receiver.recv().expect("读回回调丢失").expect("映射失败");
    let mapped = slice.get_mapped_range().expect("取映射视图失败");
    let at = |x: u32, y: u32| -> f32 {
        let row = (y * padded) as usize;
        mapped[row + (x * 4) as usize] as f32 / 255.0
    };
    let center = at(WIDTH / 2, HEIGHT / 2);
    let corner = at(0, 0);
    drop(mapped);
    buffer.unmap();
    (center, corner)
}

#[test]
fn splat_reading_survives_exposure_and_tonemap() {
    let Some((device, queue)) = headless_device() else {
        eprintln!("跳过：没有可用的 GPU adapter");
        return;
    };
    // 三档：无后处理、+2 EV、+2 EV 且 ACES。splat 的读数必须三档一致。
    let base = frame_with(&device, &queue, 0.0, TonemapMode::None);
    let mut backgrounds = vec![base.1];
    for (ev, mode) in [(2.0, TonemapMode::None), (2.0, TonemapMode::Aces)] {
        let (center, corner) = frame_with(&device, &queue, ev, mode);
        assert!(
            (center - base.0).abs() <= 2.0 / 255.0,
            "{ev} EV / {mode:?} 下 splat 读数变了：{} vs {}（说明它被 composite 曝光乘过）",
            center,
            base.0
        );
        backgrounds.push(corner);
    }
    // 对照：背景必须真的变了，否则「splat 不变」也可能只是 composite 没生效
    let hi = backgrounds.iter().copied().fold(0.0_f32, f32::max);
    let lo = backgrounds.iter().copied().fold(1.0_f32, f32::min);
    assert!(
        hi - lo > 0.2,
        "背景在三档曝光下几乎没变（{backgrounds:?}），这条判据没有分辨力"
    );
    // splat 落在中间：既不是背景色，也不是黑（证明它确实被画上去了）
    assert!(
        (base.0 - SPLAT_GRAY).abs() < 4.0 / 255.0,
        "splat 中心应为 {SPLAT_GRAY}，实际 {}",
        base.0
    );
}

/// 分辨力：如果按旧顺序让 splat 先过 composite，它会被改成多少。
///
/// 这条不依赖 GPU —— 它就是把「错的那条路」算出来，证明上面那条判据抓得住回归。
#[test]
fn going_through_composite_would_change_the_splat() {
    let color = Vec3::splat(SPLAT_GRAY);
    for (ev, mode) in [(2.0, TonemapMode::None), (2.0, TonemapMode::Aces)] {
        let wrong = tonemap(expose(color, ev), mode);
        let delta = (wrong.x - color.x).abs();
        assert!(
            delta > 0.2,
            "{ev} EV / {mode:?} 下旧顺序只差 {delta}，A-1 的判据没有分辨力"
        );
    }
}

/// 结构守卫：叠加必须排在 composite **之后**。
///
/// 这条比任何读数都硬 —— 即使将来有人把 exposure 的语义改了，
/// 「先 composite 再叠 splat」这个顺序本身才是不受曝光影响的前提。
#[test]
fn overlay_is_encoded_after_the_composite() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/renderer");
    let src = format!(
        "{}\n{}",
        std::fs::read_to_string(dir.join("frame.rs")).expect("读 frame.rs"),
        std::fs::read_to_string(dir.join("post_overlays.rs")).expect("读 post_overlays.rs")
    );
    let composite = src
        .find(".render(&self.device, &self.queue, encoder, view")
        .expect("frame.rs 里应有 composite");
    let splat = src
        .find("self.encode_splats(")
        .expect("frame.rs 里应有 splat 叠加");
    assert!(
        splat > composite,
        "splat 必须在 `postfx.render` 之后提交，否则会被曝光 / 色调映射乘掉"
    );
    // splat 的 pass 也不该再往场景 HDR 上写（那条通路是旧顺序的痕迹）
    let pass_src = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/splat_pass.rs"),
    )
    .expect("读 splat_pass.rs");
    assert!(
        !pass_src.contains("postfx.hdr_view()"),
        "splat_pass 不该再碰场景 HDR"
    );
}
