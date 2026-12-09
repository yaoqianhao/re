//! G4-P4 反射增强项静态契约：数据模型 / zero-migration / shader / 时序抖动。

const SHADER: &str = include_str!("../src/shader.wgsl");
const CORE: &str = include_str!("../../r3e-core/src/envmap.rs");
const SCENE: &str = include_str!("../../r3e-core/src/scene.rs");
const IO: &str = include_str!("../../r3e-core/src/scene/io.rs");
const UNIFORMS: &str = include_str!("../src/renderer/uniforms.rs");
const INSTANCING: &str = include_str!("../src/renderer/instancing.rs");
const CAPTURE: &str = include_str!("../src/renderer/probe_capture.rs");

#[test]
fn g4_p4_shader_validates() {
    let module = naga::front::wgsl::parse_str(SHADER)
        .unwrap_or_else(|e| panic!("shader 解析失败: {}", e.emit_to_string(SHADER)));
    let mut v = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    v.validate(&module)
        .unwrap_or_else(|e| panic!("shader 验证失败: {e:?}"));
}

#[test]
fn g4_p4_data_model_and_zero_migration() {
    assert!(CORE.contains("pub struct ReflectionEnhancements"));
    assert!(SCENE.contains("pub reflection_enhancements: Option<ReflectionEnhancements>"));
    assert!(SCENE.contains("pub reflection_enhancements: ReflectionEnhancements"));
    // 缺省全 0 → 不写段；sanitize 收敛范围。
    assert!(CORE.contains("pub fn is_neutral"));
    assert!(CORE.contains("pub fn sanitized"));
    assert!(IO.contains(".reflection_enhancements"));
    // uniform 追加末尾：更新后的总长。
    assert!(UNIFORMS.contains("pub(crate) reflection_enhance: [f32; 4]"));
    assert!(UNIFORMS.contains("1408"));
    assert!(INSTANCING.contains("scene.reflection_enhancements.leak_clamp"));
    assert!(INSTANCING.contains("scene.reflection_enhancements.grazing_boost"));
    assert!(INSTANCING.contains("scene.reflection_enhancements.temporal_alpha"));
}

#[test]
fn g4_p4_leak_clamp_and_grazing_boost() {
    // 漏光钳制：局部探针采样值用 SH 辐照度 × PI 做上界。
    assert!(SHADER.contains("u_camera.reflection_enhance.x > 0.0"));
    assert!(SHADER.contains("let bound = env_irradiance(dir) * PI;"));
    assert!(
        SHADER.contains("value = min(value, mix(value, bound, u_camera.reflection_enhance.x));")
    );
    // 掠射增强：(1-n·v)² 放大，0 = 关闭。
    assert!(SHADER.contains("u_camera.reflection_enhance.y > 0.0"));
    assert!(SHADER.contains("let grazing = 1.0 - clamp(ndv, 0.0, 1.0);"));
    assert!(SHADER.contains("u_camera.reflection_enhance.y * grazing * grazing"));
}

#[test]
fn g4_p4_temporal_phase_jitter() {
    // temporal_alpha > 0 时按探针索引给捕获加稳定相位，分散到不同帧。
    assert!(CAPTURE.contains("reflection_enhance[2]"));
    assert!(CAPTURE.contains("let phase = if alpha > 0.0"));
    assert!(CAPTURE.contains("(tick + phase) % refresh == 0"));
}

#[test]
fn g4_p4_lod_bias_and_roughness_factor_preexisting() {
    // 方案 P4 前两项在 P1 已实施，本契约锁住不回归。
    assert!(SHADER.contains("let rough_factor = 1.0 - 0.5 * clamp(roughness, 0.0, 1.0);"));
    assert!(SHADER.contains("let probe_lod = clamp(lod + extra.y, 0.0, levels - 1.0);"));
}
