//! AO 合并（AO 与 metallicRoughness 共用 ORM 图，复用一次采样读 R）的 CPU-GPU 契约。
//!
//! 载体是 `MaterialUniform::uv_scale.z`（原保留位），因此：
//! * 缺省 0 必须走独立 AO 图路径（采样 b5）→ 零像素回归；
//! * 开关闭合时 shader 必须从 b4 那次采样的 `.r` 取 AO，且不再采样 b5；
//! * 合并标志只能由「两张贴图是同一张图」推导，不能凭一个孤立布尔置位。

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

/// 缺省材质 uv_scale.z 恒为 0：独立 AO 图，旧行为不变。
#[test]
fn default_ao_flag_is_zero() {
    let uniform = MaterialUniform::default();
    assert_eq!(uniform.uv_scale[2], 0.0, "缺省 uv_scale.z 必须为 0");

    // 独立 AO 图（两张图下标不同）→ 不置合并位
    let flags = PbrMapFlags {
        roughness: true,
        occlusion: true,
        ..PbrMapFlags::default()
    };
    let uniform = MaterialUniform::build_with_maps([1.0; 4], 0.0, 0.6, [0.0; 3], false, flags);
    assert_eq!(uniform.uv_scale[2], 0.0, "独立 AO 图不得置合并位");
}

/// 合并时标志写进 uv_scale.z，不改 params2 / uv_scale.w 布局。
#[test]
fn ao_flag_written_to_uv_scale_z() {
    let maps = PbrMapFlags {
        roughness: true,
        occlusion: true,
        ao_packed: true,
        metallic_packed: true,
        ..PbrMapFlags::default()
    };
    assert_eq!(maps.ao_flag(), 1.0);
    let uniform = MaterialUniform::build_with_maps([1.0; 4], 0.0, 0.6, [0.0; 3], false, maps);
    assert_eq!(uniform.uv_scale[2], 1.0, "AO 合并标志必须写进 uv_scale.z");
    assert_eq!(uniform.uv_scale[3], 1.0, "metallic 标志仍在 uv_scale.w");
    assert_eq!(uniform.params2, [0.0, 1.0, 1.0, 0.0], "params2 布局不变");
}

/// from_material 要求两张图都挂且 ao_is_packed 为真。
#[test]
fn ao_flag_requires_both_maps() {
    let only_ao = MaterialData {
        occlusion_texture: Some((r3e_core::AssetId(1), 0)),
        ao_is_packed: true,
        ..MaterialData::default()
    };
    assert!(
        !PbrMapFlags::from_material(&only_ao).ao_packed,
        "只有 AO 图不算合并"
    );

    let both = MaterialData {
        roughness_texture: Some((r3e_core::AssetId(1), 1)),
        occlusion_texture: Some((r3e_core::AssetId(1), 1)),
        ao_is_packed: true,
        ..MaterialData::default()
    };
    assert!(PbrMapFlags::from_material(&both).ao_packed);
}

/// 场景材质表：metallicRoughness 与 occlusion 同路径 → 合并；不同路径 → 独立。
#[test]
fn scene_decl_same_path_means_packed() {
    let packed = SceneMaterialDecl {
        name: "orm".into(),
        metallic_roughness: Some("orm.png".into()),
        occlusion: Some("orm.png".into()),
        ..SceneMaterialDecl::default()
    };
    assert!(packed.to_material_data(None).ao_is_packed);

    let separate = SceneMaterialDecl {
        name: "orm".into(),
        metallic_roughness: Some("orm.png".into()),
        occlusion: Some("ao_separate.png".into()),
        ..SceneMaterialDecl::default()
    };
    assert!(!separate.to_material_data(None).ao_is_packed);
}

/// SceneMaterialKey 无需额外字段：同路径 vs 不同路径天然是不同的键。
#[test]
fn scene_key_distinguishes_packed_by_textures() {
    let packed = SceneMaterialDecl {
        name: "orm".into(),
        metallic_roughness: Some("orm.png".into()),
        occlusion: Some("orm.png".into()),
        ..SceneMaterialDecl::default()
    };
    let separate = SceneMaterialDecl {
        name: "orm".into(),
        metallic_roughness: Some("orm.png".into()),
        occlusion: Some("ao_separate.png".into()),
        ..SceneMaterialDecl::default()
    };
    assert_ne!(
        SceneMaterialKey::new(&packed, None),
        SceneMaterialKey::new(&separate, None)
    );
    assert!(
        SceneMaterialKey::new(&packed, None)
            .to_material_data()
            .ao_is_packed
    );
    assert!(
        !SceneMaterialKey::new(&separate, None)
            .to_material_data()
            .ao_is_packed
    );
}

/// shader 必须：① 读 uv_scale.z 作开关；② 从 packed.r 取 AO；
/// ③ 独立 AO 图才采样 b5；④ WGSL 能被 naga 解析。
#[test]
fn shader_reuses_packed_sample_for_ao() {
    let _ = parsed();
    assert!(
        SHADER.contains("u_material.uv_scale.z > 0.5"),
        "shader 必须读 uv_scale.z 作为 AO 合并开关"
    );
    assert!(
        SHADER.contains("ao = mix(1.0, clamp(packed.r, 0.0, 1.0), u_material.surface_scale.y)"),
        "shader 必须从同一张 ORM 图的 R 通道取 AO，并按 `occlusionTexture.strength` 混合"
    );
    assert!(
        SHADER.contains("if u_material.params2.z > 0.5 && !ao_is_packed"),
        "独立 AO 图才采样 b5"
    );
    // normal A 视差起，独立 AO 也走偏移后的 uv（强度 0 时等价于 uv_tiled）；
    // P1-A 后这里再叠一层 `KHR_texture_transform` 的 AO 槽位变换，
    // 变量名因此是 `uv_ao`，恒等变换时与 `uv_parallax` 逐位相同。
    assert!(
        SHADER.contains("textureSample(t_occlusion_map, s_uv, uv_ao).r"),
        "独立路径仍须保留 b5 采样"
    );
}
