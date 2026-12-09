//! glTF 材质扩展解析（阶段 B 新增的四项）。
//!
//! 从 `gltf_import::parse_pbr_extras` 抽出，避免该文件继续膨胀过 lint-size。
//! 每项缺省值由 `PbrExtras::default()` 提供；这里只在扩展存在时覆盖。

use r3e_core::scene_material::PbrExtras;

fn num(v: Option<&serde_json::Value>, key: &str) -> Option<f32> {
    v.and_then(|x| x.get(key))
        .and_then(|x| x.as_f64())
        .map(|x| x as f32)
}

/// 解析 KHR_materials_emissive_strength / anisotropyRotation / specular / iridescence。
///
/// 用 `extension_value` 直读原始 JSON（无校验回退路径下 gltf 1.4 的 typed extension 可能未填充）。
pub(crate) fn apply_phase_b_extras(material: &gltf::Material<'_>, e: &mut PbrExtras) {
    if let Some(em) = material.extension_value("KHR_materials_emissive_strength") {
        if let Some(v) = num(Some(em), "emissiveStrength") {
            e.emissive_strength = v.max(0.0);
        }
    }
    if let Some(an) = material.extension_value("KHR_materials_anisotropy") {
        if let Some(v) = num(Some(an), "anisotropyRotation") {
            e.anisotropy_rotation = v;
        }
    }
    if let Some(sp) = material.extension_value("KHR_materials_specular") {
        if let Some(v) = num(Some(sp), "specularFactor") {
            e.specular_factor = v.clamp(0.0, 1.0);
        }
        if let Some(c) = sp.get("specularColorFactor").and_then(|x| x.as_array()) {
            let arr: Vec<f32> = c
                .iter()
                .filter_map(|x| x.as_f64())
                .map(|x| x as f32)
                .collect();
            if arr.len() == 3 {
                e.specular_color = [
                    arr[0].clamp(0., 1.),
                    arr[1].clamp(0., 1.),
                    arr[2].clamp(0., 1.),
                ];
            }
        }
    }
    if let Some(ir) = material.extension_value("KHR_materials_iridescence") {
        if let Some(v) = num(Some(ir), "iridescenceFactor") {
            e.iridescence = v.clamp(0.0, 1.0);
        }
        if let Some(v) = num(Some(ir), "iridescenceIOR") {
            e.iridescence_ior = v.clamp(1.0, 2.5);
        }
        if let Some(v) = num(Some(ir), "iridescenceThicknessMinimum") {
            e.iridescence_thickness = v.max(0.0);
        }
    }
}
