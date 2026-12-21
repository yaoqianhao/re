//! 自发光/透射合成增强（asset3d 风格）契约：
//! 数据模型 / 零迁移 / shader 守卫 / uniform 尺寸。
//!
//! 两个旋钮都做成场景级 opt-in（`SceneFile.emissive_compositing`）：
//! * `albedo_blend`：自发光渗进基色（`mix(albedo, emissive, blend)`）；
//! * `emissive_boost`：自发光额外增益（`1 + boost`）。
//!
//! 缺省全 0 时 shader 整段跳过 → 旧场景逐像素一致。

const SHADER: &str = include_str!("../src/shader.wgsl");
const CORE: &str = include_str!("../../r3e-core/src/envmap.rs");
const SCENE: &str = include_str!("../../r3e-core/src/scene.rs");
const IO: &str = include_str!("../../r3e-core/src/scene/io.rs");
const UNIFORMS: &str = include_str!("../src/renderer/uniforms.rs");
const INSTANCING: &str = include_str!("../src/renderer/instancing.rs");

#[test]
fn emissive_compositing_shader_validates() {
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
fn emissive_compositing_data_model_and_zero_migration() {
    assert!(CORE.contains("pub struct EmissiveCompositing"));
    assert!(CORE.contains("pub fn is_neutral"));
    assert!(CORE.contains("pub fn sanitized"));
    assert!(SCENE.contains("pub emissive_compositing: Option<EmissiveCompositing>"));
    assert!(SCENE.contains("pub emissive_compositing: EmissiveCompositing"));
    assert!(IO.contains(".emissive_compositing"));
    // uniform 追加末尾：更新后的总长。
    assert!(UNIFORMS.contains("pub(crate) emissive_composite: [f32; 4]"));
    assert!(UNIFORMS.contains("1424"));
    assert!(INSTANCING.contains("scene.emissive_compositing.albedo_blend"));
    assert!(INSTANCING.contains("scene.emissive_compositing.emissive_boost"));
}

#[test]
fn emissive_compositing_shader_gates() {
    // 基色渗色：场景开关 + 贴图挂载双守卫，缺省 0 不进入。
    assert!(SHADER.contains("if u_camera.emissive_composite.x > 0.0 && u_material.params2.w > 0.5"));
    assert!(SHADER.contains(
        "albedo = mix(albedo, em_albedo, clamp(u_camera.emissive_composite.x, 0.0, 1.0));"
    ));
    // 自发光增益：乘在 emissive 项上，缺省 0 → 因子 1.0。
    assert!(SHADER.contains("* (1.0 + u_camera.emissive_composite.y)"));
    // 采样提前到光照之前，但保留原有守卫与遮罩形状（emissive_alpha_mask 契约依赖）。
    let gate = SHADER.find("if u_material.params2.w > 0.5").unwrap();
    let diffuse = SHADER.find("var diffuse = kd * albedo / PI;").unwrap();
    let sample = SHADER
        .find("textureSample(t_emissive_map, s_uv, uv_em)")
        .unwrap();
    assert!(
        sample > gate && sample < diffuse,
        "自发光采样必须在光照之前"
    );
}

#[test]
fn emissive_compositing_defaults_are_neutral() {
    let d = r3e_core::EmissiveCompositing::default();
    assert!(d.is_neutral());
    assert_eq!(d.albedo_blend, 0.0);
    assert_eq!(d.emissive_boost, 0.0);
    let s = r3e_core::EmissiveCompositing {
        albedo_blend: 0.75,
        emissive_boost: 1.0,
    };
    assert!(!s.is_neutral());
    let dirty = r3e_core::EmissiveCompositing {
        albedo_blend: f32::NAN,
        emissive_boost: 99.0,
    }
    .sanitized();
    assert_eq!(dirty.albedo_blend, 0.0);
    assert_eq!(dirty.emissive_boost, 4.0);
}
