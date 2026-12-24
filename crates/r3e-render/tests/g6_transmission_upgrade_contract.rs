//! 完全版透射升级：snapshot mip 链 + backface 厚度 pass 契约。

const SHADER: &str = include_str!("../src/shader.wgsl");
const FRAME: &str = include_str!("../src/renderer/frame.rs");
// Renderer::new 已拆到 init_new.rs；INIT 覆盖两处，保持原契约断言不变。
const INIT: &str = concat!(
    include_str!("../src/renderer/init.rs"),
    include_str!("../src/renderer/init_new.rs")
);
const STATE: &str = include_str!("../src/renderer/state.rs");
const PASS: &str = include_str!("../src/renderer/transmission_pass.rs");
const BUFFERS: &str = include_str!("../src/renderer/buffers.rs");
const MIP_WGSL: &str = include_str!("../src/snapshot_mip.wgsl");

#[test]
fn g6_upgrade_shader_validates() {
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
fn g6_upgrade_snapshot_mip_chain() {
    assert!(MIP_WGSL.contains("@compute @workgroup_size(8, 8)"));
    assert!(MIP_WGSL.contains("textureSampleLevel(t_src, s_linear, uv, 0.0)"));
    assert!(MIP_WGSL.contains("textureStore(dst"));
    // mip 层数按渲染尺寸自适应（2026-12-24）：层数由「模糊上限」反解，
    // 保证 shader 需要的最深 lod 在链上真实存在。
    assert!(PASS.contains("fn snapshot_mip_levels"));
    assert!(PASS.contains(".clamp(4, 12)"));
    assert!(PASS.contains("StorageTextureAccess::WriteOnly"));
    assert!(PASS.contains("dispatch_workgroups"));
    assert!(INIT.contains("create_scene_snapshot"));
    assert!(PASS.contains("STORAGE_BINDING"));
    assert!(STATE.contains("snapshot_mip_pass"));
    let frame_compact: String = FRAME.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(frame_compact.contains("snapshot_mip_pass.encode"));
    // roughness 项乘**固定参考宽 1024**（乘快照宽会让模糊随分辨率变化）；
    // 上限按固定 UV 模糊尺度封顶，层数只保证该 lod 存在。
    assert!(SHADER.contains("log2(1024.0) * roughness * clamp(ior * 2.0 - 2.0, 0.0, 1.0)"));
    assert!(SHADER.contains("f32(textureNumLevels(scene_color_tex)) - 1.0"));
    assert!(SHADER.contains("let trans_lod_cap = log2(TRANS_MAX_BLUR_UV) + fb_lod_max;"));
}

/// 从源码里取一个 f32 字面量常量（避免测试自带一份会漂移的拷贝）。
fn const_f32(src: &str, needle: &str) -> f32 {
    let at = src
        .find(needle)
        .unwrap_or_else(|| panic!("缺少常量 `{needle}`"));
    let rest = &src[at + needle.len()..];
    let end = rest.find(';').expect("常量缺少分号");
    rest[..end].trim().parse().expect("常量不是 f32 字面量")
}

/// shader 与 Rust 两侧的模糊上限必须同值：不同值会让 shader 封顶与层数错配，
/// 表现为「粗玻璃在某些分辨率下被浅层截断」。
#[test]
fn g6_upgrade_max_blur_uv_in_sync() {
    let shader_cap = const_f32(SHADER, "const TRANS_MAX_BLUR_UV: f32 = ");
    let rust_cap = const_f32(PASS, "const TRANS_MAX_BLUR_UV: f32 = ");
    assert_eq!(shader_cap, rust_cap, "shader 与 Rust 的上限必须同值");
}

/// 分辨率不变性：同一 roughness 在任意渲染宽度下 `2^lod / 宽` 必须恒定。
///
/// 旧公式 `(r+1)·log2(W) − 10` 在 640→8K 上让 blur_uv 从 0.0046 漂到 0.0083
/// （+81%），这正是「切分辨率会改变实际效果」的主因。
#[test]
fn g6_upgrade_transmission_lod_resolution_invariant() {
    let cap = const_f32(SHADER, "const TRANS_MAX_BLUR_UV: f32 = ");
    // 与 shader 同式的 Rust 复算（宽度走 textureDimensions 的口径）。
    let blur_uv = |w: f32, roughness: f32| -> f32 {
        let l = w.max(2.0).log2();
        let offset = 1024f32.log2() - l;
        let base = 1024f32.log2() * roughness - offset;
        let lod = base.clamp(0.0, (cap.log2() + l).max(0.0));
        2f32.powf(lod) / w
    };
    let widths = [640.0f32, 1280.0, 1920.0, 2560.0, 3840.0, 7680.0];
    // 光滑玻璃：恒定 2^(10·r)/1024。
    let want_smooth = 2f32.powf(10.0 * 0.24) / 1024.0;
    for w in widths {
        let got = blur_uv(w, 0.24);
        assert!(
            (got - want_smooth).abs() < 1e-5,
            "宽度 {w}: blur_uv={got:.6} 应为 {want_smooth:.6}（与分辨率无关）"
        );
    }
    // 粗玻璃：全部贴在上限，同样与分辨率无关。
    for w in widths {
        let got = blur_uv(w, 0.76);
        assert!(
            (got - cap).abs() < 1e-5,
            "宽度 {w}: blur_uv={got:.6} 应被固定在 {cap}"
        );
    }
}

#[test]
fn g6_upgrade_backface_pass() {
    assert!(SHADER.contains("fn fs_backface_depth"));
    assert!(INIT.contains("cull_mode: Some(wgpu::Face::Front)"));
    assert!(INIT.contains("r3e-backface-depth-pipeline"));
    assert!(INIT.contains("TextureFormat::Rg16Float"));
    assert!(STATE.contains("backface_depth_texture"));
    assert!(STATE.contains("backface_shadow_bind_group"));
    assert!(FRAME.contains("r3e-backface-depth-pass"));
    assert!(FRAME.contains("self.backface_shadow_bind_group"));
    // binding 11 声明仍在（pass 保留，供其它诊断通道复用），但主着色器不再读它：
    // 厚度口径已对齐参考 `getVolumeTransmissionRay`（只用 thicknessFactor）。
    assert!(SHADER.contains("@group(3) @binding(11)"));
    assert!(SHADER.contains("var backface_depth_tex: texture_2d<f32>;"));
    assert!(!SHADER.contains("textureLoad(backface_depth_tex"));
    assert!(BUFFERS.contains("binding: 11"));
    assert!(BUFFERS.contains("pub(crate) backface_depth:"));
}

#[test]
fn g6_upgrade_zero_migration() {
    // backface pass 只在有透射材质且透射段非空时编码（三段化后从 transparent_start 起）。
    assert!(FRAME.contains("if has_transmission && transparent_start < groups.len()"));
    // 参考口径：只用厚度因子，不再用 backface 实测值覆盖（见 getVolumeTransmissionRay）。
    assert!(SHADER.contains("let refr_thickness = material_thickness;"));
    assert!(!SHADER.contains("material_thickness <= 0.0"));
    // backface pass 用 placeholder bind group（避免写读冲突）。
    assert!(INIT.contains("backface_placeholder_view"));
}
