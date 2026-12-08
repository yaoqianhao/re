//! G4-P3 平面反射的静态契约：数据模型 / shader / 管线接线。
//! 不开 GPU；用 naga 校验 + 文本断言锁定四处易错点。

const SHADER: &str = include_str!("../src/shader.wgsl");
const PASS: &str = include_str!("../src/renderer/planar_reflection.rs");
const FRAME: &str = include_str!("../src/renderer/frame.rs");
const CORE_SCENE: &str = include_str!("../../r3e-core/src/scene.rs");
const CORE_PLANAR: &str = include_str!("../../r3e-core/src/planar.rs");

#[test]
fn g4_p3_shader_validates() {
    let module = naga::front::wgsl::parse_str(SHADER)
        .unwrap_or_else(|e| panic!("shader 解析失败: {}", e.emit_to_string(SHADER)));
    let mut v = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all());
    v.validate(&module).unwrap_or_else(|e| panic!("shader 验证失败: {e:?}"));
}

#[test]
fn g4_p3_data_model_and_zero_migration() {
    assert!(CORE_SCENE.contains("pub planar_reflections: Vec<PlanarReflection>"));
    assert!(CORE_PLANAR.contains("pub const MAX_PLANAR_REFLECTIONS")
        || include_str!("../../r3e-core/src/envmap.rs").contains("pub const MAX_PLANAR_REFLECTIONS"));
    // 老场景无 planar_reflections 段时为空表 → shader 的 planar_meta.x=0 → 走旧路径。
    assert!(SHADER.contains("if u_camera.planar_meta.x > 0.5"));
    assert!(SHADER.contains("if count == 0u { return vec3<f32>(0.0); }"));
    assert!(PASS.contains(".filter(|r| r.intensity > 0.0)"));
}

#[test]
fn g4_p3_reflection_math() {
    // 镜像矩阵与 obliqueness 数学在 core，测试锁定反射方向约定。
    assert!(CORE_PLANAR.contains("pub fn reflection_matrix"));
    assert!(CORE_PLANAR.contains("pub fn oblique_projection"));
    assert!(CORE_PLANAR.contains("reflection_matrix_mirrors_point"));
    // RTT 相机与采样矩阵必须同口径（face_size 正方形 → aspect=1）。
    assert_eq!(PASS.matches("aspect: 1.0").count(), 2, "RTT 编码与 uniform 填充都用 aspect=1");
}

#[test]
fn g4_p3_feedback_guard_and_usage_order() {
    // 防递归：RTT pass 内关平面反射，避免无限镜像。
    assert!(PASS.contains("uniform.planar_meta = [0.0; 4];"));
    // usage 冲突防护：prepare 之前重置材质视图（白图），RTT 编码后才设回。
    assert!(FRAME.contains("self.prepare_planar_reflections(scene)"));
    assert!(FRAME.find("prepare_planar_reflections").unwrap()
        < FRAME.find("self.prepare_instances(scene)").unwrap());
    assert!(FRAME.find("self.encode_planar_reflections").unwrap()
        > FRAME.find("self.prepare_instances(scene)").unwrap());
    assert!(PASS.contains("set_planar_views(pass.views())"));
}

#[test]
fn g4_p3_shader_sampling_and_blend() {
    assert!(SHADER.contains("@group(1) @binding(10)"));
    assert!(SHADER.contains("@group(1) @binding(13)"));
    assert!(SHADER.contains("textureSampleLevel(t_planar_0, s_base_color, uv, 0.0)"));
    // 与 IBL 镜面混合而非替换，避免双重反射过亮。
    assert!(SHADER.contains("env_specular = mix(env_specular,"));
    assert!(SHADER.contains("planar_specular(in.world_position, roughness, n), 0.5)"));
    // 距离窗：只在贴近平面的片元生效。
    assert!(SHADER.contains("abs(signed_dist) > window { continue; }"));
}
