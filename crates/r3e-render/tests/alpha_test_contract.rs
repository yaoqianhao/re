//! alphaTest（glTF alphaMode=MASK）的 CPU-GPU 契约。
//!
//! 载体是新增的第六个 vec4 `MaterialUniform::alpha.x`（uniform 前段，不占 bind group 槽），
//! 因此：
//! * 缺省 0 必须走旧路径（贴图 A 不参与、输出 alpha 不变）→ 零像素回归；
//! * 开启时 shader 必须真的按 baseColor 贴图 A 做 discard，不能只改 CPU 侧值；
//! * 阈值必须进 `SceneMaterialKey`，否则不同裁剪阈值的材质会错共 bind group。

use r3e_core::mesh::MaterialData;
use r3e_core::scene_material::SceneMaterialDecl;
use r3e_render::pbr::{MaterialUniform, SceneMaterialKey};

const SHADER: &str = include_str!("../src/shader.wgsl");

fn parsed() -> naga::Module {
    match naga::front::wgsl::parse_str(SHADER) {
        Ok(module) => module,
        Err(e) => panic!("shader.wgsl 解析失败：\n{}", e.emit_to_string(SHADER)),
    }
}

/// 缺省阈值恒为 0；挂了底色贴图也不自动开启裁剪。
#[test]
fn default_alpha_cutoff_is_zero() {
    let uniform = MaterialUniform::default();
    assert_eq!(uniform.alpha[0], 0.0, "缺省 alphaCutoff 必须为 0");
    assert_eq!(uniform.alpha, [0.0; 4], "alpha 保留位必须全 0");

    let mapped = MaterialUniform::build(
        [1.0; 4], 0.0, 0.6, [0.0; 3], true, // 有底色贴图
    );
    assert_eq!(mapped.alpha[0], 0.0, "贴图挂载不等于裁剪开启");
}

/// 阈值写进 alpha.x（offset 80），保留位仍为 0；不占 bind group 槽。
#[test]
fn cutoff_written_to_alpha_x_at_offset_80() {
    let uniform = MaterialUniform::build_full(
        [1.0; 4],
        0.0,
        0.9,
        [0.0; 3],
        true,
        Default::default(),
        [1.0, 1.0],
        0.0,
        0.5,
        0.0,
        3.0,
        0,
        0.0,
        0.05,
        0.0,
        [[0.0; 4]; 12],
        [f32::MIN; 12],
        [0.0, 0.0],
        0.0,
    );
    let base = &uniform as *const MaterialUniform as usize;
    let alpha = &uniform.alpha as *const [f32; 4] as usize;
    assert_eq!(alpha - base, 80, "alpha 必须落在 offset 80");
    assert_eq!(uniform.alpha[0], 0.5, "阈值必须写进 alpha.x");
    assert_eq!(&uniform.alpha[1..], &[0.0, 0.0, 0.0], "y/z/w 保留位不变");
    // B4：散射加了两个 vec4 与两个 UV 槽 → 1200 + 32 + 64 = 1296。
    // 2026-12-13：再加 `surface_scale` 一个 vec4 → 1328。
    assert_eq!(std::mem::size_of::<MaterialUniform>(), 1328);
}

/// 第二道收敛：负值 / NaN / 无穷 → 0，超 1 夹到 1。
#[test]
fn build_full_sanitizes_cutoff() {
    for bad in [-1.0, f32::NAN, f32::INFINITY] {
        let u = MaterialUniform::build_full(
            [1.0; 4],
            0.0,
            0.9,
            [0.0; 3],
            false,
            Default::default(),
            [1.0, 1.0],
            0.0,
            bad,
            0.0,
            3.0,
            0,
            0.0,
            0.05,
            0.0,
            [[0.0; 4]; 12],
            [f32::MIN; 12],
            [0.0, 0.0],
            0.0,
        );
        assert_eq!(u.alpha[0], 0.0, "非法阈值 {bad} 应归零");
    }
    let u = MaterialUniform::build_full(
        [1.0; 4],
        0.0,
        0.9,
        [0.0; 3],
        false,
        Default::default(),
        [1.0, 1.0],
        0.0,
        9.0,
        0.0,
        3.0,
        0,
        0.0,
        0.05,
        0.0,
        [[0.0; 4]; 12],
        [f32::MIN; 12],
        [0.0, 0.0],
        0.0,
    );
    assert_eq!(u.alpha[0], r3e_core::ALPHA_CUTOFF_MAX, "超上限应夹紧到 1");
}

/// 场景材质表声明 → MaterialData → uniform，全链路贯通。
#[test]
fn scene_decl_cutoff_reaches_uniform() {
    let decl = SceneMaterialDecl {
        name: "cutout".into(),
        albedo: Some("alpha_checker.png".into()),
        alpha_cutoff: 0.35,
        ..SceneMaterialDecl::default()
    };
    let sanitized = decl.clone().sanitized();
    assert_eq!(sanitized.alpha_cutoff, 0.35);

    let material: MaterialData = sanitized.to_material_data(None);
    assert_eq!(material.alpha_cutoff, 0.35);

    let uniform = MaterialUniform::build_full(
        material.base_color,
        material.metallic,
        material.roughness,
        [0.0; 3],
        material.base_color_texture.is_some(),
        Default::default(),
        material.uv_scale,
        material.parallax_strength,
        material.alpha_cutoff,
        0.0,
        3.0,
        0,
        0.0,
        0.05,
        0.0,
        [[0.0; 4]; 12],
        [f32::MIN; 12],
        [0.0, 0.0],
        0.0,
    );
    assert_eq!(uniform.alpha[0], 0.35);
}

/// sanitized 自身也要收敛：非有限 / 负值 → 0，超 1 夹到 1。
#[test]
fn scene_decl_sanitizes_cutoff() {
    let base = SceneMaterialDecl::default();
    for bad in [-0.5, f32::NAN, f32::NEG_INFINITY] {
        let decl = SceneMaterialDecl {
            alpha_cutoff: bad,
            ..base.clone()
        };
        assert_eq!(decl.sanitized().alpha_cutoff, 0.0);
    }
    let decl = SceneMaterialDecl {
        alpha_cutoff: 7.0,
        ..base
    };
    assert_eq!(decl.sanitized().alpha_cutoff, 1.0);
}

/// 阈值进 SceneMaterialKey：不同阈值的材质必须分到不同 bind group。
#[test]
fn cutoff_distinguishes_scene_material_key() {
    let base = SceneMaterialDecl {
        name: "cutout".into(),
        albedo: Some("alpha_checker.png".into()),
        ..SceneMaterialDecl::default()
    };
    let off = SceneMaterialKey::new(&base, None);
    let half = SceneMaterialKey::new(
        &SceneMaterialDecl {
            alpha_cutoff: 0.5,
            ..base.clone()
        },
        None,
    );
    let quarter = SceneMaterialKey::new(
        &SceneMaterialDecl {
            alpha_cutoff: 0.25,
            ..base
        },
        None,
    );
    assert_ne!(off, half, "关闭与开启必须是不同渲染键");
    assert_ne!(half, quarter, "不同阈值必须是不同渲染键");
    assert_eq!(off.to_material_data().alpha_cutoff, 0.0);
    assert_eq!(half.to_material_data().alpha_cutoff, 0.5);
}

/// shader 必须：① 读 alpha.x 作为阈值；② 用 baseColor 贴图 A 参与 alpha；
/// ③ 低于阈值 discard；④ 输出 alpha 走 surface_alpha 而不是旧表达式；
/// ⑤ WGSL 能被 naga 解析。
#[test]
fn shader_implements_alpha_test() {
    let _ = parsed();
    // D5：阈值经 MDEX 槽 3 求值（base 来自 alpha.x），零通道时逐像素等价旧行为。
    assert!(
        SHADER.contains("let dyn_alpha = mdex_channel(u_material.channels[3], mdex_time_3)")
            && SHADER.contains("let alpha_cutoff = dyn_alpha"),
        "shader 必须经 MDEX 槽 3 读 alpha 阈值"
    );
    assert!(
        SHADER.contains("if alpha_cutoff > 0.0 && surface_alpha < alpha_cutoff"),
        "shader 必须按阈值 discard"
    );
    assert!(
        SHADER.contains("surface_alpha = surface_alpha * sampled.a"),
        "开启裁剪时必须把底色贴图 A 乘进 alpha"
    );
    assert!(
        SHADER.contains("return vec4<f32>(final_rgb, surface_alpha)"),
        "输出 alpha 必须走 surface_alpha"
    );
    assert!(
        !SHADER.contains("return vec4<f32>(final_rgb, in.color.a * u_material.base_color.a)"),
        "旧输出 alpha 表达式必须被替换，否则开关不生效"
    );
}
