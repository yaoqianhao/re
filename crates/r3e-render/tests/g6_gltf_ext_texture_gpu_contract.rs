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
    // B4 起逐槽解析搬到了 `material_ext_maps::resolve_ext_maps` 的表里
    // （17 个槽位的重复形状守不住 800 行门禁），transmission 仍是表的第 0 行。
    const EXT_MAPS: &str = include_str!("../src/renderer/material_ext_maps.rs");
    let maps_compact: String = EXT_MAPS.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(maps_compact.contains("data.ext_transmission_texture,"));
    assert!(MAT.contains("uniform.ext_map_flags = ext_map_flags"));
    // 14 号 binding 在 bind group 里（按表循环填：`tex_entry(14 + i as u32, view)`）。
    assert!(
        MAT.contains("binding: 14") || MAT.contains("tex_entry(14 + i as u32, view)"),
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
