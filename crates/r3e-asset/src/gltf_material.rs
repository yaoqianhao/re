//! glTF 材质/贴图导入（从 gltf_import.rs 拆出）。

use super::*;

#[path = "gltf_material_ext_tex.rs"]
mod ext_tex;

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
            // 逐贴图 `wrapS/wrapT` 与 `magFilter/minFilter`，同样在登记完贴图后统一填
            // （见 `note_sampler_modes`）。
            wrap_modes: [r3e_core::texture_wrap::WRAP_UNDECLARED; r3e_core::UV_SLOT_COUNT],
            filter_modes: [r3e_core::texture_filter::FILTER_UNDECLARED; r3e_core::UV_SLOT_COUNT],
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
            // 两个标量包装器字段在下面按 `normal_slot` / `occlusion_slot` 读。
            normal_scale: None,
            occlusion_strength: None,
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
            ext_scatter_strength_texture: None,
            ext_multiscatter_color_texture: None,
            hair: parse_hair_profile(&material),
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
        // 法线 XY 缩放与 AO 强度：两个**标量包装器字段**，此前一直被静默忽略。
        // gltf crate 已经把规范缺省（1.0）填好并返回裸 `f32`，所以这里的 `Option`
        // 表达的是「该包装器属性是否存在」，而不是「是否显式声明了值」：
        // 没有 `normalTexture` → `None`，有 → `Some(1.0)`。
        // 装配点把 `None` 归一成 1.0，于是「不存在」与「存在且为缺省」都逐位等价。
        info.normal_scale = normal_slot.as_ref().map(|n| n.scale());
        info.occlusion_strength = occlusion_slot.as_ref().map(|o| o.strength());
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

        // 扩展贴图槽位（transmission 起到 scatter 止）全部在子模块里登记 ——
        // 那一段是 250 行的重复形状，留在这里会把本文件顶穿行数门禁。
        ext_tex::register(
            document,
            buffers,
            base_dir,
            &material,
            &mut info,
            &mut textures,
            &mut decoded,
        );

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
        note_sampler_modes(document, &mut info, &material);
        materials.push(info);
    }
    (materials, textures)
}

/// H0：从 glTF 材质显式读取毛发契约（`extensions.NH_hair` 或 `extras.hair`）。
///
/// 支持 `true`（用默认发卡参数）或参数对象；不靠名字猜，未声明即 `None`。
fn parse_hair_profile(material: &gltf::Material<'_>) -> Option<r3e_core::hair::HairProfile> {
    let from_value = |value: &serde_json::Value| -> Option<r3e_core::hair::HairProfile> {
        if value.as_bool() == Some(true) {
            return Some(r3e_core::hair::HairProfile::card());
        }
        serde_json::from_value::<r3e_core::hair::HairProfile>(value.clone())
            .ok()
            .map(|p| p.sanitized())
    };
    if let Some(value) = material.extension_value("NH_hair") {
        if let Some(profile) = from_value(value) {
            return Some(profile);
        }
    }
    let extras = serde_json::to_value(material.extras()).ok()?;
    extras.get("hair").and_then(from_value)
}

/// B3：把「哪张贴图用第几套 UV」记成位图（bit i = `UV_SLOT_i` 用 `TEXCOORD_1`）。
///
/// 17 个扩展贴图槽：(槽位, 扩展名, JSON 键)。
///
/// `texCoord` 与 `wrapS/wrapT` 都是逐贴图属性，两张表共用这一份清单，
/// 顺序与各自规范一致（与 `MaterialInfo` 的 17 个 `ext_*_texture` 字段同序）。
const EXT_TEXTURE_SLOTS: [(usize, &str, &str); 17] = [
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
    // B4：散射的两张图各自可挂，`texCoord` 也各自独立。
    (
        r3e_core::UV_SLOT_SCATTER_STRENGTH,
        "KHR_materials_scatter",
        "scatterStrengthTexture",
    ),
    (
        r3e_core::UV_SLOT_MULTISCATTER_COLOR,
        "KHR_materials_scatter",
        "multiscatterColorTexture",
    ),
];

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
    let ext: &[(usize, &str, &str)] = &EXT_TEXTURE_SLOTS;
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
    for &(slot, ext_name, key) in ext {
        let set = material
            .extension_value(ext_name)
            .and_then(|v| v.get(key))
            .and_then(|v| v.get("texCoord"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        mark(slot, set);
    }
}

/// 一张 glTF 贴图的采样器状态槽位值：`(wrap, filter)`。
///
/// 贴图没有 `sampler` 时两个都返回「未声明」：规范缺省虽然是 `REPEAT` +
/// `LINEAR/LINEAR_MIPMAP_LINEAR`，但「没写」必须与「写了缺省」区分开 ——
/// 渲染层只对**显式声明**的槽位切到新采样路径，未声明的沿用历史采样器，
/// 旧画面才不会迁移。
///
/// `magFilter` / `minFilter` 各自独立可选（规范允许只写一个），缺的那一半取
/// 规范缺省；两个都没写 = 这个采样器没有 filter 声明，仍记「未声明」。
fn sampler_modes_of(texture: gltf::texture::Texture<'_>) -> (u8, u8) {
    use r3e_core::texture_filter::{filter_id, MagFilter, MinFilter};
    let sampler = texture.sampler();
    if sampler.index().is_none() {
        return (
            r3e_core::texture_wrap::WRAP_UNDECLARED,
            r3e_core::texture_filter::FILTER_UNDECLARED,
        );
    }
    let wrap = {
        use gltf::texture::WrappingMode;
        let axis = |mode: WrappingMode| match mode {
            WrappingMode::Repeat => r3e_core::texture_wrap::WrapAxis::Repeat,
            WrappingMode::ClampToEdge => r3e_core::texture_wrap::WrapAxis::ClampToEdge,
            WrappingMode::MirroredRepeat => r3e_core::texture_wrap::WrapAxis::MirroredRepeat,
        };
        r3e_core::texture_wrap::wrap_id(axis(sampler.wrap_s()), axis(sampler.wrap_t()))
    };
    let filter = match (sampler.mag_filter(), sampler.min_filter()) {
        (None, None) => r3e_core::texture_filter::FILTER_UNDECLARED,
        (mag, min) => {
            let mag = mag
                .and_then(|f| MagFilter::from_gltf(f.as_gl_enum()))
                .unwrap_or(MagFilter::Linear);
            let min = min
                .and_then(|f| MinFilter::from_gltf(f.as_gl_enum()))
                .unwrap_or(MinFilter::LinearMipmapLinear);
            filter_id(mag, min)
        }
    };
    (wrap, filter)
}

/// 逐贴图采样器状态：`wrapS/wrapT` 与 `magFilter/minFilter`
/// （`textureInfo.sampler → samplers[i]`）。
///
/// 与 [`note_uv_sets`] 同形状：采样器挂在**每张贴图**上，同一个材质里
/// baseColor 可以是 `CLAMP_TO_EDGE`、metallicRoughness 是 `REPEAT`
/// （`ChronographWatch` 的表带、`PlaysetLightTest` 都是这样），只能逐槽记；
/// 过滤模式同理（有的资产 baseColor 用 `NEAREST`、AO 用带 mipmap 的线性）。
/// 扩展贴图没有 typed 包装，沿用同一份 [`EXT_TEXTURE_SLOTS`] 清单走 JSON。
fn note_sampler_modes(
    document: &gltf::Document,
    info: &mut MaterialInfo,
    material: &gltf::Material<'_>,
) {
    let pbr = material.pbr_metallic_roughness();
    let base: [(usize, Option<gltf::texture::Texture<'_>>); 5] = [
        (
            r3e_core::UV_SLOT_BASE_COLOR,
            pbr.base_color_texture().map(|t| t.texture()),
        ),
        (
            r3e_core::UV_SLOT_METALLIC_ROUGHNESS,
            pbr.metallic_roughness_texture().map(|t| t.texture()),
        ),
        (
            r3e_core::UV_SLOT_NORMAL,
            material.normal_texture().map(|t| t.texture()),
        ),
        (
            r3e_core::UV_SLOT_OCCLUSION,
            material.occlusion_texture().map(|t| t.texture()),
        ),
        (
            r3e_core::UV_SLOT_EMISSIVE,
            material.emissive_texture().map(|t| t.texture()),
        ),
    ];
    for (slot, texture) in base {
        if let Some(texture) = texture {
            let (wrap, filter) = sampler_modes_of(texture);
            info.wrap_modes[slot] = wrap;
            info.filter_modes[slot] = filter;
        }
    }
    for &(slot, ext_name, key) in &EXT_TEXTURE_SLOTS {
        let texture = material
            .extension_value(ext_name)
            .and_then(|v| v.get(key))
            .and_then(|v| v.get("index"))
            .and_then(|v| v.as_u64())
            .and_then(|idx| document.textures().nth(idx as usize));
        if let Some(texture) = texture {
            let (wrap, filter) = sampler_modes_of(texture);
            info.wrap_modes[slot] = wrap;
            info.filter_modes[slot] = filter;
        }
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
        image: Some(image.image),
        ktx2: image.ktx2,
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

/// 解出来的一张图：RGBA8 是永远有的（历史路径），KTX2 容器字节只在源真是 KTX2 时带。
///
/// 两者一起返回而不是分两次读文件：解 KTX2 与「留字节给块直传」用的是同一份
/// `Vec<u8>`，分两趟就是白读一次盘。
pub(super) struct DecodedImage {
    pub image: Arc<TextureImage>,
    pub ktx2: Option<Arc<[u8]>>,
}

/// 解码一张 glTF 贴图（bufferView 内嵌或外部文件）。
fn decode_image(
    image_source: &gltf::Image<'_>,
    buffers: &[Vec<u8>],
    base_dir: &Path,
) -> Option<DecodedImage> {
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
            // uri 是 URI 引用（`glTF%20Logo%20With%20Spaces.png`），先解百分号转义
            let file = crate::gltf_data_uri::resolve_uri(base_dir, uri);
            match std::fs::read(&file) {
                Ok(bytes) => bytes,
                Err(e) => {
                    log::warn!("glTF: 读不到外部贴图 `{}`: {e}", file.display());
                    return None;
                }
            }
        }
    };
    // `KHR_texture_basisu`：KTX2 容器 `image` crate 认不出来（它没有 ktx2 解码器），
    // 所以按**魔数**先分流。这一条同时覆盖内嵌 bufferView（没有扩展名可看）与外部文件。
    if crate::gltf_ktx2::is_ktx2(&bytes) {
        // B-1：容器字节留给块直传（BC7）。`Arc::from(&[u8])` 是一次拷贝，
        // 比「留着 Vec 再判一次长度」少一次分支，也让 `TextureInfo` 保持 `Clone`。
        let container: Arc<[u8]> = Arc::from(bytes.as_slice());
        return match crate::gltf_ktx2::decode(&bytes) {
            Ok(image) => Some(DecodedImage {
                image,
                ktx2: Some(container),
            }),
            Err(err) => {
                log::warn!("glTF: 贴图 KTX2 解码失败，该槽按缺省处理: {err}");
                None
            }
        };
    }
    let image = image::load_from_memory(&bytes).ok()?;
    let rgba = image.to_rgba8();
    Some(DecodedImage {
        image: Arc::new(TextureImage::new(
            rgba.width(),
            rgba.height(),
            rgba.into_raw(),
        )),
        ktx2: None,
    })
}
