//! KHR_materials_sheen 的 IBL 与 albedoSheenScaling 契约。
//!
//! 对齐 Khronos glTF-Sample-Renderer：
//! * `ibl.glsl::getIBLRadianceCharlie`（Charlie 预滤波环境 + `u_CharlieLUT.b`）；
//! * `material_info.glsl::albedoSheenScalingLUT`（`lut_sheen_E.png`）；
//! * `pbr.frag:451-457` IBL 合成顺序、`pbr.frag:625-627` 直射 scaling。
//!
//! 这些断言钉住「资源打包在 binding 11 的 `.b/.a`、sheen 环境占 binding 39、
//! 合成在 clearcoat 之前 / AO 之前」这几条最容易悄悄回退的口径。

const SHADER: &str = include_str!("../src/shader.wgsl");
const LAYOUT: &str = include_str!("../src/renderer/material_layout.rs");
const MATERIAL: &str = include_str!("../src/renderer/material.rs");
const PROBE: &str = include_str!("../src/renderer/probe_state.rs");
const ENVMAP: &str = include_str!("../../r3e-core/src/envmap.rs");
const PREFILTER: &str = include_str!("../../r3e-core/src/envmap_prefilter.rs");
const BRDF: &str = include_str!("../../r3e-core/src/brdf_lut.rs");

#[test]
fn packed_lut_and_sheen_env_binding() {
    // 四通道 LUT：`.rg` GGX、`.b` Charlie、`.a` sheen E；不能各自占一个 binding。
    assert!(SHADER.contains("var t_brdf_lut: texture_2d<f32>;"));
    assert!(SHADER.contains("textureSampleLevel(t_brdf_lut, s_env, uv, 0.0).rg"));
    assert!(SHADER.contains("fn sheen_brdf_lut(ndv: f32, sheen_r: f32) -> f32"));
    assert!(SHADER.contains("textureSampleLevel(t_brdf_lut, s_env, uv, 0.0).b"));
    assert!(SHADER.contains("fn sheen_e_lut(ndv: f32, sheen_r: f32) -> f32"));
    assert!(SHADER.contains("textureSampleLevel(t_brdf_lut, s_env, uv, 0.0).a"));
    assert!(PROBE.contains("format: wgpu::TextureFormat::Rgba16Float"));
    assert!(PROBE.contains("bytes_per_row: Some(res * 8)"));
    assert!(BRDF.contains("include_bytes!(\"../assets/lut_sheen_E.bin\")"));
    assert!(BRDF.contains("pub fn build_brdf_lut(resolution: usize) -> Vec<[f32; 4]>"));

    // sheen 环境立方体常驻 binding 39，走单独的 s_env（不是材质采样器）。
    assert!(SHADER.contains("@group(1) @binding(39)"));
    assert!(SHADER.contains("var t_sheen_env: texture_cube<f32>;"));
    assert!(LAYOUT.contains("crate::shader_variants::SHEEN_ENV_BINDING"));
    // 绑定写在 `tex_entry(crate::shader_variants::SHEEN_ENV_BINDING, &self.sheen_env_cube)`，
    // rustfmt 会按宽度决定是否折行，所以分两段判，不锁死换行位置。
    assert!(MATERIAL.contains("crate::shader_variants::SHEEN_ENV_BINDING"));
    assert!(MATERIAL.contains("&self.sheen_env_cube"));
    assert!(PROBE.contains("fn sheen_cube_view"));
    assert!(PROBE.contains("envprobe::encode_sheen(prefiltered)"));
}

#[test]
fn charlie_ibl_matches_reference_sampling_formula() {
    // `lod = sheenRoughness * (u_MipCount - 1)`，参考 mipCount = 5。
    assert!(SHADER.contains("let lod = clamp(sheen_r, 0.0, 1.0) * 4.0;"));
    assert!(SHADER.contains("env_rotate_dir(reflection), lod"));
    assert!(SHADER.contains("* sheen_color * sheen_brdf_lut(ndv, sheen_r)"));
    assert!(PREFILTER.contains("pub const SHEEN_MIP_LEVELS: u32 = 5;"));
    assert!(PREFILTER.contains("pub const SHEEN_PREFILTER_SAMPLES: usize = 64;"));
    // Charlie 采样核与 filterColor 的 NdotL 加权。
    assert!(PREFILTER.contains("powf(alpha / (2.0 * alpha + 1.0))"));
    assert!(PREFILTER.contains("acc += sample_source_lod(source_mips, l, lod) * ndl;"));
    assert!(PREFILTER.contains("acc / weight"));
    // 探针生成时挂上 sheen 链。
    assert!(ENVMAP.contains("sheen: Some(sheen)"));
    assert!(ENVMAP.contains("pub fn sheen_mips(&self) -> Option<&[Cubemap]>"));
}

#[test]
fn sheen_composite_order_and_direct_scaling() {
    // IBL：f_sheen 加在底层 IBL 之后、clearcoat mix 之前，随后统一乘 AO。
    let sheen_at = SHADER
        .find("ambient_term = f_sheen + ambient_term * scaling;")
        .unwrap();
    let cc_at = SHADER
        .find("ambient_term = mix(ambient_term, cc_env * u_camera.env_zenith.w, cc_weight);")
        .unwrap();
    let ao_at = SHADER.find("ambient_term = ambient_term * ao;").unwrap();
    assert!(
        sheen_at < cc_at && cc_at < ao_at,
        "sheen → clearcoat → AO 的顺序不能变"
    );
    assert!(SHADER
        .contains("let scaling = clamp(1.0 - sheen_max * sheen_e_lut(ndv, sheen_r), 0.0, 1.0);"));
    assert!(SHADER
        .contains("let f_sheen = sheen_ibl(n, v, sheen_r, sheen_color) * u_camera.env_zenith.w;"));
    // 直射：min(E(NdotV), E(NdotL)) 只压底色 BRDF，sheen 项原样加上。
    assert!(
        SHADER.contains("let sheen_e = min(sheen_e_lut(ndv, sheen_r), sheen_e_lut(ndl, sheen_r));")
    );
    let scale_at = SHADER
        .find("let l_scale = clamp(1.0 - sheen_max * sheen_e, 0.0, 1.0);")
        .unwrap();
    let add_at = SHADER
        .find("diffuse = diffuse + sheen_color * sh;")
        .unwrap();
    assert!(scale_at < add_at, "scaling 必须先于 sheen 项相加");
}
