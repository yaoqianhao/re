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
fn volume_mode_weights_by_optical_depth_and_shuts_off_when_sigma_is_zero() {
    // 路由判据只有厚度一个：`thicknessFactor = 0` 是薄壁，> 0 是体积。
    assert!(INJECT.contains("let sc_thick = clamp(u_material.pbr_extras3.x, 0.0, 1e4);"));
    // σ_t = 1 / attenuationDistance。**缺省 0 表示「无限 = 无吸收」**，
    // 此时散射权重必须是 0 而不是 1：否则「只是透射的资产」会凭空变成
    // 不透明的散射体（`ScatterAnemone` 实测 0.89% → 6.2%）。
    assert!(
        INJECT.contains("let sc_sigma = u_material.pbr_extras4.x;"),
        "σ_t 直接读衰减距离（uniform 里非有限值已被收敛成 0）"
    );
    let vol = find_in(
        INJECT,
        "sc_vol = select(0.0, 1.0 - exp(-sc_thick / max(sc_sigma, 1e-4)), sc_sigma > 0.0);",
    );
    assert!(
        INJECT.contains("let sc_weight = sc_strength * sc_vol;"),
        "权重 = 强度 × 光学深度比例"
    );
    // `select` 的**第一支是 0**：σ_t = 0 时「无穷吸收」与「无吸收」在数学上
    // 都要落到 0，写成 `select(1.0, …)` 就会把 Anemone 的触手染黑。
    let sigma_guard = INJECT.find("sc_sigma > 0.0").expect("缺少 σ_t > 0 的门槛");
    assert!(vol < sigma_guard, "先算权重再判门槛不成立");
    // 体积模式**不改表面 BSDF**：`diffuse` 只在薄壁分支里让位。
    assert!(
        INJECT.contains("只有**薄壁**模式这么做"),
        "体积模式不动正面漫反射这条注释必须留着，它是后人别踩坑的唯一提示"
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
    assert!(INJECT.contains(" * shadow + dt_btdf + sc_direct\\n"));
    assert!(INJECT.contains(") * radiance * ndl * shadow + sc_direct\\n"));
    // 两条路径都接完必须留下自检：`sc_direct` 存在但没进 `lit` 是静默丢光，
    // 只在 debug 构建里炸，正好覆盖 `cargo test`。
    assert!(INJECT.contains("debug_assert!(s.contains(\"sc_direct\")"));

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
