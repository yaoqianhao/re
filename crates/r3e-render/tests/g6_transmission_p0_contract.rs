//! 完全版透射 P0：group 3 binding 8/9/10 绑定骨架契约。

const SHADER: &str = include_str!("../src/shader.wgsl");
// Renderer::new 已拆到 init_new.rs；INIT 覆盖两处，保持原契约断言不变。
const INIT: &str = concat!(
    include_str!("../src/renderer/init.rs"),
    include_str!("../src/renderer/init_new.rs"),
    include_str!("../src/renderer/init_resources.rs")
);
const BUFFERS: &str = include_str!("../src/renderer/buffers.rs");

#[test]
fn g6_p0_shader_validates() {
    let m = naga::front::wgsl::parse_str(SHADER)
        .unwrap_or_else(|e| panic!("shader 解析失败: {}", e.emit_to_string(SHADER)));
    let mut v = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    v.validate(&m)
        .unwrap_or_else(|e| panic!("shader 验证失败: {e:?}"));
}

#[test]
fn g6_p0_bindings_declared() {
    // shader 侧：group 3 的 8/9/10 三个新绑定。
    assert!(SHADER.contains("@group(3) @binding(8)"));
    assert!(SHADER.contains("var scene_color_tex: texture_2d<f32>;"));
    // binding 9 (scene_depth_tex) 从未采样，限制3实施时删除以腾出 sampled texture 槽位。
    assert!(!SHADER.contains("var scene_depth_tex: texture_depth_2d;"));
    assert!(SHADER.contains("@group(3) @binding(10)"));
    assert!(SHADER.contains("var s_transmission: sampler;"));
    // P0 阶段只声明不使用 → 零迁移。
    assert!(SHADER.contains("Declared but unused in P0: pixel-identical"));
}

#[test]
fn g6_p0_layout_and_resources() {
    // CPU layout 条目（shadow_layout 定义已拆到 init_resources.rs，INIT 拼接覆盖）。
    for b in ["binding: 8", "binding: 10"] {
        assert!(INIT.contains(b), "layout 缺少 {b}");
    }
    assert!(!INIT.contains("binding: 9"), "scene_depth 死绑定已移除");
    assert!(INIT.contains("TextureSampleType::Float { filterable: true }"));
    assert!(INIT.contains("SamplerBindingType::Filtering"));
    // placeholder 资源与 bind group 条目。
    assert!(INIT.contains("create_depth_placeholder"));
    assert!(INIT.contains("create_white_texture(&device, &queue)"));
    let bg = &BUFFERS[BUFFERS.find("fn create_shadow_bind_group").unwrap()
        ..BUFFERS
            .find("pub(crate) fn create_depth_placeholder")
            .unwrap()];
    for b in ["binding: 8", "binding: 10"] {
        assert!(bg.contains(b), "bind group 缺少 {b}");
    }
    assert!(!bg.contains("binding: 9"), "scene_depth 死绑定已移除");
    assert!(BUFFERS.contains("pub(crate) fn create_depth_placeholder"));
    assert!(BUFFERS.contains("Depth32Float"));
}

#[test]
fn g6_p0_no_group4() {
    // 硬约束：仍然只能 4 个 group，新绑定塞在 group 3。
    let layout =
        &INIT[INIT.find("let pipeline_layout").unwrap()..INIT.find("immediate_size: 0,").unwrap()];
    assert_eq!(
        layout.matches("Some(&").count(),
        4,
        "pipeline 必须仍是 4 个 group"
    );
    assert!(!SHADER.contains("@group(4)"));
}

#[test]
fn g6_p0_transmission_factor_without_texture_is_unit() {
    // 回归锚点（#208）：没挂 transmissionTexture 的材质 `ext_map_flags.x = 0`，
    // `ext_tex_factor` 必须按 flag 短路返回 1.0，否则会去采样占位图，
    // 把 transmissionFactor 乘成 0，整条透射分支失效（玻璃变成不透明灰）。
    assert!(
        SHADER.contains(
            "fn ext_tex_factor(flag: f32, tex: texture_2d<f32>, uv: vec2<f32>) -> f32 {\n    \
             if flag < 0.5 {\n        return 1.0;\n    }"
        ),
        "ext_tex_factor 必须先判 flag 再采样"
    );
    // 占位白图必须真的写入白色像素（wgpu 纹理零初始化 = 黑）。
    let white_fn = &BUFFERS[BUFFERS.find("fn create_white_texture").unwrap()..];
    let body = &white_fn[..white_fn.find("\n}\n").unwrap()];
    assert!(
        body.contains("queue.write_texture") && body.contains("255u8, 255, 255, 255"),
        "create_white_texture 必须写入 1×1 纯白像素"
    );
}
