use super::*;
use r3e_core::material::{DEFAULT_ROUGHNESS, MAX_EMISSIVE};

fn sample_asset() -> MaterialData {
    MaterialData {
        name: "asset-mat".to_string(),
        base_color: [0.2, 0.4, 0.6, 1.0],
        metallic: 0.1,
        roughness: 0.9,
        base_color_texture: Some((r3e_core::AssetId(7), 3)),
        ..MaterialData::default()
    }
}

/// 挂了法线 / 粗糙度 / AO 三张数据贴图的资产材质。
fn mapped_asset() -> MaterialData {
    MaterialData {
        name: "mapped".to_string(),
        normal_texture: Some((r3e_core::AssetId(7), 4)),
        roughness_texture: Some((r3e_core::AssetId(7), 5)),
        occlusion_texture: Some((r3e_core::AssetId(7), 6)),
        ..MaterialData::default()
    }
}

/// uniform 布局：7 个标量 vec4 + 12 通道 vec4 + 3 触发时刻 vec4，共 368 字节，无隐藏填充。
///
/// S4-A 追加第五个 vec4（`uv_scale`），alphaTest 追加第六个（`alpha`）。
/// WGSL 侧的 `struct Material` 必须同步，否则末位字段会被读到错误的偏移，
/// 阶段 B 追加 pbr_extras5/6（specular / iridescence）两个 vec4 → 480；
/// KHR_texture_transform 追加逐槽位 offset/scale/rotation（每槽 2 个 vec4）；
/// P1-B 把扩展贴图槽位补齐到 10 个（总量 15 槽 × 2 = 30 个 vec4）→ 992；
/// 后续再补 clearcoat 两张图与薄膜下界标量（总量 17 槽 × 2 = 34 个 vec4）→ 1072；
/// B1 补漫透射参数（1 vec4）+ 第四组挂载标志（1 vec4）+ 两个 UV 槽（4 个 vec4）→ 1200；
/// B4 补散射颜色（1 vec4）+ 第五组挂载标志（1 vec4）+ 两个 UV 槽（4 个 vec4）→ 1296；
/// 2026-12-13 再加 `surface_scale`（1 vec4：glTF 法线缩放 / 遮蔽强度）→ 1328。
/// 平铺倍率或裁剪阈值会静默变成 0。
#[test]
fn uniform_layout_matches_shader() {
    assert_eq!(std::mem::size_of::<MaterialUniform>(), 1328);
    assert_eq!(std::mem::align_of::<MaterialUniform>(), 4);
    let uniform = MaterialUniform::build([1.0; 4], 0.0, 0.5, [0.0; 3], false);
    let base = &uniform as *const MaterialUniform as usize;
    let uv_scale = &uniform.uv_scale as *const [f32; 4] as usize;
    let alpha = &uniform.alpha as *const [f32; 4] as usize;
    assert_eq!(uv_scale - base, 64, "uv_scale 必须落在 offset 64");
    assert_eq!(alpha - base, 80, "alpha 必须落在 offset 80");
}

/// 扩展二十一：贴图开关落在 `params2`，不带贴图时全 0（老行为不变）。
#[test]
fn uniform_packs_pbr_map_flags() {
    let plain = MaterialUniform::build([1.0; 4], 0.0, 0.5, [0.0; 3], true);
    assert_eq!(plain.params2, [0.0, 0.0, 0.0, 0.0], "无数据贴图时开关全 0");

    let flags = PbrMapFlags::from_material(&mapped_asset());
    assert!(flags.any());
    let mapped = MaterialUniform::build_with_maps([1.0; 4], 0.0, 0.5, [0.0; 3], true, flags);
    assert_eq!(mapped.params2, [1.0, 1.0, 1.0, 0.0]);
    // 三个开关不得影响既有的 metallic / roughness / has_tex 语义
    assert_eq!(mapped.params, plain.params);
    assert_eq!(mapped.emissive, plain.emissive);
}

/// 只挂一部分贴图时，其余开关必须保持 0，不能整体置 1。
#[test]
fn uniform_packs_partial_pbr_map_flags() {
    let only_normal = MaterialData {
        normal_texture: Some((r3e_core::AssetId(1), 0)),
        ..MaterialData::default()
    };
    assert_eq!(
        PbrMapFlags::from_material(&only_normal).pack(),
        [1.0, 0.0, 0.0, 0.0]
    );

    let only_ao = MaterialData {
        occlusion_texture: Some((r3e_core::AssetId(1), 1)),
        ..MaterialData::default()
    };
    assert_eq!(
        PbrMapFlags::from_material(&only_ao).pack(),
        [0.0, 0.0, 1.0, 0.0]
    );
}

/// G1：合并图标志写进 `uv_scale.w`，不新增 bind group 槽位；独立粗糙度图保持 0。
#[test]
fn uniform_packs_metallic_packed_flag_in_uv_scale_w() {
    let packed = MaterialData {
        roughness_texture: Some((r3e_core::AssetId(7), 5)),
        roughness_is_packed: true,
        ..MaterialData::default()
    };
    let flags = PbrMapFlags::from_material(&packed);
    assert!(flags.metallic_packed);
    assert_eq!(flags.pack(), [0.0, 1.0, 0.0, 0.0], "params2 布局不变");
    let uniform = MaterialUniform::build_full(
        [1.0; 4],
        1.0,
        0.4,
        [0.0; 3],
        false,
        flags,
        [2.0, 3.0],
        0.0,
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
    assert_eq!(uniform.uv_scale, [2.0, 3.0, 0.0, 1.0]);

    let standalone = MaterialData {
        roughness_texture: Some((r3e_core::AssetId(7), 6)),
        ..MaterialData::default()
    };
    let flags = PbrMapFlags::from_material(&standalone);
    assert!(!flags.metallic_packed, "独立粗糙度图不得开启 B 通道");
    let uniform = MaterialUniform::build_full(
        [1.0; 4],
        1.0,
        0.4,
        [0.0; 3],
        false,
        flags,
        [1.0, 1.0],
        0.0,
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
    assert_eq!(uniform.uv_scale[3], 0.0);
}

/// 场景材质表的 `metallicRoughness` 槽位经由 `SceneMaterialKey` 仍能还原 packed 标志。
#[test]
fn scene_material_key_keeps_metallic_packed_flag() {
    let mut decl =
        r3e_core::SceneMaterialDecl::from_params("half-metal", SurfaceMaterial::new(1.0, 0.4));
    decl.metallic_roughness = Some("tex/mr.png".to_string());
    let data = SceneMaterialKey::new(&decl, None).to_material_data();
    assert!(data.roughness_texture.is_some());
    assert!(data.roughness_is_packed);

    decl.metallic_roughness = None;
    let data = SceneMaterialKey::new(&decl, None).to_material_data();
    assert!(!data.roughness_is_packed);
}

/// 物件级材质覆盖不得丢掉资产上的三张数据贴图（否则一改粗糙度就没法线）。
#[test]
fn overlay_keeps_pbr_maps() {
    let asset = mapped_asset();
    let merged = SurfaceKey::new(SurfaceMaterial::new(0.9, 0.2)).overlay(&asset);
    assert_eq!(merged.metallic, 0.9);
    assert_eq!(merged.roughness, 0.2);
    assert_eq!(merged.normal_texture, asset.normal_texture);
    assert_eq!(merged.roughness_texture, asset.roughness_texture);
    assert_eq!(merged.occlusion_texture, asset.occlusion_texture);
}

/// 非法参数在打包前就收敛，GPU 侧不会收到 NaN / inf。
#[test]
fn uniform_sanitizes_before_upload() {
    let u = MaterialUniform::build(
        [1.0, 1.0, 1.0, 1.0],
        f32::NAN,
        f32::INFINITY,
        [f32::NEG_INFINITY, 1e9, f32::NAN],
        true,
    );
    assert_eq!(u.params[0], 0.0, "metallic NaN → 0");
    assert_eq!(u.params[1], 1.0, "roughness +inf → 1");
    assert_eq!(u.params[2], 1.0, "有贴图标记为 1");
    assert_eq!(u.emissive[0], 0.0, "负无穷自发光归零");
    assert_eq!(u.emissive[1], MAX_EMISSIVE, "超亮自发光收到上限");
    assert_eq!(u.emissive[2], 0.0, "NaN 自发光归零");
    assert!(u.params.iter().all(|v| v.is_finite()));
    assert!(u.emissive.iter().all(|v| v.is_finite()));
}

/// 缺省材质与着色的默认值一致。
#[test]
fn uniform_default_matches_surface_default() {
    let u = MaterialUniform::default();
    let s = SurfaceMaterial::default();
    assert_eq!(u.params[0], s.metallic);
    assert_eq!(u.params[1], s.roughness);
    assert_eq!(u.params[2], 0.0);
    assert_eq!(u.emissive, [0.0, 0.0, 0.0, 0.0]);
}

/// 键往返：同一份材质得到同一个键，不同参数得到不同的键。
#[test]
fn surface_key_roundtrips_and_distinguishes() {
    let m = SurfaceMaterial::new(0.75, 0.25).with_emissive([0.5, 0.0, 0.0]);
    let key = SurfaceKey::new(m);
    assert_eq!(key.material(), m);
    assert_eq!(key, SurfaceKey::new(m));

    assert_ne!(key, SurfaceKey::new(SurfaceMaterial::new(0.75, 0.26)));
    assert_ne!(key, SurfaceKey::new(SurfaceMaterial::new(0.76, 0.25)));
    assert_ne!(key, SurfaceKey::new(m.with_emissive([0.5, 0.0, 0.1])));
}

/// `-0.0` 与 `0.0`、NaN 与缺省都必须收敛成同一个键，避免多出冗余绘制批次。
#[test]
fn surface_key_collapses_equivalent_inputs() {
    let zero = SurfaceKey::new(SurfaceMaterial::new(0.0, 0.5));
    let neg_zero = SurfaceKey::new(SurfaceMaterial::new(-0.0, 0.5));
    assert_eq!(zero, neg_zero);

    let nan = SurfaceKey::new(SurfaceMaterial {
        metallic: f32::NAN,
        roughness: DEFAULT_ROUGHNESS,
        emissive: [0.0; 3],
    });
    assert_eq!(nan, SurfaceKey::new(SurfaceMaterial::default()));
}

/// 物件级材质只覆盖 metallic / roughness，资产的颜色与贴图保持不变。
#[test]
fn overlay_keeps_asset_color_and_texture() {
    let asset = sample_asset();
    let key = SurfaceKey::new(SurfaceMaterial::new(1.0, 0.1).with_emissive([2.0, 0.0, 0.0]));
    let merged = key.overlay(&asset);
    assert_eq!((merged.metallic, merged.roughness), (1.0, 0.1));
    assert_eq!(merged.base_color, asset.base_color);
    assert_eq!(merged.base_color_texture, asset.base_color_texture);
    assert_eq!(merged.name, asset.name);
    assert_eq!(key.emissive(), [2.0, 0.0, 0.0]);
}

/// 覆盖后的材质再打包成 uniform，数值与键上的完全一致。
#[test]
fn overlay_then_build_keeps_values() {
    let asset = MaterialData::default();
    let key = SurfaceKey::new(SurfaceMaterial::new(0.3, 0.7));
    let merged = key.overlay(&asset);
    let u = MaterialUniform::build(
        merged.base_color,
        merged.metallic,
        merged.roughness,
        key.emissive(),
        false,
    );
    assert_eq!(u.params, [0.3, 0.7, 0.0, 0.0]);
}
