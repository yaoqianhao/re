//! 扩展材质贴图（`KHR_materials_*`）的**渲染侧**契约。
//!
//! 导入层把图接进来之后，还有三处必须同时对上，任何一处单边改动都会静默失效：
//!
//! 1. `MaterialUniform` 的挂载标志与 `tex_uv` 偏移（`material.rs` 有按固定字节
//!    偏移热写的路径，往中间插字段会把 channels/triggers 写错位）；
//! 2. bind group 真的填了 14..=30 这些槽（漏填 = wgpu 建组时报缺 entry）；
//! 3. 变体生成器的 `EXT_SLOTS` 表与 layout 的 binding 号一致
//!    （错位 = 采样一张 shader 没声明的纹理）。
//!
//! 覆盖的扩展：clearcoat（三张图）/ thickness / anisotropy / specular / sheen /
//! iridescence（含厚度图）/ transmission / diffuseTransmission（两张图）/
//! retroreflection / scatter（两张图，B4），共 17 个贴图槽。
//!
//! B4 起逐槽解析不再是「17 段重复形状」，而是 `material_ext_maps` 里的一张表 ——
//! 于是本文件的第 3 条判据也从「material.rs 里有没有 `binding: N,`」变成
//! 「表里第 N-14 行是不是那个槽」。

use r3e_render::MaterialUniform;

const SHADER: &str = include_str!("../src/shader.wgsl");
const MATERIAL_RS: &str = include_str!("../src/renderer/material.rs");
const EXT_MAPS_RS: &str = include_str!("../src/renderer/material_ext_maps.rs");
const LAYOUT_RS: &str = include_str!("../src/renderer/material_layout.rs");
const VARIANTS_RS: &str = include_str!("../src/shader_variants.rs");

/// 扩展贴图槽数（= 五组挂载标志的前 17 个分量 = `EXT_SLOTS` 长度）。
const EXT_SLOTS: u32 = 17;
/// 扩展贴图槽的 binding 起始号（14..=30）。
const FIRST_EXT_BINDING: u32 = 14;

/// 表里的一行（按出现顺序）：`data.ext_xxx_texture`。
const TABLE_ORDER: [&str; EXT_SLOTS as usize] = [
    "data.ext_transmission_texture,",
    "data.ext_thickness_texture,",
    "data.ext_anisotropy_texture,",
    "data.ext_clearcoat_texture,",
    "data.ext_specular_texture,",
    "data.ext_specular_color_texture,",
    "data.ext_sheen_color_texture,",
    "data.ext_sheen_roughness_texture,",
    "data.ext_iridescence_texture,",
    "data.ext_iridescence_thickness_texture,",
    "data.ext_clearcoat_roughness_texture,",
    "data.ext_clearcoat_normal_texture,",
    "data.ext_diffuse_transmission_texture,",
    "data.ext_diffuse_transmission_color_texture,",
    "data.ext_retroreflection_texture,",
    "data.ext_scatter_strength_texture,",
    "data.ext_multiscatter_color_texture,",
];

#[test]
fn uniform_layout_appends_ext_flags_before_tex_uv() {
    // 只有 channels / triggers / uv 旋转三处是**按固定字节偏移热写**的，
    // 它们的偏移绝不能被新字段挤动；扩展标志整组在它们之后、tex_uv 之前。
    assert_eq!(std::mem::offset_of!(MaterialUniform, channels), 112);
    assert_eq!(std::mem::offset_of!(MaterialUniform, triggers), 304);
    assert_eq!(std::mem::offset_of!(MaterialUniform, uv_transform), 352);
    // 五组标志紧挨着排在 pbr_extras 家族之后、tex_uv 之前。
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, pbr_extras7),
        464,
        "薄膜厚度下界紧跟 pbr_extras6"
    );
    assert_eq!(std::mem::offset_of!(MaterialUniform, ext_map_flags), 480);
    assert_eq!(std::mem::offset_of!(MaterialUniform, ext_map_flags2), 496);
    assert_eq!(std::mem::offset_of!(MaterialUniform, ext_map_flags3), 512);
    // B1：漫透射参数与第四组挂载标志紧接三组 flags，仍在 tex_uv 之前。
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, diffuse_transmission),
        528
    );
    assert_eq!(std::mem::offset_of!(MaterialUniform, ext_map_flags4), 544);
    // B4：散射颜色与第五组挂载标志插在 flags4 与 tex_uv 之间。
    assert_eq!(std::mem::offset_of!(MaterialUniform, scatter_color), 560);
    assert_eq!(std::mem::offset_of!(MaterialUniform, ext_map_flags5), 576);
    // 2026-12-13：`surface_scale`（glTF 法线缩放 / 遮蔽强度）插在 flags5 与 tex_uv 之间。
    // 它只占用 tex_uv 之前的一个 vec4；`channels`(112) / `triggers`(304) /
    // `uv_transform`(360) 三处固定偏移热写点都在它前面，不受影响。
    assert_eq!(std::mem::offset_of!(MaterialUniform, surface_scale), 592);
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, tex_uv),
        624,
        "tex_uv 必须留在末尾"
    );
    // 624 + 22 槽 × 2 × 16 字节 = 1328。
    assert_eq!(std::mem::size_of::<MaterialUniform>(), 1328);
}

#[test]
fn default_uniform_has_no_ext_maps_flagged() {
    // 零迁移锚点：默认材质的十七张扩展贴图全部「未挂载」。
    let uniform = MaterialUniform::build([1.0; 4], 0.0, 0.5, [0.0; 3], false);
    assert_eq!(uniform.ext_map_flags, [0.0; 4]);
    assert_eq!(uniform.ext_map_flags2, [0.0; 4]);
    assert_eq!(uniform.ext_map_flags3, [0.0; 4]);
    assert_eq!(uniform.ext_map_flags4, [0.0; 4]);
    assert_eq!(uniform.ext_map_flags5, [0.0; 4]);
    // 漫透射缺省 factor=0（关闭）、颜色白 —— 见 `MaterialUniform::build_full` 的注释。
    assert_eq!(uniform.diffuse_transmission[0], 0.0);
    assert_eq!(&uniform.diffuse_transmission[1..], &[1.0, 1.0, 1.0]);
    // 散射缺省：颜色**白**（不是黑，黑会把「因子 > 0 没写颜色」的资产散射抹掉）。
    assert_eq!(uniform.scatter_color, [1.0, 1.0, 1.0, 0.0]);
    // tex_uv 的挂载位也全 0（identity 直通）。
    assert!(uniform.tex_uv.iter().all(|v| v[3] == 0.0));
}

#[test]
fn shader_struct_has_five_flag_groups_and_44_uv_slots() {
    assert!(SHADER.contains("ext_map_flags: vec4<f32>,"));
    assert!(SHADER.contains("ext_map_flags2: vec4<f32>,"));
    assert!(SHADER.contains("ext_map_flags3: vec4<f32>,"));
    assert!(SHADER.contains("ext_map_flags4: vec4<f32>,"));
    assert!(SHADER.contains("ext_map_flags5: vec4<f32>,"));
    assert!(SHADER.contains("diffuse_transmission: vec4<f32>,"));
    assert!(SHADER.contains("scatter_color: vec4<f32>,"));
    assert!(
        SHADER.contains("tex_uv: array<vec4<f32>, 44>,"),
        "22 个槽位 × 2 个 vec4"
    );
    // 薄膜厚度下界必须与 pbr_extras6 分开带（mix 的两端）。
    assert!(SHADER.contains("pbr_extras7: vec4<f32>,"));
}

#[test]
fn bind_group_fills_all_ext_bindings() {
    // bind group 必须为 14..=30 每个号都提供 entry —— 该变体的 layout 若声明了
    // 某个号而这里没填，create_bind_group 会直接报错（不是静默降级）。
    //
    // B4 起逐槽展开的写法（一百多行）已经守不住 800 行门禁，改成按表循环：
    // 判据从「字面量 14..30 都在」变成「表有 17 行 + 循环从 14 起推」。
    let compact: String = EXT_MAPS_RS.split_whitespace().collect();
    assert!(
        compact.contains("EXT_MAP_SLOTS:usize=17;"),
        "表长必须等于扩展槽数"
    );
    assert_eq!(TABLE_ORDER.len() as u32, EXT_SLOTS);
    for (i, needle) in TABLE_ORDER.iter().enumerate() {
        assert!(compact.contains(needle), "槽位表缺少第 {i} 行（{needle}）");
    }
    // 循环按表顺序推 binding，起点必须是 14，否则整排都会错位。
    let mat_compact: String = MATERIAL_RS.split_whitespace().collect();
    assert!(
        mat_compact.contains("for(i,view)inext_maps.views.iter().enumerate(){"),
        "bind group 必须按表循环"
    );
    assert!(
        mat_compact.contains("tex_entry(14+iasu32,view)"),
        "循环的 binding 起点是 14"
    );
    // 视图与标志必须同长（错长会让表尾的槽悄悄不接线）。
    assert!(
        EXT_MAPS_RS.contains("views.push(view);"),
        "每个槽位都要产出视图"
    );
    assert!(
        EXT_MAPS_RS.contains("flags[i] = if mounted { 1.0 } else { 0.0 };"),
        "标志必须按表下标写"
    );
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
    // 变体生成器的 (bit, binding, name) 表：binding 必须从 14 连续排到 30，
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
        "DIFFUSE_TRANSMISSION",
        "DIFFUSE_TRANSMISSION_COLOR",
        "RETROREFLECTION",
        "SCATTER_STRENGTH_TEX",
        "MULTISCATTER_COLOR_TEX",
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
    // 十七个扩展槽与 uniform 的五组标志必须同序：
    // flags.xyzw = 0..3、flags2.xyzw = 4..7、flags3.xyzw = 8..11、
    // flags4.xyz = 12..14、flags5.xy = 15..16。
    //
    // B4 起标志不再由 `ext_xxx_flag` 这些具名变量组装，而是直接就是
    // `material_ext_maps` 表的下标 —— 所以这里判据换成「表行顺序」。
    let compact: String = EXT_MAPS_RS.split_whitespace().collect();
    let mut cursor = 0usize;
    for (i, needle) in TABLE_ORDER.iter().enumerate() {
        let at = compact[cursor..]
            .find(needle)
            .unwrap_or_else(|| panic!("槽位表第 {i} 行（{needle}）缺失或顺序不对"));
        cursor += at + needle.len();
    }
    // 两个新组的分量必须从同一张表里取（不是另算一遍）。
    let mat_compact: String = MATERIAL_RS.split_whitespace().collect();
    assert!(
        mat_compact.contains("ext_flags[12],ext_flags[13],ext_flags[14],"),
        "flags4.xyz 必须接漫透射两张图与 retroreflection"
    );
    assert!(
        mat_compact.contains("letext_map_flags5=[ext_flags[15],ext_flags[16],0.0,0.0];"),
        "flags5.xy 必须接散射两张图"
    );
}

#[test]
fn shader_variant_key_is_twenty_eight_bits() {
    // 17 扩展（低 15 + 24/25）+ 4 基础 + planar + 5 个算法位 = 28 位，
    // u32 才装得下；Debug 位宽也要对上（`{:027b}`）。
    assert!(
        VARIANTS_RS.contains("0x7fff | Self::SCATTER_STRENGTH_TEX"),
        "扩展掩码 = 低 15 位 + 散射的两张图"
    );
    assert!(VARIANTS_RS.contains("PLANAR: u32 = 1 << 19"));
    assert!(VARIANTS_RS.contains("DIFFUSE_TRANSMISSION_FS: u32 = 1 << 20"));
    assert!(VARIANTS_RS.contains("RETROREFLECTION_FS: u32 = 1 << 21"));
    assert!(VARIANTS_RS.contains("VERTEX_COLOR_FS: u32 = 1 << 22"));
    assert!(VARIANTS_RS.contains("TEXCOORD_1_FS: u32 = 1 << 23"));
    assert!(VARIANTS_RS.contains("SCATTER_FS: u32 = 1 << 26"));
    assert!(VARIANTS_RS.contains("WRAP_TEX: u32 = 1 << 27"));
    assert!(VARIANTS_RS.contains("ALL_BITS: u32 = 0x1fffffff"));
    assert!(VARIANTS_RS.contains("struct VariantKey(u32)"));
}
