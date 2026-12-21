//! `COLOR_0` + `TEXCOORD_1` 的**渲染侧**契约（B3）。
//!
//! 这一层有两个只在运行时才暴露的坑，两个都写过实测记录：
//!
//! 1. **顶点 location 上限是 16（0..15）**，不是「够大就行」。B3 原打算用
//!    16 / 17，`VertexColorTest` 单模型跑出来直接
//!    `Vertex attribute location 16 must be less than limit 16`，管线建不起来、
//!    三个变体全 `failed: screenshot`。现用 12 / 13 —— 那是形变权重整体搬进
//!    `morph_weights` storage 之后空出来的历史位。
//! 2. **顶点属性可以「布局里有、着色器不声明」**。零迁移靠这条成立：主
//!    `shader.wgsl` 的 `VsIn` 不声明 12 / 13，naga 就把它们当「管线没用到」丢掉，
//!    于是不含这两项的资产拿到的顶点着色器与本改动前逐字节相同。
//!
//! 顶点色刻意**不进片元着色器**：参考实现在 `pbr.frag` 做 `baseColor *= vColor`，
//! 本仓的 `albedo` / `surface_alpha` 都经实例色，所以在 vs 里把两者乘起来即可，
//! `shader.wgsl` 一行不用改。这也是「顶点色只影响 alpha」照样生效的原因。

use r3e_core::mesh::{Vertex, DEFAULT_COLOR};

const SHADER: &str = include_str!("../src/shader.wgsl");
const VARIANTS: &str = include_str!("../src/shader_variants.rs");
const INJECT: &str = include_str!("../src/shader_variants_inject.rs");
const GPU_MESH: &str = include_str!("../src/renderer/mesh_cache.rs");

fn find_in(src: &str, needle: &str) -> usize {
    src.find(needle)
        .unwrap_or_else(|| panic!("找不到 {needle:?}"))
}

/// `Vertex` 只加两段：72 → 96 字节，color 落在 tangent 之后、uv1 收尾。
#[test]
fn vertex_grows_from_seventy_two_to_ninety_six_bytes() {
    assert_eq!(std::mem::size_of::<Vertex>(), 96);
    assert_eq!(std::mem::offset_of!(Vertex, color), 72);
    assert_eq!(std::mem::offset_of!(Vertex, uv1), 88);
    assert_eq!(
        Vertex::new([0.0; 3], [0.0; 3], [0.0; 2]).color,
        DEFAULT_COLOR
    );
    assert_eq!(DEFAULT_COLOR, [1.0; 4], "缺省必须是乘法恒等的白");
}

/// 布局里两项**永久存在**，但 location 必须落在 0..15 且避开实例属性的 5..=10。
#[test]
fn the_two_new_attributes_live_below_the_sixteen_limit() {
    let layout = r3e_render::vertex_layout();
    assert_eq!(layout.array_stride, 96);
    let attrs = layout.attributes;
    let at = |loc: u32| {
        attrs
            .iter()
            .find(|a| a.shader_location == loc)
            .unwrap_or_else(|| panic!("布局里没有 location {loc}"))
    };
    assert_eq!(at(12).offset, 72, "顶点色读 Vertex::color");
    assert_eq!(at(13).offset, 88, "第二套 UV 读 Vertex::uv1");
    for a in attrs {
        assert!(
            a.shader_location < 16,
            "location {} 越了 max_vertex_attributes 的 16 格",
            a.shader_location
        );
        assert!(
            !(5..=10).contains(&a.shader_location),
            "location {} 是实例属性占用区",
            a.shader_location
        );
    }
}

/// 零迁移的构造保证：主文件里没有这两项的任何痕迹。
#[test]
fn the_main_shader_declares_neither_vertex_color_nor_second_uv() {
    for needle in [
        "vcolor",
        "slot_uv_pick",
        "uv_set_mask",
        "@location(12)",
        "@location(13)",
    ] {
        assert!(
            !SHADER.contains(needle),
            "主 shader 里不该出现 {needle:?} —— 那会漂移无关资产"
        );
    }
}

/// 两个新位的编号、位宽与「只带算法位不裁贴图」的判据。
#[test]
fn the_algorithm_bits_sit_outside_every_texture_bit() {
    let vc = find_in(VARIANTS, "const VERTEX_COLOR_FS: u32 = 1 << 22;");
    let tc = find_in(VARIANTS, "const TEXCOORD_1_FS: u32 = 1 << 23;");
    // B4 扩到 27 位（散射两张贴图排 24/25、散射算法位 26），B5 的环绕模式位排 27。
    let all = find_in(VARIANTS, "const ALL_BITS: u32 = 0x1fffffff;");
    assert!(vc < tc && tc < all, "位布局的顺序不能乱");
    // 扩展贴图位里，前 15 个仍占低 15 位；B4 的两张散射贴图跳到 24/25
    // （15..23 已被基础贴图、planar 与各扩展的算法位占满）。
    assert!(VARIANTS.contains("0x7fff | Self::SCATTER_STRENGTH_TEX | Self::MULTISCATTER_COLOR_TEX"));

    // TRIM_MASK 是「会让变体裁剪贴图」的全部位；顶点色与第二套 UV 不在其中。
    let trim = &VARIANTS[find_in(VARIANTS, "const TRIM_MASK: u32")..][..400];
    assert!(trim.contains("Self::EXT_MASK"), "扩展贴图必须算进裁剪");
    for base in [
        "NORMAL_MAP",
        "ROUGHNESS_MAP",
        "OCCLUSION_MAP",
        "EMISSIVE_MAP",
    ] {
        assert!(trim.contains(base), "{base} 必须算进裁剪");
    }
    assert!(trim.contains("PLANAR"));
    assert!(
        !trim.contains("VERTEX_COLOR_FS"),
        "顶点色不挂图，不该参与裁剪"
    );
    assert!(!trim.contains("TEXCOORD_1_FS"));
}

/// 只带算法位的变体沿用主 layout 形状 —— 否则管线 layout 与按主 layout
/// 建的 bind group 不兼容，draw 当场报 binding 不匹配。
#[test]
fn algorithm_only_variants_keep_the_main_binding_shape() {
    let guard = find_in(VARIANTS, "if key.0 & VariantKey::TRIM_MASK == 0 {");
    let body = &VARIANTS[guard..guard + 400];
    // 主 layout 形状不再是连续区间：planar 合并后 binding 13 成了空洞，
    // 改由 `main_material_bindings()` 单一真源给出。
    assert!(
        body.contains("main_material_bindings()"),
        "纯算法位必须返回主 layout 的形状（main_material_bindings）"
    );
    // B5：环绕模式变体在这份形状上追加自己的 binding，位不置时追加项为空。
    assert!(
        body.contains("b.extend(wrap_bindings(key));"),
        "环绕模式的 binding 必须叠加在主 layout 之上，而不是替换它"
    );
}

/// 注入的两处落点：顶点输入声明 + 把实例色乘上去；采样点则统一过 `slot_uv_pick`。
#[test]
fn injection_touches_only_the_vertex_stage_and_the_uv_picker() {
    let vc = &INJECT[find_in(INJECT, "pub(super) fn vertex_color(")..];
    assert!(vc.contains("@location(12) vcolor: vec4<f32>,"), "顶点输入");
    assert!(
        vc.contains("\"    out.color = in.color;\\n\""),
        "乘法锚点必须是实例色那一行"
    );
    assert!(
        vc.contains("out.color = in.color * in.vcolor;\\n"),
        "乘进去，fs 一行不改"
    );

    let tc = &INJECT[find_in(INJECT, "pub(super) fn texcoord1(")..];
    assert!(tc.contains("@location(13) uv1: vec2<f32>,"), "顶点输入");
    assert!(tc.contains("@location(7) uv1: vec2<f32>,"), "透传给片元");
    assert!(
        tc.contains("slot_uv(select(uv0, uv1, ((mask >> slot) & 1u) == 1u), slot)"),
        "选套必须落在 slot_uv 里，保留逐槽 texture transform"
    );
    // 位图借 `ext_map_flags4.w`：20 位整数在 f32 里精确可表示，不涨 uniform。
    assert!(tc.contains("u32(u_material.ext_map_flags4.w)"), "位图来源");
    assert!(
        tc.contains("slot_uv_pick(uv_parallax, in.uv1,"),
        "基础贴图五槽"
    );
    assert!(tc.contains("slot_uv_pick(in.uv, in.uv1,"), "扩展贴图槽");

    // 注入顺序有讲究：扩展贴图的采样串先落地，第二套 UV 才能一起改。
    let order_ext = find_in(VARIANTS, "src = inject_ext_sampling(&src, key);");
    let order_tc = find_in(VARIANTS, "src = inject::texcoord1(&src, key);");
    assert!(order_ext < order_tc, "texcoord1 必须排在扩展采样之后");
}

/// 顶点缓冲布局是渲染层的，`GpuMesh::vertex_color` 的判据是**数据非白**，
/// 不是「资产声明了 COLOR_0」—— 全白的顶点色乘上去逐位恒等。
#[test]
fn the_upload_flag_reads_the_data_not_the_declaration() {
    assert!(GPU_MESH.contains("vertex_color: bool"));
    let upload = include_str!("../src/renderer/upload.rs");
    assert!(upload.contains("vertex_color: data.has_vertex_color()"));
    let core = include_str!("../../r3e-core/src/mesh.rs");
    assert!(core.contains("self.vertices.iter().any(|v| !v.color_is_white())"));
}
