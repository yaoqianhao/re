//! PBR 第一阶段（物理正确性补齐）契约：数据模型 / 零迁移 / shader 四项实现。

const SHADER: &str = include_str!("../src/shader.wgsl");
const CORE: &str = include_str!("../../r3e-core/src/envmap.rs");
const SCENE: &str = include_str!("../../r3e-core/src/scene.rs");
const IO: &str = include_str!("../../r3e-core/src/scene/io.rs");
const UNIFORMS: &str = include_str!("../src/renderer/uniforms.rs");

#[test]
fn g5_pbr_phase1_shader_validates() {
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
fn g5_pbr_phase1_data_model_and_zero_migration() {
    assert!(CORE.contains("pub struct PbrImprovements"));
    assert!(SCENE.contains("pub pbr_improvements: Option<PbrImprovements>"));
    assert!(SCENE.contains("pub pbr_improvements: PbrImprovements"));
    assert!(CORE.contains("pub fn is_neutral"));
    assert!(IO.contains("pbr_improvements"));
    assert!(UNIFORMS.contains("pub(crate) pbr_improve: [f32; 4]"));
    assert!(UNIFORMS.contains("1424"));
    // 每项都有 uniform 守卫，缺省 0 时逐像素旧路径。
    for gate in [
        "pbr_improve.x > 0.0",
        "pbr_improve.y > 0.0",
        "pbr_improve.z > 0.0",
        "pbr_improve.w > 0.0",
    ] {
        assert!(SHADER.contains(gate), "缺少开关守卫: {gate}");
    }
}

#[test]
fn g5_pbr_phase1_four_improvements() {
    // PBR-1 多散射能量补偿（Fdez-Agüera FmsEms，对齐参考 getIBLGGXFresnel）
    assert!(SHADER.contains("fn multiscatter_fms_ems"));
    assert!(
        SHADER.contains("let fms_ems = multiscatter_fms_ems(ab, f0_ibl, spec_weight_ibl, f_ibl)")
    );
    // PBR-2 Burley 漫反射
    assert!(SHADER.contains("fn burley_diffuse_factor"));
    assert!(SHADER.contains("diffuse_shape = mix(1.0, burley_diffuse_factor"));
    // PBR-3 精确 BRDF 拟合（Karis 替换）
    assert!(SHADER.contains("fn env_brdf_precise"));
    assert!(SHADER.contains("ab = mix(ab, env_brdf_precise(roughness, ndv)"));
    // PBR-4 IBL 漫反射钳制
    assert!(SHADER.contains("let bound = env_average() * 1.5"));
    assert!(SHADER.contains("irradiance = mix(irradiance, min(irradiance, bound)"));
}

#[test]
fn g5_pbr_phase1_order_and_interaction() {
    // 顺序契约：多散射补偿在掠射增强之前。
    let ms = SHADER.find("let fms_ems = multiscatter_fms_ems").unwrap();
    let grazing = SHADER.find("u_camera.reflection_enhance.y > 0.0").unwrap();
    assert!(ms < grazing, "多散射必须在掠射增强之前，保持能量门控顺序");
    // 漫反射钳制在 IBL 计算之前。
    let clamp = SHADER.find("let bound = env_average() * 1.5").unwrap();
    // 漫透射（B1）刻意保持 `let diffuse_ibl` 不动，另用 `dt_diffuse` 覆盖
    // `ambient_term` —— 改成 `var` 会动到 factor=0 资产的优化路径，破坏零迁移。
    let diffuse_ibl = SHADER.find("let diffuse_ibl =").unwrap();
    assert!(clamp < diffuse_ibl, "漫反射钳制必须在 diffuse_ibl 之前");
    // 精确 BRDF 与旧 BRDF 是 mix 关系，不是替换后丢失旧路径。
    assert!(SHADER.contains("var ab = env_brdf(roughness, ndv);"));
}
