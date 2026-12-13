//! glTF 逐贴图采样器的 `wrapS` / `wrapT` 导入契约。
//!
//! 钉住三件事：
//! 1. **逐轴**读对 —— `TextureSettingsTest` 的四块板分别是 R/M、R/C、M/R、C/R；
//! 2. **逐槽**记对 —— 同一个材质里 normal 与 occlusion 可以是不同模式
//!    （`ChronographWatch` 的表带）；
//! 3. **未声明保持未声明** —— 没写 `sampler` 的贴图必须是 `WRAP_UNDECLARED`，
//!    不能被规范缺省 `REPEAT` 顶替，否则渲染层会把它当成「显式 REPEAT」切换路径。

use std::path::PathBuf;

use r3e_asset::{import_gltf, AssetEntry};
use r3e_core::texture_wrap::{wrap_id, wrap_split, WrapAxis, WRAP_UNDECLARED};
use r3e_core::{UV_SLOT_BASE_COLOR, UV_SLOT_NORMAL, UV_SLOT_OCCLUSION};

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

fn material<'a>(entry: &'a AssetEntry, name: &str) -> &'a r3e_asset::MaterialInfo {
    entry
        .materials
        .iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("找不到材质 `{name}`"))
}

#[test]
fn texture_settings_test_reads_both_axes_per_material() {
    let Some(entry) = load("TextureSettingsTest") else {
        return;
    };
    let cases = [
        (
            "TextureMirrorMaterialT",
            WrapAxis::Repeat,
            WrapAxis::MirroredRepeat,
        ),
        (
            "TextureClampMaterialT",
            WrapAxis::Repeat,
            WrapAxis::ClampToEdge,
        ),
        (
            "TextureMirrorMaterialS",
            WrapAxis::MirroredRepeat,
            WrapAxis::Repeat,
        ),
        (
            "TextureClampMaterialS",
            WrapAxis::ClampToEdge,
            WrapAxis::Repeat,
        ),
        // 显式写了 `wrapS/T: 10497` 的采样器：是「声明的 REPEAT」，不是未声明。
        ("DoubleSidedMaterial", WrapAxis::Repeat, WrapAxis::Repeat),
    ];
    for (name, s, t) in cases {
        let got = material(&entry, name).wrap_modes[UV_SLOT_BASE_COLOR];
        assert_eq!(got, wrap_id(s, t), "{name} 的 baseColor 环绕模式读错了");
        assert_eq!(wrap_split(got), Some((s, t)));
    }
    // 没有贴图的材质：整张表都是未声明。
    assert!(material(&entry, "BackgroundMaterial")
        .wrap_modes
        .iter()
        .all(|&w| w == WRAP_UNDECLARED));
}

#[test]
fn chronograph_watch_band_mixes_wrap_modes_within_one_material() {
    let Some(entry) = load("ChronographWatch") else {
        return;
    };
    let band = material(&entry, "Band Carbon Fiber");
    let normal = band.wrap_modes[UV_SLOT_NORMAL];
    let occlusion = band.wrap_modes[UV_SLOT_OCCLUSION];
    assert_ne!(normal, WRAP_UNDECLARED, "表带的法线图声明了采样器");
    assert_eq!(
        wrap_split(occlusion),
        Some((WrapAxis::ClampToEdge, WrapAxis::ClampToEdge)),
        "表带的 AO 图是 CLAMP_TO_EDGE"
    );
    assert_eq!(
        wrap_split(normal),
        Some((WrapAxis::Repeat, WrapAxis::Repeat)),
        "同一个材质的法线图是 REPEAT —— 环绕模式必须逐槽记"
    );
}

#[test]
fn textures_without_a_sampler_stay_undeclared() {
    // `Box` 的贴图没有 `samplers[]`：规范缺省是 REPEAT，但这里必须记成「未声明」。
    let Some(entry) = load("Box") else {
        return;
    };
    for m in &entry.materials {
        assert!(
            m.wrap_modes.iter().all(|&w| w == WRAP_UNDECLARED),
            "材质 `{}` 没有采样器，却有槽位被写成声明值",
            m.name
        );
    }
}
