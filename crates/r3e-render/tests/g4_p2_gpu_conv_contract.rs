//! G4-P2 GPU compute 卷积的静态契约：锁住与 CPU `prefilter_level` 的公式同源。
//! 不开 GPU；用 naga 校验 + 文本断言，防止单边改动让两种路径的反射不一致。

const CONV: &str = include_str!("../src/probe_conv.wgsl");
const CAPTURE: &str = include_str!("../src/renderer/probe_capture.rs");
const CORE: &str = include_str!("../../r3e-core/src/envmap.rs");
const PREFILTER: &str = include_str!("../../r3e-core/src/envmap_prefilter.rs");
const SHADER: &str = include_str!("../src/shader.wgsl");

#[test]
fn g4_p2_conv_shader_validates() {
    let module = naga::front::wgsl::parse_str(CONV)
        .unwrap_or_else(|e| panic!("probe_conv.wgsl 解析失败: {}", e.emit_to_string(CONV)));
    let mut v = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    v.validate(&module)
        .unwrap_or_else(|e| panic!("卷积 shader 验证失败: {e:?}"));

    let main = naga::front::wgsl::parse_str(SHADER)
        .unwrap_or_else(|e| panic!("主 shader 解析失败: {}", e.emit_to_string(SHADER)));
    v.validate(&main)
        .unwrap_or_else(|e| panic!("主 shader 验证失败: {e:?}"));
}

#[test]
fn g4_p2_conv_formula_matches_cpu() {
    // 采样数、Hammersley 序列、GGX NDF 重要性采样 + NdotL 加权必须与 CPU 逐字同源。
    assert!(CORE.contains("pub const PREFILTER_SAMPLES: usize = 32;"));
    assert!(CONV.contains("let u1 = f32(i) / f32(samples);"));
    assert!(CONV.contains("let u2 = f32(reverseBits(i)) * 2.3283064365386963e-10;"));
    assert!(CONV
        .contains("let cos_theta = sqrt(clamp((1.0 - u2) / (1.0 + (a2 - 1.0) * u2), 0.0, 1.0));"));
    assert!(CONV.contains("let l = normalize(2.0 * dot(n, h) * h - n);"));
    assert!(CONV.contains("weight += ndl;"));
    assert!(PREFILTER.contains("let u1 = i as f32 / PREFILTER_SAMPLES as f32;"));
    assert!(PREFILTER.contains("(i as u32).reverse_bits() as f32 * 2.328_306_4e-10"));
    assert!(PREFILTER.contains("weight += ndl;"));

    // alpha = roughness²; a2 = alpha²，在 Rust 侧 encode_conv 计算后通过 uniform 传给 shader，CPU/GPU 同式。
    assert!(CAPTURE.contains("let alpha = (roughness * roughness).max(1e-4);"));
    assert!(CAPTURE.contains("let a2 = alpha * alpha;"));
}

#[test]
fn g4_p2_conv_mip0_direct_copy() {
    // core::prefilter_specular 的 mip 0 是 base.clone()（不卷积），GPU 必须一致。
    assert!(CORE.contains("mips.push(base.clone());"));
    assert!(CONV.contains("if params.rough_size.x <= 0.0"));
    assert!(CONV.contains("return;"));
}

#[test]
fn g4_p2_conv_src_layer_wired() {
    // 回归锁：src_layer 必须来自 face_src.y（曾漏传导致永远采样 layer 0）。
    assert!(CONV.contains("let src_layer = u32(params.face_src.y);"));
    assert!(CONV.contains("textureSampleLevel(t_src, s_linear, uv, src_layer, 0.0)"));
    // 归一化空白后再比：rustfmt 会把数组字面量折行，断言不该绑在排版上。
    // 语义锁仍是「face 连传两次」——src_layer 来自 face_src.y，漏传就永远采样 layer 0。
    let compact: String = CAPTURE.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("faceasf32,faceasf32,0.0,0.0,"),
        "face 必须同时传 face_src.x 与 face_src.y"
    );
}

#[test]
fn g4_p2_no_cpu_readback() {
    // GPU 路径不得再读回：poll / map_async / f16 解码都已移除。
    assert!(!CAPTURE.contains("map_async"));
    assert!(!CAPTURE.contains("wait_indefinitely"));
    assert!(!CAPTURE.contains("f16_to_f32"));
    assert!(
        CAPTURE.contains("texture_storage_2d<rgba16float, write>")
            || CONV.contains("texture_storage_2d<rgba16float, write>")
    );
    // 源必须是 D2Array（compute 按 face 索引采样），不是 6 张独立纹理。
    assert!(CONV.contains("texture_2d_array<f32>"));
    assert!(CAPTURE.contains("D2Array"));
}

#[test]
fn g4_p2_storage_view_single_mip() {
    // wgpu-core 要求 storage view 恰好一个 mip level。
    assert!(CAPTURE.contains("base_mip_level: mip"));
    assert!(CAPTURE.contains("mip_level_count: Some(1)"));
    assert!(CAPTURE
        .contains("base_array_layer: target_layer * envprobe::CUBE_FACES as u32 + face as u32"));
}

/// G4-P2 多探针轮转：每个 capture 探针独立计帧 + 游标轮转，避免第二个永不刷新。
#[test]
fn g4_p2_multi_probe_rotation() {
    let capture = include_str!("../src/renderer/probe_capture.rs");
    let state = include_str!("../src/renderer/state.rs");

    // 每个探针独立计数，而不是全局 probe_captures == 0（曾导致第二个探针永不刷新）。
    assert!(state.contains("probe_capture_ticks: Vec<u64>"));
    assert!(capture.contains("for (i, d) in self.probe_data.iter().enumerate()"));
    assert!(capture.contains("*tick = tick.wrapping_add(1);"));
    assert!(
        !capture.contains("self.probe_captures == 0 && self.probe_envs.get(i + 1).is_some()"),
        "不得再用全局计数判断 refresh=0"
    );

    // 轮转游标：从游标之后扫描一圈，选中后推进游标。
    assert!(state.contains("probe_capture_cursor: usize"));
    assert!(capture.contains("let start = self.probe_capture_cursor % n;"));
    assert!(capture.contains("for step in 0..n {"));
    assert!(capture.contains("let i = (start + step) % n;"));
    assert!(capture.contains("self.probe_capture_cursor = (slot + 1) % n;"));

    // refresh=0 的语义：每个探针只在自己的 tick==1 时捕获一次。
    assert!(capture.contains("tick == 1 // 仅首帧"));
    assert!(capture.contains("(tick + phase) % refresh == 0"));
}
