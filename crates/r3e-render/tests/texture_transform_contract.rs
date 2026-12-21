//! `KHR_texture_transform` → 逐槽位 UV 变换的契约。
//!
//! 锁三件事：
//! 1. `MaterialUniform` 里 `tex_uv` 的字节布局（必须留在末尾，热写偏移不能动）；
//! 2. 恒等槽位写成挂载标志 0（着色器直通 = 零迁移的锚点）；
//! 3. WGSL 与 CPU 用**同一个**仿射公式（绕 UV 原点，不是绕 0.5 中心）。

use r3e_core::{UvTransform, UV_SLOT_BASE_COLOR, UV_SLOT_COUNT, UV_SLOT_NORMAL};
use r3e_render::MaterialUniform;

const SHADER: &str = include_str!("../src/shader.wgsl");

#[test]
fn uniform_layout_keeps_hot_write_offsets() {
    // B4（散射）加了两个 UV 槽（20/21）→ 1200 + 32 + 64 = 1296；
    // 2026-12-13 的 `surface_scale` 再加一个 vec4 → 1328。
    assert_eq!(std::mem::size_of::<MaterialUniform>(), 1328);
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, channels),
        112,
        "channels 按 offset 112 热写（material.rs::ensure）"
    );
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, triggers),
        304,
        "triggers 按 offset 304 热写"
    );
    // uv 旋转动画写的是 uv_transform.z，即 352 + 8 = 360。
    assert_eq!(std::mem::offset_of!(MaterialUniform, uv_transform), 352);
    // B4（散射）在 flags4 之后插了 `scatter_color` 与 `ext_map_flags5` 两个 vec4，
    // tex_uv 顺延到 592；2026-12-13 的 `surface_scale` 再把它推到 624。
    // 上面三处热写的偏移一个都没动 —— 这正是「必须留在末尾」的意义：
    // 新字段只许插在 flags5 之后，不许插进 channels / triggers / uv_transform 之前。
    assert_eq!(
        std::mem::offset_of!(MaterialUniform, tex_uv),
        624,
        "tex_uv 必须留在末尾，往中间插字段会让上面三处热写错位"
    );
}

#[test]
fn identity_slots_are_not_flagged() {
    let uniform = MaterialUniform::build([1.0; 4], 0.0, 0.5, [0.0; 3], false)
        .with_slot_uv(&[UvTransform::IDENTITY; UV_SLOT_COUNT]);
    for slot in 0..UV_SLOT_COUNT {
        // w = 挂载标志 → 0 表示该槽位没有变换，着色器直通返回原 uv。
        assert_eq!(uniform.tex_uv[2 * slot][3], 0.0, "槽位 {slot} 标志应为 0");
        // scale 保留真实值 1，便于读 uniform 时自解释。
        assert_eq!(uniform.tex_uv[2 * slot + 1][0], 1.0);
        assert_eq!(uniform.tex_uv[2 * slot + 1][1], 1.0);
    }
}

#[test]
fn transform_is_packed_per_slot() {
    let mut slots = [UvTransform::IDENTITY; UV_SLOT_COUNT];
    slots[UV_SLOT_BASE_COLOR] = UvTransform {
        offset: [0.5, 0.0],
        scale: [1.0, 1.0],
        rotation: 0.0,
    };
    slots[UV_SLOT_NORMAL] = UvTransform {
        offset: [-0.2, -0.1],
        scale: [1.5, 1.5],
        rotation: 0.3,
    };
    let uniform = MaterialUniform::build([1.0; 4], 0.0, 0.5, [0.0; 3], false).with_slot_uv(&slots);

    let head = uniform.tex_uv[2 * UV_SLOT_BASE_COLOR];
    assert_eq!(head, [0.5, 0.0, 0.0, 1.0]);
    let scl = uniform.tex_uv[2 * UV_SLOT_BASE_COLOR + 1];
    assert_eq!([scl[0], scl[1]], [1.0, 1.0]);

    let head = uniform.tex_uv[2 * UV_SLOT_NORMAL];
    assert!((head[0] + 0.2).abs() < 1e-6 && (head[1] + 0.1).abs() < 1e-6);
    assert!((head[2] - 0.3).abs() < 1e-6 && head[3] == 1.0);
    let scl = uniform.tex_uv[2 * UV_SLOT_NORMAL + 1];
    assert_eq!([scl[0], scl[1]], [1.5, 1.5]);

    // 未设置的槽位仍必须是直通，否则会给不相干的贴图带来偏移。
    let untouched = uniform.tex_uv[2 * (UV_SLOT_COUNT - 1)];
    assert_eq!(untouched[3], 0.0);
}

#[test]
fn shader_and_cpu_share_the_affine_formula() {
    // 槽位常量两边必须一一对应（core 有单元测试锁序号，这里锁 shader 侧）。
    for (name, value) in [
        ("UV_SLOT_BASE_COLOR", 0),
        ("UV_SLOT_NORMAL", 1),
        ("UV_SLOT_METALLIC_ROUGHNESS", 2),
        ("UV_SLOT_OCCLUSION", 3),
        ("UV_SLOT_EMISSIVE", 4),
        ("UV_SLOT_TRANSMISSION", 5),
        ("UV_SLOT_THICKNESS", 6),
        ("UV_SLOT_CLEARCOAT", 7),
        ("UV_SLOT_SPECULAR", 8),
        ("UV_SLOT_SPECULAR_COLOR", 9),
        ("UV_SLOT_SHEEN_COLOR", 10),
        ("UV_SLOT_SHEEN_ROUGHNESS", 11),
        ("UV_SLOT_IRIDESCENCE", 12),
        ("UV_SLOT_IRIDESCENCE_THICKNESS", 13),
        ("UV_SLOT_ANISOTROPY", 14),
        ("UV_SLOT_CLEARCOAT_ROUGHNESS", 15),
        ("UV_SLOT_CLEARCOAT_NORMAL", 16),
    ] {
        assert!(
            SHADER.contains(&format!("const {name}: u32 = {value}u;")),
            "shader.wgsl 缺少 `{name} = {value}`"
        );
    }
    // 结构体字段存在且长度与 UV_SLOT_COUNT 对齐（2 个 vec4 / 槽位）。
    // 从常量推出期望值，扩槽位时不用再手改这里（改漏就会两边错位）。
    let expected = format!("tex_uv: array<vec4<f32>, {}>", 2 * UV_SLOT_COUNT);
    assert!(
        SHADER.contains(&expected),
        "shader.wgsl 的 tex_uv 长度应与 2 * UV_SLOT_COUNT 一致：{expected}"
    );

    // 仿射公式：绕原点旋转 + 缩放 + 平移，与 UvTransform::apply 逐项同形。
    // 旋转符号必须是 `R(-rotation)`（见 `uv_transform.rs` 模块注释）：
    // UV 的 v 轴朝下，规范那张行向量矩阵落到列向量就是这个负号，官方
    // glTF-Sample-Viewer 同口径。写反会让 transform 后的图案上下镜像。
    let body = SHADER
        .split("fn slot_uv(")
        .nth(1)
        .expect("找不到 slot_uv 函数");
    let body = &body[..body.find("\n}").expect("slot_uv 没有闭合")];
    assert!(body.contains("if head.w < 0.5 {"), "恒等必须直通");
    assert!(body.contains("return uv;"), "直通分支必须原样返回");
    assert!(
        body.contains("let scaled = uv * u_material.tex_uv[slot * 2u + 1u].xy;"),
        "缩放必须先于旋转"
    );
    assert!(
        body.contains("scaled.x * c + scaled.y * s")
            && body.contains("-scaled.x * s + scaled.y * c"),
        "旋转矩阵必须是 [c, s] / [-s, c] 那一组（绕原点，逆时针在图像空间）"
    );
    assert!(body.contains("+ head.xy"), "平移取自 [2s].xy");
}

#[test]
fn sampling_sites_use_slot_uv() {
    // 每个采样点必须取自己槽位的 uv；漏一处就会让那张贴图不跟随变换。
    for pattern in [
        "textureSample(t_base_color, s_uv, uv_bc)",
        "textureSample(t_normal_map, s_uv, uv_nm)",
        "textureSample(t_roughness_map, s_uv, uv_mr)",
        "textureSample(t_occlusion_map, s_uv, uv_ao)",
        "textureSample(t_emissive_map, s_uv, uv_em)",
        "ext_tex_factor(u_material.ext_map_flags.x, t_ext_transmission, uv_trans)",
    ] {
        assert!(SHADER.contains(pattern), "采样点未使用槽位 UV：{pattern}");
    }
    // 五个槽位 uv 必须在视差块之后统一求出，否则某张图会漏掉视差偏移。
    let parallax = SHADER
        .find("var uv_parallax = uv_tiled;")
        .expect("找不到视差块");
    let first_slot = SHADER.find("let uv_bc = slot_uv(").expect("找不到 uv_bc");
    assert!(first_slot > parallax, "槽位 UV 必须由 uv_parallax 派生");
}
