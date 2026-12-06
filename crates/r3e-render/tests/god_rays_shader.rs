//! B8 屏幕空间 God Rays 的跨端契约：常量比对 + naga 语义校验 + CPU 公式锚点。
//! 不开窗口、不建 GPU。公式权威实现在 `r3e_core::god_rays`，
//! `god_rays.wgsl` 逐字搬运，本测试锁住两边的关键常量与循环结构。

use r3e_core::{
    occlusion_value, radial_accumulate, radial_decay, sun_disk, GodRaysSettings,
    DEFAULT_GODRAYS_DECAY, DEFAULT_GODRAYS_DENSITY, DEFAULT_GODRAYS_EXPOSURE,
    DEFAULT_GODRAYS_SAMPLES, DEFAULT_GODRAYS_SUN_RADIUS, DEFAULT_GODRAYS_THRESHOLD,
    DEFAULT_GODRAYS_WEIGHT, GODRAYS_DIVISOR, MAX_GODRAYS_SAMPLES, MIN_GODRAYS_SAMPLES,
};

const WGSL: &str = include_str!("../src/god_rays.wgsl");

#[test]
fn wgsl_has_both_passes_and_formula_functions() {
    for token in [
        "fn sun_disk",
        "fn occlusion_value",
        "@fragment\nfn fs_occlusion",
        "@fragment\nfn fs_radial",
        "textureLoad(t_depth",
        "textureSampleLevel(t_primary, s_primary, coord, 0.0).r",
        "vec4<f32>(scatter, 0.0)",
    ] {
        assert!(WGSL.contains(token), "god_rays.wgsl 缺少标记: {token}");
    }
}

#[test]
fn constants_match_core() {
    assert_eq!(GODRAYS_DIVISOR, 2);
    assert_eq!(MIN_GODRAYS_SAMPLES, 8);
    assert_eq!(MAX_GODRAYS_SAMPLES, 64);
    assert_eq!(DEFAULT_GODRAYS_SAMPLES, 32);
    // WGSL 里采样数从 params.radial1.w 读，不写死常量；但 shader 必须按 u32 转
    assert!(WGSL.contains("let samples = u32(params.radial1.w);"));
    // CPU 缺省常量锁定，防止改动公式时一边改一边忘
    assert!((DEFAULT_GODRAYS_DENSITY - 0.85).abs() < 1e-6);
    assert!((DEFAULT_GODRAYS_DECAY - 0.96).abs() < 1e-6);
    assert!((DEFAULT_GODRAYS_WEIGHT - 0.42).abs() < 1e-6);
    assert!((DEFAULT_GODRAYS_EXPOSURE - 0.55).abs() < 1e-6);
    assert!((DEFAULT_GODRAYS_THRESHOLD - 0.6).abs() < 1e-6);
    assert!((DEFAULT_GODRAYS_SUN_RADIUS - 0.06).abs() < 1e-6);
}

#[test]
fn radial_loop_matches_cpu_reference() {
    // CPU: coord -= delta; sum += occlusion(coord) * decay * weight; decay *= decay_const
    for token in [
        "coord = coord - delta;",
        "decay * params.radial0.z",
        "decay = decay * params.radial0.y;",
        "sum * params.radial0.w * params.radial1.x",
    ] {
        assert!(WGSL.contains(token), "径向循环与 CPU 不同源: {token}");
    }
    // 深度可见性阈值：两边同为 0.9999
    assert!(WGSL.contains("depth >= 0.9999"));
}

#[test]
fn wgsl_parses_and_validates() {
    let module = match naga::front::wgsl::parse_str(WGSL) {
        Ok(m) => m,
        Err(e) => panic!("god_rays.wgsl 解析失败:\n{}", e.emit_to_string(WGSL)),
    };
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    if let Err(e) = validator.validate(&module) {
        panic!("god_rays.wgsl 语义校验失败: {e:?}");
    }
}

#[test]
fn cpu_formula_anchors_are_stable() {
    let disk = sun_disk([0.5, 0.3], [0.5, 0.3], 16.0 / 9.0, 0.1);
    assert!((disk - 1.0).abs() < 1e-6);
    assert_eq!(occlusion_value(1.0, 1.0, 3.0, 0.6, 0.5), 0.0);
    assert_eq!(occlusion_value(0.0, 0.0, 2.0, 0.6, 1.0), 1.4);
    assert!((radial_decay(0.96, 4) - 0.96f32.powi(4)).abs() < 1e-6);

    let s = GodRaysSettings {
        intensity: 2.0,
        samples: 16,
        ..Default::default()
    };
    let occ = |_uv: [f32; 2]| 1.0f32;
    let a = radial_accumulate([0.7, 0.6], &s, occ);
    assert!(a > 0.0 && a < 8.0, "CPU 累积锚点异常: {a}");
}
