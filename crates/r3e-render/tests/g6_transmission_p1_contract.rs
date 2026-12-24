//! 完全版透射 P1：scene_snapshot 资源与帧首 copy 契约。

const FRAME: &str = include_str!("../src/renderer/frame.rs");
// 构造入口已拆成 init_new（装配）+ init_entry（new/new_offscreen），
// 快照纹理创建又搬到 transmission_pass::create_scene_snapshot（层数按尺寸自适应），
// INIT 覆盖全部四处，保持原契约断言不变。
const INIT: &str = concat!(
    include_str!("../src/renderer/init.rs"),
    include_str!("../src/renderer/init_new.rs"),
    include_str!("../src/renderer/init_entry.rs"),
    include_str!("../src/renderer/transmission_pass.rs"),
);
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
fn g6_p1_copy_after_opaque_pass() {
    let render = &FRAME[FRAME.find("pub(crate) fn render_to_view").unwrap()..];
    let copy = render
        .find("copy_texture_to_texture")
        .expect("必须有 snapshot copy");
    let opaque_done = render.find("drop(pass)").expect("opaque pass 结束点");
    let transparent = render.find("r3e-transparent-pass").expect("透明 pass 起点");
    assert!(
        opaque_done < copy && copy < transparent,
        "copy 必须在 opaque pass 结束之后、transparent pass 之前（B 级架构）"
    );
    assert!(render.contains("TexelCopyTextureInfo"));
    assert!(render.contains("has_transmission"));
    assert!(render.contains("m.extras.transmission > 0.0"));
}

#[test]
fn g6_p1_zero_migration() {
    // P1 阶段 shader 不采样 snapshot（B-1 才用）。
    let shader = include_str!("../src/shader.wgsl");
    assert!(
        !shader.contains("scene_color_tex("),
        "P1 不得使用 snapshot 采样"
    );
    // snapshot copy 受 has_transmission 守卫。
    assert!(FRAME.contains("if has_transmission"));
}
