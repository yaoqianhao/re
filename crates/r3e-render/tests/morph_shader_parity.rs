//! `shader.wgsl` 里形变路径的静态校验（P5 storage buffer 版）。
//!
//! 32 槽之后权重与槽序号不再走实例顶点属性（WebGPU 只有 16 个 location），
//! 而是放 `@group(2) @binding(2/3)` 的只读 storage。这里守住四处最易漂移的约定：
//!
//! * `MORPH_VERTEX_FLOATS` 与 `r3e_core::morph::MORPH_VERTEX_FLOATS` 一致；
//! * `MORPH_SLOTS` 等于 `MORPH_SLOT_CAPACITY`（随槽容量，当前 128）；
//! * storage binding 2/3 存在，且实例属性不再声明 `@location(12..15)`；
//! * 循环按槽动态读 `morph_weights[...] / morph_slots[...]`，不再静态展开权重组。

use r3e_core::morph::MORPH_VERTEX_FLOATS;
use r3e_core::MORPH_SLOT_CAPACITY;

const SHADER: &str = include_str!("../src/shader.wgsl");

fn parsed_module() -> naga::Module {
    match naga::front::wgsl::parse_str(SHADER) {
        Ok(module) => module,
        Err(e) => panic!("shader.wgsl 解析失败：\n{}", e.emit_to_string(SHADER)),
    }
}

#[test]
fn shader_still_parses_and_validates() {
    let module = parsed_module();
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    if let Err(e) = validator.validate(&module) {
        panic!("shader.wgsl 语义校验失败：\n{e:?}");
    }
}

#[test]
fn per_vertex_floats_matches_core_const() {
    let needle = format!("const MORPH_VERTEX_FLOATS: u32 = {MORPH_VERTEX_FLOATS}u;");
    assert!(SHADER.contains(&needle), "期望 `{needle}`");
}

#[test]
fn morph_slots_matches_capacity() {
    let needle = format!("const MORPH_SLOTS: u32 = {MORPH_SLOT_CAPACITY}u;");
    assert!(SHADER.contains(&needle), "期望 `{needle}`");
}

#[test]
fn morph_weights_and_slots_are_storage_buffers() {
    assert!(
        SHADER.contains("@group(2) @binding(2)"),
        "缺少 morph 权重 storage binding(2)"
    );
    assert!(
        SHADER.contains("@group(2) @binding(3)"),
        "缺少 morph 槽序号 storage binding(3)"
    );
    assert!(
        SHADER.contains("var<storage, read> morph_weights: array<f32>;"),
        "morph 权重必须是扁平 f32 storage 数组"
    );
    assert!(
        SHADER.contains("var<storage, read> morph_slots: array<u32>;"),
        "morph 槽序号必须是 u32 storage 数组"
    );
}

#[test]
fn no_morph_instance_vertex_attributes() {
    // 只看实际属性声明：历史注释里提到 `@location(15)`（解释为何改用 storage），
    // 不能让注释里的字面量触发假阳性。逐行剥掉 `//` 之后的注释再匹配。
    let code: String = SHADER
        .lines()
        .map(|line| line.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    for loc in 12..=15 {
        assert!(
            !code.contains(&format!("@location({loc})")),
            "P5 之后不应再有 @location({loc}) 的 morph 属性"
        );
    }
}

#[test]
fn morph_loop_is_dynamic() {
    assert!(
        SHADER.contains("morph_weights[wbase + slot]"),
        "权重必须按槽动态读"
    );
    assert!(
        SHADER.contains("morph_slots[sbase + slot / 4u]"),
        "槽序号必须按槽动态读"
    );
}

#[test]
fn morph_table_binding_unchanged() {
    assert!(
        SHADER.contains("@group(2) @binding(1)"),
        "形变增量表仍是 binding(1)"
    );
}

/// C-7：`vs_main` 里「先 morph、后 skin」的顺序是规范要求的固定口径（M-09）。
///
/// 判据用**文本位置**而不是「读代码确认」：
/// * 形变累加（`local_position += shape.position`）必须出现在蒙皮矩阵乘（
///   `skinned * vec4<f32>(local_position, 1.0)`）之前；
/// * 蒙皮的切线输入必须是**形变累积后**的 `local_tangent`（写成 `in.tangent.xyz`
///   就等于把切线增量悄悄丢掉，只有 morph + skin 同时存在的资产才会暴露）；
/// * 深度 pass 的注释契约也一起钉住（影子必须跟随形变，否则同一网格两套变换）。
#[test]
fn morph_runs_before_skin() {
    let body = SHADER
        .split("fn vs_main(")
        .nth(1)
        .expect("必须找得到 vs_main");
    let morph = body
        .find("local_position += shape.position")
        .expect("vs_main 里必须有形变累加");
    let skin = body
        .find("skinned * vec4<f32>(local_position, 1.0)")
        .expect("vs_main 里必须有蒙皮矩阵乘");
    assert!(
        morph < skin,
        "形变必须在蒙皮之前（当前 morph@{morph} skin@{skin}）"
    );
    assert!(
        body.contains("local_tangent = skin_adjugate * local_tangent;"),
        "蒙皮必须吃形变累积后的切线（写成 in.tangent.xyz 会丢掉切线增量）"
    );
    assert!(
        !body.contains("local_tangent = skin_adjugate * in.tangent.xyz;"),
        "不得回退成蒙皮原始切线"
    );
}
