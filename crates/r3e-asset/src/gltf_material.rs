//! glTF 材质/贴图导入（从 gltf_import.rs 拆出）。

use super::*;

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
        };

        // glTF 的贴图槽位是显式字段（不像 FBX 靠槽名猜），逐个登记即可。
        // 注意：同一张 image 被多个槽位引用时只解码一次，靠 `decoded` 去重。
        // 法线与 AO 挂在 `material` 上（不在 pbr 子结构里），槽位名按 glTF 规范取。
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
        materials.push(info);
    }
    (materials, textures)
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
