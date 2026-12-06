//! B6 L3 雾体积的跨端契约：文字断言 shader 分支齐全 + naga 语义校验 +
//! CameraUniform 体积尾部布局 + CPU 纯函数与 WGSL 公式同源。不开窗口、不建 GPU。

use r3e_core::{fog_volume_factor, FogVolume, FogVolumeShape, MAX_FOG_VOLUMES};

const SHADER: &str = include_str!("../src/shader.wgsl");
const PARTICLE_SHADER: &str = include_str!("../src/gpu_particle.wgsl");
const CAMERA_UNIFORM_BYTES: usize = 624;

#[test]
fn fog_volume_shader_has_uniform_tail_and_tail_mix() {
    for token in [
        "fog_volume_count: vec4<f32>",
        "fog_volumes: array<vec4<f32>, 12>",
        "fn fog_volume_one",
        "fn fog_volume_at",
        "if u_camera.fog_volume_count.x > 0.5",
        "final_rgb = mix(final_rgb, vol.rgb, vol.w)",
        "shape: 1=box(三轴半尺寸) 2=sphere(extents.x 半径)",
    ] {
        assert!(
            SHADER.contains(token),
            "shader.wgsl 缺少 B6 体积标记: {token}"
        );
    }
}

#[test]
fn particle_shader_has_shadow_and_volume_semantics() {
    for token in [
        "@group(0) @binding(7) var fog_shadow_map: texture_depth_2d_array",
        "@group(0) @binding(8) var fog_shadow_sampler: sampler_comparison",
        "@group(0) @binding(9) var<uniform> fog_shadow: FogShadow",
        "fn fog_shadow_sample_level",
        "fn fog_shadow_visibility",
        "fn fog_shadow_alpha",
        "distance_fade * shadow",
        "@group(0) @binding(10) var<uniform> fog_volume_uniform: FogVolumeUniform",
        "fn fog_volume_one",
        "fn fog_volume_at",
        "let fog_volume = fog_volume_at(input.world_position)",
        "* shadow * volume_alpha",
    ] {
        assert!(
            PARTICLE_SHADER.contains(token),
            "gpu_particle.wgsl 缺少 B6 标记: {token}"
        );
    }
}

#[test]
fn camera_uniform_volume_tail_is_16_aligned() {
    assert_eq!(CAMERA_UNIFORM_BYTES % 16, 0);
    assert_eq!(MAX_FOG_VOLUMES, 4);
    let order = [
        SHADER.find("fog_volume_count: vec4<f32>"),
        SHADER.find("fog_volumes: array<vec4<f32>, 12>"),
    ];
    assert!(order.iter().all(|o| o.is_some()));
    assert!(order[0] < order[1]);
}

#[test]
fn wgsl_both_parse_and_validate() {
    for src in [SHADER, PARTICLE_SHADER] {
        let module = match naga::front::wgsl::parse_str(src) {
            Ok(m) => m,
            Err(e) => panic!("WGSL 解析失败:\n{}", e.emit_to_string(src)),
        };
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        if let Err(e) = validator.validate(&module) {
            panic!("WGSL 语义校验失败: {e:?}");
        }
    }
}

#[test]
fn cpu_volume_formula_anchors_match_wgsl_semantics() {
    // box：中心满权重，边界外 0，羽化带内介于 (0, density)。
    let box_v = FogVolume {
        shape: FogVolumeShape::Box,
        center: [0.0, 0.0, 0.0],
        extents: [2.0, 1.0, 1.0],
        feather: 0.25,
        density: 0.8,
        ..FogVolume::default()
    };
    let center = fog_volume_factor(&box_v, [0.0, 0.0, 0.0]);
    assert!((center - 0.8).abs() < 1e-5);
    assert_eq!(fog_volume_factor(&box_v, [3.0, 0.0, 0.0]), 0.0);
    let edge = fog_volume_factor(&box_v, [1.9, 0.0, 0.0]);
    assert!(edge > 0.0 && edge < 0.8);
    // sphere：按 x 半径。
    let sphere = FogVolume {
        shape: FogVolumeShape::Sphere,
        center: [1.0, 2.0, 3.0],
        extents: [2.0, 0.0, 0.0],
        feather: 0.2,
        density: 1.0,
        ..FogVolume::default()
    };
    assert_eq!(fog_volume_factor(&sphere, [1.0, 2.0, 3.0]), 1.0);
    assert_eq!(fog_volume_factor(&sphere, [5.0, 2.0, 3.0]), 0.0);
}
