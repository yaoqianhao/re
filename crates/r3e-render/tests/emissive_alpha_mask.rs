//! emissive A 遮罩（自发光贴图 alpha 乘进 RGB）的 CPU-GPU 契约。
//!
//! 载体是 `MaterialUniform::emissive.a`（原保留位，固定 0），因此：
//! * 缺省 0 必须走旧路径（忽略贴图 alpha）→ 零像素回归；
//! * 开关闭合时 shader 必须真的把 `.a` 乘进 RGB，不能只改了 CPU 侧标志；
//! * 遮罩开关必须进 `SceneMaterialKey`，否则开/关两种材质会错共 bind group。

use r3e_core::mesh::MaterialData;
use r3e_core::scene_material::SceneMaterialDecl;
use r3e_render::pbr::{MaterialUniform, PbrMapFlags, SceneMaterialKey};

const SHADER: &str = include_str!("../src/shader.wgsl");

fn parsed() -> naga::Module {
    match naga::front::wgsl::parse_str(SHADER) {
        Ok(module) => module,
        Err(e) => panic!("shader.wgsl 解析失败：\n{}", e.emit_to_string(SHADER)),
    }
}

/// 缺省材质（含挂了自发光贴图的材质）emissive.a 恒为 0：忽略 alpha，旧行为不变。
#[test]
fn default_mask_flag_is_zero() {
    let uniform = MaterialUniform::default();
    assert_eq!(uniform.emissive[3], 0.0, "缺省 emissive.a 必须为 0");

    // 挂了自发光贴图但没开遮罩 → 仍然是 0（零迁移的关键分支）
    let maps = PbrMapFlags {
        emissive: true,
        ..PbrMapFlags::default()
    };
    let uniform =
        MaterialUniform::build_with_maps([1.0; 4], 0.0, 0.6, [1.0; 3], false, maps);
    assert_eq!(uniform.emissive[3], 0.0, "贴图挂载不等于遮罩开启");
}

/// 开遮罩时标志写进 emissive.a，不占 bind group 槽位（params2 布局不变）。
#[test]
fn mask_flag_written_to_emissive_alpha() {
    let maps = PbrMapFlags {
        emissive: true,
        emissive_alpha_mask: true,
        ..PbrMapFlags::default()
    };
    assert_eq!(maps.emissive_alpha_flag(), 1.0);
    let uniform =
        MaterialUniform::build_with_maps([1.0; 4], 0.0, 0.6, [1.0; 3], false, maps);
    assert_eq!(uniform.emissive[3], 1.0, "遮罩开关必须写进 emissive.a");
    assert_eq!(uniform.params2, [0.0, 0.0, 0.0, 1.0], "params2 布局不变");
}

/// from_material 只在贴图挂载时才认遮罩位（无贴图时开标志不生效）。
#[test]
fn mask_flag_requires_emissive_texture() {
    let no_tex = MaterialData {
        emissive_alpha_mask: true,
        ..MaterialData::default()
    };
    assert!(!PbrMapFlags::from_material(&no_tex).emissive_alpha_mask);

    let with_tex = MaterialData {
        emissive_texture: Some((r3e_core::AssetId(1), 0)),
        emissive_alpha_mask: true,
        ..MaterialData::default()
    };
    assert!(PbrMapFlags::from_material(&with_tex).emissive_alpha_mask);
}

/// 场景材质表声明 → MaterialData → 渲染标志，全链路贯通。
#[test]
fn scene_decl_mask_reaches_render_flags() {
    let decl = SceneMaterialDecl {
        name: "glow-masked".into(),
        emissive_map: Some("glow.png".into()),
        emissive_alpha_mask: true,
        ..SceneMaterialDecl::default()
    };
    let material = decl.to_material_data(None);
    assert!(material.emissive_alpha_mask);
    assert!(PbrMapFlags::from_material(&material).emissive_alpha_mask);
}

/// 遮罩开关进 SceneMaterialKey：开/关必须分到两个 bind group。
#[test]
fn mask_flag_distinguishes_scene_material_key() {
    let base = SceneMaterialDecl {
        name: "glow".into(),
        emissive_map: Some("glow.png".into()),
        ..SceneMaterialDecl::default()
    };
    let off = SceneMaterialKey::new(&base, None);
    let on = SceneMaterialKey::new(
        &SceneMaterialDecl {
            emissive_alpha_mask: true,
            ..base.clone()
        },
        None,
    );
    assert_ne!(off, on, "遮罩开/关必须是不同的渲染键");
    assert!(!off.to_material_data().emissive_alpha_mask);
    assert!(on.to_material_data().emissive_alpha_mask);
}

/// shader 必须：① 读 emissive.a 作为开关；② 把采样到的 .a 乘进 RGB；
/// ③ 未挂贴图时不采样（params2.w 守门）；④ WGSL 能被 naga 解析。
#[test]
fn shader_samples_emissive_alpha_as_mask() {
    let _ = parsed(); // 解析通过即保证语法合法
    assert!(
        SHADER.contains("u_material.emissive.a > 0.5"),
        "shader 必须读 emissive.a 作为遮罩开关"
    );
    assert!(
        SHADER.contains("let mask = select(1.0, etex.a, u_material.emissive.a > 0.5)"),
        "shader 必须按开关把贴图 alpha 作为遮罩值"
    );
    assert!(
        SHADER.contains("emissive_map_term = etex.rgb * mask"),
        "shader 必须把遮罩乘进自发光 RGB"
    );
    assert!(
        SHADER.contains("if u_material.params2.w > 0.5"),
        "未挂贴图时不得采样自发光图"
    );
}
