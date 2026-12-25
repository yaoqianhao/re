//! 边技术原语库（P7）的跨 shader 契约。
//!
//! WGSL 没有 include 机制：`edge_common.wgsl` 是四函数真源，消费端 shader
//! 内嵌同名同体的副本。本测试把函数体抽取、归一化后逐字比对，任何一方
//! 单边修改都会变红。做法与 `fog_formula_parity.rs` 一致：零 GPU、零像素回归。
//!
//! 锁定的内容：
//! * 真源七函数齐全，且能被 naga 解析（语法正确）；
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
fn common_has_all_fifteen_primitives() {
    for name in [
        "edge_sd_rounded_box",
        "edge_coverage",
        "edge_fresnel_schlick",
        "edge_noise_threshold",
        "edge_quad_feather",
        "edge_apply_rim",
        "edge_depth_outline",
        "edge_burn_band",
        "edge_toon_coverage",
        "edge_inset_mask",
        "mdex_wave",
        "mdex_channel",
        "mdex_hue_rotate",
        "mdex_triggered_time",
        "mdex_uv_transform",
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
        Ok(module) => assert_eq!(module.functions.len(), 15, "真源应恰好十五个纯函数"),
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
    // 距离在片元阶段按局部像素坐标求（四角 sd 恒 0，按顶点插值会让整条通道恒半透明）。
    assert!(
        UI.contains("edge_sd_rounded_box(p, half_size, 0.0)"),
        "ui.wgsl 片元阶段未调用 edge_sd_rounded_box"
    );
    assert!(
        UI.contains("edge_coverage(dist, aa)"),
        "ui.wgsl 片元阶段未调用 edge_coverage"
    );
    // 旧的 rounded_box 定义与内联 smoothstep 必须彻底消失。
    assert!(
        !UI.contains("fn rounded_box("),
        "ui.wgsl 仍保留旧 rounded_box 定义"
    );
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

#[test]
fn rim_primitive_matches_main_shader() {
    // E6 在 shader.wgsl 内嵌，函数名与真源一致，无别名。
    assert_eq!(
        body(MAIN, "edge_apply_rim", &[]),
        body(COMMON, "edge_apply_rim", &[]),
        "shader.wgsl 的 E6 与真源不一致"
    );
}

#[test]
fn main_shader_rim_uses_reserved_alpha_slots() {
    // RIM 走 alpha.yzw 保留位，默认 0 时整段跳过（零迁移）。
    // 按行归一化，避免 CRLF/LF 差异造成假阴性。
    // D5 补齐后：RIM 强度/幂次走 MDEX 槽 4/5（dyn_rim / dyn_rim_power），
    // base 取自静态 alpha.y/z，零通道时逐像素等价旧行为。
    let rim_lines: Vec<&str> = MAIN
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| {
            l.contains("if dyn_rim > 0.0")
                || l.contains("edge_apply_rim(ndv, dyn_rim_power)")
                || l.contains("rim_factor * dyn_rim")
        })
        .collect();
    assert_eq!(
        rim_lines.len(),
        3,
        "shader.wgsl 的 RIM 叠加段被改动或缺失：{rim_lines:?}"
    );
    // alpha.x 的静态值仍是槽 3 的 base，不得挪位。
    assert!(MAIN.contains("let dyn_alpha = mdex_channel(u_material.channels[3], mdex_time_3)"));
}

#[test]
fn rim_and_depth_outline_numeric_anchors() {
    // E6：正对 (cos=1) → 0，掠射 (cos=0) → 1，幂次越大收束越窄。
    fn rim(cos_theta: f32, power: f32) -> f32 {
        (1.0 - cos_theta.clamp(0.0, 1.0)).powf(power.max(1e-4))
    }
    assert!(rim(1.0, 3.0).abs() < 1e-6, "正对 RIM 应为 0");
    assert!((rim(0.0, 3.0) - 1.0).abs() < 1e-6, "掠射 RIM 应为 1");
    let mid = 0.5;
    assert!(rim(mid, 6.0) < rim(mid, 2.0), "幂次越大边缘越窄");
    // E7：中心与四邻深度相等 → 0；出现断崖 → 接近 1；阈值以下视为 0。
    fn outline(c: f32, n: f32, s: f32, e: f32, w: f32, threshold: f32) -> f32 {
        let d = (c - n)
            .abs()
            .max((c - s).abs())
            .max((c - e).abs())
            .max((c - w).abs());
        let t = ((d - threshold) / threshold).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
    assert!(outline(0.5, 0.5, 0.5, 0.5, 0.5, 0.01).abs() < 1e-6);
    assert!(outline(0.5, 0.9, 0.5, 0.5, 0.5, 0.01) > 0.99);
    assert!(outline(0.5, 0.501, 0.5, 0.5, 0.5, 0.01).abs() < 1e-6);
}

#[test]
fn edge_pass_shader_embeds_e7_verbatim() {
    // E7 在 edge.wgsl 内嵌（描边后处理），函数名与真源一致，无别名。
    let edge_shader = include_str!("../src/edge.wgsl");
    assert_eq!(
        body(edge_shader, "edge_depth_outline", &[]),
        body(COMMON, "edge_depth_outline", &[]),
        "edge.wgsl 的 E7 与真源不一致"
    );
}

#[test]
fn edge_settings_neutral_by_default() {
    // 缺省造边设置必须全关，保证老场景逐像素不变（零迁移）。
    let s = r3e_core::EdgeSettings::default();
    assert!(s.is_neutral(), "EdgeSettings 缺省应关闭");
    assert_eq!(s.outline_intensity, 0.0);
    assert_eq!(s.occlude_intensity, 0.0);
    // sanitized 不得把 NaN 变成开启状态。
    let bad = r3e_core::EdgeSettings {
        outline_intensity: f32::NAN,
        occlude_intensity: f32::INFINITY,
        ..Default::default()
    }
    .sanitized();
    assert!(bad.is_neutral(), "非法强度不得开启造边");
}

#[test]
fn swap_edge_primitives_match_main_shader() {
    // E4/E8/E9 在 shader.wgsl 内嵌（换边接入），函数名与真源一致，无别名。
    for name in [
        "edge_noise_threshold",
        "edge_burn_band",
        "edge_toon_coverage",
    ] {
        assert_eq!(
            body(MAIN, name, &[]),
            body(COMMON, name, &[]),
            "shader.wgsl 的 {name} 与真源不一致"
        );
    }
}

#[test]
fn main_shader_swap_edge_uses_reserved_vec4() {
    // 换边走新增的第七个 vec4 `edge`，缺省 mode=0 时整段跳过。
    let lines: Vec<&str> = MAIN
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| {
            l.contains("let edge_mode = u32(u_material.edge.x + 0.5)")
                || l.contains("var mask = edge_noise_threshold(uv_tiled")
                || l.contains("let band = edge_burn_band(mask")
                || l.contains("let stepped = edge_toon_coverage(lum")
                || l.contains("final_rgb = final_rgb + burn_glow")
        })
        .collect();
    assert_eq!(lines.len(), 5, "shader.wgsl 换边段被改动或缺失：{lines:?}");
    // 溶解/消融必须走 discard（复用 alphaTest 裁剪通道），阈值支持时间推进。
    assert!(
        MAIN.lines().any(|l| l.contains("if mask < threshold")),
        "溶解未走 discard 通道"
    );
}

#[test]
fn burn_band_and_toon_numeric_anchors() {
    // E8：mask 正好在阈值 → 1，远离阈值（超过 width）→ 0。
    fn burn(mask: f32, threshold: f32, width: f32) -> f32 {
        let d = (mask - threshold).abs();
        let w = width.max(1e-4);
        let t = (d / w).clamp(0.0, 1.0);
        1.0 - t * t * (3.0 - 2.0 * t)
    }
    assert!((burn(0.5, 0.5, 0.1) - 1.0).abs() < 1e-6);
    assert!(burn(0.7, 0.5, 0.1).abs() < 1e-6, "超出带宽应为 0");
    // E9：2 档时 [0,0.5) → 0、[0.5,1] → 1；steps<2 退化为直通。
    fn toon(coverage: f32, steps: f32) -> f32 {
        let n = steps.floor().max(1.0);
        (coverage.clamp(0.0, 1.0) * n + 0.5).floor() / n
    }
    assert!(toon(0.2, 2.0).abs() < 1e-6);
    assert!((toon(0.8, 2.0) - 1.0).abs() < 1e-6);
    assert!((toon(0.8, 1.0) - 1.0).abs() < 1e-6, "1 档应直通为 1");
}

#[test]
fn swap_edge_settings_neutral_by_default() {
    // 缺省换边必须关闭，且 build_full 写出的 edge.x=0（零迁移）。
    let decl = r3e_core::SceneMaterialDecl::default();
    assert_eq!(decl.edge_mode, 0, "缺省换边模式应为关闭");
    // 非法 mode 收敛到 0..3，非法阈值/软度不得开启换边。
    let bad = r3e_core::SceneMaterialDecl {
        edge_mode: 99,
        edge_threshold: f32::NAN,
        edge_softness: f32::INFINITY,
        ..Default::default()
    }
    .sanitized();
    assert_eq!(bad.edge_mode, 4, "超上限模式应夹到 4");
    assert_eq!(bad.edge_threshold, 0.0, "非法阈值应归零");
}

#[test]
fn inset_mask_primitive_matches_main_shader() {
    // E10 在 shader.wgsl 内嵌（从边缘消融），函数名与真源一致，无别名。
    assert_eq!(
        body(MAIN, "edge_inset_mask", &[]),
        body(COMMON, "edge_inset_mask", &[]),
        "shader.wgsl 的 E10 与真源不一致"
    );
}

#[test]
fn inset_mask_edge_zero_center_one() {
    // E10：uv 到最近边距离，边缘 0、中心 1（CPU 参考同式）。
    fn inset(uvx: f32, uvy: f32) -> f32 {
        let d = uvx.min(1.0 - uvx).min(uvy.min(1.0 - uvy));
        (d * 2.0).clamp(0.0, 1.0)
    }
    assert!(inset(0.0, 0.5).abs() < 1e-6, "边缘应为 0");
    assert!(inset(1.0, 1.0).abs() < 1e-6, "角点应为 0");
    assert!((inset(0.5, 0.5) - 1.0).abs() < 1e-6, "中心应为 1");
    // 从左边缘到中心（uv.x: 0→0.5）单调不减；再到右边缘对称不增。
    let mut prev = -1.0;
    for i in 0..=50 {
        let x = i as f32 / 100.0;
        let v = inset(x, 0.5);
        assert!(v >= prev - 1e-6, "左半段应单调不减：uv.x={x}");
        prev = v;
    }
    let mut prev = 2.0;
    for i in 50..=100 {
        let x = i as f32 / 100.0;
        let v = inset(x, 0.5);
        assert!(v <= prev + 1e-6, "右半段应单调不增：uv.x={x}");
        prev = v;
    }
}

#[test]
fn dynamic_dissolve_time_drive_and_camera_layout() {
    // 时间驱动：edge.w=speed>0 时阈值 = edge.y + time×speed。
    let lines: Vec<&str> = MAIN
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| {
            l.contains("u_camera.frame_time.x * u_material.edge.w")
                || l.contains("let threshold = dyn_dissolve + progress")
                || l.contains("mask = edge_inset_mask(in.uv)")
        })
        .collect();
    assert_eq!(lines.len(), 3, "动态消融时间驱动段被改动：{lines:?}");
    // Camera 末尾必须有 frame_time，与 renderer/uniforms.rs 同源。
    assert!(
        MAIN.contains("frame_time: vec4<f32>,"),
        "shader.wgsl Camera 缺 frame_time"
    );
    let terrain = include_str!("../src/terrain.wgsl");
    assert!(
        terrain.contains("frame_time: vec4<f32>,"),
        "terrain.wgsl Camera 缺 frame_time"
    );
}

#[test]
fn mdex_primitives_match_main_shader() {
    // MDEX1/MDEX2 在 shader.wgsl 内嵌（D2 接线），函数名与真源一致，无别名。
    for name in [
        "mdex_wave",
        "mdex_channel",
        "mdex_hue_rotate",
        "mdex_triggered_time",
        "mdex_uv_transform",
    ] {
        assert_eq!(
            body(MAIN, name, &[]),
            body(COMMON, name, &[]),
            "shader.wgsl 的 {name} 与真源不一致"
        );
    }
}

#[test]
fn main_shader_wires_d2_four_channels() {
    // D2 接 4 通道：emissive(0) / roughness(2) / uv_u(8) / uv_v(9)。
    let lines: Vec<&str> = MAIN
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| {
            l.contains("u_material.channels[0]")
                || l.contains("u_material.channels[2]")
                || l.contains("u_material.channels[8]")
                || l.contains("u_material.channels[9]")
                || l.contains("dyn_roughness")
                || l.contains("dyn_emissive")
                || l.contains("mdex_uv_u, mdex_uv_v")
        })
        .collect();
    // 7 = 原四点（channels 0/2/8/9 ×2 + uv 偏移）+ 1 行新的
    // 「自发光渗进基色」消费点（emissive_composite.x > 0 时才走，缺省 0 零迁移）。
    assert_eq!(lines.len(), 8, "D2 四通道接线被改动：{lines:?}");
    // 四个替换点必须生效：roughness 与 emissive 走 dyn 值，uv 加偏移。
    assert!(MAIN.contains("var roughness_scalar = dyn_roughness;"));
    assert!(
        MAIN.contains("+ u_material.emissive.rgb * emissive_map_term * dyn_emissive"),
        "D2 动态自发光接线被改（阶段 B 增加了 emissiveStrength 乘法）"
    );
    assert!(MAIN.contains("+ vec2<f32>(mdex_uv_u, mdex_uv_v)"));
}
