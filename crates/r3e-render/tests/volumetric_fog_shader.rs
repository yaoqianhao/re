//! B7a L4 体积雾场的跨端契约：常量比对 + naga 语义校验 + CPU 公式锚点。
//! 不开窗口、不建 GPU。公式权威实现在 `r3e_core::volumetric_fog`，
//! `volfog.wgsl` 逐字搬运，本测试锁住两边的关键常量与函数体。

use r3e_core::{
    beam_light_visibility, fbm3, fog_density_at, froxel_density_at, hash3, hg_phase, raymarch_fog,
    value_noise3, BeamScatteringSettings, FroxelSettings, VolumetricFogSettings,
    DEFAULT_VOLFOG_STEPS, MAX_VOLFOG_STEPS, VOLFOG_OCTAVES,
};

const WGSL: &str = include_str!("../src/volfog.wgsl");

#[test]
fn wgsl_has_all_formula_functions_and_two_passes() {
    for token in [
        "fn hash3",
        "fn vsmooth",
        "fn value_noise3",
        "fn fbm3",
        "fn fog_density_at",
        "fn world_at",
        "fn raymarch_fog",
        "fn froxel_density_at",
        "fn hg_phase",
        "fn light_visibility",
        "fn beam_inscatter",
        "var<storage, read> froxel_grid",
        "@fragment\nfn fs_raymarch",
        "@fragment\nfn fs_blend",
        "textureLoad(depth_tex, coord, 0)",
        "params.cam_basis0.xyz",
        "params.cam_basis1.xyz",
        "params.cam_basis2.xyz",
    ] {
        assert!(WGSL.contains(token), "volfog.wgsl 缺少标记: {token}");
    }
}

#[test]
fn hash_constants_match_core() {
    // core 里的 hash3 常量：374761393 / 668265263 / 1274126177 / >>13 / >>16 / 0x00FFFFFF
    for token in [
        "374761393u",
        "668265263u",
        "1274126177u",
        "h >> 13u",
        "h >> 16u",
        "0x00FFFFFFu",
        "16777215.0",
    ] {
        assert!(WGSL.contains(token), "hash 常量与 core 不一致: {token}");
    }
}

#[test]
fn fbm_octaves_and_normalization_match_core() {
    assert_eq!(VOLFOG_OCTAVES, 4);
    assert_eq!(DEFAULT_VOLFOG_STEPS, 24);
    assert_eq!(MAX_VOLFOG_STEPS, 32);
    assert!(WGSL.contains("for (var k = 0; k < 4; k = k + 1)"));
    assert!(WGSL.contains("sum / 0.9375"));
}

#[test]
fn density_offset_and_blend_formula_match() {
    // 17.3 / 9.1 / 5.7 是 hash3(0,0,0)=0 的规避偏移，两边必须同值
    for token in ["17.3", "9.1", "5.7"] {
        assert!(WGSL.contains(token), "密度场偏移与 core 不一致: {token}");
    }
    // alpha 混合的输入：scatter 与 coverage 由 WGSL 产出，rust 侧用 One/OneMinusSrcAlpha
    assert!(WGSL.contains("let shaped = n * n * (3.0 - 2.0 * n)"));
    assert!(WGSL.contains("params.fog0.x * shaped * hw"));
    assert!(WGSL.contains("transmittance * a * (params.scatter.rgb + beam_inscatter(rd, p))"));
}

#[test]
fn froxel_formula_linearization_and_strength_match_core() {
    // 线性化索引与三线性采样两边同源：把整格填 3、strength=2 → 中心密度恒 6。
    for token in [
        "(cell.z * d + cell.y) * d + cell.x",
        "u32(clamp(base.x + dx, 0, dim_i - 1))",
        "let coord = uvw * f32(d) - vec3<f32>(0.5)",
        "return strength * sum;",
        "params.fog0.x * shaped * hw + froxel_density_at(wp)",
    ] {
        assert!(WGSL.contains(token), "froxel WGSL 缺少契约片段: {token}");
    }
    let f = FroxelSettings {
        enabled: true,
        resolution: 8,
        bounds_min: [-1.0; 3],
        bounds_max: [1.0; 3],
        strength: 2.0,
    };
    let grid = vec![3u32; 512];
    let d = froxel_density_at(&f, &grid, [0.0, 0.0, 0.0]);
    assert!((d - 6.0).abs() < 1e-5, "中心密度应为 2·3 = 6: {d}");
    assert_eq!(froxel_density_at(&f, &grid, [5.0, 0.0, 0.0]), 0.0);
    // 缺省 froxel 不参与任何计算。
    assert_eq!(
        froxel_density_at(&FroxelSettings::default(), &grid, [0.0; 3]),
        0.0
    );
}

#[test]
fn beam_single_scattering_formula_matches_core() {
    // CPU/WGSL 同源的三段：HG 相函数、朝光遮挡积分、视线散射叠加。
    for token in [
        "let denom = max(1.0 + g2 - 2.0 * g * cos_theta, 1e-4)",
        "return (1.0 - g2) / (denom * sqrt(denom));",
        "tau = tau + fog_density_at(q) * params.fog0.w * step_len;",
        "return clamp(exp(-tau), 0.0, 1.0);",
        "clamp(dot(rd, params.beam0.xyz), -1.0, 1.0)",
        "params.beam1.rgb * (params.beam0.w * phase * light_visibility(p))",
    ] {
        assert!(WGSL.contains(token), "beam WGSL 缺少契约片段: {token}");
    }
    assert_eq!(hg_phase(0.0, 0.0), 1.0);
    assert!(hg_phase(1.0, 0.45) > hg_phase(-1.0, 0.45));

    // 同一条视线，把光方向翻转 180°：覆盖度不变、散射显著变化。
    let s = VolumetricFogSettings {
        density: 0.5,
        beam: BeamScatteringSettings {
            enabled: true,
            intensity: 2.0,
            shadow_steps: 0,
            ..BeamScatteringSettings::default()
        },
        ..VolumetricFogSettings::default()
    };
    let toward = VolumetricFogSettings {
        beam: BeamScatteringSettings {
            direction: [0.0, 0.0, -1.0],
            ..s.beam
        },
        ..s
    };
    let away = VolumetricFogSettings {
        beam: BeamScatteringSettings {
            direction: [0.0, 0.0, 1.0],
            ..s.beam
        },
        ..s
    };
    let ro = [0.0, 0.0, 4.0];
    let rd = [0.0, 0.0, -1.0];
    let a = raymarch_fog(&toward, ro, rd, 12.0, 24, 0.0);
    let b = raymarch_fog(&away, ro, rd, 12.0, 24, 0.0);
    assert!((a.coverage - b.coverage).abs() < 1e-6);
    assert!(a.scatter[0] > b.scatter[0] * 3.0);

    // 朝光遮挡必须真的降低可见度。
    let with_shadow = VolumetricFogSettings {
        density: 0.8,
        beam: BeamScatteringSettings {
            enabled: true,
            shadow_steps: 6,
            shadow_length: 8.0,
            ..BeamScatteringSettings::default()
        },
        ..VolumetricFogSettings::default()
    };
    assert!(beam_light_visibility(&with_shadow, None, [0.0, 0.0, 0.0], 0.0) < 1.0);
}

#[test]
fn wgsl_parses_and_validates() {
    let module = match naga::front::wgsl::parse_str(WGSL) {
        Ok(m) => m,
        Err(e) => panic!("volfog.wgsl 解析失败:\n{}", e.emit_to_string(WGSL)),
    };
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    if let Err(e) = validator.validate(&module) {
        panic!("volfog.wgsl 语义校验失败: {e:?}");
    }
}

#[test]
fn cpu_formula_anchors_are_stable() {
    // CPU 纯函数给出稳定锚点：契约测试锁住数值，WGSL 搬运错误会在截图对比时暴露。
    assert_eq!(hash3([0, 0, 0]), 0.0);
    let h = hash3([3, -2, 5]);
    assert!((0.0..1.0).contains(&h));
    assert!((value_noise3([3.0, -2.0, 5.0]) - h).abs() < 1e-6);
    let n = fbm3([0.3, 1.7, -0.9]);
    assert!((0.0..=1.0).contains(&n));

    let s = VolumetricFogSettings {
        density: 0.6,
        ..VolumetricFogSettings::default()
    };
    let d = fog_density_at(&s, [0.0, 0.0, 0.0], 0.0);
    assert!(d > 0.0, "加偏移后原点密度不应为 0");
    let sample = raymarch_fog(&s, [0.0, 0.0, 4.0], [0.0, 0.0, -1.0], 12.0, 24, 0.0);
    assert!(sample.coverage > 0.0 && sample.coverage <= 1.0);
    assert!(sample.scatter.iter().all(|v| *v >= 0.0));
}
