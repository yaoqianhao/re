//! 女性基座（Tifa）脸部/头部默认素肤贴图：去掉原贴图上画死的眉毛与头发痕迹。
//!
//! 男性基座的脸皮用 `YangFaceD_nohair`，默认没有眉毛/头发痕迹；女性基座
//! `Tifa_Head_D_wrapped`（`flat_Tifa Face` 与 `flat_Tifa EyeSocket` 共用）和
//! `Tifa_D_Head` 的贴图则把眉毛、刘海、鬓角和后脑头发都画死在像素里。
//!
//! 这里**原地换掉原 image 的 bufferView**（不新增 texture / 不改材质里的 image 索引），
//! 这样 `import_path` 解析出的 `mesh.materials[*].base_color_texture` 与预览/导出都
//! 指向同一张清洗后的素肤图，不会出现「预览/导出仍读旧图」的分叉。

use nh_core::Result;
use serde_json::json;

use crate::glb::GlbFile;
use crate::lash_write::push_blob_view;

pub const FACE_SOURCE_IMAGE: &str = "Tifa_Head_D_wrapped";
pub const HEAD_SOURCE_IMAGE: &str = "Tifa_D_Head";
pub const FACE_IMAGE_NAME: &str = "nh_tifa_face_clean";
pub const HEAD_IMAGE_NAME: &str = "nh_tifa_head_clean";

const FACE_PNG: &[u8] = include_bytes!("../assets/tifa_face_clean.png");
const HEAD_PNG: &[u8] = include_bytes!("../assets/tifa_head_clean.png");

/// 本次替换改到的材质（按引用旧底图的材质列）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TifaCleanReport {
    pub face_materials: Vec<usize>,
    pub head_materials: Vec<usize>,
}

impl TifaCleanReport {
    pub fn applied(&self) -> bool {
        !self.face_materials.is_empty() || !self.head_materials.is_empty()
    }

    pub fn summary(&self) -> String {
        format!(
            "女性基座素肤贴图：脸 {} 槽，头 {} 槽",
            self.face_materials.len(),
            self.head_materials.len()
        )
    }
}

/// 把 `Tifa_Head_D_wrapped` / `Tifa_D_Head` 两张底图原地换成内置素肤贴图。
///
/// 找不到对应底图时返回空回执，不报错——其它 Tifa 资产可能不带这两张图。
pub fn apply_clean_tifa_skin(glb: &mut GlbFile) -> Result<TifaCleanReport> {
    let mut report = TifaCleanReport::default();
    let images = glb.json["images"].as_array().cloned().unwrap_or_default();

    // (旧 image 下标, 新图名, PNG, 是否脸图)
    let mut jobs: Vec<(usize, &'static str, &'static [u8], bool)> = Vec::new();
    for (index, image) in images.iter().enumerate() {
        let Some(name) = image["name"].as_str() else {
            continue;
        };
        let job = if name == FACE_SOURCE_IMAGE {
            Some((FACE_IMAGE_NAME, FACE_PNG, true))
        } else if name == HEAD_SOURCE_IMAGE {
            Some((HEAD_IMAGE_NAME, HEAD_PNG, false))
        } else {
            None
        };
        if let Some((label, png, is_face)) = job {
            jobs.push((index, label, png, is_face));
        }
    }
    if jobs.is_empty() {
        return Ok(report);
    }

    for (image_index, label, png, is_face) in jobs {
        // 先统计有哪些材质底图引用这张旧 image（Face 与 EyeSocket 共用同一张）。
        let mut referenced: Vec<usize> = Vec::new();
        for (material_index, material) in glb.json["materials"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let Some(texture) =
                material["pbrMetallicRoughness"]["baseColorTexture"]["index"].as_u64()
            else {
                continue;
            };
            let source = glb.json["textures"]
                .get(texture as usize)
                .and_then(|t| t["source"].as_u64());
            if source == Some(image_index as u64) {
                referenced.push(material_index);
            }
        }
        let view = push_blob_view(&mut glb.json, &mut glb.bin, png);
        let Some(image) = glb.json["images"]
            .get_mut(image_index)
            .and_then(|v| v.as_object_mut())
        else {
            continue;
        };
        image.insert("name".to_string(), json!(label));
        image.insert("mimeType".to_string(), json!("image/png"));
        image.insert("bufferView".to_string(), json!(view));
        image.insert(
            "extras".to_string(),
            json!({ "generator": "neohuman::nh-io tifa_clean" }),
        );
        if is_face {
            report.face_materials.extend(referenced);
        } else {
            report.head_materials.extend(referenced);
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn replaces_tifa_face_and_head_images_in_place() {
        let mut glb = GlbFile {
            json: json!({
                "asset": { "version": "2.0" },
                "materials": [
                    { "name": "flat_Tifa Body", "pbrMetallicRoughness": { "baseColorTexture": { "index": 2 } } },
                    { "name": "flat_Tifa Face", "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } },
                    { "name": "flat_Tifa Head", "pbrMetallicRoughness": { "baseColorTexture": { "index": 3 } } },
                    { "name": "flat_Tifa EyeSocket", "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } }
                ],
                "textures": [
                    { "source": 0, "sampler": 1 },
                    { "source": 0, "sampler": 1 },
                    { "source": 1, "sampler": 1 },
                    { "source": 2, "sampler": 1 }
                ],
                "samplers": [{}, {}],
                "images": [
                    { "name": "Tifa_Head_D_wrapped", "mimeType": "image/png", "bufferView": 0 },
                    { "name": "Tifa_D_Torso", "mimeType": "image/png", "bufferView": 0 },
                    { "name": "Tifa_D_Head", "mimeType": "image/png", "bufferView": 0 }
                ],
                "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 1 }],
                "buffers": [{ "byteLength": 1 }]
            }),
            bin: vec![0],
            version: 2,
        };
        let report = apply_clean_tifa_skin(&mut glb).expect("应用素肤");
        assert_eq!(
            report.face_materials,
            vec![1, 3],
            "Face 与 EyeSocket 要一起覆盖"
        );
        assert_eq!(report.head_materials, vec![2]);
        // 材质与纹理索引不动，只原地换掉 image 的 bufferView 并改名。
        assert_eq!(
            glb.json["materials"][1]["pbrMetallicRoughness"]["baseColorTexture"]["index"],
            0
        );
        assert_eq!(
            glb.json["materials"][3]["pbrMetallicRoughness"]["baseColorTexture"]["index"],
            0
        );
        assert_eq!(glb.json["images"][0]["name"], FACE_IMAGE_NAME);
        assert_eq!(glb.json["images"][2]["name"], HEAD_IMAGE_NAME);
        assert_ne!(
            glb.json["images"][0]["bufferView"], 0,
            "要换到新追加的 PNG 数据"
        );
        assert_ne!(glb.json["images"][2]["bufferView"], 0);
        assert_eq!(
            glb.json["images"][1]["name"], "Tifa_D_Torso",
            "Body 底图不被误改"
        );
        assert_eq!(glb.json["images"][1]["bufferView"], 0);
        // 二次应用幂等
        let again = apply_clean_tifa_skin(&mut glb).expect("重复应用");
        assert!(!again.applied());
    }
}
