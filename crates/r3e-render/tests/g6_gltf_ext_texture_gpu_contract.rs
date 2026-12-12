//! 扩展贴图到 GPU 的链路契约。

const SHADER: &str = include_str!("../src/shader.wgsl");
const MESH: &str = include_str!("../../r3e-core/src/mesh.rs");
const TI: &str = include_str!("../../r3e-asset/src/texture_import.rs");
const MAT: &str = include_str!("../src/renderer/material.rs");
const PBR: &str = include_str!("../src/pbr.rs");

#[test]
fn gltf_ext_texture_reaches_gpu() {
    // shader：1 个扩展贴图 binding（sampled texture 上限 16）。
    assert!(SHADER.contains("@group(1) @binding(14)"));
    assert!(SHADER.contains("var t_ext_transmission: texture_2d<f32>;"));
    assert!(SHADER.contains("ext_map_flags.x, t_ext_transmission"));
    // 死绑定 scene_depth 已移除腾槽。
    assert!(!SHADER.contains("scene_depth_tex"));
    // uniform 扩到 448B，新增 ext_map_flags。
    assert!(PBR.contains("pub ext_map_flags: [f32; 4]"));
    const PBR_TESTS: &str = include_str!("../src/pbr_tests.rs");
    assert!(
        PBR_TESTS.contains("size_of::<MaterialUniform>()"),
        "MaterialUniform 大小断言已外移"
    );
    // 数据链路：AIR → MaterialData → uniform。
    assert!(MESH.contains("pub ext_transmission_texture: Option<(AssetId, u32)>"));
    assert!(TI.contains("info.ext_transmission_texture.map(|i| (asset, i))"));
    let mat_compact: String = MAT.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(mat_compact.contains("data.ext_transmission_texture,library"));
    assert!(MAT.contains("uniform.ext_map_flags = ext_map_flags"));
    // 14 号 binding 在 bind group 里（展开式或压缩式，B1 起改成 `tex_entry(N, ..)`）。
    assert!(
        MAT.contains("binding: 14") || MAT.contains("tex_entry(14, "),
        "material.rs 必须给 14 号 binding 提供 entry"
    );
}

#[test]
fn gltf_ext_texture_shader_validates() {
    let m = naga::front::wgsl::parse_str(SHADER)
        .unwrap_or_else(|e| panic!("shader 解析失败: {}", e.emit_to_string(SHADER)));
    let mut v = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    v.validate(&m)
        .unwrap_or_else(|e| panic!("shader 验证失败: {e:?}"));
}
