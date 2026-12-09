//! 完全版透射升级：snapshot mip 链 + backface 厚度 pass 契约。

const SHADER: &str = include_str!("../src/shader.wgsl");
const FRAME: &str = include_str!("../src/renderer/frame.rs");
// Renderer::new 已拆到 init_new.rs；INIT 覆盖两处，保持原契约断言不变。
const INIT: &str = concat!(
    include_str!("../src/renderer/init.rs"),
    include_str!("../src/renderer/init_new.rs")
);
const STATE: &str = include_str!("../src/renderer/state.rs");
const PASS: &str = include_str!("../src/renderer/transmission_pass.rs");
const BUFFERS: &str = include_str!("../src/renderer/buffers.rs");
const MIP_WGSL: &str = include_str!("../src/snapshot_mip.wgsl");

#[test]
fn g6_upgrade_shader_validates() {
    let m = naga::front::wgsl::parse_str(SHADER)
        .unwrap_or_else(|e| panic!("shader 解析失败: {}", e.emit_to_string(SHADER)));
    let mut v = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    v.validate(&m)
        .unwrap_or_else(|e| panic!("shader 验证失败: {e:?}"));
}

#[test]
fn g6_upgrade_snapshot_mip_chain() {
    assert!(MIP_WGSL.contains("@compute @workgroup_size(8, 8)"));
    assert!(MIP_WGSL.contains("textureSampleLevel(t_src, s_linear, uv, 0.0)"));
    assert!(MIP_WGSL.contains("textureStore(dst"));
    assert!(PASS.contains("SNAPSHOT_MIP_LEVELS: u32 = 4"));
    assert!(PASS.contains("StorageTextureAccess::WriteOnly"));
    assert!(PASS.contains("dispatch_workgroups"));
    assert!(INIT.contains("SNAPSHOT_MIP_LEVELS"));
    assert!(INIT.contains("STORAGE_BINDING"));
    assert!(STATE.contains("snapshot_mip_pass"));
    let frame_compact: String = FRAME.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(frame_compact.contains("snapshot_mip_pass.encode"));
    // shader 按 mip 0..3 采样。
    assert!(SHADER.contains("clamp(roughness, 0.0, 1.0) * 3.0"));
}

#[test]
fn g6_upgrade_backface_pass() {
    assert!(SHADER.contains("fn fs_backface_depth"));
    assert!(INIT.contains("cull_mode: Some(wgpu::Face::Front)"));
    assert!(INIT.contains("r3e-backface-depth-pipeline"));
    assert!(INIT.contains("TextureFormat::Rg16Float"));
    assert!(STATE.contains("backface_depth_texture"));
    assert!(STATE.contains("backface_shadow_bind_group"));
    assert!(FRAME.contains("r3e-backface-depth-pass"));
    assert!(FRAME.contains("self.backface_shadow_bind_group"));
    // binding 11 声明 + 采样。
    assert!(SHADER.contains("@group(3) @binding(11)"));
    assert!(SHADER.contains("var backface_depth_tex: texture_2d<f32>;"));
    assert!(SHADER.contains("textureLoad(backface_depth_tex"));
    assert!(BUFFERS.contains("binding: 11"));
    assert!(BUFFERS.contains("pub(crate) backface_depth:"));
}

#[test]
fn g6_upgrade_zero_migration() {
    // backface pass 只在有透射材质且透明段非空时编码。
    assert!(FRAME.contains("if has_transmission && transparent_start < groups.len()"));
    // 真实厚度优先于材质厚度的条件：材质厚度 <= 0 才用 backface。
    assert!(SHADER.contains("material_thickness <= 0.0"));
    // backface pass 用 placeholder bind group（避免写读冲突）。
    assert!(INIT.contains("backface_placeholder_view"));
}
