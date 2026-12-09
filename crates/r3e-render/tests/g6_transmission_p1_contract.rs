//! 完全版透射 P1：scene_snapshot 资源与帧首 copy 契约。

const FRAME: &str = include_str!("../src/renderer/frame.rs");
const INIT: &str = include_str!("../src/renderer/init.rs");
const STATE: &str = include_str!("../src/renderer/state.rs");
const POSTFX: &str = include_str!("../src/postfx.rs");

#[test]
fn g6_p1_snapshot_resources() {
    assert!(STATE.contains("scene_snapshot: wgpu::Texture"));
    assert!(STATE.contains("scene_snapshot_view: wgpu::TextureView"));
    assert!(INIT.contains("r3e-scene-snapshot"));
    assert!(INIT.contains("crate::postfx::HDR_FORMAT"));
    assert!(INIT.contains("TextureUsages::COPY_DST"));
    // hdr target 必须可 COPY_SRC，否则 copy 校验失败。
    let create = &POSTFX[POSTFX.find("fn create_hdr_target").unwrap()..];
    assert!(create.contains("COPY_SRC"));
    assert!(POSTFX.contains("pub fn hdr_texture"));
}

#[test]
fn g6_p1_copy_at_frame_start() {
    let render = &FRAME[FRAME.find("pub(crate) fn render_to_view").unwrap()..];
    let copy = render.find("copy_texture_to_texture").expect("帧首必须有 snapshot copy");
    let prepare = render.find("prepare_instances").expect("prepare_instances 位置");
    assert!(copy < prepare, "copy 必须在 prepare_instances 之前（帧首）");
    // wgpu 30 API 名。
    assert!(render.contains("TexelCopyTextureInfo"));
    // 只在有透射材质时 copy：无透射场景零 GPU 命令。
    assert!(render.contains("has_transmission"));
    assert!(render.contains("m.extras.transmission > 0.0"));
}

#[test]
fn g6_p1_zero_migration() {
    // P1 阶段 shader 不采样 snapshot（B-1 才用）。
    let shader = include_str!("../src/shader.wgsl");
    assert!(!shader.contains("scene_color_tex("), "P1 不得使用 snapshot 采样");
    // snapshot copy 受 has_transmission 守卫。
    assert!(FRAME.contains("if has_transmission"));
}
