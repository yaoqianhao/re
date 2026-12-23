//! `KHR_materials_scatter` 的**渲染侧**契约（B4）。
//!
//! 算法真源是 `glTF-Sample-Renderer` 的 `pbr.frag` / `material_info.glsl`：
//!
//! * 薄壁模式（`thicknessFactor` 缺省或 0）—— **改写表面 BSDF**：
//!   ```text
//!   base = mix(diffuse_brdf(baseColor),
//!              mix(specular_btdf * baseColor,
//!                  scatter_bsdf(multiscatterColor, g),
//!                  scatterStrength),
//!              transmission)
//!   scatter_bsdf = (1/π)·color·((1+g)/2)   // 光与视线分居两半球（前向）
//!                = (1/π)·color·((1-g)/2)   // 同半球（后向）
//!   ```
//! * 体积模式（`thicknessFactor > 0`）—— 表面 BSDF **不变**，只往介质里加
//!   `σ_s = σ_t·ρ_ss`（Kulla-Conty 映射）。
//!
//! 本仓没有做随机游走 / 扩散 pass（那是路线图里「体积模式要新 pass」那一半），
//! 体积模式用**光学深度近似**：被散射掉的比例 `1 - exp(-t·σ_t)` 当权重。
//! 这个近似必须明说，否则后人会以为 `σ_s` 真进了介质。
//!
//! 四个失效模式在这里锚成字符串 —— 全都**能编译、都出图**，只是物理意义不对：
//!
//! 1. 散射色去染**正面漫反射**（把后向项加进 `ambient_term` 的 `irradiance`）：
//!    骷髅从「青绿 + 白色漫反射」变成一块平整的青色磨砂，max_delta 157 → 114；
//! 2. `attenuationDistance` 缺省（= 无限吸收）时权重取 1 而不是 0：
//!    `ScatterAnemone` 从 0.89% 顶到 6.2%，触手被染黑；
//! 3. 强度图取 `.r`（规范是 **A 通道**）：灰度图上数值相近，看不出差别；
//! 4. 各向异性按 0..1 钳：负值（后向散射）被抹成各向同性。

use r3e_core::scene_material::PbrExtras;
use r3e_render::MaterialUniform;

const SHADER: &str = include_str!("../src/shader.wgsl");
const VARIANTS: &str = include_str!("../src/shader_variants.rs");
const INJECT: &str = include_str!("../src/shader_variants_inject.rs");
const PBR: &str = include_str!("../src/pbr.rs");
const MATERIAL: &str = include_str!("../src/renderer/material.rs");
const EXT_MAPS: &str = include_str!("../src/renderer/material_ext_maps.rs");
const LAYOUT: &str = include_str!("../src/renderer/material_layout.rs");

fn find_in(src: &str, needle: &str) -> usize {
    src.find(needle)
        .unwrap_or_else(|| panic!("找不到 {needle:?}"))
}

/// 把源码里的续行（`\` + 换行 + 缩进）接回一行。
///
/// 注入串为了让源码可读会把长串拆成多行，`include_str!` 拿到的是**源码文本**
/// 而不是拼好的字符串字面量 —— 直接 find 多行片段会永远找不到。
fn joined(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut it = src.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' && matches!(it.peek(), Some('\r') | Some('\n')) {
            // 仓库里的源码是 CRLF：`\` 后面可能跟着 `\r\n`。
            if it.peek() == Some(&'\r') {
                it.next();
            }
            it.next();
            while it.peek().is_some_and(|c| *c == ' ' || *c == '\t') {
                it.next();
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[test]
fn uniform_grows_by_two_vec4_and_two_uv_slots() {
    // B4 新增 `scatter_color`（颜色因子）与 `ext_map_flags5`（两张图的挂载标志），
    // 再加 2 个 UV 槽（强度图 / 颜色图）→ tex_uv 从 40 个 vec4 变 44。
    // 1200 + 2×16（两个 vec4）+ 2×2×16（两个 UV 槽）= 1296；
    // 2026-12-13 再加 `surface_scale`（glTF 法线缩放 / 遮蔽强度）1×16 → 1328。
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, ext_map_flags4),
        544,
        "B1 的第四组标志不许被挤动（flags4.w 是逐槽 UV 集位图）"
    );
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, scatter_color),
        560,
        "散射颜色紧跟 flags4"
    );
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, ext_map_flags5),
        576,
        "第五组挂载标志在 scatter_color 之后"
    );
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, surface_scale),
        592,
        "surface_scale 紧跟 flags5（只推后 tex_uv 的落点）"
    );
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, tex_uv),
        624,
        "tex_uv 必须留在末尾（长度随槽位数增长，不得牵动前面的偏移）"
    );
    assert_eq!(std::mem::size_of::<MaterialUniform>(), 1328);
    assert_eq!(
        std::mem::size_of::<MaterialUniform>() - *&std::mem::offset_of!(MaterialUniform, tex_uv),
        22 * 2 * 16,
        "22 个 UV 槽 × 2 个 vec4"
    );

    // WGSL 侧的声明必须逐字对齐（offset 由 `#[repr(C)]` 与 vec4 对齐保证）。
    assert!(SHADER.contains("scatter_color: vec4<f32>,"));
    assert!(SHADER.contains("ext_map_flags5: vec4<f32>,"));
    assert!(SHADER.contains("tex_uv: array<vec4<f32>, 44>,"));
    assert!(SHADER.contains("const UV_SLOT_SCATTER_STRENGTH: u32 = 20u;"));
    assert!(SHADER.contains("const UV_SLOT_MULTISCATTER_COLOR: u32 = 21u;"));
}

#[test]
fn default_uniform_keeps_the_effect_off_and_the_color_white() {
    // 零迁移锚点：缺省 flags5 全 0（不采样两张图）、颜色是**白**不是黑。
    // 黑会让「因子 > 0 但没写颜色」的资产散射归零 —— 比不接还难查。
    let u = MaterialUniform::build([1.0; 4], 0.0, 0.5, [0.0; 3], false);
    assert_eq!(u.pbr_extras7[2], 0.0, "缺省散射强度 0（关闭）");
    assert_eq!(u.pbr_extras7[3], 0.0, "缺省各向异性 0");
    assert_eq!(u.scatter_color, [1.0, 1.0, 1.0, 0.0]);
    assert_eq!(u.ext_map_flags5, [0.0; 4]);
    // 两个新 UV 槽的挂载位全是 0（直通）——旧资产的采样坐标逐位不变。
    for slot in [20usize, 21] {
        assert_eq!(u.tex_uv[slot * 2][3], 0.0, "槽位 {slot} 的挂载位应为 0");
    }
}

#[test]
fn pack_places_strength_and_anisotropy_in_the_seventh_group_and_color_in_the_ninth() {
    // 强度与各向异性借第 7 组一直空着的 z / w（y 是 B2 的回反射）；
    // 颜色新开第 9 组 —— 散射颜色是 RGB，塞不进任何剩下的尾位。
    let extras = PbrExtras {
        scatter_strength: 0.5,
        scatter_anisotropy: -0.5,
        multiscatter_color: [0.2, 0.4, 0.6],
        ..PbrExtras::default()
    };
    let packed = extras.pack();
    assert_eq!(packed.6[2], 0.5, "pbr_extras7.z = 散射强度");
    assert_eq!(
        packed.6[3], -0.5,
        "pbr_extras7.w = 各向异性，负值（后向散射）必须保留"
    );
    assert_eq!(packed.8, [0.2, 0.4, 0.6, 0.0], "第 9 组是散射颜色");
    assert_eq!(packed.6[1], 0.0, "y 仍是回反射（B2），不许被挪动");
    assert_eq!(packed.6[0], 100.0, "x 仍是薄膜厚度下界");

    // 缺省：强度 0 / 各向异性 0 / 颜色白。
    let d = PbrExtras::default().pack();
    assert_eq!([d.6[2], d.6[3]], [0.0, 0.0]);
    assert_eq!(d.8, [1.0, 1.0, 1.0, 0.0], "颜色缺省必须是白");

    // 各向异性的定义域是 **(-1, 1)**：两端都要通得过，超出才钳。
    let clamp = |g: f32| {
        PbrExtras {
            scatter_anisotropy: g,
            ..PbrExtras::default()
        }
        .pack()
        .6[3]
    };
    assert_eq!(clamp(0.999), 0.999);
    assert_eq!(clamp(-0.999), -0.999);
    assert_eq!(clamp(2.0), 1.0);
    assert_eq!(clamp(-2.0), -1.0);
    // 强度是 [0, 1]；非有限值收敛成 0（不是 NaN —— `if sc_strength > 0.0` 在 NaN 下为假，
    // 但 `mix(·, ·, NaN)` 会污染整条 IBL）。
    let s = |v: f32| {
        PbrExtras {
            scatter_strength: v,
            ..PbrExtras::default()
        }
        .pack()
        .6[2]
    };
    assert_eq!(s(4.0), 1.0);
    assert_eq!(s(-1.0), 0.0);
    assert_eq!(s(f32::NAN), 0.0);

    // `is_neutral` 必须认得强度：否则场景 JSON 会把「因子 0.5」的材质当纯中性
    // 省掉整段 extras，渲染时退回无散射。
    assert!(PbrExtras::default().is_neutral());
    assert!(!extras.is_neutral());
}

#[test]
fn the_master_shader_carries_no_scatter_algorithm() {
    // 零迁移只能由**构造**保证。B1 的实测：主 shader 常驻一段 `if factor > 0`
    // 的算术，会让无关资产差 1 LSB（驱动重排指令 / FMA 配对）。所以散射的全部
    // 算法只存在于 `inject::scatter` 生成的变体里，主文件一行都不留。
    for needle in [
        "sc_strength",
        "sc_color",
        "sc_direct",
        "sc_btdf",
        "sc_weight",
        "scatter_bsdf",
        "t_ext_scatter_strength",
        "t_ext_multiscatter_color",
    ] {
        assert!(
            !SHADER.contains(needle),
            "主 shader 里不该出现 {needle:?} —— 那会漂移不含该扩展的资产"
        );
    }
    // 主文件只允许留下结构体声明与两列 UV 槽常量（`slot_uv` 的读者）。
    assert_eq!(
        SHADER.matches("UV_SLOT_SCATTER_STRENGTH").count(),
        1,
        "常量只该声明一次，多一处就是算法漏回主文件了"
    );
}

#[test]
fn thin_wall_mode_surrenders_front_diffuse_and_adds_a_back_bsdf() {
    // 薄壁：`mix(diffuse_brdf, ·, transmission)` 的外层「让位」必须先发生，
    // 否则散射色会与正面漫反射叠在一起 —— 画面变成一块平整的彩色磨砂。
    let surrender = find_in(
        INJECT,
        "if sc_thick <= 0.0 { diffuse = diffuse * (1.0 - sc_gate); }",
    );
    // 两半球能量分割（`forward = (1+g)/2`、`backward = (1-g)/2`）在同一处算。
    let fwd = find_in(INJECT, "let sc_fwd = (1.0 + sc_g) * 0.5;");
    let bwd = find_in(INJECT, "let sc_bwd = (1.0 - sc_g) * 0.5;");
    assert!(fwd < bwd, "先算前向再算后向");
    // BtDF：`ml` 与 `ndl` 互斥，一次表达式覆盖两个半球。
    let btdf = find_in(
        INJECT,
        "let sc_btdf = sc_color * (sc_fwd * sc_ndl_back + sc_bwd * ndl) / PI;",
    );
    assert!(
        INJECT.contains("let sc_ndl_back = clamp(dot(-n, l), 0.0, 1.0);"),
        "背面方向必须取 `dot(-n, l)`（法线反号），不是 `ndl`"
    );
    // 透射光从正面射出，受**正面透射率**约束；用反射菲涅尔会把正对背光抹成 0。
    assert!(INJECT
        .contains("let sc_transmittance = vec3<f32>(1.0) - fresnel_schlick(ndv, dielectric_f0);"));
    let direct = find_in(
        INJECT,
        "sc_direct = sc_btdf * radiance * shadow * sc_weight * sc_gate * sc_transmittance;",
    );
    assert!(btdf < direct, "先算 BtDF，再乘辐照与权重");
    assert!(
        surrender < direct,
        "薄壁的正面让位要先于直接光赋值 —— 否则 `sc_gate` 还没定"
    );
}

#[test]
fn volume_mode_evaluates_the_ray_integral_instead_of_scaling_a_thin_wall_bsdf() {
    // 缺陷（2026-12-22 P0）：体积模式被薄壁近似压成全黑。旧实现把薄壁 BSDF 的
    // 前向项乘 `pow(attenColor, t/dist)`（ScatteringSkull 上 t/dist ≈ 11.8 →
    // 1.5e-5），骷髅身 RGB 接近 0。参考 `pbr.frag:552` 的 `if (thickness <= 0.0)`
    // 说明体积模式**不改表面 BSDF**，散射改为沿折射射线积分（`pbr.frag:45-133`）。
    let flat = joined(INJECT);
    // ① 路由：薄壁权重按厚度归零，体积模式改走 `sc_volume`。
    assert!(
        flat.contains("let sc_weight = select(sc_strength, 0.0, sc_thick > 0.0);"),
        "体积模式下薄壁 BSDF 的权重必须归零"
    );
    assert!(
        flat.contains("if sc_thick > 0.0 && sc_strength > 0.0 && transmission_strength > 0.0 {")
    );
    // ② 旧的「光学深度比例」权重必须彻底消失：`sc_vol` 与
    // `1 - exp(-sc_thick / …)` 都是那条错公式的指纹。
    assert!(
        !flat.contains("let sc_weight = sc_strength * sc_vol;"),
        "旧的「光学深度比例」权重必须删掉"
    );
    assert!(
        !flat.contains("sc_vol = select("),
        "旧的 select(0.0, 1.0 - exp(...)) 权重必须删掉"
    );
    assert!(
        !flat.contains("exp(-sc_thick"),
        "旧的 1 - exp(-t·σ_t) 权重必须删掉"
    );
    // ③ 散射瓣上不许再乘 Beer-Lambert 的 `absorb` —— 参考的薄壁散射瓣没有介质厚度，
    // 那是本仓曾自行加的耦合。
    assert!(
        !flat.contains("sc_ibl_fwd = sc_color * env_irradiance(-n) * sc_fwd * absorb"),
        "散射瓣不许再乘 absorb"
    );
    // ④ 射线积分的四件套：σ_t、弦长、`(1 - e^{-2σ_t L})/2 · ρ_ss`、入射光。
    assert!(flat.contains("sigma_t = max(-log(atten) / atten_dist, vec3<f32>(0.0));"));
    assert!(flat.contains("let chord_len = thickness * model_scale;"));
    // σ_t 的缺省语义：attenuationDistance = 0 表示「既不吸收也不散射」，
    // 单散射必须恒 0 —— 否则「只是透射的资产」（ScatterAnemone 的 attenuD 缺省）
    // 会凭空变成一块不透明的散射体（`optical` 在 σ_t = 0 时精确为 0）。
    assert!(flat.contains("var sigma_t = vec3<f32>(0.0);"));
    assert!(flat.contains("if atten_dist > 0.0 {"));
    assert!(flat.contains("let inscatter = light_intensity * phase + ambient_irr / PI;"));
    assert!(flat.contains(
        "let optical = vec3<f32>(0.5) * (vec3<f32>(1.0) - exp(-2.0 * sigma_t * chord_len));"
    ));
    assert!(flat.contains("return inscatter * single_scatter * optical;"));
    // 16 步中点求积必须删掉：稠密介质（ScatterColorAndDensity 的 0.058 cm 行）
    // 每步跨越 1.2 个 e 折，步进会塌成「只有红通道」，颜色不再是公式的值。
    assert!(
        !flat.contains("SCATTER_VOLUME_STEPS"),
        "步进求积必须换成闭式解（同一条公式的精确求值）"
    );
    // ρ_ss 映射必须是 Kulla-Conty 的那三个常数（手调系数过不了这一关）。
    assert!(flat.contains("vec3<f32>(4.09712) + vec3<f32>(4.20863) * rho_ms"));
    assert!(flat.contains("sqrt(vec3<f32>(9.59217) + vec3<f32>(41.6808) * rho_ms"));
    // ⑤ 参考 `pbr.frag:690` 的四道门。
    assert!(flat.contains("sc_volume = sc_volume * (1.0 - metallic) * (1.0 - cc_weight)"));
    assert!(flat.contains("(1.0 - irid_factor) * transmission_strength;"));
    // ⑥ 必须真的接进 `lit`（两种 `lit` 形状都要认）。
    assert!(INJECT.contains(" * shadow + dt_btdf + sc_direct + sc_volume\\n"));
    assert!(INJECT.contains(") * radiance * ndl * shadow + sc_direct + sc_volume\\n"));
    // ⑦ 三段辅助函数只在变体里出现（主 shader 一行都不许有）。
    for needle in [
        "sc_volume_single",
        "sc_henyey_greenstein",
        "sc_multi_to_single",
    ] {
        assert!(
            !SHADER.contains(needle),
            "主 shader 里不该出现 {needle} —— 那会漂移无关资产"
        );
        assert!(
            flat.contains(&format!("fn {needle}(")),
            "变体里缺 {needle} 的定义"
        );
    }
}

/// 单散射的**数值判据**：用参考公式在两个工况上对账。
///
/// 为什么要有这一条：字符串锚点只能证明式子还在，证明不了量级。
///
/// 着色器用的是同一个积分的闭式解 `ρ_ss/2 · (1 - e^{-2σ_t·t}) · 入射光`；
/// 下面同时算 16 步中点求积（参考的原始方案），用它说明两者的差距：
///
/// * 工况 A（光学薄，`thickness = 1e-3` → σ_t·t ≈ 0.06）：16 步求积完全分辨
///   介质，与解析解 `σ_s·(1 - e^{-2σ_t·t})/(2σ_t)·phase` 对上 0.5% ——
///   步长、`1 + cosRay`、`/ π`、相位函数任何一处写错都会偏出量级；
/// * 工况 B（ScatteringSkull 的真实参数，σ_t·t ≈ 11.8）：必须亮
///   （每单位入射辐亮度 > 0.01），而旧的「薄壁 × Beer-Lambert」必然全黑
///   （< 1e-3）。这一对就是 2026-12-22 那条 P0 的量化判据。
/// * 工况 C（ScatterColorAndDensity 的 0.058 cm 行，σ_t·t ≈ 55）：
///   16 步求积只剩红通道（绿通道每步 1.2 个 e 折，采不到），闭式解仍给出
///   ρ_ss/2 的三通道比例 —— 这就是「球体发红」与「颜色不对」的根因。
#[test]
fn single_scattering_matches_the_analytic_limit_and_the_skull_is_no_longer_black() {
    const STEPS: u32 = 16;
    const RADIANCE: f32 = 1.0;

    // 参考 `punctual.glsl:178-189` 的 Kulla-Conty 映射。
    fn multi_to_single(rho: f32, g: f32) -> f32 {
        let s = (4.097_12 + 4.208_63 * rho
            - (9.592_17 + 41.680_8 * rho + 17.712_6 * rho * rho).sqrt())
        .clamp(0.0, 1.0);
        let s = if rho == 0.0 { 1.0 } else { s };
        ((1.0 - s * s) / (1.0 - g * s * s)).clamp(0.0, 1.0)
    }

    // 沿折射射线的 16 步中点累积（与 `sc_volume_single` 同步长、同积分点）。
    fn march(sigma_t: f32, sigma_s: f32, thick: f32, phase: f32) -> f32 {
        let step_len = thick / STEPS as f32;
        let mut acc = 0.0_f32;
        for k in 1..=STEPS {
            let t = (k as f32 - 0.5) * step_len;
            let inscatter = RADIANCE * phase * sigma_s;
            // 出射光内部走 t、出射再走 t·cosRay（cosRay = 1）。
            acc += inscatter * (-sigma_t * (t * 2.0)).exp() * step_len;
        }
        acc
    }

    // HG 相位在 g = 0 时退化成 1/(4π)（参考 `pbr.frag:36-43`）。
    let g = 0.0_f32;
    let phase = (1.0 - g * g) / (4.0 * std::f32::consts::PI);

    // ---- 工况 A：光学薄，与解析解对账 ----
    let sigma_t = 60.0_f32;
    let sigma_s = sigma_t * multi_to_single(0.55, g);
    let thin = 1e-3_f32;
    let marched = march(sigma_t, sigma_s, thin, phase);
    let analytic = sigma_s * (1.0 - (-2.0 * sigma_t * thin).exp()) / (2.0 * sigma_t) * phase;
    assert!(
        (marched - analytic).abs() / analytic < 0.005,
        "射线累积 {marched:.6} 与解析解 {analytic:.6} 不符 —— 步长/因子写错了"
    );

    // ---- 工况 B：ScatteringSkull 的真实材质参数 ----
    // 取自 glTF-Sample-Assets/Models/ScatteringSkull（`subsurface_material`），
    // 按 f32 精度取值即可 —— 判据是量级（亮的通道 vs 全黑的吸收），不是逐位复现。
    const ATTEN: [f32; 3] = [0.367_9, 0.485_7, 0.396_4];
    const ATTEN_DIST: f32 = 0.016_89;
    const THICK: f32 = 0.2; // thicknessFactor × thicknessTexture.g（≈1）
    const MS_COLOR: [f32; 3] = [0.168_3, 0.527_1, 0.590_6];
    let sigma_t: [f32; 3] = std::array::from_fn(|i| -ATTEN[i].ln() / ATTEN_DIST);
    let sigma_s: [f32; 3] = std::array::from_fn(|i| sigma_t[i] * multi_to_single(MS_COLOR[i], g));
    for (c, _) in ATTEN.iter().enumerate() {
        let v = march(sigma_t[c], sigma_s[c], THICK, phase);
        // ① 修复后不是黑的：远高于 8 bit 量化的一档（1/255 ≈ 0.0039）。
        assert!(v > 0.01, "通道 {c} 的单散射只有 {v:.5}，骷髅会被压成黑块");
        // ② 上限：粗求积在光学厚介质上只会**低估**（σ_t·t ≈ 11.8，16 步采不到
        //    头部），所以 0.5×解析极限是合理下界，超过解析极限说明能量凭空多出。
        let analytic = sigma_s[c] / (2.0 * sigma_t[c]) * phase;
        assert!(
            v < analytic * 1.05,
            "通道 {c} 的单散射 {v:.5} 超过了能量上界 {analytic:.5}"
        );
        // ③ 旧公式（薄壁前向项 × Beer-Lambert）必然全黑：三个通道都 < 1e-3
        //    （实测 R 7.2e-6 / G 1.9e-4 / B 1.7e-5，8 bit 量化后全是 0）。
        let old_absorb = ATTEN[c].powf(THICK / ATTEN_DIST);
        assert!(
            old_absorb < 1e-3,
            "通道 {c} 的旧吸收 {old_absorb:.3e} 没到全黑量级，参数抄错或公式理解有误"
        );
    }

    // ---- 工况 C：ScatterColorAndDensity 的 0.058 cm 行 ----
    // 材质：attenuationColor = [0.7498, 0.3679, 0.3679]、attenuationDistance =
    // 5.76e-4 m、thicknessFactor = 8.9、节点缩放 0.01 → 弦长 ≈ 5e-2 m（厚度图
    // 取 0.6）。multiscatterColorFactor 第一列 [0.8, 0.8, 0.1]。
    let atten = [0.749_8_f32, 0.367_9, 0.367_9];
    let dist = 5.76e-4_f32;
    let chord = 5e-2_f32;
    let rho_ms = [0.8_f32, 0.8, 0.1];
    let sigma_t: [f32; 3] = std::array::from_fn(|i| -atten[i].ln() / dist);
    let rho_ss: [f32; 3] = std::array::from_fn(|i| multi_to_single(rho_ms[i], g));
    let sigma_s: [f32; 3] = std::array::from_fn(|i| sigma_t[i] * rho_ss[i]);
    // 闭式解（着色器实际执行的式子）。
    let closed: [f32; 3] = std::array::from_fn(|i| {
        rho_ss[i] * 0.5 * (1.0 - (-2.0 * sigma_t[i] * chord).exp()) * phase * RADIANCE
    });
    // 16 步中点求积（参考的原始方案，同一组参数）。
    let marched: [f32; 3] = std::array::from_fn(|i| march(sigma_t[i], sigma_s[i], chord, phase));
    assert!(
        marched[1] / marched[0] < 0.1,
        "16 步求积在 σ_t·t ≈ 55 上应塌成单通道（实测 G/R = {:.3}），\
         否则这条判据失去分辨力",
        marched[1] / marched[0]
    );
    assert!(
        closed[1] / closed[0] > 0.9,
        "闭式解必须保住 ρ_ss 的三通道比例（G/R = {:.3}）—— 球体发红的根因就在这里",
        closed[1] / closed[0]
    );
    assert!(
        closed[2] / closed[0] < 0.5,
        "蓝通道必须仍然按 ρ_ss 压低（B/R = {:.3}）",
        closed[2] / closed[0]
    );
}

#[test]
fn the_strength_texture_reads_alpha_and_both_maps_go_through_slot_uv() {
    // 强度图取 **A 通道**（`material_info.glsl` 是 `.a`），与漫透射同口径；
    // 颜色图取 RGB。通道选错在灰度图上几乎是同一个数 —— 只能靠字符串锚。
    let flat = joined(INJECT);
    assert!(
        flat.contains(
            "textureSample(t_ext_scatter_strength, s_base_color, \
             slot_uv(in.uv, UV_SLOT_SCATTER_STRENGTH)).a"
        ),
        "强度图必须乘 .a"
    );
    assert!(
        flat.contains(
            "textureSample(t_ext_multiscatter_color, s_base_color, \
             slot_uv(in.uv, UV_SLOT_MULTISCATTER_COLOR)).rgb"
        ),
        "颜色图必须取 .rgb"
    );
    // 采样坐标必须走 `slot_uv`（不是裸 `in.uv`）：后续 `inject::texcoord1`
    // 会把 `slot_uv(x, K)` 改写成 `slot_uv_pick` —— 写裸 uv 就等于丢掉 UV1。
    assert!(
        !flat.contains("textureSample(t_ext_scatter_strength, s_base_color, in.uv)"),
        "散射图不许绕过 slot_uv"
    );
    // 两张图各自可挂：只挂一张时另一张不声明、不采样。
    assert!(VARIANTS.contains("SCATTER_STRENGTH_TEX: u32 = 1 << 24"));
    assert!(VARIANTS.contains("MULTISCATTER_COLOR_TEX: u32 = 1 << 25"));
    assert!(VARIANTS.contains("SCATTER_FS: u32 = 1 << 26"));
}

#[test]
fn injection_order_puts_scatter_before_texcoord1_and_after_ext_sampling() {
    // 顺序三连：ext_sampling（贴图采样串）→ scatter（算法，读采样结果）
    // → vertex_color / texcoord1（改写 `slot_uv`）。任何一步错位都是静默失效。
    let tex = find_in(VARIANTS, "src = inject_ext_sampling(&src, key);");
    let sc = find_in(VARIANTS, "src = inject::scatter(&src, key);");
    let tc1 = find_in(VARIANTS, "src = inject::texcoord1(&src, key);");
    let vc = find_in(VARIANTS, "src = inject::vertex_color(&src, key);");
    assert!(tex < sc, "散射算法读的是采样结果，必须排在贴图注入之后");
    assert!(
        sc < tc1,
        "散射插入的 `slot_uv` 采样串必须被 texcoord1 一起改写"
    );
    assert!(sc < vc, "顶点色注入同样要能看见散射插进来的 uv 串");
}

#[test]
fn the_two_maps_take_bindings_twenty_nine_and_thirty() {
    // 17 个扩展贴图槽排在 14..=30。散射是第 16/17 个（下标 15/16）→ 29/30。
    let compact: String = VARIANTS.split_whitespace().collect();
    assert!(
        compact.contains("(VariantKey::SCATTER_STRENGTH_TEX,29,\"t_ext_scatter_strength\","),
        "强度图应占 binding 29"
    );
    assert!(
        compact.contains("(VariantKey::MULTISCATTER_COLOR_TEX,30,\"t_ext_multiscatter_color\","),
        "颜色图应占 binding 30"
    );
    assert!(
        LAYOUT.contains("const MAX_MATERIAL_BINDING: u32 = 30;"),
        "layout 上限必须跟上 binding 30"
    );
    // 挂载标志的解析与 bind group 填槽都由同一张表驱动（17 项），
    // 逐槽展开的写法在 B4 已经守不住 800 行门禁。
    assert!(EXT_MAPS.contains("pub(crate) const EXT_MAP_SLOTS: usize = 17;"));
    assert!(
        EXT_MAPS.contains("data.ext_scatter_strength_texture,"),
        "表里必须有强度图这一行"
    );
    assert!(
        EXT_MAPS.contains("data.ext_multiscatter_color_texture,"),
        "表里必须有颜色图这一行"
    );
    // 颜色图是 **sRGB** 颜色图（GPU 侧解码到线性）；强度图是线性数据图。
    let tail: String = EXT_MAPS[EXT_MAPS
        .find("data.ext_scatter_strength_texture,")
        .expect("缺强度图")..]
        .chars()
        .take(220)
        .collect();
    assert!(
        tail.contains("TextureColorSpace::Linear"),
        "强度图按线性解码"
    );
    let tail2: String = EXT_MAPS[EXT_MAPS
        .find("data.ext_multiscatter_color_texture,")
        .expect("缺颜色图")..]
        .chars()
        .take(220)
        .collect();
    assert!(
        tail2.contains("TextureColorSpace::Srgb"),
        "颜色图按 sRGB 解码"
    );
    // bind group 用循环填 14..30（`tex_entry(14 + i as u32, view)`）。
    assert!(
        MATERIAL.contains("tex_entry(14 + i as u32, view)"),
        "bind group 必须按表循环填槽"
    );
}

#[test]
fn flags_five_and_scatter_color_are_wired_into_the_uniform() {
    // 两个新字段必须有真正的写入点，否则 uniform 里永远是缺省（关闭）。
    // flags5 现在带 alpha_blend 位在数组字面量里构造（z 位）
    assert!(
        MATERIAL.contains("uniform.ext_map_flags5 = [")
            && MATERIAL.contains("if data.alpha_blend { 1.0 } else { 0.0 }"),
        "flags5 没接线 = 两张图永远不采样 / BLEND 位丢失"
    );
    assert!(
        MATERIAL.contains("uniform.scatter_color = extras.8;"),
        "颜色因子没接线 = 颜色图乘的永远是白"
    );
    // flags5 = [ext_flags[15], ext_flags[16], 0, 0]：下标顺着表走，不是手写 15/16 之外的值。
    let compact: String = MATERIAL.split_whitespace().collect();
    assert!(
        compact.contains("letext_map_flags5=[ext_flags[15],ext_flags[16],0.0,0.0];"),
        "flags5 的两个分量必须取表里最后两格"
    );
    // 变体由**因子**决定（不是由有没有图决定）：因子 > 0 才建 SCATTER_FS，
    // 否则「挂了图但因子 0」的材质白付一份变体编译。
    assert!(
        MATERIAL.contains("let sc_fs = scene_material"),
        "缺 SCATTER_FS 的开关"
    );
    assert!(MATERIAL.contains("variant_key.with_scatter_fs(sc_fs);"));
}

#[test]
fn scatter_is_mutually_exclusive_with_diffuse_transmission_in_the_variant() {
    // 规范上 `KHR_materials_scatter` 与 `KHR_materials_diffuse_transmission`
    // 互斥。但坏资产可能同时写两份 —— 注入器不能崩，两个 `dt_btdf` / `sc_direct`
    // 都要接进 `lit`（静默丢一个会让「透射 + 散射」的资产少一项能量）。
    assert!(
        INJECT.contains("if s.contains(\" * shadow + dt_btdf\\n\")"),
        "必须认出漫透射已改写的 lit 形状"
    );
    // 每条注入都必须留自检：锚点失效时 `String::replace` 是**静默空操作**，
    // 2026-12-22 之前 IBL 那一段（`sc_trans_lobe`）就因为锚点对不上而整段
    // 从未落地，却没有任何测试报警。`debug_assert!` 在 `cargo test` 里必炸。
    for needle in [
        "s.contains(\"sc_direct = sc_btdf\")",
        "s.contains(\"let sc_trans_lobe = mix(transmitted * albedo\")",
        "s.contains(from)",
        "s.contains(FS_ANCHOR)",
    ] {
        assert!(
            INJECT.contains(needle),
            "注入器缺自检 {needle} —— 锚点失效会静默丢光"
        );
    }

    // 变体身份里 `SCATTER_FS` 与 `DIFFUSE_TRANSMISSION_FS` 各占一位，互不覆盖。
    assert!(VARIANTS.contains("DIFFUSE_TRANSMISSION_FS: u32 = 1 << 20"));
    assert!(VARIANTS.contains("SCATTER_FS: u32 = 1 << 26"));
    // 降级顺序必须把两张散射图排在漫透射之后丢（薄壁的散射比贴图重要）。
    let deg = find_in(VARIANTS, "const DEGRADE_ORDER");
    let tail: String = VARIANTS[deg..].chars().take(1400).collect();
    let dt = tail
        .find("Self::DIFFUSE_TRANSMISSION,")
        .expect("降级表缺漫透射");
    let sc = tail
        .find("Self::MULTISCATTER_COLOR_TEX")
        .expect("降级表缺散射颜色图");
    let sc_strength = tail
        .find("Self::SCATTER_STRENGTH_TEX")
        .expect("降级表缺散射强度图");
    assert!(dt < sc, "降级顺序：先丢漫透射，再丢散射颜色图");
    assert!(sc < sc_strength, "颜色先丢（退化为白散射），强度图后丢");
}

#[test]
fn variant_key_is_twenty_eight_bits_and_the_tower_is_not_contiguous() {
    // 位宽第二次扩张：24 → 27。新位必然**不连续**（0..=14 扩展槽、
    // 15..=18 基础贴图、19 planar、20..=23 算法位），散射贴图只能排 24/25、
    // 算法位 26 —— 所以 `VariantKey::new` 不能用「下标即位号」，
    // 必须查 `EXT_BITS` 表。这一条就是那张表存在的理由。
    assert!(
        VARIANTS.contains("const EXT_BITS: [u32; 17]"),
        "缺 EXT_BITS 表"
    );
    assert!(
        VARIANTS.contains("bits |= Self::EXT_BITS[i];"),
        "`new` 必须查表取位，不能用 `1 << i`"
    );
    assert!(
        VARIANTS.contains("ext_flags: [f32; 17]"),
        "导入侧登记的槽已是 17 个，入参必须跟上"
    );
    assert!(
        VARIANTS.contains("ALL_BITS: u32 = 0x1fffffff"),
        "29 位全掩码（B5 的环绕模式位排 27，bit 28 起并入）"
    );
    assert!(VARIANTS.contains("{:028b}"), "Debug 位宽同步");
    // 前 15 位仍是「下标即位号」（旧代码与旧日志依赖这个塔形）。
    assert!(VARIANTS.contains("EXT_MASK: u32 =\n") || VARIANTS.contains("EXT_MASK: u32 ="));
}

#[test]
fn the_identity_covers_all_nine_extras_groups() {
    // 散射的强度/各向异性在第 7 组、颜色在第 9 组 —— 都靠
    // `pbr_extras_bits` 全量进 `SceneMaterialKey` 自动分 bind group。
    assert!(
        PBR.contains("pbr_extras_bits: [[u32; 4]; 9],"),
        "身份必须覆盖 9 组 extras（散射在第 7 组与第 9 组）"
    );
    assert!(PBR.contains("self.pbr_extras_bits == other.pbr_extras_bits"));
    // 打包/还原必须对称：9 组进、9 组出。
    assert!(PBR.contains("pbr_extras_bits: {"));
    assert!(PBR.contains("let (a, b, c, d, e, f, g, h, i) = decl.extras.pack();"));
}

#[test]
fn scatter_replaces_the_punctual_btdf_instead_of_adding_to_it() {
    // 参考 `pbr.frag:562` 是**替换**：
    //   transmittedLight = mix(transmittedLight, scatterLobe, scatterStrength)
    // 写成加性（`lit += sc_direct` 而 `trans_direct` 原样留着）会把镜面 BTDF 的
    // 底色透射与散射色叠在一起 —— `ScatterTest` 的 `multiscatterColorTexture`
    // 行最右一格是纯红 `Khronos-Red`，叠了绿色底板的 BTDF 后变成橙色。
    let flat = joined(INJECT);
    assert!(
        flat.contains("+ trans_direct * radiance * shadow * (1.0 - sc_weight * sc_gate)"),
        "直射透射的 BTDF 必须按 (1 - 散射权重) 让位，等价于参考的 mix 替换"
    );
}
