//! normal A 视差（取法线图 A 通道作高度、按切线空间视线偏移 uv）的 CPU-GPU 契约。
//!
//! 载体是 `MaterialUniform::params.w`（原保留位，直接存强度值）：
//! * 强度 0 = 关闭 → uv_parallax 恒等于 uv_tiled → 零像素回归；
//! * 强度 >0 时 shader 必须真的采样 normal.a、偏移 uv，且**所有**贴图采样都用偏移后的 uv；
//! * 强度必须收敛到 [0, PARALLAX_STRENGTH_MAX]，绕过文档层也不能收到 NaN / 爆炸值；
//! * 强度必须进 SceneMaterialKey，否则不同强度的材质会错共 bind group。

use r3e_core::mesh::MaterialData;
use r3e_core::scene_material::SceneMaterialDecl;
use r3e_core::PARALLAX_STRENGTH_MAX;
use r3e_render::pbr::{MaterialUniform, PbrMapFlags, SceneMaterialKey};

const SHADER: &str = include_str!("../src/shader.wgsl");

fn parsed() -> naga::Module {
    match naga::front::wgsl::parse_str(SHADER) {
        Ok(module) => module,
        Err(e) => panic!("shader.wgsl 解析失败：\n{}", e.emit_to_string(SHADER)),
    }
}

/// 缺省材质 params.w 恒为 0：关闭视差，旧行为不变。
#[test]
fn default_parallax_strength_is_zero() {
    assert_eq!(MaterialUniform::default().params[3], 0.0);
    assert_eq!(MaterialData::default().parallax_strength, 0.0);
    assert_eq!(SceneMaterialDecl::default().parallax_strength, 0.0);
}

/// 强度写入 params.w（原保留位），不占 bind group 槽位（params2 / uv_scale 前两位布局不变）。
#[test]
fn strength_written_to_params_w() {
    let maps = PbrMapFlags {
        normal: true,
        ..PbrMapFlags::default()
    };
    let uniform = MaterialUniform::build_full(
        [1.0; 4],
        0.0,
        0.6,
        [0.0; 3],
        false,
        maps,
        [1.0, 1.0],
        0.08,
        0.0,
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
    assert!(
        (uniform.params[3] - 0.08).abs() < 1e-6,
        "强度应写进 params.w"
    );
    assert_eq!(uniform.params2, [1.0, 0.0, 0.0, 0.0], "params2 布局不变");
    assert_eq!(uniform.uv_scale, [1.0, 1.0, 0.0, 0.0], "uv_scale 布局不变");
}

/// 第二道收敛：负值 / NaN → 0，超上限 → 夹到 PARALLAX_STRENGTH_MAX。
#[test]
fn build_full_sanitizes_strength() {
    let maps = PbrMapFlags::default();
    for bad in [-1.0, f32::NAN, f32::NEG_INFINITY] {
        let u = MaterialUniform::build_full(
            [1.0; 4],
            0.0,
            0.6,
            [0.0; 3],
            false,
            maps,
            [1.0, 1.0],
            bad,
            0.0,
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
        assert_eq!(u.params[3], 0.0, "非法强度 {bad} 应归零");
    }
    let u = MaterialUniform::build_full(
        [1.0; 4],
        0.0,
        0.6,
        [0.0; 3],
        false,
        maps,
        [1.0, 1.0],
        100.0,
        0.0,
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
    assert_eq!(u.params[3], PARALLAX_STRENGTH_MAX, "超上限应夹紧");
}

/// SceneMaterialDecl 的 sanitized 同样收敛强度。
#[test]
fn scene_decl_sanitizes_strength() {
    let decl = SceneMaterialDecl {
        parallax_strength: f32::NAN,
        ..SceneMaterialDecl::default()
    }
    .sanitized();
    assert_eq!(decl.parallax_strength, 0.0);
    let decl = SceneMaterialDecl {
        parallax_strength: 10.0,
        ..SceneMaterialDecl::default()
    }
    .sanitized();
    assert_eq!(decl.parallax_strength, PARALLAX_STRENGTH_MAX);
}

/// 场景材质声明的强度经 SceneMaterialKey 往返后不丢失。
#[test]
fn scene_material_key_keeps_strength() {
    let decl = SceneMaterialDecl {
        name: "relief".to_string(),
        parallax_strength: 0.12,
        ..SceneMaterialDecl::default()
    };
    let key = SceneMaterialKey::new(&decl, None);
    let data = key.to_material_data();
    assert!((data.parallax_strength - 0.12).abs() < 1e-6);

    // 不同强度 → 不同键（否则两种材质错共 bind group）
    let other = SceneMaterialDecl {
        name: "relief".to_string(),
        parallax_strength: 0.05,
        ..SceneMaterialDecl::default()
    };
    assert_ne!(key, SceneMaterialKey::new(&other, None));
}

/// 场景材质表 to_material_data 也把强度透传下去。
#[test]
fn scene_decl_to_material_data_keeps_strength() {
    let decl = SceneMaterialDecl {
        parallax_strength: 0.07,
        ..SceneMaterialDecl::default()
    };
    assert!((decl.to_material_data(None).parallax_strength - 0.07).abs() < 1e-6);
}

/// shader：WGSL 必须能解析；视差块读 normal.a；强度来自 params.w；
/// 且全部贴图采样都用偏移后的 uv_parallax（只偏移部分贴图会错位）。
#[test]
fn shader_applies_parallax_to_all_samples() {
    let _ = parsed(); // naga 解析通过即语法合法
                      // D5：视差强度经 MDEX 槽 10 求值（base 来自 params.w），零通道时逐像素等价旧行为。
    assert!(
        SHADER.contains("let dyn_parallax = mdex_channel(u_material.channels[10], mdex_time_10)")
            && SHADER.contains("let parallax_strength = dyn_parallax"),
        "视差强度应经 MDEX 槽 10 读 params.w 的静态值"
    );
    assert!(
        SHADER.contains("textureSample(t_normal_map, s_uv, uv_tiled).a"),
        "视差高度应取 normal 贴图 A 通道（原始 uv，避免递归）"
    );
    assert!(
        SHADER.contains("tangent_basis(geometric_n, in.world_tangent, in.tangent_handedness)"),
        "视差需要 TBN 把视线转到切线空间"
    );
    // 五类贴图采样都必须走视差 uv。P1-A 之后每类再叠一层自己的
    // `KHR_texture_transform`（`uv_bc` / `uv_nm` / `uv_mr` / `uv_ao` / `uv_em`），
    // 这几个分量都由 `slot_uv(uv_parallax, 槽位)` 派生，恒等变换时逐位等于 uv_parallax。
    for sampler in [
        "let uv_bc = slot_uv(uv_parallax, UV_SLOT_BASE_COLOR)",
        "let uv_nm = slot_uv(uv_parallax, UV_SLOT_NORMAL)",
        "let uv_mr = slot_uv(uv_parallax, UV_SLOT_METALLIC_ROUGHNESS)",
        "let uv_ao = slot_uv(uv_parallax, UV_SLOT_OCCLUSION)",
        "let uv_em = slot_uv(uv_parallax, UV_SLOT_EMISSIVE)",
    ] {
        assert!(SHADER.contains(sampler), "贴图采样未用视差 uv：{sampler}");
    }
    // 采样点本身必须用上面那几个分量，而不是退回 in.uv / uv_tiled。
    for sampler in [
        "textureSample(t_base_color, s_uv, uv_bc)",
        "textureSample(t_normal_map, s_uv, uv_nm)",
        "textureSample(t_roughness_map, s_uv, uv_mr)",
        "textureSample(t_occlusion_map, s_uv, uv_ao)",
        "textureSample(t_emissive_map, s_uv, uv_em)",
    ] {
        assert!(SHADER.contains(sampler), "贴图采样未用槽位 uv：{sampler}");
    }
}

/// 零迁移锚点：视差块以强度 >0 且挂法线图为条件，关闭时 uv_parallax 初始化为 uv_tiled。
#[test]
fn shader_parallax_is_opt_in() {
    assert!(
        SHADER.contains("var uv_parallax = uv_tiled;"),
        "缺省应让 uv_parallax 等于 uv_tiled"
    );
    assert!(
        SHADER.contains("if parallax_strength > 0.0 && u_material.params2.x > 0.5"),
        "视差应为强度>0 且挂法线图时才开启"
    );
}
