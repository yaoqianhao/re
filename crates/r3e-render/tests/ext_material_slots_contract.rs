//! 扩展材质贴图（`KHR_materials_*`）的**渲染侧**契约。
//!
//! 导入层把图接进来之后，还有三处必须同时对上，任何一处单边改动都会静默失效：
//!
//! 1. `MaterialUniform` 的挂载标志与 `tex_uv` 偏移（`material.rs` 有按固定字节
//!    偏移热写的路径，往中间插字段会把 channels/triggers 写错位）；
//! 2. bind group 真的填了 18..25 这几个槽（漏填 = wgpu 建组时报缺 entry）；
//! 3. 变体生成器的 `EXT_SLOTS` 表与 layout 的 binding 号一致
//!    （错位 = 采样一张 shader 没声明的纹理）。
//!
//! 覆盖的扩展：clearcoat（三张图）/ thickness / anisotropy / specular / sheen /
//! iridescence（含厚度图）/ transmission，共 12 个贴图槽。

use r3e_render::MaterialUniform;

const SHADER: &str = include_str!("../src/shader.wgsl");
const MATERIAL_RS: &str = include_str!("../src/renderer/material.rs");
const LAYOUT_RS: &str = include_str!("../src/renderer/material_layout.rs");
const VARIANTS_RS: &str = include_str!("../src/shader_variants.rs");

/// 扩展贴图槽数（= 三组挂载标志的分量数 = `EXT_SLOTS` 长度）。
const EXT_SLOTS: u32 = 12;
/// 扩展贴图槽的 binding 起始号（14..=25）。
const FIRST_EXT_BINDING: u32 = 14;

#[test]
fn uniform_layout_appends_ext_flags_before_tex_uv() {
    // 只有 channels / triggers / uv 旋转三处是**按固定字节偏移热写**的，
    // 它们的偏移绝不能被新字段挤动；扩展标志整组在它们之后、tex_uv 之前。
    assert_eq!(std::mem::offset_of!(MaterialUniform, channels), 112);
    assert_eq!(std::mem::offset_of!(MaterialUniform, triggers), 304);
    assert_eq!(std::mem::offset_of!(MaterialUniform, uv_transform), 352);
    // 三组标志紧挨着排在 pbr_extras 家族之后、tex_uv 之前。
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, pbr_extras7),
        464,
        "薄膜厚度下界紧跟 pbr_extras6"
    );
    assert_eq!(std::mem::offset_of!(MaterialUniform, ext_map_flags), 480);
    assert_eq!(std::mem::offset_of!(MaterialUniform, ext_map_flags2), 496);
    assert_eq!(std::mem::offset_of!(MaterialUniform, ext_map_flags3), 512);
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, tex_uv),
        528,
        "tex_uv 必须留在末尾"
    );
    // 528 + 17 槽 × 2 × 16 字节 = 1072。
    assert_eq!(std::mem::size_of::<MaterialUniform>(), 1072);
}

#[test]
fn default_uniform_has_no_ext_maps_flagged() {
    // 零迁移锚点：默认材质的十二张扩展贴图全部「未挂载」。
    let uniform = MaterialUniform::build([1.0; 4], 0.0, 0.5, [0.0; 3], false);
    assert_eq!(uniform.ext_map_flags, [0.0; 4]);
    assert_eq!(uniform.ext_map_flags2, [0.0; 4]);
    assert_eq!(uniform.ext_map_flags3, [0.0; 4]);
    // tex_uv 的挂载位也全 0（identity 直通）。
    assert!(uniform.tex_uv.iter().all(|v| v[3] == 0.0));
}

#[test]
fn shader_struct_has_three_flag_groups_and_34_uv_slots() {
    assert!(SHADER.contains("ext_map_flags: vec4<f32>,"));
    assert!(SHADER.contains("ext_map_flags2: vec4<f32>,"));
    assert!(SHADER.contains("ext_map_flags3: vec4<f32>,"));
    assert!(
        SHADER.contains("tex_uv: array<vec4<f32>, 34>,"),
        "17 个槽位 × 2 个 vec4"
    );
    // 薄膜厚度下界必须与 pbr_extras6 分开带（mix 的两端）。
    assert!(SHADER.contains("pbr_extras7: vec4<f32>,"));
}

#[test]
fn bind_group_fills_all_ext_bindings() {
    // bind group 必须为 14..25 每个号都提供 entry —— 该变体的 layout 若声明了
    // 某个号而这里没填，create_bind_group 会直接报错（不是静默降级）。
    for binding in FIRST_EXT_BINDING..(FIRST_EXT_BINDING + EXT_SLOTS) {
        let needle = format!("binding: {binding},");
        assert!(
            MATERIAL_RS.contains(&needle),
            "material.rs 的 bind group 缺少 {binding} 号 entry"
        );
    }
}

#[test]
fn layout_covers_every_ext_binding() {
    // layout 的单一真源用一个连续区间生成扩展槽，上限必须盖住最后一个槽。
    let last = FIRST_EXT_BINDING + EXT_SLOTS - 1;
    assert!(
        LAYOUT_RS.contains(&format!("MAX_MATERIAL_BINDING: u32 = {last}")),
        "layout 的 binding 上限必须与 EXT_SLOTS 的最高号（{last}）一致"
    );
    assert!(LAYOUT_RS.contains("for binding in 14..=MAX_MATERIAL_BINDING {"));
}

#[test]
fn variant_ext_slots_are_contiguous_bindings() {
    // 变体生成器的 (bit, binding, name) 表：binding 必须从 14 连续排到 25，
    // 且每个都出现在 bind group 与 layout 覆盖范围内。
    // rustfmt 会把长条目拆成多行，比较时把空白全去掉。
    let compact: String = VARIANTS_RS.split_whitespace().collect();
    let slots = [
        "TRANSMISSION",
        "THICKNESS",
        "ANISOTROPY",
        "CLEARCOAT",
        "SPECULAR",
        "SPECULAR_COLOR",
        "SHEEN_COLOR",
        "SHEEN_ROUGHNESS",
        "IRIDESCENCE",
        "IRIDESCENCE_THICKNESS",
        "CLEARCOAT_ROUGHNESS",
        "CLEARCOAT_NORMAL",
    ];
    assert_eq!(slots.len() as u32, EXT_SLOTS);
    for (i, bit_name) in slots.iter().enumerate() {
        let binding = FIRST_EXT_BINDING + i as u32;
        let needle = format!("(VariantKey::{bit_name},{binding},");
        assert!(
            compact.contains(&needle),
            "EXT_SLOTS 第 {i} 项应为 `{needle}`"
        );
    }
}

#[test]
fn ext_flag_bit_order_matches_uniform_groups() {
    // 十二个扩展 bit 与 uniform 的三组标志必须同序：
    // flags.xyzw = 0..3、flags2.xyzw = 4..7、flags3.xyzw = 8..11。
    // 抓 material.rs 里组装 ext_flags 的那段，检查下标顺序。
    let idx = MATERIAL_RS
        .find("let ext_flags: [f32; 12] = [")
        .expect("找不到 ext_flags 组装");
    let tail = &MATERIAL_RS[idx..(idx + 900).min(MATERIAL_RS.len())];
    let order = [
        "ext_trans_flag",
        "ext_thick_flag",
        "ext_aniso_flag",
        "ext_clear_flag",
        "ext_spec_flag",
        "ext_spec_col_flag",
        "ext_sheen_col_flag",
        "ext_sheen_r_flag",
        "ext_irid_flag",
        "ext_iridt_flag",
        "ext_cc_r_flag",
        "ext_cc_n_flag",
    ];
    assert_eq!(order.len() as u32, EXT_SLOTS);
    let mut cursor = 0;
    for flag in order {
        let at = tail[cursor..]
            .find(flag)
            .unwrap_or_else(|| panic!("ext_flags 里缺少 {flag}，或顺序不对"));
        cursor += at + flag.len();
    }
    // 第三组的后两位也必须真的写进 flags3（而不是留 0）。
    let group3 = MATERIAL_RS
        .find("let ext_map_flags3 = ")
        .expect("找不到 flags3 组装");
    let tail3 = &MATERIAL_RS[group3..(group3 + 200).min(MATERIAL_RS.len())];
    assert!(
        tail3.contains("ext_flags[10]") && tail3.contains("ext_flags[11]"),
        "flags3.zw 必须接 clearcoatRoughness / clearcoatNormal：{tail3}"
    );
}

#[test]
fn shader_variant_key_is_seventeen_bits() {
    // 12 扩展 + 4 基础 + planar = 17 位，u32 才装得下；Debug 位宽也要对上。
    assert!(
        VARIANTS_RS.contains("EXT_MASK: u32 = 0x0fff"),
        "扩展十二位的掩码"
    );
    assert!(VARIANTS_RS.contains("PLANAR: u32 = 1 << 16"));
    assert!(VARIANTS_RS.contains("struct VariantKey(u32)"));
}
