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
    // mip 层数按渲染尺寸自适应（2026-12-24）：4 层只够 1024 基准，
    // 8K 需要更深，否则折射被卡在浅层、玻璃糊成一片。
    assert!(PASS.contains("fn snapshot_mip_levels"));
    assert!(PASS.contains(".clamp(4, 8)"));
    assert!(PASS.contains("StorageTextureAccess::WriteOnly"));
    assert!(PASS.contains("dispatch_workgroups"));
    assert!(INIT.contains("create_scene_snapshot"));
    assert!(PASS.contains("STORAGE_BINDING"));
    assert!(STATE.contains("snapshot_mip_pass"));
    let frame_compact: String = FRAME.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(frame_compact.contains("snapshot_mip_pass.encode"));
    // shader 按 mip 0..N-1 采样（参考 ibl.glsl:71 的 log2(宽) × roughness × ior 系数），
    // 上限取 textureNumLevels —— 层数随尺寸变化，不能再写死 3。
    assert!(SHADER.contains("fb_lod_max * roughness * clamp(ior * 2.0 - 2.0, 0.0, 1.0)"));
    assert!(SHADER.contains("f32(textureNumLevels(scene_color_tex)) - 1.0"));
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
    // binding 11 声明仍在（pass 保留，供其它诊断通道复用），但主着色器不再读它：
    // 厚度口径已对齐参考 `getVolumeTransmissionRay`（只用 thicknessFactor）。
    assert!(SHADER.contains("@group(3) @binding(11)"));
    assert!(SHADER.contains("var backface_depth_tex: texture_2d<f32>;"));
    assert!(!SHADER.contains("textureLoad(backface_depth_tex"));
    assert!(BUFFERS.contains("binding: 11"));
    assert!(BUFFERS.contains("pub(crate) backface_depth:"));
}

#[test]
fn g6_upgrade_zero_migration() {
    // backface pass 只在有透射材质且透射段非空时编码（三段化后从 transparent_start 起）。
    assert!(FRAME.contains("if has_transmission && transparent_start < groups.len()"));
    // 参考口径：只用厚度因子，不再用 backface 实测值覆盖（见 getVolumeTransmissionRay）。
    assert!(SHADER.contains("let refr_thickness = material_thickness;"));
    assert!(!SHADER.contains("material_thickness <= 0.0"));
    // backface pass 用 placeholder bind group（避免写读冲突）。
    assert!(INIT.contains("backface_placeholder_view"));
}
