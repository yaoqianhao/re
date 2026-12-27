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
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    v.validate(&module)
        .unwrap_or_else(|e| panic!("shader 验证失败: {e:?}"));
}

#[test]
fn g4_p3_data_model_and_zero_migration() {
    assert!(CORE_SCENE.contains("pub planar_reflections: Vec<PlanarReflection>"));
    assert!(
        CORE_PLANAR.contains("pub const MAX_PLANAR_REFLECTIONS")
            || include_str!("../../r3e-core/src/envmap.rs")
                .contains("pub const MAX_PLANAR_REFLECTIONS")
    );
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
    assert_eq!(
        PASS.matches("aspect: 1.0").count(),
        2,
        "RTT 编码与 uniform 填充都用 aspect=1"
    );
}

#[test]
fn g4_p3_feedback_guard_and_usage_order() {
    // 防递归：RTT pass 内关平面反射，避免无限镜像。
    assert!(PASS.contains("uniform.planar_meta = [0.0; 4];"));
    // usage 冲突防护：prepare 之前重置材质视图（白图），RTT 编码后才设回。
    assert!(FRAME.contains("self.prepare_planar_reflections(scene)"));
    assert!(
        FRAME.find("prepare_planar_reflections").unwrap()
            < FRAME
                .find("self.prepare_instances(scene, &filter, &light)")
                .unwrap()
    );
    assert!(
        FRAME.find("self.encode_planar_reflections").unwrap()
            > FRAME
                .find("self.prepare_instances(scene, &filter, &light)")
                .unwrap()
    );
    assert!(PASS.contains("set_planar_array(pass.array_view().clone())"));
}

#[test]
fn g4_p3_shader_sampling_and_blend() {
    // G4-P3 合并：4 张独立 RTT 合成一张 4 层 `texture_2d_array`，只占 binding 10。
    assert!(SHADER.contains("@group(1) @binding(10)\nvar t_planar: texture_2d_array<f32>;"));
    assert!(SHADER.contains("textureSampleLevel(t_planar, s_env, uv, i, 0.0)"));
    // 与 IBL 镜面混合而非替换，避免双重反射过亮。
    assert!(SHADER.contains("env_specular = mix(env_specular,"));
    assert!(SHADER.contains("planar_specular(in.world_position, roughness, n), 0.5)"));
    // 距离窗：只在贴近平面的片元生效。
    assert!(SHADER.contains("abs(signed_dist) > window { continue; }"));
}

/// G4-P3 偏差修复 1：obliqueness 必须真正启用（曾因参数误传/矩阵行误设导致 RTT 全黑）。
#[test]
fn g4_p3_obliqueness_is_wired() {
    // 归一化空白后再比：rustfmt 会把链式调用折行，断言不该绑在排版上。
    let compact: String = PASS.chars().filter(|c| !c.is_whitespace()).collect();
    // oblique_projection 的第一个参数必须是纯投影（不是 view_proj），且结果再乘 view。
    assert!(
        compact.contains("reflect_camera.projection(),reflect_camera.view(),plane"),
        "必须传纯投影矩阵给 oblique_projection"
    );
    assert!(
        compact.contains(")*reflect_camera.view();"),
        "oblique 后的投影必须再乘 view 才是 shader 用的 view_proj"
    );
    assert!(compact.contains(")*rc.view();"));
    // core 侧保留 row2 的 z 系数（曾误设为 0 导致倒影主体被裁）。
    assert!(CORE_PLANAR.contains("out[2][2] = k * p.z;"));
    assert!(!CORE_PLANAR.contains("out[2][2] = 0.0;"));
    // 回归测试必须存在。
    assert!(CORE_PLANAR.contains("oblique_clipping_keeps_object_and_clips_plane_backside"));
}

/// G4-P3 偏差修复 2：材质名过滤必须端到端接线（场景配置 → uniform → shader → 材质掩码）。
#[test]
fn g4_p3_material_filter_wired() {
    // 归一化空白后再比：rustfmt 会把 `.iter().fold` 链折行，断言不该绑在排版上。
    let compact: String = PASS.chars().filter(|c| !c.is_whitespace()).collect();
    // 场景 materials 名 → 8 位掩码，写进反射条目的 extra.z。
    assert!(compact.contains("material_name_mask"));
    assert!(compact.contains("r.materials.iter().fold"));
    assert!(compact.contains("material_maskasf32"));
    // 材质名 → 掩码经 SceneMaterialKey::name_hash 派生，写进 uv_transform.w。
    let pbr = include_str!("../../r3e-render/src/pbr.rs");
    assert!(pbr.contains("pub fn reflect_mask"));
    assert!(pbr.contains("fnv1a_64(decl.name.as_bytes())"));
    let mat = include_str!("../src/renderer/material.rs");
    assert!(mat.contains("m.reflect_mask()"));
    // shader 用精确相等匹配（按位与会因 hash 低位重叠误放行）。
    assert!(
        SHADER.contains("if want != 0u && u32(u_material.uv_transform.w) != want { continue; }")
    );
    // set_planar_views 清空缓存后必须重建全部材质，否则主 pass 回退 Default(mask=0)。
    assert!(PASS.contains("self.prepare_materials(groups);"));
}
