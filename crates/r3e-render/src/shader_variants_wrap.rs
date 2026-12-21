//! B5：逐贴图环绕模式（glTF `samplers[].wrapS/wrapT`）的变体支撑。
//!
//! 从 `shader_variants.rs` 拆出：那个文件贴着 800 行门禁。这里放三样东西 ——
//! 环绕模式变体额外声明的 binding 清单、哪些 binding 不是 sampled texture、
//! 以及把每个贴图采样点改写成「按槽选采样器」的源码注入。
//!
//! 为什么需要变体，而不是「按材质换掉 binding 2 / 8 的采样器对象」：
//! 环绕模式是**逐贴图**属性。`ChronographWatch` 的表带材质里法线图是
//! `REPEAT`、AO 图是 `CLAMP_TO_EDGE`，而着色器只有两个采样器槽位，一个材质
//! 装不下两种以上的组合。WGSL 又不允许采样器数组或运行期下标，所以只能把
//! 每个采样点改写成 `sample_wrap(贴图, uv, wrap_id(槽))`，在函数里对模式号
//! 做 `switch`。
//!
//! 主文件里没有 `u_wrap`、没有 `sample_wrap`；位不置时源码逐字节不变，
//! 「默认像素零迁移」仍由构造成立。

use super::VariantKey;

/// B5：环绕模式变体额外声明的 binding（31 + 32..=38），位不置时为空。
pub(super) fn wrap_bindings(key: VariantKey) -> Vec<u32> {
    if !key.has(VariantKey::WRAP_TEX) {
        return Vec::new();
    }
    let mut b = vec![VariantKey::WRAP_UNIFORM_BINDING];
    b.extend(wrap_sampler_bindings());
    b
}

/// B5：七个补充采样器的 binding 号（32..=38）。
pub(crate) fn wrap_sampler_bindings() -> std::ops::Range<u32> {
    VariantKey::WRAP_FIRST_SAMPLER_BINDING
        ..VariantKey::WRAP_FIRST_SAMPLER_BINDING + VariantKey::WRAP_SAMPLER_COUNT
}

/// 该 binding 是 uniform 或采样器（不是 sampled texture）。
pub(super) fn is_non_texture_binding(b: u32) -> bool {
    b == 0
        || b == 2
        || b == 8
        || b == 13
        || b == VariantKey::WRAP_UNIFORM_BINDING
        || wrap_sampler_bindings().contains(&b)
}

/// 七个补充采样器的模式号，下标即 binding 32 起的偏移。材质侧按同一顺序绑采样器。
pub(crate) fn wrap_mode_ids() -> [u8; VariantKey::WRAP_SAMPLER_COUNT as usize] {
    WRAP_SAMPLERS.map(|(id, _)| id)
}

/// 七个补充采样器：(模式号, WGSL 变量名)，下标即 binding 32 起的偏移。
///
/// 模式号与 `r3e_core::texture_wrap` 的 `1 + 3·S + T` 同源。`Repeat/Repeat`（1）
/// 与 `Clamp/Clamp`（5）**不在此表** —— 它们复用主文件的 `s_uv`（binding 8）
/// 与 `s_base_color`（binding 2），参数本来就相同。
const WRAP_SAMPLERS: [(u8, &str); VariantKey::WRAP_SAMPLER_COUNT as usize] = [
    (2, "s_wrap_rc"),
    (3, "s_wrap_rm"),
    (4, "s_wrap_cr"),
    (6, "s_wrap_cm"),
    (7, "s_wrap_mr"),
    (8, "s_wrap_mc"),
    (9, "s_wrap_mm"),
];

/// B5：把变体源码里所有贴图采样点改写成逐槽选采样器。位不置时原样返回。
pub(super) fn inject(src: &str, key: VariantKey) -> String {
    if !key.has(VariantKey::WRAP_TEX) {
        return src.to_string();
    }
    let mut s = src.to_string();

    // ① 声明：uniform + 七个补充采样器，插到 group(1) 的末尾（group(2) 之前）。
    let mut decls = String::from(
        "// B5：逐贴图环绕模式 —— 每槽 4 位模式号（1 + 3·wrapS + wrapT）。\n\
         @group(1) @binding(31)\nvar<uniform> u_wrap: vec4<u32>;\n",
    );
    for (binding, (_, name)) in wrap_sampler_bindings().zip(WRAP_SAMPLERS.iter()) {
        decls.push_str(&format!(
            "@group(1) @binding({binding})\nvar {name}: sampler;\n"
        ));
    }
    let anchor = "@group(2) @binding(0)";
    debug_assert!(s.contains(anchor), "找不到 group(2) 的声明锚点");
    s = s.replacen(anchor, &format!("{decls}\n{anchor}"), 1);

    // ② 两个辅助函数，放在 `vs_main` 之前（与第二套 UV 的 `slot_uv_pick` 同位）。
    let vs = "@vertex\nfn vs_main(in: VsIn) -> VsOut {";
    debug_assert!(s.contains(vs), "找不到 vs_main 锚点");
    s = s.replacen(vs, &format!("{}\n{vs}", wrap_helpers()), 1);

    // ③ 逐个采样点改写。基础五图在主文件里；transmission 只经 `ext_tex_factor`
    //    这一个调用点采样；其余扩展贴图的采样串由前面的注入步骤生成，
    //    所以本步必须排在它们之后（见 `generate_variant` 的步骤说明）。
    for (tex, slot) in [
        ("t_base_color", "UV_SLOT_BASE_COLOR"),
        ("t_normal_map", "UV_SLOT_NORMAL"),
        ("t_roughness_map", "UV_SLOT_METALLIC_ROUGHNESS"),
        ("t_occlusion_map", "UV_SLOT_OCCLUSION"),
        ("t_emissive_map", "UV_SLOT_EMISSIVE"),
    ] {
        rewrap(&mut s, tex, "s_uv", slot);
    }
    // transmission 经 `ext_tex_factor(flag, tex, uv)` 采样：函数体里只有形参 `tex`，
    // 模式号只能跟着唯一的调用点写死成 transmission 槽。
    debug_assert!(
        s.matches("ext_tex_factor(u_material").count() <= 1,
        "`ext_tex_factor` 出现了第二个调用点，transmission 的模式号不能写死"
    );
    let factor_sample = "return textureSample(tex, s_base_color, uv).r;";
    debug_assert!(
        s.contains(factor_sample),
        "找不到 `ext_tex_factor` 的采样体"
    );
    s = s.replacen(
        factor_sample,
        "return sample_wrap(tex, uv, wrap_id(UV_SLOT_TRANSMISSION)).r;",
        1,
    );
    // 扩展槽的 WGSL 变量名 `t_ext_<x>` 与 UV 槽常量 `UV_SLOT_<X>` 同名异形，
    // 可以直接从变量名推出常量名（17 个槽逐一核对过）。
    for (bit, _, name) in super::EXT_SLOTS {
        if !key.has(*bit) {
            continue;
        }
        let slot = format!("UV_SLOT_{}", name["t_ext_".len()..].to_uppercase());
        let before = s.matches(&format!("textureSample({name}, ")).count();
        rewrap(&mut s, name, "s_base_color", &slot);
        debug_assert!(
            before == 0 || s.contains(&format!("sample_wrap({name}, ")),
            "`{name}` 已声明却没有被改写"
        );
    }
    s
}

/// `wrap_id`（取槽）与 `sample_wrap`（按模式号选采样器）两段 WGSL。
fn wrap_helpers() -> String {
    let mut cases = String::new();
    for (id, name) in WRAP_SAMPLERS {
        cases.push_str(&format!(
            "        case {id}u: {{ return textureSample(tex, {name}, uv); }}\n"
        ));
    }
    format!(
        "/// B5：取第 `slot` 个贴图槽的环绕模式号（每槽 4 位）。\n\
         fn wrap_id(slot: u32) -> u32 {{\n    \
             let word = select(\n        \
             select(select(u_wrap.x, u_wrap.y, slot >= 8u), u_wrap.z, slot >= 16u),\n        \
             u_wrap.w,\n        \
             slot >= 24u,\n    \
             );\n    \
             return (word >> ((slot & 7u) * 4u)) & 0xFu;\n\
         }}\n\
         /// B5：按模式号选采样器。模式号来自 uniform，分支是 uniform 控制流，\n\
         /// `textureSample` 的隐式导数在这里合法。\n\
         fn sample_wrap(tex: texture_2d<f32>, uv: vec2<f32>, id: u32) -> vec4<f32> {{\n    \
             switch id {{\n        \
             case 1u: {{ return textureSample(tex, s_uv, uv); }}\n{cases}        \
             case 5u: {{ return textureSample(tex, s_base_color, uv); }}\n        \
             default: {{ return textureSample(tex, s_uv, uv); }}\n    \
             }}\n\
         }}\n"
    )
}

/// 把源码里所有 `textureSample({tex}, {sampler}, {uv})` 改写成
/// `sample_wrap({tex}, {uv}, wrap_id({slot}))`。
///
/// `{uv}` 用括号配对截取而不是写死形状：它可能是 `uv_bc` 这样的标识符，也可能是
/// `slot_uv(in.uv, UV_SLOT_X)`，注入时还会在逗号后夹进换行与缩进。
fn rewrap(s: &mut String, tex: &str, sampler: &str, slot: &str) {
    let needle = format!("textureSample({tex}, {sampler},");
    while let Some(at) = s.find(&needle) {
        let rest = &s[at + needle.len()..];
        let uv_start = at + needle.len() + (rest.len() - rest.trim_start().len());
        let mut depth = 1usize;
        let mut close = uv_start;
        for (i, c) in s[uv_start..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        close = uv_start + i;
                        break;
                    }
                }
                _ => {}
            }
        }
        assert!(depth == 0, "`{tex}` 的采样表达式括号不配对");
        let uv = s[uv_start..close].to_string();
        let repl = format!("sample_wrap({tex}, {uv}, wrap_id({slot}))");
        s.replace_range(at..=close, &repl);
    }
}
