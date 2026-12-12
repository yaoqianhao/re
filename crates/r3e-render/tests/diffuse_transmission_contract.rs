//! `KHR_materials_diffuse_transmission` 的**渲染侧**契约（B1）。
//!
//! 算法真源是 `glTF-Sample-Renderer` 的两段：
//!
//! * `pbr.frag:369-377`：IBL 漫反射 `mix(irr(n)·albedo, irr(-n)·color, factor)`；
//! * `pbr.frag:522-535 / 637-644`：直接光的 `l_diffuse *= (1-factor)` 加背面 BtDF，
//!   以及与 `KHR_materials_transmission` 的「镜面透射优先」互斥。
//!
//! 这里把每一处都锚成字符串，因为真正的失效模式不是「编译不过」而是
//! 「公式写顺了但语义反了」—— 例如把 `-n` 写成 `n`、把 `(1-factor)` 写成 `factor`，
//! 都能编译、都出图，只是物理上完全错。

use r3e_core::scene_material::PbrExtras;
use r3e_render::MaterialUniform;

const SHADER: &str = include_str!("../src/shader.wgsl");
const VARIANTS: &str = include_str!("../src/shader_variants.rs");
/// B1 起注入片段搬进独立文件（`shader_variants` 的行数门禁），算法锚点查这里。
const INJECT: &str = include_str!("../src/shader_variants_inject.rs");

fn find(needle: &str) -> usize {
    SHADER
        .find(needle)
        .unwrap_or_else(|| panic!("shader 里找不到 {needle:?}"))
}

/// 在变体生成器源码里定位注入片段（B1 的算法都在那边，主 shader 一行都没有）。
fn find_in(src: &str, needle: &str) -> usize {
    src.find(needle)
        .unwrap_or_else(|| panic!("变体注入里找不到 {needle:?}"))
}

#[test]
fn pack_puts_factor_and_color_in_the_eighth_group() {
    // uniform 的 `diffuse_transmission` 就是 `PbrExtras::pack()` 的第 8 组：
    // x = factor、yzw = 颜色。这层映射是唯一一处「字段 → 槽位」的翻译，
    // 顺序错了不会崩，只会把红色透射渲成绿色。
    let extras = PbrExtras {
        diffuse_transmission: 0.4,
        diffuse_transmission_color: [1.0, 0.0, 0.25],
        ..PbrExtras::default()
    };
    let packed = extras.pack();
    assert_eq!(packed.7, [0.4, 1.0, 0.0, 0.25]);

    // 缺省必须中性：factor=0 关闭混合，颜色白。写成 0 会让「挂着扩展但因子为 0」
    // 的材质在 mix 里被染黑。
    let neutral = PbrExtras::default().pack();
    assert_eq!(neutral.7, [0.0, 1.0, 1.0, 1.0]);

    // 非有限值必须收敛成 0（不是 NaN / inf）。
    let nan = PbrExtras {
        diffuse_transmission: f32::NAN,
        diffuse_transmission_color: [f32::INFINITY, -1.0, 2.0],
        ..PbrExtras::default()
    }
    .pack();
    assert_eq!(nan.7, [0.0, 0.0, 0.0, 1.0]);

    // `is_neutral` 要认得这个字段：否则场景 JSON 会把「factor=0.5」的材质当成
    // 中性而省掉整个 extras 段，渲染时退回不透明。
    assert!(PbrExtras::default().is_neutral());
    assert!(!extras.is_neutral());
}

#[test]
fn default_uniform_closes_the_effect() {
    // 零迁移锚点：默认材质 factor=0、颜色白，shader 里两个用法都是恒等/零贡献。
    let uniform = MaterialUniform::build([1.0; 4], 0.0, 0.5, [0.0; 3], false);
    assert_eq!(uniform.diffuse_transmission, [0.0, 1.0, 1.0, 1.0]);
    assert_eq!(uniform.ext_map_flags4, [0.0; 4]);
}

#[test]
fn ibl_uses_backfacing_irradiance_and_mixes_by_factor() {
    // 参考：`diffuseTransmissionIBL = getDiffuseLight(-n) * colorFactor`，
    // 再 `f_diffuse = mix(f_diffuse, 该值, factor)`。
    //
    // 这三段算法**只在变体里**（零迁移要求主 shader 逐字节不动），所以断言
    // 分两半：主文件必须没有，注入里必须按参考的顺序有。
    assert!(
        !SHADER.contains("env_irradiance(-n)"),
        "主 shader 不得引入背面辐照 —— 那会漂移不含该扩展的资产"
    );
    assert!(
        SHADER.contains(
            "let diffuse_ibl = albedo * (1.0 - metallic) * irradiance * diffuse_shape / PI;"
        ),
        "主 shader 的正面漫反射 IBL 必须保持原式"
    );
    // 正面项进 mix 前被改名成 front_ibl：mix 的两个输入必须同形同量纲。
    let front = find_in(
        INJECT,
        "let front_ibl = albedo * (1.0 - metallic) * irradiance * diffuse_shape / PI;",
    );
    let back = find_in(
        INJECT,
        "let dt_ibl = dt_color * (1.0 - metallic) * env_irradiance(-n) * diffuse_shape / PI;",
    );
    let mixed = find_in(
        INJECT,
        "let diffuse_ibl = mix(front_ibl, dt_ibl, clamp(dt_factor, 0.0, 1.0));",
    );
    assert!(
        front < back,
        "先算正面辐照，再算背面 —— 与 fs 里的求值顺序一致"
    );
    assert!(back < mixed, "先取背面辐照，再 mix");
    // 背面 —— 少了这个负号，透射方向和正面完全一样，等于什么都没做。
    assert!(
        INJECT.contains("env_irradiance(-n)"),
        "必须取 -n 方向的辐照"
    );
}

#[test]
fn direct_light_gives_up_front_diffuse_and_adds_backface_btdf() {
    // 正面让位插在 `var diffuse` 之后：而 `var diffuse` 在 sheen 累加之前，
    // 所以 sheen 不会被透射吃掉（sheen 是独立的叶）。
    let diffuse_decl = find("var diffuse = kd * albedo / PI;");
    let sheen = find("diffuse = diffuse + sheen_tint_c * sh * u_material.pbr_extras2.y;");
    assert!(diffuse_decl < sheen, "sheen 累加必须在正面漫反射之后");
    assert!(
        INJECT.contains("\"    var diffuse = kd * albedo / PI;\\n\""),
        "让位分支必须以 `var diffuse` 这一行为锚点插进去"
    );
    assert!(INJECT.contains("diffuse = diffuse * (1.0 - clamp(dt_factor, 0.0, 1.0));"));

    // BtDF 用 `clampedDot(-n, l)` 当入射角（光在背面时 `dot(n,l)` 为负）。
    let back_ndl = find_in(INJECT, "let back_ndl = clamp(dot(-n, l), 0.0, 1.0);");
    let btdf = find_in(
        INJECT,
        "let btdf = kd * dt_color / PI * radiance * back_ndl * shadow;",
    );
    assert!(back_ndl < btdf, "先算背面入射角再算 BtDF");

    // 能量守恒：正面让出 `(1-factor)`、背面补回 `factor`（乘以 scale）。
    assert!(
        INJECT
            .contains("let dt_scale = clamp(dt_factor, 0.0, 1.0) * (1.0 - transmission_strength);"),
        "漫透射必须与镜面透射互斥（镜面优先）"
    );
    // 透射光受正面透射率约束，不是反射菲涅尔（`pbr.frag:630-635` 的注释原文）。
    assert!(
        INJECT
            .contains("let transmittance = vec3<f32>(1.0) - fresnel_schlick(ndv, dielectric_f0);"),
        "透射率必须是 1 - F(ndv)，不能拿反射菲涅尔充数"
    );

    // BtDF 只加在直接光那一项上，不能混进自发光 / 环境项。
    assert!(
        INJECT.contains("let lit = (diffuse + specular) * radiance * ndl * shadow + dt_btdf"),
        "BtDF 必须作为直接光的一项加进 lit"
    );
    assert!(
        SHADER.contains("let lit = (diffuse + specular) * radiance * ndl * shadow\n"),
        "主 shader 的 lit 不得含 dt_btdf"
    );
}

#[test]
fn transmission_strength_is_hoisted_for_mutual_exclusion() {
    // 互斥需要「已乘 transmissionTexture 的最终强度」，而它原本只在 IBL 块内可见。
    // 提出来时不能顺手多采样一次：采样点必须仍在原来的 `pbr_extras.w > 0` 分支里。
    let decl = find("var transmission_strength = 0.0;");
    let sample = find("transmission_strength = strength;");
    let strength = find("let strength = clamp(u_material.pbr_extras.w");
    assert!(decl < strength, "必须先声明再赋值");
    assert!(strength < sample, "赋值跟在原强度计算之后");
    // 原采样表达式一个字都没动（仍带 transmissionTexture + 槽位 UV）。
    assert!(
        SHADER.contains("ext_tex_factor(u_material.ext_map_flags.x, t_ext_transmission, uv_trans)")
    );
    // 赋值点必须落在 IBL 分支之后（声明在分支之前），这样没有 IBL 时它保持 0，
    // 与「未实现该扩展」等价。
    let env_gate = find("if u_camera.env_horizon.w > 0.5 {");
    assert!(decl < env_gate, "声明必须在 IBL 分支之前");
    assert!(env_gate < sample, "赋值点必须在 IBL 分支内");
}

#[test]
fn variant_slots_point_at_two_new_bindings() {
    // 两张图各占 26 / 27，且顺序与 uniform 的 flags4.xy 一致。
    // 这里只检查表里的 binding 号；通道语义（.a / .rgb）在
    // `shader_variants_tests::variant_ext_sampling_channels_match_khronos` 里锁。
    let compact: String = VARIANTS.split_whitespace().collect();
    assert!(
        compact.contains("(VariantKey::DIFFUSE_TRANSMISSION,26,\"t_ext_diffuse_transmission\",)"),
        "漫透射强度图应占 binding 26"
    );
    assert!(
        compact.contains(
            "(VariantKey::DIFFUSE_TRANSMISSION_COLOR,27,\"t_ext_diffuse_transmission_color\",)"
        ),
        "漫透射颜色图应占 binding 27"
    );
    // 新位必须进扩展掩码，否则 `needs_variant` 不会为它们建变体。
    // B4 起掩码 = 低 15 位 | 散射两张贴图（24/25），所以只断言低 15 位这一段。
    assert!(VARIANTS.contains("0x7fff"));
    assert!(VARIANTS.contains("DIFFUSE_TRANSMISSION: u32 = 1 << 12"));
    assert!(VARIANTS.contains("DIFFUSE_TRANSMISSION_COLOR: u32 = 1 << 13"));
}

#[test]
fn variant_injection_multiplies_only_the_factor_lines() {
    // 贴图注入是「替换两行参数」，不动光照结构：这样 factor=0 时挂了图也仍是关闭。
    let dt_map = find("let dt_factor = u_material.diffuse_transmission.x;");
    let dt_color = find("let dt_color = u_material.diffuse_transmission.yzw;");
    assert!(dt_map < dt_color);
    // 主 shader 里这两行没有读者（算法全在变体里），naga 会把它们消掉。
    assert_eq!(
        SHADER
            .matches("let dt_factor = u_material.diffuse_transmission.x;")
            .count(),
        1,
        "主 shader 只该有这一个锚点，多一处就是算法漏回主文件了"
    );
    assert_eq!(
        SHADER
            .matches("let dt_color = u_material.diffuse_transmission.yzw;")
            .count(),
        1
    );
    // 两条注入替换的正是这两行（一字不差，否则替换会静默失效）。
    assert!(VARIANTS.contains("\"let dt_factor = u_material.diffuse_transmission.x;\""));
    assert!(VARIANTS.contains("\"let dt_color = u_material.diffuse_transmission.yzw;\""));
    // 算法位的注入必须排在贴图注入之后被调用：贴图注入会改写参数行，
    // 算法注入读的是改好的 `dt_factor` —— 顺序反了会读到未乘贴图的值。
    let tex_call = find_in(VARIANTS, "src = inject_ext_sampling(&src, key);");
    // B3 起注入函数搬到了 `shader_variants_inject` 模块（行数门禁），调用点带模块前缀。
    let fs_call = find_in(VARIANTS, "src = inject::diffuse_transmission(&src, key);");
    assert!(
        tex_call < fs_call,
        "`inject_diffuse_transmission` 必须在 `inject_ext_sampling` 之后调用"
    );
}

#[test]
fn double_sided_survives_the_variant_switch() {
    // 「双面」与「要不要变体」是两件独立的事。旧写法把 `double_sided` 的条件
    // 写成 `&& want.is_none()`，于是双面 + 扩展贴图的材质退回背面剔除 ——
    // `DiffuseTransmissionTest` 的 20 块薄板全是 `doubleSided: true` 且背面
    // 朝相机，因子 > 0 的四列整列消失（R1 实测：2 像素级差异 → 整列不见）。
    // 同一个 bug 也命中 `AnisotropyRotationTest` / `SheenCloth` / `ToyCar`，
    // 故判定整体放开，不再按扩展名逐项豁免。
    let pass = include_str!("../src/renderer/pass.rs");
    // 逐字比对会被 rustfmt 的重排打断，先压掉全部空白再匹配表达式形状。
    let flat: String = pass.split_whitespace().collect();
    // 旧写法是 `&&want.is_none()`：只要走变体就强制单面。
    assert!(
        !flat.contains("&&want.is_none()"),
        "双面判定不得再写成 `&& want.is_none()` —— 走了变体也必须保留双面"
    );
    // 判定只剩材质三条件：`want` 一个字都不许进来（双面是材质属性，
    // 与着色路径正交）。R1 实测这条放开后 `AnisotropyRotationTest` 197 点、
    // `SheenCloth` 403 点、`ToyCar` 2 点的背面都补回来了。
    assert!(
        flat.contains(
            "letdouble_sided=!transparent&&!keep_default_material&&material.double_sided;"
        ),
        "双面判定必须只由材质决定，且保留 double_sided"
    );
    assert!(
        pass.contains("get_double_sided_pipeline(vk)"),
        "变体分支要能取到双面 pipeline"
    );
    // 变体缓存里三种 pipeline 都要有：单面 / 半透明 / 双面不透明。
    let vp = include_str!("../src/renderer/variant_pipelines.rs");
    for needle in [
        "double_sided_pipeline",
        "Cull::NoneAndWriteDepth",
        "fn make_pipeline_double_sided",
    ] {
        assert!(vp.contains(needle), "变体 pipeline 缺 {needle:?}");
    }
}
