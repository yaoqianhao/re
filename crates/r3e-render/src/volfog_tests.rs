use super::*;

#[test]
fn volfog_params_layout_matches_wgsl() {
    // 64 (mat4) + 16×16 = 320 字节（B11 后 224，B13 场参数 272 + 相机基 48）
    assert_eq!(std::mem::size_of::<VolFogParams>(), 320);
    assert_eq!(std::mem::size_of::<VolFogParams>() % 16, 0);
}

#[test]
fn shader_has_both_passes_and_blend_formula() {
    let wgsl = include_str!("volfog.wgsl");
    for token in [
        "fn hash3",
        "fn value_noise3",
        "fn fbm3",
        "fn fog_density_at",
        "fn raymarch_fog",
        "fn fs_raymarch",
        "fn fs_blend",
        "textureLoad(depth_tex",
        "fn froxel_density_at",
        "var<storage, read> froxel_grid",
        "params.fog0.x * shaped * hw + froxel_density_at(wp)",
        "fn hg_phase",
        "fn light_visibility",
        "fn beam_inscatter",
        "params.scatter.rgb + beam_inscatter(rd, p)",
        "fn fluid_density_at",
        "var<storage, read> fluid_field",
        "froxel_density_at(wp) + fluid_density_at(wp)",
    ] {
        assert!(wgsl.contains(token), "WGSL 缺少契约片段: {token}");
    }
}

#[test]
fn planned_passes_is_zero_when_neutral() {
    assert_eq!(
        VolFogPass::planned_passes(&VolumetricFogSettings::default()),
        0
    );
    let on = VolumetricFogSettings {
        density: 0.5,
        ..VolumetricFogSettings::default()
    };
    assert_eq!(VolFogPass::planned_passes(&on), VOLFOG_PASSES_PER_FRAME);
}
