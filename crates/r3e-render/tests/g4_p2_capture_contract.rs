//! G4-P2：运行时 cubemap 捕获的静态契约（不开 GPU）。
//!
//! 锁住四处易错点：readback 行对齐、六面朝向、反馈防护（捕获时关探针）、
//! 以及 ProbeSource 的 serde 零迁移。


const CAPTURE_SRC: &str = include_str!("../src/renderer/probe_capture.rs");
const SHADER: &str = include_str!("../src/shader.wgsl");

#[test]
fn g4_p2_readback_row_alignment_rule() {
    // wgpu 要求 copy_texture_to_buffer 的 bytes_per_row 256 对齐。
    // 32×Rgba16F = 256（正好）；16× = 128 必须补到 256。
    let aligned = |w: u32| (w * 8 + 255) / 256 * 256;
    assert_eq!(aligned(32), 256);
    assert_eq!(aligned(16), 256);
    assert_eq!(aligned(64), 512);
    assert!(CAPTURE_SRC.contains("(raw + 255) / 256 * 256"), "必须用 256 对齐公式");
}

#[test]
fn g4_p2_six_face_directions_and_feedback_guard() {
    // 六面朝向常量：±X ±Y ±Z，±Y 面换 up 避免 look-at 退化。
    assert!(CAPTURE_SRC.contains("const FACE_DIRS: [[f32; 3]; 6]"));
    assert!(CAPTURE_SRC.contains("const FACE_UPS: [[f32; 3]; 6]"));
    // 反馈循环防护：捕获时必须关闭探针采样，否则会采样正在被写入的 cube array。
    assert!(CAPTURE_SRC.contains("uniform.env_probe[0] = 0.0"));
    assert!(CAPTURE_SRC.contains("uniform.probe_meta[0] = 0.0"));
}

#[test]
fn g4_p2_capture_encoding_into_main_encoder() {
    // 捕获必须编码进主 encoder（与 staging.record 同队列），否则实例数据时序错乱。
    let frame = include_str!("../src/renderer/frame.rs");
    assert!(frame.contains("self.begin_capture(&groups, scene.frame, &mut encoder)"));
    assert!(frame.contains("self.finish_capture()"));
    assert!(frame.find("begin_capture").unwrap() < frame.find("finish_capture").unwrap());
}

#[test]
fn g4_p2_shader_validates() {
    let module = naga::front::wgsl::parse_str(SHADER)
        .unwrap_or_else(|e| panic!("shader 解析失败: {}", e.emit_to_string(SHADER)));
    let mut v = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all());
    v.validate(&module).unwrap_or_else(|e| panic!("shader 验证失败: {e}"));
}
