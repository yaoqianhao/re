//! KHR_materials_unlit 色调映射路径契约（对齐参考渲染器 `toneMapFlag`）。
//!
//! 参考渲染器（glTF-Sample-Renderer）对 unlit 像素走与普通 PBR 不同的显示路径：
//! `pbr.frag` 里 unlit 写 `g_finalColor = baseColor; toneMapFlag = 1u;`（普通 PBR 是 2），
//! `tonemap_main.frag` 据此对 unlit 只做 `linearTosRGB`（不乘曝光、不做 tone map）。
//!
//! r3e 的 composite 只有一条路径，因此用「独立 R8 掩码通道 + composite 分流」复刻：
//!
//! 1. `fs_unlit_mask` 片元入口写掩码（1 = unlit），按材质 uniform 的 `pbr_extras6.w` 判定；
//! 2. 掩码目标 `R8Unorm` 单采样 + 两条掩码管线（单面 / 双面），depth_compare 必须 LessEqual
//!    （深度由预通道写好，同一批几何深度相等，Less 会把全部片元拒掉 — 实测踩过）；
//! 3. 主通道之后、composite 之前提交 `r3e-unlit-mask-pass`，无 unlit 材质时整段跳过；
//! 4. `postfx.wgsl` 的 `composite_color` 读掩码，命中时跳过 exposure / AO / bloom / tonemap；
//! 5. `PostFxPass` 的 source layout 有 binding 5（掩码）且 blend 组每帧重绑。

const SHADER: &str = include_str!("../src/shader.wgsl");
const POSTFX_WGSL: &str = include_str!("../src/postfx.wgsl");
const POSTFX: &str = include_str!("../src/postfx.rs");
const FRAME: &str = include_str!("../src/renderer/frame.rs");
const POST: &str = include_str!("../src/renderer/post_overlays.rs");
const INIT_NEW: &str = include_str!("../src/renderer/init_new.rs");
const PASS: &str = include_str!("../src/renderer/pass.rs");
const MESH_CACHE: &str = include_str!("../src/renderer/mesh_cache.rs");

#[test]
fn shader_has_unlit_mask_entry() {
    assert!(
        SHADER.contains("fn fs_unlit_mask("),
        "着色器必须有 unlit 掩码片元入口"
    );
    let idx = SHADER.find("fn fs_unlit_mask(").unwrap();
    let body: String = SHADER[idx..].chars().take(400).collect();
    assert!(
        body.contains("u_material.pbr_extras6.w > 0.5"),
        "掩码判定必须读材质 uniform 的 unlit 开关，不能是无条件写 1"
    );
}

#[test]
fn mask_pipeline_depth_compare_is_less_equal() {
    // 深度预通道已写好同一批几何的深度；掩码通道只测试不覆盖。
    // Less 会因深度相等而全部拒掉片元（掩码全 0、composite 永远不走 unlit 分支）。
    let idx = INIT_NEW
        .find("let make_unlit_mask_pipeline")
        .expect("必须有掩码管线工厂");
    let body: String = INIT_NEW[idx..].chars().take(3000).collect();
    assert!(
        body.contains("depth_compare: Some(wgpu::CompareFunction::LessEqual)"),
        "掩码管线必须用 LessEqual（深度相等要能通过）"
    );
    assert!(
        body.contains("entry_point: Some(\"fs_unlit_mask\")"),
        "掩码管线片元入口必须是 fs_unlit_mask"
    );
    assert!(
        body.contains("TextureFormat::R8Unorm"),
        "掩码目标格式必须是 R8Unorm"
    );
}

#[test]
fn mask_pass_guarded_and_before_composite() {
    assert!(
        MESH_CACHE.contains("pub(crate) fn has_unlit_material(&self) -> bool"),
        "MeshCache 必须提供按资产材质查 unlit 的入口"
    );
    assert!(
        MESH_CACHE.contains(".any(|m| m.unlit)"),
        "判据必须读 MaterialData.unlit 本身"
    );
    let all = format!("{FRAME}\n{POST}");
    let pass_idx = all.find("r3e-unlit-mask-pass").expect("必须有掩码通道");
    let guard_idx = all[..pass_idx]
        .rfind("if self.mesh_cache.has_unlit_material()")
        .expect("掩码通道必须有门控（无 unlit 材质时整段跳过）");
    let postfx_idx = all
        .find("&postfx_settings);")
        .expect("找不到 postfx.render 调用");
    assert!(pass_idx < postfx_idx, "掩码通道必须在 composite 之前提交");
    assert!(guard_idx < pass_idx, "门控必须在掩码通道开始之前");
    assert!(
        all.contains(".bind_unlit_mask(&self.device"),
        "composite 必须绑定掩码视图（否则读不到本帧掩码）"
    );
}

#[test]
fn draw_unlit_mask_only_draws_unlit() {
    let idx = PASS
        .find("pub(crate) fn draw_unlit_mask(")
        .expect("必须有 draw_unlit_mask");
    let body: String = PASS[idx..].chars().take(2500).collect();
    assert!(
        body.contains("if !material.unlit {") && body.contains("continue;"),
        "非 unlit 材质分区必须跳过（一个 draw 都不发）"
    );
    assert!(
        body.contains("unlit_mask_any_pipeline") && body.contains("unlit_mask_pipeline"),
        "双面 / 单面材质必须切到对应掩码管线"
    );
}

#[test]
fn composite_reads_mask_and_skips_tonemap() {
    assert!(
        POSTFX_WGSL.contains("@group(1) @binding(5) var t_unlit_mask"),
        "postfx 必须声明 unlit 掩码纹理绑定（binding 5）"
    );
    let idx = POSTFX_WGSL
        .find("fn composite_color(")
        .expect("找不到 composite_color");
    let body: String = POSTFX_WGSL[idx..].chars().take(1400).collect();
    let mask_idx = body
        .find("t_unlit_mask")
        .expect("composite 必须读 unlit 掩码");
    let tonemap_idx = body
        .find("tonemap_color(c,")
        .expect("composite 必须调用 tonemap_color");
    assert!(mask_idx < tonemap_idx, "掩码分支必须在 tonemap 之前分流");
    // 命中掩码的早退路径里不能出现 exposure / bloom / ao 的乘加。
    let early = &body[..tonemap_idx];
    assert!(
        early.contains("return clamp(c,"),
        "unlit 命中必须直接返回（不做曝光/色调映射）"
    );
    assert!(
        !early.contains("params.exposure_scale"),
        "unlit 分支不能乘曝光"
    );
}

#[test]
fn source_layout_has_unlit_binding() {
    let idx = POSTFX
        .find("let source_layout = device.create_bind_group_layout(")
        .expect("找不到 source_layout");
    let body: String = POSTFX[idx..].chars().take(4200).collect();
    // binding 4 (AO) 与 binding 5 (unlit mask) 都要在 entries 里。
    assert!(body.contains("binding: 4,"), "AO binding 4 必须保留");
    assert!(
        body.contains("binding: 5,"),
        "unlit 掩码 binding 5 必须声明"
    );
    // make_source_bind_group 必须接受掩码视图参数并把它绑到 binding 5。
    let fn_idx = POSTFX
        .find("fn make_source_bind_group(")
        .expect("找不到 make_source_bind_group");
    let fn_body: String = POSTFX[fn_idx..].chars().take(2200).collect();
    assert!(
        fn_body.contains("binding: 5,") && fn_body.contains("TextureView(unlit_mask)"),
        "make_source_bind_group 必须把掩码视图绑到 binding 5"
    );
}
