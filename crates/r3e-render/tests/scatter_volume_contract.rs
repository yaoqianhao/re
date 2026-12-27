//! C-4 `KHR_materials_scatter` 体积模式屏幕空间扩散 pass 的**真实 device 探针**
//!（无窗口 headless，仿 `god_rays_pass.rs`）。
//!
//! 验证四件事：
//! 1. `ScatterPass::new` 能在 headless device 上建出管线 + LUT/深度纹理 + 绑定组
//!    （`scatter.wgsl` 经 naga 校验可编译，判据 8）；
//! 2. `render` 开启态提交一个卷积 pass，统计如实回报；
//! 3. 关闭态（半径 0）零命令且统计归零（零迁移判据 2 的 pass 侧锚点）；
//! 4. 源码契约：`frame.rs` 只在 `has_scatter` 时编排 LUT pre-pass；非散射材质
//!    由 `SCATTER_FS` 位过滤；卷积半径 = attenuationDistance × scatterStrength。

use r3e_core::Camera;
use r3e_render::scatter_pass::{ScatterPass, ScatterStats};

const FRAME: &str = include_str!("../src/renderer/frame.rs");
const POST: &str = include_str!("../src/renderer/post_overlays.rs");
const PASS: &str = include_str!("../src/renderer/pass.rs");
const MESH_CACHE: &str = include_str!("../src/renderer/mesh_cache.rs");
const WGSL: &str = include_str!("../src/scatter.wgsl");

fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("scatter-probe-device"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .ok()?;
    Some((device, queue))
}

fn make_hdr_view(device: &wgpu::Device, w: u32, h: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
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
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

fn make_depth_view(device: &wgpu::Device, w: u32, h: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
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
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

#[test]
fn scatter_pass_builds_and_reports_on_headless_device() {
    let Some((device, queue)) = headless_device() else {
        // CI 无 GPU：源码契约仍要跑，GPU 链路由本地门禁覆盖。
        assert!(WGSL.contains("burley_eval"));
        return;
    };
    let size = (64u32, 48u32);
    let mut pass = ScatterPass::new(&device, size);
    pass.resize(&device, size, &make_depth_view(&device, size.0, size.1));
    let hdr = make_hdr_view(&device, size.0, size.1);
    let camera = Camera::default();

    // 开启态：半径 > 0 提交一个卷积 pass。
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("probe-encoder"),
    });
    pass.render(&queue, &mut encoder, &hdr, 0.5, 0.02, &camera);
    let stats = pass.stats();
    assert!(stats.convolve, "开启态必须提交卷积 pass");
    assert_eq!(stats.radius_px, 0.5);
    let _ = encoder.finish();

    // 关闭态：半径 0 零命令、统计归零（零迁移的 pass 侧锚点）。
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("probe-encoder-off"),
    });
    pass.render(&queue, &mut encoder, &hdr, 0.0, 0.02, &camera);
    assert_eq!(
        pass.stats(),
        ScatterStats {
            prepass: false,
            convolve: false,
            radius_px: 0.0,
        },
        "关闭态统计必须归零"
    );
    let _ = encoder.finish();
    queue.submit([]);
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
}

#[test]
fn frame_gates_the_prepass_on_scatter_materials_only() {
    let all = format!("{FRAME}\n{POST}");
    // 判据 2（零迁移）：无散射材质时整个 LUT pre-pass 不提交。
    assert!(
        all.contains("has_asset_scatter_volume"),
        "帧编排必须先判散射材质"
    );
    assert!(
        all.contains("if has_scatter {"),
        "LUT pre-pass 必须包在 has_scatter 门里"
    );
    // 判据 5（门语义）：半径/强度必须从资产库取（mesh_cache），
    // 不能从场景 JSON 材质表取（材质全在资产里的场景它是空的）。
    assert!(
        all.contains("self.mesh_cache.asset_scatter_params()"),
        "卷积半径与强度必须来自 mesh_cache.asset_scatter_params（资产库材质表）"
    );
    let radius_found = MESH_CACHE
        .lines()
        .any(|l| l.contains("m.pbr_extras.attenuation_distance * m.pbr_extras.scatter_strength"));
    assert!(
        radius_found,
        "卷积半径必须是 attenuationDistance × scatterStrength"
    );
}

#[test]
fn draw_filter_uses_the_scatter_fs_variant_bit() {
    // 判据（材质过滤）：pre-pass 只画 SCATTER_FS 分区，其余零 draw。
    assert!(PASS.contains("draw_group_range_filtered"));
    assert!(PASS.contains("only_scatter_volume"));
    assert!(PASS.contains("SCATTER_FS"));
    // 旧调用点（frame/shadow/probe/planar）必须原样走零过滤包装（主链零改动）。
    let frame = FRAME.matches("draw_group_range(&mut pass").count();
    assert!(frame >= 3, "frame.rs 的主/透明段调用点不许被改");
}

#[test]
fn mesh_cache_exposes_volume_scatter_predicate() {
    // 判据 5：体积判定 = scatter_strength > 0 && thickness > 0（薄壁不进 pass）。
    assert!(MESH_CACHE.contains("has_asset_scatter_volume"));
    let line = MESH_CACHE
        .lines()
        .find(|l| l.contains("scatter_strength > 0.0 && m.pbr_extras.thickness > 0.0"))
        .expect("体积散射判定必须同时查强度与厚度");
    assert!(line.contains("any"), "逐材质判定");
}

#[test]
fn wgsl_carries_burley_profile_and_occlusion_gates() {
    // 判据 1/4/8：Burley 剖面 + 遮挡/材质双门 + 无伪代码（真实 WGSL）。
    assert!(WGSL.contains("fn burley_eval(d: f32, r: f32) -> f32"));
    assert!(
        WGSL.contains("exp(-r / (3.0 * d))"),
        "Burley 剖面公式（参考实现 burley_eval）"
    );
    // alpha 门：非散射像素零输出（零迁移的 shader 侧锚点）。
    assert!(WGSL.contains("center_lut.a < gate"));
    // 遮挡门：主深度一致性（LUT 独立深度看不到遮挡物）。
    assert!(WGSL.contains("t_depth_scatter"));
    assert!(WGSL.contains("center_depth - main_depth"));
    // 半径护栏：16 像素上限。
    assert!(WGSL.contains("16.0"), "卷积半径必须有性能护栏");
}
