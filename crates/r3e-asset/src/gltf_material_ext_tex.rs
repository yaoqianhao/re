//! 扩展贴图（`KHR_materials_*`）的登记：把每个贴图槽位落成 `AssetEntry::textures`
//! 的下标，并记下该槽位的 `KHR_texture_transform`。
//!
//! 从 `gltf_material.rs` 拆出：那一段有 250 多行、几乎全是「读 JSON → 登记图 →
//! 记变换」的重复形状，留在调用方会把那个文件顶穿 800 行门禁。

use super::*;

/// 登记一份材质的全部扩展贴图槽位（transmission 起、scatter 止）。
///
/// `textures` / `decoded` 是**整个资产共享**的贴图表与去重表：同一张 image 被
/// 多个槽位引用时只解码一次，所以这里必须拿 `&mut`，不能各自持有副本。
pub(super) fn register(
    document: &gltf::Document,
    buffers: &[Vec<u8>],
    base_dir: &Path,
    material: &gltf::Material<'_>,
    info: &mut super::MaterialInfo,
    textures: &mut Vec<TextureInfo>,
    decoded: &mut HashMap<usize, u32>,
) {
    // 扩展贴图：优先用 gltf typed API（transmission/volume），
    // 其余走 extension_value 手动取 texture index。
    info.ext_transmission_texture = material
        .transmission()
        .and_then(|t| t.transmission_texture())
        .and_then(|ti| register_texture(textures, decoded, Some(ti.texture()), buffers, base_dir))
        .or_else(|| {
            ext_texture_by_json(
                document,
                material.extension_value("KHR_materials_transmission"),
                "transmissionTexture",
                textures,
                decoded,
                buffers,
                base_dir,
            )
        });
    info.ext_thickness_texture = material
        .volume()
        .and_then(|v| v.thickness_texture())
        .and_then(|ti| register_texture(textures, decoded, Some(ti.texture()), buffers, base_dir))
        .or_else(|| {
            ext_texture_by_json(
                document,
                material.extension_value("KHR_materials_volume"),
                "thicknessTexture",
                textures,
                decoded,
                buffers,
                base_dir,
            )
        });
    info.ext_anisotropy_texture = ext_texture_by_json(
        document,
        material.extension_value("KHR_materials_anisotropy"),
        "anisotropyTexture",
        textures,
        decoded,
        buffers,
        base_dir,
    );
    info.ext_clearcoat_texture = ext_texture_by_json(
        document,
        material.extension_value("KHR_materials_clearcoat"),
        "clearcoatTexture",
        textures,
        decoded,
        buffers,
        base_dir,
    );
    info.ext_clearcoat_roughness_texture = ext_texture_by_json(
        document,
        material.extension_value("KHR_materials_clearcoat"),
        "clearcoatRoughnessTexture",
        textures,
        decoded,
        buffers,
        base_dir,
    );
    info.ext_clearcoat_normal_texture = ext_texture_by_json(
        document,
        material.extension_value("KHR_materials_clearcoat"),
        "clearcoatNormalTexture",
        textures,
        decoded,
        buffers,
        base_dir,
    );
    // 扩展贴图槽位的逐贴图变换。transmission / thickness 走 typed API，
    // clearcoat 只有 JSON（gltf crate 不认该扩展的 typed 结构）。
    info.slot_uv[r3e_core::UV_SLOT_TRANSMISSION] = uv_transform_of(
        material
            .transmission()
            .and_then(|t| t.transmission_texture()),
    );
    info.slot_uv[r3e_core::UV_SLOT_THICKNESS] =
        uv_transform_of(material.volume().and_then(|v| v.thickness_texture()));
    info.slot_uv[r3e_core::UV_SLOT_CLEARCOAT] = slot_transform_of_json(
        material.extension_value("KHR_materials_clearcoat"),
        "clearcoatTexture",
    );
    info.slot_uv[r3e_core::UV_SLOT_CLEARCOAT_ROUGHNESS] = slot_transform_of_json(
        material.extension_value("KHR_materials_clearcoat"),
        "clearcoatRoughnessTexture",
    );
    info.slot_uv[r3e_core::UV_SLOT_CLEARCOAT_NORMAL] = slot_transform_of_json(
        material.extension_value("KHR_materials_clearcoat"),
        "clearcoatNormalTexture",
    );

    // ---- P1-B 剩余三类：specular / sheen / iridescence 的贴图 ----
    // specular 是 glTF crate 唯一给了 typed 结构的（feature 已开），走 typed；
    // sheen / iridescence 没有 typed 结构，读原始 JSON。
    //
    // 三者的「成对贴图」在真实资产里常常指向不同 image（SpecularTest 的
    // specularTexture / specularColorTexture 就是两张），所以每张各占一个槽，
    // 不能用「一张图两通道」的写法合并。
    let specular = material.specular();
    info.ext_specular_texture = specular
        .as_ref()
        .and_then(|s| s.specular_texture())
        .and_then(|ti| register_texture(textures, decoded, Some(ti.texture()), buffers, base_dir))
        .or_else(|| {
            ext_texture_by_json(
                document,
                material.extension_value("KHR_materials_specular"),
                "specularTexture",
                textures,
                decoded,
                buffers,
                base_dir,
            )
        });
    info.ext_specular_color_texture = specular
        .as_ref()
        .and_then(|s| s.specular_color_texture())
        .and_then(|ti| register_texture(textures, decoded, Some(ti.texture()), buffers, base_dir))
        .or_else(|| {
            ext_texture_by_json(
                document,
                material.extension_value("KHR_materials_specular"),
                "specularColorTexture",
                textures,
                decoded,
                buffers,
                base_dir,
            )
        });
    let sheen = material.extension_value("KHR_materials_sheen");
    info.ext_sheen_color_texture = ext_texture_by_json(
        document,
        sheen,
        "sheenColorTexture",
        textures,
        decoded,
        buffers,
        base_dir,
    );
    info.ext_sheen_roughness_texture = ext_texture_by_json(
        document,
        sheen,
        "sheenRoughnessTexture",
        textures,
        decoded,
        buffers,
        base_dir,
    );
    let iridescence = material.extension_value("KHR_materials_iridescence");
    info.ext_iridescence_texture = ext_texture_by_json(
        document,
        iridescence,
        "iridescenceTexture",
        textures,
        decoded,
        buffers,
        base_dir,
    );
    info.ext_iridescence_thickness_texture = ext_texture_by_json(
        document,
        iridescence,
        "iridescenceThicknessTexture",
        textures,
        decoded,
        buffers,
        base_dir,
    );
    info.slot_uv[r3e_core::UV_SLOT_ANISOTROPY] = slot_transform_of_json(
        material.extension_value("KHR_materials_anisotropy"),
        "anisotropyTexture",
    );
    info.slot_uv[r3e_core::UV_SLOT_SPECULAR] =
        uv_transform_of(specular.as_ref().and_then(|s| s.specular_texture()));
    info.slot_uv[r3e_core::UV_SLOT_SPECULAR_COLOR] =
        uv_transform_of(specular.as_ref().and_then(|s| s.specular_color_texture()));
    info.slot_uv[r3e_core::UV_SLOT_SHEEN_COLOR] =
        slot_transform_of_json(sheen, "sheenColorTexture");
    info.slot_uv[r3e_core::UV_SLOT_SHEEN_ROUGHNESS] =
        slot_transform_of_json(sheen, "sheenRoughnessTexture");
    info.slot_uv[r3e_core::UV_SLOT_IRIDESCENCE] =
        slot_transform_of_json(iridescence, "iridescenceTexture");
    info.slot_uv[r3e_core::UV_SLOT_IRIDESCENCE_THICKNESS] =
        slot_transform_of_json(iridescence, "iridescenceThicknessTexture");
    // KHR_materials_diffuse_transmission：两张贴图各自可挂，语义不同 ——
    // 强度图取 **A 通道**（不是 .r），颜色图取 RGB。gltf 1.4 没有这两项的
    // typed API，只能读扩展原始 JSON。
    let dt = material.extension_value("KHR_materials_diffuse_transmission");
    info.ext_diffuse_transmission_texture = ext_texture_by_json(
        document,
        dt,
        "diffuseTransmissionTexture",
        textures,
        decoded,
        buffers,
        base_dir,
    );
    info.ext_diffuse_transmission_color_texture = ext_texture_by_json(
        document,
        dt,
        "diffuseTransmissionColorTexture",
        textures,
        decoded,
        buffers,
        base_dir,
    );
    info.slot_uv[r3e_core::UV_SLOT_DIFFUSE_TRANSMISSION] =
        slot_transform_of_json(dt, "diffuseTransmissionTexture");
    info.slot_uv[r3e_core::UV_SLOT_DIFFUSE_TRANSMISSION_COLOR] =
        slot_transform_of_json(dt, "diffuseTransmissionColorTexture");
    // B2：`KHR_materials_retroreflection` 的强度图。通道是 **.r**（与漫透射
    // 强度图的 .a 不同）——`material_info.glsl:351` 写的是 `texture(...).r`。
    let rr = material.extension_value("KHR_materials_retroreflection");
    info.ext_retroreflection_texture = ext_texture_by_json(
        document,
        rr,
        "retroreflectionTexture",
        textures,
        decoded,
        buffers,
        base_dir,
    );
    info.slot_uv[r3e_core::UV_SLOT_RETROREFLECTION] =
        slot_transform_of_json(rr, "retroreflectionTexture");

    // B4：`KHR_materials_scatter` 的两张图。强度图取 **A 通道**（与漫透射
    // 强度图同通道，语义都是「与 factor 相乘的比例」），颜色图取 RGB 且是
    // sRGB 颜色图（`multiscatterColorTexture` 定义的就是颜色）。
    let sc = material.extension_value("KHR_materials_scatter");
    info.ext_scatter_strength_texture = ext_texture_by_json(
        document,
        sc,
        "scatterStrengthTexture",
        textures,
        decoded,
        buffers,
        base_dir,
    );
    info.ext_multiscatter_color_texture = ext_texture_by_json(
        document,
        sc,
        "multiscatterColorTexture",
        textures,
        decoded,
        buffers,
        base_dir,
    );
    info.slot_uv[r3e_core::UV_SLOT_SCATTER_STRENGTH] =
        slot_transform_of_json(sc, "scatterStrengthTexture");
    info.slot_uv[r3e_core::UV_SLOT_MULTISCATTER_COLOR] =
        slot_transform_of_json(sc, "multiscatterColorTexture");
}
