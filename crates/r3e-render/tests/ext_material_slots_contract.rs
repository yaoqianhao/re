//! `KHR_materials_specular` / `sheen` / `iridescence` 的**渲染侧**契约。
//!
//! 导入层把图接进来之后，还有三处必须同时对上，任何一处单边改动都会静默失效：
//!
//! 1. `MaterialUniform` 的挂载标志与 `tex_uv` 偏移（`material.rs` 有按固定字节
//!    偏移热写的路径，往中间插字段会把 channels/triggers 写错位）；
//! 2. bind group 真的填了 18..23 这六个槽（漏填 = wgpu 建组时报缺 entry）；
//! 3. 变体生成器的 `EXT_SLOTS` 表与 layout 的 binding 号一致
//!    （错位 = 采样一张 shader 没声明的纹理）。

use r3e_render::MaterialUniform;

const SHADER: &str = include_str!("../src/shader.wgsl");
const MATERIAL_RS: &str = include_str!("../src/renderer/material.rs");
const LAYOUT_RS: &str = include_str!("../src/renderer/material_layout.rs");
const VARIANTS_RS: &str = include_str!("../src/shader_variants.rs");

#[test]
fn uniform_layout_appends_ext_flags_before_tex_uv() {
    // 三组挂载标志紧排在 tex_uv 之前；channels / triggers / uv 旋转的偏移不变。
    assert_eq!(std::mem::offset_of!(MaterialUniform, channels), 112);
    assert_eq!(std::mem::offset_of!(MaterialUniform, triggers), 304);
    assert_eq!(std::mem::offset_of!(MaterialUniform, uv_transform), 352);
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, ext_map_flags),
        464,
        "原有 4 分量标志的位置不能动"
    );
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, ext_map_flags2),
        480,
        "specular / sheen 的挂载标志"
    );
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, ext_map_flags3),
        496,
        "iridescence 的挂载标志"
    );
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, tex_uv),
        512,
        "tex_uv 必须留在末尾"
    );
    assert_eq!(std::mem::size_of::<MaterialUniform>(), 992);
}

#[test]
fn default_uniform_has_no_ext_maps_flagged() {
    // 零迁移锚点：默认材质的十张扩展贴图全部「未挂载」。
    let uniform = MaterialUniform::build([1.0; 4], 0.0, 0.5, [0.0; 3], false);
    assert_eq!(uniform.ext_map_flags, [0.0; 4]);
    assert_eq!(uniform.ext_map_flags2, [0.0; 4]);
    assert_eq!(uniform.ext_map_flags3, [0.0; 4]);
    // tex_uv 的挂载位也全 0（identity 直通）。
    assert!(uniform.tex_uv.iter().all(|v| v[3] == 0.0));
}

#[test]
fn shader_struct_has_three_flag_groups_and_30_uv_slots() {
    assert!(SHADER.contains("ext_map_flags: vec4<f32>,"));
    assert!(SHADER.contains("ext_map_flags2: vec4<f32>,"));
    assert!(SHADER.contains("ext_map_flags3: vec4<f32>,"));
    assert!(
        SHADER.contains("tex_uv: array<vec4<f32>, 30>,"),
        "15 个槽位 × 2 个 vec4"
    );
}

#[test]
fn bind_group_fills_all_ext_bindings() {
    // bind group 必须为 14..23 每个号都提供 entry —— 该变体的 layout 若声明了
    // 某个号而这里没填，create_bind_group 会直接报错（不是静默降级）。
    for binding in 14..=23u32 {
        let needle = format!("binding: {binding},");
        assert!(
            MATERIAL_RS.contains(&needle),
            "material.rs 的 bind group 缺少 {binding} 号 entry"
        );
    }
}

#[test]
fn layout_covers_every_ext_binding() {
    // layout 的单一真源用一个连续区间生成扩展槽，上限必须盖住 23。
    assert!(
        LAYOUT_RS.contains("MAX_MATERIAL_BINDING: u32 = 23"),
        "layout 的 binding 上限必须与 EXT_SLOTS 的最高号一致"
    );
    assert!(LAYOUT_RS.contains("for binding in 14..=MAX_MATERIAL_BINDING {"));
}

#[test]
fn variant_ext_slots_are_contiguous_bindings() {
    // 变体生成器的 (bit, binding, name) 表：binding 必须从 14 连续排到 23，
    // 且每个都出现在 bind group 与 layout 覆盖范围内。
    // rustfmt 会把长条目拆成多行，比较时把空白全去掉。
    let compact: String = VARIANTS_RS.split_whitespace().collect();
    let mut found = 0;
    for (i, (bit_name, channel)) in [
        ("TRANSMISSION", "14"),
        ("THICKNESS", "15"),
        ("ANISOTROPY", "16"),
        ("CLEARCOAT", "17"),
        ("SPECULAR", "18"),
        ("SPECULAR_COLOR", "19"),
        ("SHEEN_COLOR", "20"),
        ("SHEEN_ROUGHNESS", "21"),
        ("IRIDESCENCE", "22"),
        ("IRIDESCENCE_THICKNESS", "23"),
    ]
    .iter()
    .enumerate()
    {
        let needle = format!("(VariantKey::{bit_name},{channel},");
        assert!(
            compact.contains(&needle),
            "EXT_SLOTS 第 {i} 项应为 `{needle}`"
        );
        found += 1;
    }
    assert_eq!(found, 10);
}

#[test]
fn ext_flag_bit_order_matches_uniform_groups() {
    // 十个扩展 bit 与 uniform 的三组标志必须同序：
    // flags.xyzw = 0..3、flags2.xyzw = 4..7、flags3.xy = 8..9。
    // 抓 material.rs 里组装 ext_flags 的那段，检查下标顺序。
    let idx = MATERIAL_RS
        .find("let ext_flags: [f32; 10] = [")
        .expect("找不到 ext_flags 组装");
    let tail = &MATERIAL_RS[idx..(idx + 700).min(MATERIAL_RS.len())];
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
    ];
    let mut cursor = 0;
    for flag in order {
        let at = tail[cursor..]
            .find(flag)
            .unwrap_or_else(|| panic!("ext_flags 里缺少 {flag}，或顺序不对"));
        cursor += at + flag.len();
    }
}
