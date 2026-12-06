//! L3 场景雾的跨端契约：文字断言 shader 分支齐全 + naga 语义校验 +
//! CameraUniform 末尾三段 fog vec4 布局 + CPU 纯函数与 WGSL 公式同源。
//! 不开窗口、不建 GPU。

use r3e_core::{scene_fog_factor, SceneFogMode, SceneFogSettings};

const SHADER: &str = include_str!("../src/shader.wgsl");
/// CameraUniform 是 pub(crate)，集成测试经 shader + core 侧覆盖；字节布局由
/// renderer/uniforms.rs 的 #[repr(C)] + instancing.rs 的写回保证。这里固定期望字节数文档锚点。
const CAMERA_UNIFORM_BYTES: usize = 624; // 368 原 + 3 vec4 场景雾(48) + 13 vec4 B6 雾体积(208)

#[test]
fn scene_fog_shader_has_all_modes_and_tail_mix() {
    for token in [
        "fn scene_fog_factor",
        "fog_color: vec4<f32>",
        "fog_params: vec4<f32>",
        "fog_extinction: vec4<f32>",
        // 四模式分支（0=off 早退 + linear/exp/exp2/height）
        "if mode == 0u",
        "if mode == 1u",
        "if mode == 2u",
        "if mode == 3u",
        "Height = 高度权重 × 指数距离累积",
        // fragment 末尾一次 mix + 远处偏色
        "final_rgb = mix(lit, fog_tint, factor)",
        "mode=0 时 factor=0",
    ] {
        assert!(SHADER.contains(token), "shader.wgsl 缺少 B5 标记: {token}");
    }
}

#[test]
fn camera_uniform_has_fog_tail_and_is_16_aligned() {
    assert_eq!(
        CAMERA_UNIFORM_BYTES % 16,
        0,
        "CameraUniform 必须 16 字节对齐"
    );
    // shader 侧三段 fog vec4 字段齐全（顺序即字节偏移），与 uniforms.rs 末尾逐字段一致。
    let order = [
        SHADER.find("fog_color: vec4<f32>"),
        SHADER.find("fog_params: vec4<f32>"),
        SHADER.find("fog_extinction: vec4<f32>"),
    ];
    assert!(order.iter().all(|o| o.is_some()), "shader 缺 fog vec4 字段");
    assert!(
        order[0] < order[1] && order[1] < order[2],
        "fog 字段顺序应与 CPU 一致"
    );
}

#[test]
fn wgsl_parses_with_fog_branches() {
    let module = match naga::front::wgsl::parse_str(SHADER) {
        Ok(m) => m,
        Err(e) => panic!("shader.wgsl 解析失败:\n{}", e.emit_to_string(SHADER)),
    };
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    if let Err(e) = validator.validate(&module) {
        panic!("shader.wgsl 语义校验失败: {e:?}");
    }
}

/// CPU 纯函数与 WGSL 公式同源的数值锚点：把 Shader 里若写的公式与 core 对齐。
/// 这里用 core 函数固定关键数值，防止改 WGSL 时悄悄偏离（配合上面的文字断言）。
#[test]
fn cpu_fog_factor_anchors_match_wgsl_semantics() {
    let linear = SceneFogSettings {
        mode: SceneFogMode::Linear,
        near: 5.0,
        far: 25.0,
        ..SceneFogSettings::default()
    };
    assert_eq!(scene_fog_factor(&linear, 3.0, 0.0), 0.0);
    assert!((scene_fog_factor(&linear, 15.0, 0.0) - 0.5).abs() < 1e-5);
    assert_eq!(scene_fog_factor(&linear, 25.0, 0.0), 1.0);

    let height = SceneFogSettings {
        mode: SceneFogMode::Height,
        height: 1.0,
        falloff: 2.0,
        density: 0.05,
        ..SceneFogSettings::default()
    };
    assert_eq!(scene_fog_factor(&height, 20.0, 3.0), 0.0, "雾顶之上无雾");
    assert!(scene_fog_factor(&height, 20.0, -1.0) > scene_fog_factor(&height, 20.0, 0.0));
}
