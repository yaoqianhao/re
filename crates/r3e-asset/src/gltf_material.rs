//! glTF 材质/贴图导入（从 gltf_import.rs 拆出）。

use super::*;

/// 从 `texture::Info` 读 `KHR_texture_transform`（typed API）。
///
/// 只覆盖 gltf crate 提供 typed 访问的槽位（baseColor / metallicRoughness /
/// emissive / transmission / thickness）；法线与 AO 的包装器没有 typed 方法，
/// 走 [`uv_transform_of_json`]。
fn uv_transform_of(info: Option<gltf::texture::Info<'_>>) -> r3e_core::UvTransform {
    let Some(transform) = info.and_then(|i| i.texture_transform()) else {
        return r3e_core::UvTransform::IDENTITY;
    };
    r3e_core::UvTransform {
        offset: transform.offset(),
        scale: transform.scale(),
        rotation: transform.rotation(),
    }
    .sanitized()
}

/// 从扩展 JSON 读 `KHR_texture_transform`（法线 / AO / clearcoat / anisotropy 等）。
///
/// `value` 是**贴图槽位级**的扩展表（`normalTexture.extensions`），不是材质级。
fn uv_transform_of_json(value: Option<&serde_json::Value>) -> r3e_core::UvTransform {
    let Some(json) = value else {
        return r3e_core::UvTransform::IDENTITY;
    };
    let read2 = |key: &str, default: [f32; 2]| -> [f32; 2] {
        match json.get(key).and_then(|v| v.as_array()) {
            Some(arr) if arr.len() >= 2 => [
                arr[0].as_f64().unwrap_or(default[0] as f64) as f32,
                arr[1].as_f64().unwrap_or(default[1] as f64) as f32,
            ],
            _ => default,
        }
    };
    r3e_core::UvTransform {
        offset: read2("offset", [0.0, 0.0]),
        scale: read2("scale", [1.0, 1.0]),
        rotation: json.get("rotation").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
    }
    .sanitized()
}

/// 取某个 JSON 扩展里 `key` 贴图槽位的 `extensions.KHR_texture_transform`。
fn slot_transform_of_json(value: Option<&serde_json::Value>, key: &str) -> r3e_core::UvTransform {
    uv_transform_of_json(
        value
            .and_then(|v| v.get(key))
            .and_then(|v| v.get("extensions"))
            .and_then(|v| v.get("KHR_texture_transform")),
    )
}

fn ext_texture_by_json(
    document: &gltf::Document,
    value: Option<&serde_json::Value>,
    key: &str,
    textures: &mut Vec<TextureInfo>,
    decoded: &mut HashMap<usize, u32>,
    buffers: &[Vec<u8>],
    base_dir: &Path,
) -> Option<u32> {
    let idx = value?.get(key)?.get("index")?.as_u64()? as usize;
    let texture = document.textures().nth(idx)?;
    register_texture(textures, decoded, Some(texture), buffers, base_dir)
}

/// 材质 + 贴图。贴图下标以 `AssetEntry::textures` 为准，同一 image 只解码一次。
pub(super) fn import_materials(
    document: &gltf::Document,
    buffers: &[Vec<u8>],
    base_dir: &Path,
) -> (Vec<MaterialInfo>, Vec<TextureInfo>) {
    let mut textures: Vec<TextureInfo> = Vec::new();
    let mut decoded: HashMap<usize, u32> = HashMap::new();
    let mut materials: Vec<MaterialInfo> = Vec::new();

    for material in document.materials() {
        let pbr = material.pbr_metallic_roughness();
        let mut info = MaterialInfo {
            index: material.index().unwrap_or(materials.len()) as u32,
            name: material
                .name()
                .map(|n| n.to_string())
                .unwrap_or_else(|| format!("material{}", materials.len())),
            base_color: pbr.base_color_factor(),
            emissive_factor: [0.0, 0.0, 0.0],
            emissive_texture: None,
            uv_rotation: 0.0,
            slot_uv: [r3e_core::UvTransform::IDENTITY; r3e_core::UV_SLOT_COUNT],
            // B3：逐贴图槽的 `texCoord` 位图，下面登记完贴图后统一填（见 `note_uv_sets`）。
            uv_set_mask: 0,
            metallic: pbr.metallic_factor(),
            roughness: pbr.roughness_factor(),
            double_sided: material.double_sided(),
            // BLEND 必须显式记下：它的透明度常来自贴图 alpha，染色因子恒 1，
            // 只看 `base_color.a` 会漏判成不透明件。
            alpha_blend: matches!(material.alpha_mode(), gltf::material::AlphaMode::Blend),
            unlit: material.unlit(),
            textures: Vec::new(),
            base_color_texture: None,
            normal_texture: None,
            roughness_texture: None,
            roughness_is_packed: false,
            occlusion_texture: None,
            ao_is_packed: false,
            alpha_cutoff: 0.0,
            pbr_extras: parse_pbr_extras(&material),
            ext_transmission_texture: None,
            ext_thickness_texture: None,
            ext_anisotropy_texture: None,
            ext_clearcoat_texture: None,
            ext_clearcoat_roughness_texture: None,
            ext_clearcoat_normal_texture: None,
            ext_specular_texture: None,
            ext_specular_color_texture: None,
            ext_sheen_color_texture: None,
            ext_sheen_roughness_texture: None,
            ext_iridescence_texture: None,
            ext_iridescence_thickness_texture: None,
            ext_diffuse_transmission_texture: None,
            ext_diffuse_transmission_color_texture: None,
            ext_retroreflection_texture: None,
        };

        // glTF 的贴图槽位是显式字段（不像 FBX 靠槽名猜），逐个登记即可。
        // 注意：同一张 image 被多个槽位引用时只解码一次，靠 `decoded` 去重。
        // 法线与 AO 挂在 `material` 上（不在 pbr 子结构里），槽位名按 glTF 规范取。
        //
        // KHR_texture_transform 是**逐贴图槽位**的：同一份材质里法线图可以平铺 3×3
        // 而底色图不动，所以变换必须按槽位存，不能像场景材质那样一份材质一个。
        info.slot_uv[r3e_core::UV_SLOT_BASE_COLOR] = uv_transform_of(pbr.base_color_texture());
        info.slot_uv[r3e_core::UV_SLOT_METALLIC_ROUGHNESS] =
            uv_transform_of(pbr.metallic_roughness_texture());
        // 法线 / AO 的包装器（`NormalTexture` / `OcclusionTexture`）在 gltf crate 里
        // 没有 typed 的 `texture_transform()`，只能读自己那层 `extensions`。
        // 包装器是临时值，`extension_value` 的返回值借用它，必须先落到局部变量。
        let normal_slot = material.normal_texture();
        let occlusion_slot = material.occlusion_texture();
        info.slot_uv[r3e_core::UV_SLOT_NORMAL] = uv_transform_of_json(
            normal_slot
                .as_ref()
                .and_then(|n| n.extension_value("KHR_texture_transform")),
        );
        info.slot_uv[r3e_core::UV_SLOT_OCCLUSION] = uv_transform_of_json(
            occlusion_slot
                .as_ref()
                .and_then(|o| o.extension_value("KHR_texture_transform")),
        );
        let slots: [(&str, Option<u32>); 4] = [
            (
                "BaseColor",
                register_texture(
                    &mut textures,
                    &mut decoded,
                    pbr.base_color_texture().map(|info| info.texture()),
                    buffers,
                    base_dir,
                ),
            ),
            (
                "Normal",
                register_texture(
                    &mut textures,
                    &mut decoded,
                    material.normal_texture().map(|info| info.texture()),
                    buffers,
                    base_dir,
                ),
            ),
            (
                "MetallicRoughness",
                register_texture(
                    &mut textures,
                    &mut decoded,
                    pbr.metallic_roughness_texture().map(|info| info.texture()),
                    buffers,
                    base_dir,
                ),
            ),
            (
                "Occlusion",
                register_texture(
                    &mut textures,
                    &mut decoded,
                    material.occlusion_texture().map(|info| info.texture()),
                    buffers,
                    base_dir,
                ),
            ),
        ];
        for (slot_name, slot) in slots {
            let Some(index) = slot else { continue };
            match slot_name {
                "BaseColor" => info.base_color_texture = Some(index),
                "Normal" => info.normal_texture = Some(index),
                // metallicRoughness 合并图落到粗糙度槽位：粗糙度在 G、金属度在 B
                "MetallicRoughness" => {
                    info.roughness_texture = Some(index);
                    info.roughness_is_packed = true;
                }
                _ => info.occlusion_texture = Some(index),
            }
            if let Some(tex) = textures.get(index as usize) {
                info.textures.push(tex.clone());
            }
        }
        // 自发光：emissiveFactor 强度 + emissiveTexture 贴图。
        // 两者必须同时存在才发光——渲染侧 emissive 强度缺省 0（零迁移）。
        info.emissive_factor = material.emissive_factor();
        let emissive_slot = register_texture(
            &mut textures,
            &mut decoded,
            material.emissive_texture().map(|info| info.texture()),
            buffers,
            base_dir,
        );
        if let Some(index) = emissive_slot {
            info.emissive_texture = Some(index);
            if let Some(tex) = textures.get(index as usize) {
                info.textures.push(tex.clone());
            }
        }
        info.slot_uv[r3e_core::UV_SLOT_EMISSIVE] = uv_transform_of(material.emissive_texture());

        // 扩展贴图：优先用 gltf typed API（transmission/volume），
        // 其余走 extension_value 手动取 texture index。
        info.ext_transmission_texture = material
            .transmission()
            .and_then(|t| t.transmission_texture())
            .and_then(|ti| {
                register_texture(
                    &mut textures,
                    &mut decoded,
                    Some(ti.texture()),
                    buffers,
                    base_dir,
                )
            })
            .or_else(|| {
                ext_texture_by_json(
                    document,
                    material.extension_value("KHR_materials_transmission"),
                    "transmissionTexture",
                    &mut textures,
                    &mut decoded,
                    buffers,
                    base_dir,
                )
            });
        info.ext_thickness_texture = material
            .volume()
            .and_then(|v| v.thickness_texture())
            .and_then(|ti| {
                register_texture(
                    &mut textures,
                    &mut decoded,
                    Some(ti.texture()),
                    buffers,
                    base_dir,
                )
            })
            .or_else(|| {
                ext_texture_by_json(
                    document,
                    material.extension_value("KHR_materials_volume"),
                    "thicknessTexture",
                    &mut textures,
                    &mut decoded,
                    buffers,
                    base_dir,
                )
            });
        info.ext_anisotropy_texture = ext_texture_by_json(
            document,
            material.extension_value("KHR_materials_anisotropy"),
            "anisotropyTexture",
            &mut textures,
            &mut decoded,
            buffers,
            base_dir,
        );
        info.ext_clearcoat_texture = ext_texture_by_json(
            document,
            material.extension_value("KHR_materials_clearcoat"),
            "clearcoatTexture",
            &mut textures,
            &mut decoded,
            buffers,
            base_dir,
        );
        info.ext_clearcoat_roughness_texture = ext_texture_by_json(
            document,
            material.extension_value("KHR_materials_clearcoat"),
            "clearcoatRoughnessTexture",
            &mut textures,
            &mut decoded,
            buffers,
            base_dir,
        );
        info.ext_clearcoat_normal_texture = ext_texture_by_json(
            document,
            material.extension_value("KHR_materials_clearcoat"),
            "clearcoatNormalTexture",
            &mut textures,
            &mut decoded,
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
            .and_then(|ti| {
                register_texture(
                    &mut textures,
                    &mut decoded,
                    Some(ti.texture()),
                    buffers,
                    base_dir,
                )
            })
            .or_else(|| {
                ext_texture_by_json(
                    document,
                    material.extension_value("KHR_materials_specular"),
                    "specularTexture",
                    &mut textures,
                    &mut decoded,
                    buffers,
                    base_dir,
                )
            });
        info.ext_specular_color_texture = specular
            .as_ref()
            .and_then(|s| s.specular_color_texture())
            .and_then(|ti| {
                register_texture(
                    &mut textures,
                    &mut decoded,
                    Some(ti.texture()),
                    buffers,
                    base_dir,
                )
            })
            .or_else(|| {
                ext_texture_by_json(
                    document,
                    material.extension_value("KHR_materials_specular"),
                    "specularColorTexture",
                    &mut textures,
                    &mut decoded,
                    buffers,
                    base_dir,
                )
            });
        let sheen = material.extension_value("KHR_materials_sheen");
        info.ext_sheen_color_texture = ext_texture_by_json(
            document,
            sheen,
            "sheenColorTexture",
            &mut textures,
            &mut decoded,
            buffers,
            base_dir,
        );
        info.ext_sheen_roughness_texture = ext_texture_by_json(
            document,
            sheen,
            "sheenRoughnessTexture",
            &mut textures,
            &mut decoded,
            buffers,
            base_dir,
        );
        let iridescence = material.extension_value("KHR_materials_iridescence");
        info.ext_iridescence_texture = ext_texture_by_json(
            document,
            iridescence,
            "iridescenceTexture",
            &mut textures,
            &mut decoded,
            buffers,
            base_dir,
        );
        info.ext_iridescence_thickness_texture = ext_texture_by_json(
            document,
            iridescence,
            "iridescenceThicknessTexture",
            &mut textures,
            &mut decoded,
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
            &mut textures,
            &mut decoded,
            buffers,
            base_dir,
        );
        info.ext_diffuse_transmission_color_texture = ext_texture_by_json(
            document,
            dt,
            "diffuseTransmissionColorTexture",
            &mut textures,
            &mut decoded,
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
            &mut textures,
            &mut decoded,
            buffers,
            base_dir,
        );
        info.slot_uv[r3e_core::UV_SLOT_RETROREFLECTION] =
            slot_transform_of_json(rr, "retroreflectionTexture");
        // AO 合并：register_texture 按 image_index 去重，ORM 合并图被两个槽位引用时
        // roughness 与 occlusion 会得到相同下标 → shader 可复用那次采样读 R 通道。
        info.ao_is_packed = match (info.roughness_texture, info.occlusion_texture) {
            (Some(r), Some(a)) => r == a && info.roughness_is_packed,
            _ => false,
        };
        // alphaTest：glTF 规范只有 MASK 模式吃 alphaCutoff（缺省 0.5）；
        // OPAQUE / 一律 0。BLEND 也不能开裁剪：它要的是混合而不是硬切，
        // 混合语义由 `alpha_blend` 标志送进半透明段，与 cutoff 互不相干。
        if matches!(material.alpha_mode(), gltf::material::AlphaMode::Mask) {
            info.alpha_cutoff = material.alpha_cutoff().unwrap_or(0.5).clamp(0.0, 1.0);
        }
        // B2：`KHR_materials_pbrSpecularGlossiness` 在导入期转成 metal-rough。
        // 必须放在最后：它会**覆盖** base_color / metallic / roughness 与
        // base_color_texture / roughness_texture，而上面那些槽位是按
        // `pbrMetallicRoughness` 登记的 —— 双写时规范要求以 SG 为准。
        super::gltf_spec_gloss::apply(
            &mut info,
            &material,
            document,
            &mut textures,
            buffers,
            base_dir,
        );
        // B3：逐贴图槽的 `texCoord`。放在最后 —— SG 转换会换掉 base / roughness 槽，
        // 位图必须按**换完之后**的材质状态登记（不过 SG 版没有 texCoord 字段，
        // 这一步实际不影响它）。
        note_uv_sets(&mut info, &material);
        materials.push(info);
    }
    (materials, textures)
}

/// B3：把「哪张贴图用第几套 UV」记成位图（bit i = `UV_SLOT_i` 用 `TEXCOORD_1`）。
///
/// glTF 的 `texCoord` 是**逐贴图**属性：`MultiUVTest` 的 baseColor 用 uv0、
/// emissive 用 uv1，两者在同一个材质里共存。位图下标直接复用 `UV_SLOT_*`
/// 的编号（0..20），shader 侧 `slot_uv_pick(uv0, uv1, mask, slot)` 按同一个
/// 编号取位，两侧不需要第二张对照表。
///
/// **已知未覆盖**：`KHR_texture_transform.texCoord`（用变换对象覆盖贴图自带的
/// texCoord）—— 本仓的 gltf crate 1.4 不暴露该字段，样本里也没有这种组合。
/// 用到时贴图会退回 uv0，属于「少接一种写法」，不会渲错成别的图案。
fn note_uv_sets(info: &mut MaterialInfo, material: &gltf::Material<'_>) {
    let pbr = material.pbr_metallic_roughness();
    // 五张基础贴图的 texCoord 只能各自取 —— gltf 1.4 里 normal / occlusion
    // 是带自己 `tex_coord()` 的包装类型，不共用一个 `Info`。
    let base: [(usize, u32); 5] = [
        (
            r3e_core::UV_SLOT_BASE_COLOR,
            pbr.base_color_texture().map(|t| t.tex_coord()).unwrap_or(0),
        ),
        (
            r3e_core::UV_SLOT_METALLIC_ROUGHNESS,
            pbr.metallic_roughness_texture()
                .map(|t| t.tex_coord())
                .unwrap_or(0),
        ),
        (
            r3e_core::UV_SLOT_NORMAL,
            material
                .normal_texture()
                .map(|t| t.tex_coord())
                .unwrap_or(0),
        ),
        (
            r3e_core::UV_SLOT_OCCLUSION,
            material
                .occlusion_texture()
                .map(|t| t.tex_coord())
                .unwrap_or(0),
        ),
        (
            r3e_core::UV_SLOT_EMISSIVE,
            material
                .emissive_texture()
                .map(|t| t.tex_coord())
                .unwrap_or(0),
        ),
    ];
    // 15 个扩展贴图槽：(槽位, 扩展名, JSON 键)。顺序来自各自的规范，
    // 与 `MaterialInfo` 里那 15 个 `ext_*_texture` 字段一一对应。
    let ext: [(usize, &str, &str); 15] = [
        (
            r3e_core::UV_SLOT_TRANSMISSION,
            "KHR_materials_transmission",
            "transmissionTexture",
        ),
        (
            r3e_core::UV_SLOT_THICKNESS,
            "KHR_materials_volume",
            "thicknessTexture",
        ),
        (
            r3e_core::UV_SLOT_ANISOTROPY,
            "KHR_materials_anisotropy",
            "anisotropyTexture",
        ),
        (
            r3e_core::UV_SLOT_CLEARCOAT,
            "KHR_materials_clearcoat",
            "clearcoatTexture",
        ),
        (
            r3e_core::UV_SLOT_CLEARCOAT_ROUGHNESS,
            "KHR_materials_clearcoat",
            "clearcoatRoughnessTexture",
        ),
        (
            r3e_core::UV_SLOT_CLEARCOAT_NORMAL,
            "KHR_materials_clearcoat",
            "clearcoatNormalTexture",
        ),
        (
            r3e_core::UV_SLOT_SPECULAR,
            "KHR_materials_specular",
            "specularTexture",
        ),
        (
            r3e_core::UV_SLOT_SPECULAR_COLOR,
            "KHR_materials_specular",
            "specularColorTexture",
        ),
        (
            r3e_core::UV_SLOT_SHEEN_COLOR,
            "KHR_materials_sheen",
            "sheenColorTexture",
        ),
        (
            r3e_core::UV_SLOT_SHEEN_ROUGHNESS,
            "KHR_materials_sheen",
            "sheenRoughnessTexture",
        ),
        (
            r3e_core::UV_SLOT_IRIDESCENCE,
            "KHR_materials_iridescence",
            "iridescenceTexture",
        ),
        (
            r3e_core::UV_SLOT_IRIDESCENCE_THICKNESS,
            "KHR_materials_iridescence",
            "iridescenceThicknessTexture",
        ),
        (
            r3e_core::UV_SLOT_DIFFUSE_TRANSMISSION,
            "KHR_materials_diffuse_transmission",
            "diffuseTransmissionTexture",
        ),
        (
            r3e_core::UV_SLOT_DIFFUSE_TRANSMISSION_COLOR,
            "KHR_materials_diffuse_transmission",
            "diffuseTransmissionColorTexture",
        ),
        (
            r3e_core::UV_SLOT_RETROREFLECTION,
            "KHR_materials_retroreflection",
            "retroreflectionTexture",
        ),
    ];
    let mut mark = |slot: usize, set: u32| {
        if set > 0 {
            // 只有两套顶点 UV；`texCoord: 2` 及以上的资产按 uv1 处理并提示。
            if set > 1 {
                log::warn!("glTF: 材质 `{}` 的贴图用了 TEXCOORD_{set}，本仓只有两套 UV，按 TEXCOORD_1 处理", info.name);
            }
            info.uv_set_mask |= 1 << slot;
        }
    };
    for (slot, set) in base {
        mark(slot, set);
    }
    for (slot, ext_name, key) in ext {
        let set = material
            .extension_value(ext_name)
            .and_then(|v| v.get(key))
            .and_then(|v| v.get("texCoord"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        mark(slot, set);
    }
}

/// B2：`gltf_spec_gloss` 的贴图登记入口。
///
/// 与 [`register_texture`] 只差去重方式：那边靠 `decoded`（本次导入内的
/// `image_index → 贴图下标` 表），而兄弟模块拿不到那张表，改成在 `textures`
/// 里按 `element_id` 线性查重。两者等价 —— `register_texture` 写进去的
/// `element_id` 就是 image 下标，同一 image 在表里最多一条。
pub(super) fn register_texture_for_spec_gloss(
    textures: &mut Vec<TextureInfo>,
    texture: gltf::texture::Texture<'_>,
    buffers: &[Vec<u8>],
    base_dir: &Path,
) -> Option<u32> {
    let image_index = texture.source().index() as u32;
    if let Some(existing) = textures.iter().find(|t| t.element_id == image_index) {
        return Some(existing.index);
    }
    let mut local = HashMap::new();
    register_texture(textures, &mut local, Some(texture), buffers, base_dir)
}

/// 把一张 glTF 贴图登记进扁平表（已登记过则复用下标），解码失败返回 `None`。
fn register_texture(
    textures: &mut Vec<TextureInfo>,
    decoded: &mut HashMap<usize, u32>,
    texture: Option<gltf::texture::Texture<'_>>,
    buffers: &[Vec<u8>],
    base_dir: &Path,
) -> Option<u32> {
    let texture = texture?;
    let image_index = texture.source().index();
    if let Some(index) = decoded.get(&image_index) {
        return Some(*index);
    }
    let image = decode_image(&texture.source(), buffers, base_dir)?;
    let index = textures.len() as u32;
    let source_name = match texture.source().source() {
        gltf::image::Source::Uri { uri, .. } => uri.to_string(),
        gltf::image::Source::View { .. } => format!("embedded#{image_index}"),
    };
    textures.push(TextureInfo {
        index,
        element_id: image_index as u32,
        slot: slot_name_of(&texture.source().source()),
        filename: source_name,
        relative_filename: String::new(),
        absolute_filename: String::new(),
        embedded: matches!(texture.source().source(), gltf::image::Source::View { .. }),
        content_bytes: 0,
        has_file: true,
        uv_set: "UV0".to_string(),
        image: Some(image),
    });
    decoded.insert(image_index, index);
    Some(index)
}

/// 只用于日志/元数据的贴图名（真正的用途由 `MaterialInfo` 的槽位字段表达）。
fn slot_name_of(source: &gltf::image::Source<'_>) -> String {
    match source {
        gltf::image::Source::Uri { uri, .. } => uri.to_string(),
        gltf::image::Source::View { .. } => "embedded".to_string(),
    }
}

/// 解码一张 glTF 贴图（bufferView 内嵌或外部文件）。
fn decode_image(
    image_source: &gltf::Image<'_>,
    buffers: &[Vec<u8>],
    base_dir: &Path,
) -> Option<Arc<TextureImage>> {
    let bytes: Vec<u8> = match image_source.source() {
        gltf::image::Source::View { view, mime_type } => {
            let buffer = buffers.get(view.buffer().index())?;
            let start = view.offset();
            let end = start + view.length();
            if end > buffer.len() {
                log::warn!(
                    "glTF: 贴图 bufferView 越界（{start}..{end} / {}）",
                    buffer.len()
                );
                return None;
            }
            log::debug!("glTF: 解码内嵌贴图 {mime_type} {} 字节", view.length());
            buffer[start..end].to_vec()
        }
        gltf::image::Source::Uri { uri, .. } => {
            if uri.starts_with("data:") {
                log::warn!("glTF: base64 data URI 贴图不支持，已跳过");
                return None;
            }
            let file = base_dir.join(uri);
            match std::fs::read(&file) {
                Ok(bytes) => bytes,
                Err(e) => {
                    log::warn!("glTF: 读不到外部贴图 `{}`: {e}", file.display());
                    return None;
                }
            }
        }
    };
    let image = image::load_from_memory(&bytes).ok()?;
    let rgba = image.to_rgba8();
    Some(Arc::new(TextureImage::new(
        rgba.width(),
        rgba.height(),
        rgba.into_raw(),
    )))
}
