//! P0 能力契约：`alphaMode = BLEND` 进半透明段、`KHR_materials_unlit` 跳过光照。
//!
//! 三条都是「解析对了但没接线就白做」的类型，所以在源码级锁住接线点：
//!
//! 1. `MeshCache` 必须能按网格查 `alpha_blend`，判据读 `MaterialData.alpha_blend`；
//! 2. 透明段判定必须同时包含 transmission 与 BLEND 两条来源，且结果并进 `transparent`；
//! 3. 着色器必须在光照之前按 `pbr_extras6.w` 提前返回 albedo。
//!
//! 为什么不用像素级断言：BLEND 的可见效果依赖背后有东西可透，unlit 的差异取决于
//! 光照强度，两者都容易受场景布光影响。源码级契约 + 导入单测（`gltf_alpha_test`）
//! 覆盖「有没有接上」，像素级的「接上后对不对」由 R1 截图验收。

const MESH_CACHE: &str = include_str!("../src/renderer/mesh_cache.rs");
const INSTANCING: &str = include_str!("../src/renderer/instancing.rs");
const MATERIAL: &str = include_str!("../src/renderer/material.rs");
const SHADER: &str = include_str!("../src/shader.wgsl");

#[test]
fn mesh_cache_can_query_alpha_blend() {
    assert!(
        MESH_CACHE.contains("pub(crate) fn mesh_declares_blend("),
        "MeshCache 必须提供按网格查 BLEND 的入口"
    );
    assert!(
        MESH_CACHE.contains(".any(|m| m.alpha_blend)"),
        "判据必须读 MaterialData.alpha_blend 本身，而不是 base_color.a 之类近似"
    );
}

#[test]
fn transparent_segment_covers_blend_and_transmission() {
    assert!(
        MESH_CACHE.contains("pub(crate) fn mesh_is_transmissive("),
        "透射归属必须有独立入口"
    );
    assert!(
        MESH_CACHE.contains("pub(crate) fn mesh_declares_blend("),
        "BLEND 归属必须有独立入口"
    );
    // 三段化后 instancing 不再合并成单一「透明」段：BLEND（含节点 / 材质因子透明）
    // 归 Segment::Blend，透射归 Segment::Transmission。两条来源都必须各自有落点。
    let start = INSTANCING
        .find("let is_blend =")
        .expect("找不到 BLEND 判定");
    // 按字符取窗口，避免切断中文多字节边界。
    let seg: String = INSTANCING[start..].chars().take(500).collect();
    assert!(
        seg.contains("material_transmission"),
        "透射判定必须参与分段，否则 BLEND 与透射会混段"
    );
    assert!(
        seg.contains("declares_blend"),
        "BLEND 材质必须真的进 BLEND 段"
    );
    assert!(
        INSTANCING.contains("Segment::Blend") && INSTANCING.contains("Segment::Transmission"),
        "三段化后 BLEND 与透射是两个独立桶段"
    );
}

#[test]
fn unlit_flag_reaches_uniform() {
    assert!(
        MATERIAL.contains("uniform.pbr_extras6[3] = if data.unlit"),
        "unlit 标志必须打包进 uniform（pbr_extras6.w 是原来的保留位）"
    );
}

#[test]
fn shader_short_circuits_before_lighting() {
    let idx = SHADER
        .find("if u_material.pbr_extras6.w > 0.5")
        .expect("着色器必须有 unlit 分支");
    // 提前返回必须发生在法线贴图与光照之前：否则「跳过光照」只是少加了环境光。
    let normal_idx = SHADER
        .find("if u_material.params2.x > 0.5")
        .expect("找不到法线贴图分支");
    assert!(
        idx < normal_idx,
        "unlit 的提前返回必须排在法线贴图/光照之前（{idx} < {normal_idx}）"
    );
    // 按字符取窗口，避免切在中文多字节边界上。
    let tail: String = SHADER[idx..].chars().take(200).collect();
    assert!(
        tail.contains("albedo"),
        "unlit 输出的应当是 albedo（base color），不是别的组合"
    );
}
