//! PBR 第二阶段（材质参数扩展）契约：数据模型 / 零迁移 / shader 四项实现 / 顺序。

const SHADER: &str = include_str!("../src/shader.wgsl");
const CORE_SM: &str = include_str!("../../r3e-core/src/scene_material.rs");
// B1 起 `PbrExtras` 本体拆到独立文件（scene_material.rs 顶着 800 行门禁）。
const CORE_PBR: &str = include_str!("../../r3e-core/src/pbr_extras.rs");
const PBR: &str = include_str!("../src/pbr.rs");
const MAT: &str = include_str!("../src/renderer/material.rs");

#[test]
fn g5_pbr_phase2_shader_validates() {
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
fn g5_pbr_phase2_data_model() {
    assert!(CORE_SM.contains("pub use crate::pbr_extras::{PbrExtras, PbrExtrasPacked};"));
    assert!(CORE_SM.contains("pub extras: PbrExtras"));
    assert!(CORE_PBR.contains("pub struct PbrExtras"));
    assert!(CORE_PBR.contains("pub fn is_neutral"));
    assert!(CORE_PBR.contains("pub fn pack"));
    // 场景材质键携带扩展参数（按位，进身份）。
    assert!(PBR.contains("pbr_extras_bits: [[u32; 4]; 9]"));
    assert!(PBR.contains("self.pbr_extras_bits == other.pbr_extras_bits"));
    assert!(PBR.contains("self.pbr_extras_bits.hash(state)"));
    // uniform 里六个扩展 vec4（阶段 B 扩到 pbr_extras5/6）+ 扩展贴图挂载标志三组 + 30 个 UV 槽位 vec4，总长 992。
    assert!(SHADER.contains("pbr_extras: vec4<f32>"));
    assert!(SHADER.contains("pbr_extras2: vec4<f32>"));
    // MaterialUniform 的 448 字节断言随测试块外移到 pbr_tests.rs，
    // 这里改为验证该断言仍存在（原 PBR.contains("448") 验的是测试自己的字面量）。
    const PBR_TESTS: &str = include_str!("../src/pbr_tests.rs");
    assert!(
        PBR_TESTS.contains("size_of::<MaterialUniform>()"),
        "pbr_tests.rs 必须保留 MaterialUniform 大小断言"
    );
    assert!(MAT.contains("m.pbr_extras()"));
}

#[test]
fn g5_pbr_phase2_zero_migration() {
    // PbrExtras 缺省 ior=1.5，其余全 0；is_neutral 跳过序列化。
    assert!(CORE_PBR.contains("ior: 1.5"));
    assert!(CORE_SM.contains("skip_serializing_if = \"PbrExtras::is_neutral\""));
    // shader 每项都有 uniform 守卫。
    for gate in [
        "u_material.pbr_extras.x > 0.0",
        "u_material.pbr_extras.z > 0.0",
        "u_material.pbr_extras.w > 0.0",
        "u_material.pbr_extras2.y + u_material.pbr_extras2.z + u_material.pbr_extras2.w > 0.0",
    ] {
        assert!(SHADER.contains(gate), "缺少守卫: {gate}");
    }
    // 非场景材质（Asset/Surface/Default）不写 extras，保持全 0。
    assert!(MAT.contains("if let Some(m) = scene_material"));
}

#[test]
fn g5_pbr_phase2_four_brdfs() {
    // PBR-5 clearcoat（对齐 glTF-Sample-Renderer：IOR 推导 F0、mix 替换式、IBL + emissive 衰减）
    assert!(SHADER.contains("fn clearcoat_specular"));
    assert!(SHADER.contains("cc_weight = cc_factor * cc_fresnel;"));
    assert!(SHADER
        .contains("ambient_term = mix(ambient_term, cc_env * u_camera.env_zenith.w, cc_weight);"));
    // PBR-6 anisotropy：切线基取自导入期按 UV 补算的 mesh TANGENT，
    // 与法线贴图同源；屏幕导数切线会随视角漂，不许回退到它。
    assert!(SHADER.contains("fn distribution_ggx_aniso"));
    assert!(SHADER.contains("let t0 = tbn0[0];"));
    assert!(
        !SHADER.contains("dpdx(in.world_position)"),
        "各向异性不得再用屏幕导数构造切线"
    );
    // PBR-7 transmission
    assert!(SHADER.contains("fn fresnel_ior"));
    assert!(SHADER.contains("refract(-v, n, 1.0 / ior)"));
    // PBR-8 sheen：对齐 glTF-Sample-Renderer BRDF_specularSheen（Charlie·V_Sheen，逐通道颜色）。
    assert!(SHADER.contains("fn sheen_brdf"));
    assert!(SHADER.contains("fn d_charlie"));
    assert!(SHADER.contains("fn v_sheen"));
    assert!(SHADER.contains("diffuse = diffuse + sheen_color * sh;"));
    // sheenColorFactor 连续放在 pbr_extras2.yzw（uniform 不涨尺寸），粗糙度挪到 scatter_color.w。
    assert!(SHADER.contains("let sheen_color = u_material.pbr_extras2.yzw;"));
    assert!(SHADER.contains("clamp(u_material.scatter_color.w, 0.0, 1.0)"));
    // 旧实现把颜色塌成标量再乘 `extras2.y`，红绒毛会变灰白。
    assert!(!SHADER.contains("sheen_tint_c"));
    assert!(!SHADER.contains("* sh * u_material.pbr_extras2.y"));
}

#[test]
fn g5_pbr_phase2_order() {
    // 各向异性/sheen 在直接光段，transmission 在环境段之后。
    let aniso = SHADER.find("PBR-6 各向异性").unwrap();
    let trans = SHADER.find("B 级完全版 transmission").unwrap();
    let ambient = SHADER.find("ambient_term = ambient_term * ao;").unwrap();
    assert!(
        aniso < trans && trans < ambient,
        "直接光项必须先于透射与环境合成"
    );
}
