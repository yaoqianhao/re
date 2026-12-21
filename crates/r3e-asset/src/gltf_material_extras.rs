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
    if let Some(cc) = material.extension_value("KHR_materials_clearcoat") {
        if let Some(v) = num(cc.get("clearcoatNormalTexture"), "scale") {
            if v.is_finite() && v >= 0.0 {
                e.clearcoat_normal_scale = v;
            }
        }
    }
    if let Some(em) = material.extension_value("KHR_materials_emissive_strength") {
        if let Some(v) = num(Some(em), "emissiveStrength") {
            e.emissive_strength = v.max(0.0);
        }
    }
    // B2：回反射强度。缺省 0 = 关闭；与其它扩展一样只在存在时覆盖。
    if let Some(rr) = material.extension_value("KHR_materials_retroreflection") {
        if let Some(v) = num(Some(rr), "retroreflectionFactor") {
            e.retroreflection = v.clamp(0.0, 1.0);
        }
    }
    if let Some(an) = material.extension_value("KHR_materials_anisotropy") {
        if let Some(v) = num(Some(an), "anisotropyRotation") {
            e.anisotropy_rotation = v;
        }
    }
    // KHR_materials_specular：gltf crate 启用了 `KHR_materials_specular` feature，
    // 该扩展走 **typed 解析**（`extensions.specular`），不会进 `others` 表 ——
    // `extension_value()` 对它永远返回 None。必须优先走 `material.specular()`，
    // JSON 直读只作无校验回退路径的兜底。
    if let Some(sp) = material.specular() {
        let f = sp.specular_factor();
        if f.is_finite() {
            e.specular_factor = f.clamp(0.0, 1.0);
        }
        let col = sp.specular_color_factor();
        // 规范允许分量 > 1（SpecularSilkPouf 是 [10, 0.6, 0]）：因子本身不封顶，
        // 着色器按参考 `min(iorF0 * specularColorFactor, 1.0)` 再钳到 1。
        let c = |v: f32| if v.is_finite() { v.max(0.0) } else { 1.0 };
        e.specular_color = [c(col[0]), c(col[1]), c(col[2])];
    } else if let Some(sp) = material.extension_value("KHR_materials_specular") {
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
                let c = |v: f32| if v.is_finite() { v.max(0.0) } else { 1.0 };
                e.specular_color = [c(arr[0]), c(arr[1]), c(arr[2])];
            }
        }
    }
    // KHR_materials_diffuse_transmission：一个强度标量 + 一个线性颜色因子。
    // 两张贴图在 `gltf_material.rs` 里注册；这里只管标量。
    if let Some(dt) = material.extension_value("KHR_materials_diffuse_transmission") {
        if let Some(v) = num(Some(dt), "diffuseTransmissionFactor") {
            e.diffuse_transmission = v.clamp(0.0, 1.0);
        }
        if let Some(c) = dt
            .get("diffuseTransmissionColorFactor")
            .and_then(|x| x.as_array())
        {
            let arr: Vec<f32> = c
                .iter()
                .filter_map(|x| x.as_f64())
                .map(|x| x as f32)
                .collect();
            if arr.len() == 3 {
                e.diffuse_transmission_color = [
                    arr[0].clamp(0., 1.),
                    arr[1].clamp(0., 1.),
                    arr[2].clamp(0., 1.),
                ];
            }
        }
    }
    // B4：`KHR_materials_scatter`。三个标量/颜色因子，两张贴图在
    // `gltf_material_ext_tex` 里登记；这里只管数值。
    //
    // 注意 `scatterStrengthFactor` 的缺省是 **0**（关）而不是 1：扩展存在但没写
    // 这个字段时按规范就是「不生效」。`multiscatterColorFactor` 的缺省相反是白，
    // 两者都在 `PbrExtras::default()` 里定好了，这里只在字段存在时覆盖。
    if let Some(sc) = material.extension_value("KHR_materials_scatter") {
        if let Some(v) = num(Some(sc), "scatterStrengthFactor") {
            e.scatter_strength = v.clamp(0.0, 1.0);
        }
        // 区间是 (-1, 1)：负值是后向散射，钳成 0..1 会把「背面亮」的材质
        // 全变成各向同性，观感差得不多但语义错。
        if let Some(v) = num(Some(sc), "scatterAnisotropy") {
            e.scatter_anisotropy = v.clamp(-1.0, 1.0);
        }
        if let Some(c) = sc.get("multiscatterColorFactor").and_then(|x| x.as_array()) {
            let arr: Vec<f32> = c
                .iter()
                .filter_map(|x| x.as_f64())
                .map(|x| x as f32)
                .collect();
            if arr.len() == 3 {
                e.multiscatter_color = [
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
        // 规范属性名是 `iridescenceIor`（glTF 的 camelCase，不是全大写 IOR）。
        // 写成 `iridescenceIOR` 会永远读不到，折射率静默停在缺省 1.3 ——
        // IridescenceLamp 的两份材质分别声明了 2.0 / 1.8，全都丢掉了。
        if let Some(v) = num(Some(ir), "iridescenceIor") {
            e.iridescence_ior = v.clamp(1.0, 3.0);
        }
        // 无厚度贴图时，规范规定薄膜厚度就是 `iridescenceThicknessMaximum`
        // （缺省 400nm），不是 Minimum。取 Minimum 会让干涉色整体偏到蓝紫端
        // ——`PbrExtras` 的缺省值本来就是 400，两边必须一致。
        if let Some(v) = num(Some(ir), "iridescenceThicknessMaximum") {
            e.iridescence_thickness = v.max(0.0);
        }
        // 有厚度贴图时规范式是 `mix(min, max, tex.g)`，两端都要带出来
        // （缺省 100 / 400）。只带 max 会让贴图最薄处停在 max 上，
        // 干涉色少走一大段，观感偏「没贴图」。
        if let Some(v) = num(Some(ir), "iridescenceThicknessMinimum") {
            e.iridescence_thickness_min = v.max(0.0);
        }
        // 两者写反（min > max）时按 max 收口：规范要求 min ≤ max，
        // 不纠正的话 mix 会外插出负厚度。
        if e.iridescence_thickness_min > e.iridescence_thickness {
            e.iridescence_thickness_min = e.iridescence_thickness;
        }
    }
    // KHR_materials_sheen：现行规范没有 strength，颜色本身就是强度。
    // sheenColorFactor 逐通道进 `sheen_color`（旧实现塌缩成 max 分量，红绒毛变灰白）；
    // `sheen` 标量取最大分量作总开关。只有 sheenRoughness 没颜色 = 无绒感。
    if let Some(sh) = material.extension_value("KHR_materials_sheen") {
        if let Some(c) = sh.get("sheenColorFactor").and_then(|x| x.as_array()) {
            let arr: Vec<f32> = c
                .iter()
                .filter_map(|x| x.as_f64())
                .map(|x| x as f32)
                .collect();
            if arr.len() == 3 {
                e.sheen = arr.iter().cloned().fold(0.0_f32, f32::max).clamp(0.0, 1.0);
                e.sheen_color = [
                    arr[0].clamp(0.0, 1.0),
                    arr[1].clamp(0.0, 1.0),
                    arr[2].clamp(0.0, 1.0),
                ];
            }
        }
        if let Some(v) = num(Some(sh), "sheenRoughnessFactor") {
            e.sheen_roughness = v.clamp(0.0, 1.0);
        }
    }
}
