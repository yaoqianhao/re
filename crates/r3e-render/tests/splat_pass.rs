//! B8 的像素判据：对着**真实 device**（headless，无窗口）画 splat 再读回。
//!
//! 四件事只能在这里验：
//! 1. 椭圆真的落在 CPU 算出来的位置与尺寸上（包围盒中心 ≤1.5 px、边长 ±6%）；
//! 2. 3σ 之外**逐字节等于背景**（quad 再大也不会漏出高斯尾巴）；
//! 3. 重叠区的颜色等于手算的预乘前向合成 `C = Σ c_i·α_i·Π_{j<i}(1−α_j)`；
//! 4. `srgb_rec709_display` 是**先混合、后解码**（规范 MUST），
//!    与「先解码、后混合」在同样的数据上必须给出明显不同的读数。
//!
//! 没有 adapter 的机器（CI 无 GPU）整组跳过 —— 与 `god_rays_pass.rs` 同口径。

use r3e_core::splat::{
    project_splat, srgb_to_linear, SplatColorSpace, SplatScreen, SPLAT_CUTOFF_WEIGHT,
};
use r3e_core::{Camera, Quat, Vec3};
use r3e_render::postfx::HDR_FORMAT;
use r3e_render::splat::{SplatPass, SplatSegment};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 160;

fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()?;
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("splat-probe-device"),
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

fn screen_of(position: Vec3, scale: f32, opacity: f32, color: [f32; 3]) -> SplatScreen {
    let camera = camera();
    project_splat(
        &camera.view(),
        &camera.projection(),
        (WIDTH, HEIGHT),
        position,
        Quat::IDENTITY,
        Vec3::splat(scale),
        opacity,
        color,
    )
    .expect("判据里的 splat 都该投影得出来")
}

/// 一帧的读回结果（RGBA32Float 语义，从 f16 解出来）。
struct Frame {
    pixels: Vec<[f32; 4]>,
}

impl Frame {
    fn at(&self, x: u32, y: u32) -> [f32; 4] {
        self.pixels[(y * WIDTH + x) as usize]
    }
}

/// 清成透明黑 → 跑 splat pass（含 resolve）→ 读回。
fn render(device: &wgpu::Device, queue: &wgpu::Queue, screens: &[SplatScreen]) -> Frame {
    render_segments(
        device,
        queue,
        &[SplatSegment {
            // 判据里的解析参考直接拿 `SplatScreen::color` 当「合成后的颜色」，
            // 所以这组必须是线性空间 —— 那样 resolve 只做一次恒等搬运。
            color_space: SplatColorSpace::LinRec709Display,
            screens: screens.to_vec(),
        }],
    )
}

/// 同 [`render`]，但分段与颜色空间由调用方给。
fn render_segments(device: &wgpu::Device, queue: &wgpu::Queue, segments: &[SplatSegment]) -> Frame {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("splat-probe-target"),
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

    // overlay 的目标就是判据要读回的那张 HDR 纹理：生产环境传 `config.format`
    // （surface / 截图离屏），判据里没有 surface，用同一张 HDR 代替即可。
    let mut pass = SplatPass::new(device, HDR_FORMAT);
    pass.prepare(device, queue, (WIDTH, HEIGHT), segments);

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("splat-probe"),
    });
    // 先清成 (0,0,0,0)：本 pass 用的是 LoadOp::Load，不清的话读回的是未初始化内存
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("splat-probe-clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.encode(&mut encoder, &view);

    let bytes_per_pixel = 8u32; // Rgba16Float
    let unpadded = WIDTH * bytes_per_pixel;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded = unpadded.div_ceil(align) * align;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("splat-probe-readback"),
        size: u64::from(padded) * u64::from(HEIGHT),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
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
    let mut pixels = Vec::with_capacity((WIDTH * HEIGHT) as usize);
    for y in 0..HEIGHT {
        let row = (y * padded) as usize;
        for x in 0..WIDTH {
            let base = row + (x * bytes_per_pixel) as usize;
            let mut px = [0.0_f32; 4];
            for (channel, value) in px.iter_mut().enumerate() {
                let bits = u16::from_le_bytes([
                    mapped[base + channel * 2],
                    mapped[base + channel * 2 + 1],
                ]);
                *value = r3e_render::envprobe::f16_to_f32(bits);
            }
            pixels.push(px);
        }
    }
    drop(mapped);
    buffer.unmap();
    Frame { pixels }
}

/// 解析参考：前向合成（over）。画序是**远→近**，所以从最后画的（最近的）往回走，
/// 每层贡献都被「更近的那些」的透射积 `Π(1−α)` 衰减 —— 这与管线状态
/// `src = One, dst = OneMinusSrcAlpha` 在画序上累加出来的结果逐项相同。
fn reference_color(screens: &[SplatScreen], px: f32, py: f32) -> [f32; 3] {
    let mut color = [0.0_f32; 3];
    let mut transmittance = 1.0_f32;
    for screen in screens.iter().rev() {
        let weight = screen.weight_at(px - screen.center[0], py - screen.center[1]);
        if weight < SPLAT_CUTOFF_WEIGHT {
            continue;
        }
        let alpha = (screen.alpha * weight).clamp(0.0, 1.0);
        for (channel, value) in color.iter_mut().enumerate() {
            *value += screen.color[channel] * alpha * transmittance;
        }
        transmittance *= 1.0 - alpha;
    }
    color
}

#[test]
fn splat_lands_on_the_cpu_geometry_and_stops_at_three_sigma() {
    let Some((device, queue)) = headless_device() else {
        eprintln!("跳过：没有可用的 GPU adapter");
        return;
    };
    let screen = screen_of(Vec3::ZERO, 0.2, 1.0, [1.0, 0.0, 0.0]);
    let frame = render(&device, &queue, std::slice::from_ref(&screen));

    // 覆盖范围 = alpha > 0 的像素（背景已被清成 0）
    let (mut x0, mut y0, mut x1, mut y1) = (WIDTH, HEIGHT, 0u32, 0u32);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            if frame.at(x, y)[3] > 0.0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    assert!(x1 >= x0 && y1 >= y0, "一个像素都没画出来");

    // 包围盒中心 ≈ CPU 给的椭圆中心（像素的离散化 + 半个像素相位，容许 1.5 px）
    let measured_center = [
        (x0 as f32 + x1 as f32 + 1.0) * 0.5,
        (y0 as f32 + y1 as f32 + 1.0) * 0.5,
    ];
    assert!(
        (measured_center[0] - screen.center[0]).abs() <= 1.5
            && (measured_center[1] - screen.center[1]).abs() <= 1.5,
        "包围盒中心 {:?} 与 CPU 中心 {:?} 差超过 1.5 px",
        measured_center,
        screen.center
    );

    // 边长 ≈ 2 × 3σ 半边（只差边缘像素的圆整）
    let measured_extent = (x1 - x0 + 1) as f32;
    let expected_extent = 2.0 * screen.half_extent;
    assert!(
        (measured_extent - expected_extent).abs() <= expected_extent * 0.06,
        "边长应为 {expected_extent}，实际 {measured_extent}"
    );

    // 3σ 之外逐字节等于背景：角落与「中心 + 1.5 倍半边」两处都必须严格是 0
    assert_eq!(frame.at(0, 0), [0.0, 0.0, 0.0, 0.0], "角落应保持清屏值");
    let outside_x = (screen.center[0] + screen.half_extent * 1.5) as u32;
    let outside_y = screen.center[1] as u32;
    if outside_x < WIDTH {
        assert_eq!(
            frame.at(outside_x, outside_y),
            [0.0, 0.0, 0.0, 0.0],
            "3σ 之外不该有高斯尾巴"
        );
    }
}

/// 重叠区：颜色必须等于**按绘制顺序**手算的前向合成值；把两条对调后必须改变。
#[test]
fn premultiplied_compositing_follows_the_draw_order() {
    let Some((device, queue)) = headless_device() else {
        eprintln!("跳过：没有可用的 GPU adapter");
        return;
    };
    let far = screen_of(Vec3::new(0.0, 0.0, -1.0), 0.3, 0.5, [1.0, 0.0, 0.0]);
    let near = screen_of(Vec3::ZERO, 0.3, 0.5, [0.0, 1.0, 0.0]);

    // 顺序 A：远（红）先画、近（绿）后画
    let order_a = vec![far, near];
    let frame_a = render(&device, &queue, &order_a);
    // 顺序 B：对调（模拟排序反了）
    let order_b = vec![near, far];
    let frame_b = render(&device, &queue, &order_b);

    let px = 80.0_f32;
    let py = 80.0_f32;
    let expected_a = reference_color(&order_a, px, py);
    let expected_b = reference_color(&order_b, px, py);
    assert!(
        (expected_a[0] - expected_b[0]).abs() > 0.02
            || (expected_a[2] - expected_b[2]).abs() > 0.02,
        "两条顺序的手算值必须不同，否则这条判据没有分辨力：{expected_a:?} / {expected_b:?}"
    );

    let measured_a = frame_a.at(px as u32, py as u32);
    let measured_b = frame_b.at(px as u32, py as u32);
    for (channel, expected) in expected_a.iter().enumerate() {
        assert!(
            (measured_a[channel] - expected).abs() < 0.02,
            "顺序 A 的第 {channel} 通道应为 {expected}，实际 {}（f16 量化 + 半像素相位）",
            measured_a[channel]
        );
    }
    for (channel, expected) in expected_b.iter().enumerate() {
        assert!(
            (measured_b[channel] - expected).abs() < 0.02,
            "顺序 B 的第 {channel} 通道应为 {expected}，实际 {}",
            measured_b[channel]
        );
    }
    // 两条顺序的读数本身必须不同 —— 「画出来了」判不出顺序
    assert!(
        (measured_a[0] - measured_b[0]).abs() > 0.02,
        "对调顺序后红色通道应改变，实际 {} vs {}",
        measured_a[0],
        measured_b[0]
    );
}

#[test]
fn empty_batch_keeps_the_target_untouched() {
    let Some((device, queue)) = headless_device() else {
        eprintln!("跳过：没有可用的 GPU adapter");
        return;
    };
    let frame = render(&device, &queue, &[]);
    assert!(
        frame.pixels.iter().all(|px| *px == [0.0; 4]),
        "空表时不该产生任何绘制"
    );
}

/// 规范 MUST：alpha 混合必须发生在任何传递函数转换之前。
///
/// 两条重合的 splat（远 0.05、近 0.95，各 α=0.5），同一份数据跑两种 `colorSpace`：
///
/// - **先混合后解码**（本实现的 sRGB 组）：显示域合成 → 解码 → 乘累计 alpha；
/// - **线性组**：颜色本来就是线性，合成结果不动。
///
/// 两者读数必须明显不同，且本实现的 sRGB 读数必须**离「逐 splat 先解码再混合」
/// 那种错误实现的值更远**。特意不用纯黑 / 纯白：`0` 与 `1` 是 sRGB 曲线的
/// 不动点，用端点会让「先解码」与「后解码」算出同一个数，判据就没有分辨力了。
#[test]
fn srgb_blends_before_decoding() {
    let Some((device, queue)) = headless_device() else {
        eprintln!("跳过：没有可用的 GPU adapter");
        return;
    };
    let far = screen_of(Vec3::new(0.0, 0.0, -1.0), 0.3, 0.5, [0.05; 3]);
    let near = screen_of(Vec3::ZERO, 0.3, 0.5, [0.95; 3]);

    // 像素 (80,80) 的中心是 (80.5, 80.5)，所以相对椭圆中心的偏移是 (0.5, 0.5)
    let a_far = (0.5 * far.weight_at(0.5, 0.5)).clamp(0.0, 1.0);
    let a_near = (0.5 * near.weight_at(0.5, 0.5)).clamp(0.0, 1.0);
    // over 是「后画的在上面」：远的贡献被近的 alpha 衰减，近的贡献不衰减
    let acc = 0.05 * a_far * (1.0 - a_near) + 0.95 * a_near;
    let total = a_far + a_near * (1.0 - a_far);
    let composed = acc / total;

    let srgb = render_segments(
        &device,
        &queue,
        &[SplatSegment {
            color_space: SplatColorSpace::SrgbRec709Display,
            screens: vec![far, near],
        }],
    );
    let lin = render_segments(
        &device,
        &queue,
        &[SplatSegment {
            color_space: SplatColorSpace::LinRec709Display,
            screens: vec![far, near],
        }],
    );

    let srgb_read = srgb.at(80, 80)[0];
    let lin_read = lin.at(80, 80)[0];
    // 线性组：合成结果就是累计的预乘 rgb
    assert!(
        (lin_read - acc).abs() < 0.02,
        "线性组应为累计预乘值 {acc}，实际 {lin_read}"
    );
    // sRGB 组：先合成出显示域颜色，再解码，最后乘回 alpha
    let expected_srgb = srgb_to_linear(composed) * total;
    assert!(
        (srgb_read - expected_srgb).abs() < 0.02,
        "sRGB 组应为 {expected_srgb}（先混合后解码），实际 {srgb_read}"
    );
    // 两种 colorSpace 在同一份数据上必须给出明显不同的读数
    assert!(
        (srgb_read - lin_read).abs() > 0.1,
        "两种 colorSpace 读数太接近：{srgb_read} vs {lin_read}"
    );
    // 分辨力：与「逐 splat 先解码再混合」会得到的值（也就是线性组那一支）拉开距离
    assert!(
        (srgb_read - acc).abs() > 0.1,
        "与错误实现的读数太接近，判据没有分辨力：{srgb_read} vs {acc}"
    );
}

/// 跨 `colorSpace` 的顺序：近的 splat 必须盖住远的，**哪怕两者空间不同**。
///
/// 早先的实现按空间归并（Lin 一组、Srgb 一组），组间顺序与深度无关，于是
/// 「Lin 近 / Srgb 中 / Lin 远」这种交错会画出：Lin 组整体先画 → Srgb 组后画 →
/// 中间那层盖住了最近那层。现在按全局远→近序列切成**连续段**，段间 over 的顺序
/// 就是深度顺序，三段（AB A）各段都正确。
///
/// 数值上：三层都是 α≈1（中心处），所以读数就是**最上那层的颜色**。
/// 正确 → `0.25`（最近的 Lin）；按空间归并 → `srgb_to_linear(0.2) ≈ 0.0331`。
#[test]
fn nearer_splat_wins_across_color_spaces() {
    let Some((device, queue)) = headless_device() else {
        eprintln!("跳过：没有可用的 GPU adapter");
        return;
    };
    let far_lin = screen_of(Vec3::new(0.0, 0.0, -4.0), 0.6, 1.0, [0.9; 3]);
    let mid_srgb = screen_of(Vec3::new(0.0, 0.0, -2.0), 0.6, 1.0, [0.2; 3]);
    let near_lin = screen_of(Vec3::ZERO, 0.6, 1.0, [0.25; 3]);

    // 段的先后就是全局远→近顺序：Lin(远) → Srgb(中) → Lin(近)
    let frame = render_segments(
        &device,
        &queue,
        &[
            SplatSegment {
                color_space: SplatColorSpace::LinRec709Display,
                screens: vec![far_lin],
            },
            SplatSegment {
                color_space: SplatColorSpace::SrgbRec709Display,
                screens: vec![mid_srgb],
            },
            SplatSegment {
                color_space: SplatColorSpace::LinRec709Display,
                screens: vec![near_lin],
            },
        ],
    );
    let center = frame.at(80, 80)[0];
    assert!(
        (center - 0.25).abs() < 0.02,
        "最近的 Lin splat 必须盖住中间那层 Srgb：期望 0.25，实际 {center}"
    );
    // 分辨力：按空间归并时最近那层会被中间层盖住，读数落到解码后的 0.2
    let grouped = srgb_to_linear(0.2);
    assert!(
        (center - grouped).abs() > 0.15,
        "读数与「按空间归并」的结果太接近，判据没有分辨力：{center} vs {grouped}"
    );
    // 三段里只有一段是 sRGB，解码只该发生在那一段上：另两段是线性，不该被再解一次
    assert!(
        (frame.at(0, 0)[0] - 0.0).abs() < 1e-6,
        "3σ 之外必须仍是清屏值，多于一段时也不该漏出尾巴"
    );
}
