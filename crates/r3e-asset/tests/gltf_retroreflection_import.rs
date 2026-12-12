//! `KHR_materials_retroreflection` 的**导入侧**契约（B2）。
//!
//! `TrafficCone` 是一份天然的四向对照，同一模型里四份材质把该扩展的
//! 三种形态全占了：
//!
//! | 材质 | 扩展声明 | 期望 |
//! | --- | --- | --- |
//! | `ConeMatRetro` | `retroreflectionFactor: 1.0` + `retroreflectionTexture` | 因子 1、有图 |
//! | `ConeBaseMat` | 只有 `KHR_materials_specular` | 因子 0、无图 |
//! | `Plane Material` | 无扩展 | 因子 0、无图 |
//! | `BulbMaterial` | 只有 `KHR_materials_unlit` | 因子 0、无图 |
//!
//! 因此不需要造夹具：只要断言「一份开、三份关」，就能同时钉住
//! 「扩展被读到」和「没声明该扩展的材质一个字都没被碰」。

use std::path::PathBuf;

use r3e_asset::{import_gltf, AssetEntry, MaterialInfo};
use r3e_core::uv_transform::UvTransform;

fn sample(model: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(model)
        .join("glTF")
        .join(format!("{model}.gltf"));
    path.is_file().then_some(path)
}

fn load(model: &str) -> Option<AssetEntry> {
    let path = sample(model)?;
    Some(import_gltf(&path).unwrap_or_else(|e| panic!("{model} 导入失败: {e}")))
}

fn material<'a>(entry: &'a AssetEntry, name: &str) -> &'a MaterialInfo {
    entry
        .materials
        .iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("找不到材质 `{name}`"))
}

#[test]
fn cone_retro_material_reads_factor_and_texture() {
    let Some(entry) = load("TrafficCone") else {
        return;
    };
    let retro = material(&entry, "ConeMatRetro");

    // 因子：glTF 里写死 `retroreflectionFactor: 1.0`（满强度）。
    // 这个值直接进 `PbrExtras::retroreflection`，再由 `pack()` 落到
    // `pbr_extras7.y` —— 链路上任何一环丢字段，这里都会是 0。
    assert!(
        (retro.pbr_extras.retroreflection - 1.0).abs() < 1e-6,
        "retroreflectionFactor 应为 1.0，实际 {}",
        retro.pbr_extras.retroreflection
    );

    // 贴图：`retroreflectionTexture: { index: 6, texCoord: 0 }` → `Cone_Retro.png`。
    let idx = retro
        .ext_retroreflection_texture
        .expect("ConeMatRetro 挂了 retroreflectionTexture，导入后必须非 None");
    let tex = entry
        .textures
        .get(idx as usize)
        .unwrap_or_else(|| panic!("贴图表里没有下标 {idx}"));
    assert!(
        tex.filename.contains("Cone_Retro"),
        "该槽位应指向 Cone_Retro，实际是 `{}`",
        tex.filename
    );

    // 强度图用 `texCoord: 0` 且没声明 `KHR_texture_transform` → 恒等变换。
    // 槽位表 `UV_SLOT_RETROREFLECTION` 是本次新开的第 19 号（0 基），
    // 少登记一位会让贴图按 base_color 的 UV 走，图就错位了。
    let slot = retro.slot_uv[r3e_core::UV_SLOT_RETROREFLECTION];
    assert_eq!(slot.offset, [0.0, 0.0]);
    assert_eq!(slot.scale, [1.0, 1.0]);
    assert_eq!(slot.rotation, 0.0);
    assert_eq!(r3e_core::UV_SLOT_RETROREFLECTION, 19);
    // 恒等即等于 `UvTransform::IDENTITY`（同一个收敛口径）。
    assert_eq!(
        (slot.offset, slot.scale, slot.rotation),
        (
            UvTransform::IDENTITY.offset,
            UvTransform::IDENTITY.scale,
            UvTransform::IDENTITY.rotation
        )
    );
}

#[test]
fn materials_without_the_extension_stay_neutral() {
    let Some(entry) = load("TrafficCone") else {
        return;
    };
    // 三份对照材质各有各的「别的扩展」，正好检查互不串门：
    // `ConeBaseMat` 带 specular、`BulbMaterial` 带 unlit、`Plane Material` 全裸。
    for name in ["ConeBaseMat", "Plane Material", "BulbMaterial"] {
        let mat = material(&entry, name);
        assert_eq!(
            mat.pbr_extras.retroreflection, 0.0,
            "`{name}` 没声明 retroreflection，因子必须保持 0（否则会静默变亮）"
        );
        assert!(
            mat.ext_retroreflection_texture.is_none(),
            "`{name}` 不该凭空长出回反射贴图"
        );
        // 其余 extras 也得是中性 —— 相邻字段被写串时这里会先炸。
        let slot = mat.slot_uv[r3e_core::UV_SLOT_RETROREFLECTION];
        assert_eq!(slot.scale, [1.0, 1.0], "`{name}` 的回反射槽位应是恒等");
    }
}

#[test]
fn assets_without_the_extension_are_fully_neutral() {
    let Some(entry) = load("Box") else {
        return;
    };
    // `Box` 完全没有扩展：`PbrExtras::is_neutral()` 为 true，意味着场景序列化时
    // 整个 extras 段都可以省掉 —— 这是零迁移在**数据层**的表现。
    let mat = &entry.materials[0];
    assert_eq!(mat.pbr_extras.retroreflection, 0.0);
    assert!(mat.ext_retroreflection_texture.is_none());
    assert!(mat.pbr_extras.is_neutral(), "无扩展资产必须是全中性");
}
