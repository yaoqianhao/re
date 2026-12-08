//! 边技术原语库（P7）的跨 shader 契约。
//!
//! WGSL 没有 include 机制：`edge_common.wgsl` 是四函数真源，消费端 shader
//! 内嵌同名同体的副本。本测试把函数体抽取、归一化后逐字比对，任何一方
//! 单边修改都会变红。做法与 `fog_formula_parity.rs` 一致：零 GPU、零像素回归。
//!
//! 锁定的内容：
//! * 真源五函数齐全，且能被 naga 解析（语法正确）；
//! * UI shader 内嵌的 E1/E2 与真源逐字一致（保证 UI 渲染零变化）；
//! * shader.wgsl 的 fresnel_schlick 与真源 E3 同源（造边 RIM 底座）；
//! * E4 噪声阈值的关键常量与单调性锚点；
//! * E2 覆盖率与 UI 原内联公式数值等价（CPU 参考，逐点比对）；
//! * 粒子 shader 内嵌的 E5 与真源逐字一致，且 fs_main_textured 已接入修边（P8）。

const COMMON: &str = include_str!("../src/edge_common.wgsl");
const UI: &str = include_str!("../src/ui.wgsl");
const MAIN: &str = include_str!("../src/shader.wgsl");
const PARTICLE: &str = include_str!("../src/particle.wgsl");

/// 从源码中截取 `fn name(..) { ... }` 的完整函数体，用大括号配平找右边界。
fn extract_fn(src: &str, name: &str) -> String {
    let needle = format!("fn {}(", name);
    let start = src
        .find(&needle)
        .unwrap_or_else(|| panic!("源码缺少函数 {name}"));
    let brace = src[start..]
        .find('{')
        .unwrap_or_else(|| panic!("函数 {name} 缺少函数体"))
        + start;
    let mut depth = 0i32;
    let mut end = brace;
    for (i, ch) in src.char_indices() {
        if i < brace {
            continue;
        }
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = i + 1;
                    break;
                }
            }
            _ => {}
        }
    }
    src[start..end].to_string()
}

/// 归一化：去掉行注释与全部空白，再按别名表统一函数名差异。
fn normalize(src: &str, aliases: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for line in src.lines() {
        let line = line.split("//").next().unwrap_or("");
        out.push_str(line);
    }
    for (from, to) in aliases {
        out = out.replace(from, to);
    }
    out.chars().filter(|c| !c.is_whitespace()).collect()
}

fn body(src: &str, name: &str, aliases: &[(&str, &str)]) -> String {
    normalize(&extract_fn(src, name), aliases)
}

#[test]
fn common_has_all_five_primitives() {
    for name in [
        "edge_sd_rounded_box",
        "edge_coverage",
        "edge_fresnel_schlick",
        "edge_noise_threshold",
        "edge_quad_feather",
    ] {
        assert!(
            COMMON.contains(&format!("fn {}(", name)),
            "edge_common.wgsl 缺少原语 {name}"
        );
    }
}

#[test]
fn common_parses_with_naga() {
    match naga::front::wgsl::parse_str(COMMON) {
        Ok(module) => assert_eq!(module.functions.len(), 5, "真源应恰好五个纯函数"),
        Err(e) => panic!("edge_common.wgsl 解析失败：\n{}", e.emit_to_string(COMMON)),
    }
}

#[test]
fn ui_embedded_primitives_match_common() {
    // E1/E2 在 UI shader 内嵌，函数名与真源一致，无别名。
    for name in ["edge_sd_rounded_box", "edge_coverage"] {
        assert_eq!(
            body(UI, name, &[]),
            body(COMMON, name, &[]),
            "ui.wgsl 的 {name} 与真源不一致：单边修改会破坏 UI 零变化"
        );
    }
}

#[test]
fn ui_calls_common_primitives() {
    // 调用点也必须改过来，否则函数虽在但没被使用，零变化不成立。
    assert!(
        UI.contains("edge_sd_rounded_box(p, half_size, 0.0)"),
        "ui.wgsl 顶点阶段未调用 edge_sd_rounded_box"
    );
    assert!(
        UI.contains("edge_coverage(in.dist, aa)"),
        "ui.wgsl 片元阶段未调用 edge_coverage"
    );
    // 旧的 rounded_box 定义与内联 smoothstep 必须彻底消失。
    assert!(!UI.contains("fn rounded_box("), "ui.wgsl 仍保留旧 rounded_box 定义");
    assert!(
        !UI.contains("1.0 - smoothstep(-aa, aa, in.dist)"),
        "ui.wgsl 仍保留旧内联覆盖率公式"
    );
}

#[test]
fn fresnel_in_main_shader_matches_common() {
    // shader.wgsl 原函数名 fresnel_schlick，真源改名 edge_fresnel_schlick。
    let aliases = [("fresnel_schlick", "edge_fresnel_schlick")];
    assert_eq!(
        body(MAIN, "fresnel_schlick", &aliases),
        body(COMMON, "edge_fresnel_schlick", &[]),
        "shader.wgsl 的 fresnel_schlick 与真源 E3 不同源"
    );
}

#[test]
fn noise_threshold_constants_and_monotonicity() {
    // 常量锁死，防止日后有人换 hash 种子却只改一处。
    assert!(COMMON.contains("127.1, 311.7"), "E4 hash 点积常量被改动");
    assert!(COMMON.contains("43758.5453"), "E4 hash 缩放常量被改动");
    // CPU 参考：smoothstep(threshold-softness, threshold+softness, h) 单调不减。
    fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
    let (threshold, softness) = (0.5f32, 0.1f32);
    let mut prev = -1.0;
    for i in 0..=100 {
        let h = i as f32 / 100.0;
        let v = smoothstep(threshold - softness, threshold + softness, h);
        assert!(v >= prev, "E4 覆盖率应单调不减：h={h}");
        prev = v;
    }
    assert!((smoothstep(0.4, 0.6, 0.4) - 0.0).abs() < 1e-6);
    assert!((smoothstep(0.4, 0.6, 0.6) - 1.0).abs() < 1e-6);
}

#[test]
fn coverage_matches_original_inline_formula() {
    // 真源函数体的公式骨架必须与 UI 原内联式逐字一致：
    // `1.0 - smoothstep(-aa, aa, dist)`。归一化后比对整段 body，
    // 任何系数 / 符号漂移都会被抓住。
    let expected = normalize(
        "fn edge_coverage(dist: f32, aa: f32) -> f32 { return 1.0 - smoothstep(-aa, aa, dist); }",
        &[],
    );
    assert_eq!(
        body(COMMON, "edge_coverage", &[]),
        expected,
        "E2 已偏离 UI 原内联覆盖率公式"
    );
    // UI 的 aa 仍是 0.75，抽函数不得顺手改宽度。
    assert!(
        UI.contains("let aa = 0.75;"),
        "UI 抗锯齿宽度被改动（原为 0.75）"
    );
}

#[test]
fn particle_embedded_e5_matches_common() {
    // E5 在 particle.wgsl 内嵌，函数名与真源一致，无别名。
    assert_eq!(
        body(PARTICLE, "edge_quad_feather", &[]),
        body(COMMON, "edge_quad_feather", &[]),
        "particle.wgsl 的 E5 与真源不一致：单边修改会破坏修边口径"
    );
}

#[test]
fn particle_textured_path_uses_e5() {
    // 调用点必须落在 fs_main_textured 的 alpha 上，且四边遮罩生效。
    // 无贴图路径 fs_main 不得被误改（P8 只影响带贴图粒子）。
    let textured = extract_fn(PARTICLE, "fs_main_textured");
    assert!(
        textured.contains("edge_quad_feather(input.uv, TEXTURED_EDGE_FEATHER)"),
        "fs_main_textured 未调用 E5 四边羽化"
    );
    assert!(
        textured.contains("texel.a * falloff * edge_mask"),
        "fs_main_textured 的 alpha 未乘边缘遮罩"
    );
    let plain = extract_fn(PARTICLE, "fs_main");
    assert!(
        !plain.contains("edge_quad_feather"),
        "无贴图路径 fs_main 不应接入 E5"
    );
    assert!(
        PARTICLE.contains("const TEXTURED_EDGE_FEATHER: f32 = 0.12;"),
        "修边羽化宽度被改动（P8 验收值 0.12）"
    );
}

#[test]
fn quad_feather_edge_zero_center_one_and_monotonic() {
    // CPU 参考：与 E5 同式的实现，锁定边界 → 0、中心 → 1、过渡单调。
    fn edge_quad_feather(uvx: f32, uvy: f32, feather: f32) -> f32 {
        let edge_dist = 1.0 - uvx.abs().max(uvy.abs());
        let t = (edge_dist / feather).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
    let f = 0.12f32;
    // 四边：max(|uv|)=1 → edge_dist=0 → 遮罩 0。
    for uv in [(1.0, 0.0), (-1.0, 0.5), (0.3, -1.0), (0.0, 1.0)] {
        assert!(
            edge_quad_feather(uv.0, uv.1, f).abs() < 1e-6,
            "四边 uv={uv:?} 遮罩应为 0"
        );
    }
    // 中心：edge_dist=1 → 遮罩 1。
    assert!((edge_quad_feather(0.0, 0.0, f) - 1.0).abs() < 1e-6);
    // 沿 uv.x 从边到中心单调不减。
    let mut prev = -1.0;
    for i in 0..=100 {
        let x = 1.0 - i as f32 / 100.0;
        let v = edge_quad_feather(x, 0.0, f);
        assert!(v >= prev - 1e-6, "遮罩应单调不减：uv.x={x}");
        prev = v;
    }
}
