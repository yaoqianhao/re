//! 透射三项进一步优化契约：高斯 mip / inv_view_proj 精确厚度 / backface 深度测试。

const SHADER: &str = include_str!("../src/shader.wgsl");
const MIP_WGSL: &str = include_str!("../src/snapshot_mip.wgsl");
const PASS: &str = include_str!("../src/renderer/transmission_pass.rs");
const UNIFORMS: &str = include_str!("../src/renderer/uniforms.rs");
// Renderer::new 已拆到 init_new.rs；INIT 覆盖两处，保持原契约断言不变。
const INIT: &str = concat!(
    include_str!("../src/renderer/init.rs"),
    include_str!("../src/renderer/init_new.rs")
);
const FRAME: &str = include_str!("../src/renderer/frame.rs");
const STATE: &str = include_str!("../src/renderer/state.rs");
const INST: &str = include_str!("../src/renderer/instancing.rs");

#[test]
fn g6_opt_shaders_validate() {
    for src in [SHADER, MIP_WGSL] {
        let m = naga::front::wgsl::parse_str(src)
            .unwrap_or_else(|e| panic!("shader 解析失败: {}", e.emit_to_string(src)));
        let mut v = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        v.validate(&m)
            .unwrap_or_else(|e| panic!("shader 验证失败: {e:?}"));
    }
}

#[test]
fn g6_opt_gaussian_mip() {
    assert!(MIP_WGSL.contains("sigma_dir: vec4<f32>"));
    assert!(MIP_WGSL.contains("rgb * 0.375"));
    assert!(MIP_WGSL.contains("0.0625"), "5-tap 高斯权重");
    assert!(PASS.contains("size: 32"), "params buffer 扩到 32B");
    assert!(PASS.contains("0.5 + i as f32 * 0.5"), "sigma 随层增长");
}

#[test]
fn g6_opt_inv_view_proj_thickness() {
    assert!(UNIFORMS.contains("pub(crate) inv_view_proj: [[f32; 4]; 4]"));
    assert!(UNIFORMS.contains("1424"));
    assert!(SHADER.contains("inv_view_proj: mat4x4<f32>"));
    assert!(SHADER.contains("fn world_at"));
    // 参考口径只用材质厚度因子（getVolumeTransmissionRay），不再用反投影实测厚度。
    assert!(SHADER.contains("let refr_thickness = material_thickness;"));
    assert!(!SHADER.contains("length(back_world - in.world_position)"));
    assert!(INST.contains("camera.view_projection().inverse()"));
    // 旧的线性近似已移除。
    assert!(!SHADER.contains("ndc_delta * 10.0"));
}

#[test]
fn g6_opt_backface_depth_test() {
    assert!(STATE.contains("backface_test_texture"));
    assert!(STATE.contains("backface_test_view"));
    assert!(INIT.contains("r3e-backface-test-depth"));
    // WebGPU NDC z 近=0 远=1 → Less 保留最近背面。
    assert!(INIT.contains("CompareFunction::Less"));
    assert!(INIT.contains("depth_write_enabled: Some(true)"));
    assert!(FRAME.contains("backface_test_view"));
    assert!(FRAME.contains("LoadOp::Clear(1.0)"));
    assert!(!FRAME.contains("depth_stencil_attachment: None,\n                timestamp_writes"));
}

#[test]
fn g6_opt_zero_migration() {
    // 厚度口径改为纯材质因子：不再有 backface 双守卫路径。
    assert!(SHADER.contains("let refr_thickness = material_thickness;"));
    // 三项都只在 has_transmission 场景执行。
    assert!(FRAME.contains("if has_transmission"));
    let frame_compact: String = FRAME.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(frame_compact.contains("snapshot_mip_pass.encode"));
}
