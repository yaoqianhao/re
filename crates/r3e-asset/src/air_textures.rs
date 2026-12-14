//! AIR 的贴图重建（从 `air_import.rs` 拆出）。
//!
//! 拆出来的理由只有一条：`air_import.rs` 已经贴着 `lint-size` 的 800 行上限
//! （登记在 `xtask/size_debt.json` 里的债务 1234 行），而 B-1 要给
//! `TextureInfo` 补一个 `ktx2` 字段 —— 再往里塞一行就顶破门禁。
//!
//! 行为与拆分前**逐句相同**：先吃 AIR 内嵌 base64，再按 `source_path` 去源文件旁找，
//! 找不到就记一条 debug 并让渲染层回退纯色。

use std::path::Path;
use std::sync::Arc;

use r3e_core::mesh::TextureImage;

use crate::air_import::{decode_base64, AirDoc};
use crate::fbx_extract::decode_image_bytes;
use crate::TextureInfo;

pub(crate) fn convert_textures(doc: &AirDoc, base_dir: Option<&Path>) -> Vec<TextureInfo> {
    let mut out = Vec::with_capacity(doc.textures.len());
    for texture in &doc.textures {
        // 1) 随 AIR 内嵌的 base64 优先；2) 否则按 source_path 去源文件旁找。
        let embedded_bytes = texture
            .data_base64
            .as_deref()
            .and_then(|encoded| decode_base64(encoded).ok());
        let mut image: Option<Arc<TextureImage>> = embedded_bytes
            .as_deref()
            .and_then(|bytes| decode_image_bytes(bytes, Some(&texture.name)));
        if image.is_none() {
            if let (Some(dir), Some(relative)) = (base_dir, texture.source_path.as_deref()) {
                let candidate = resolve_relative(dir, relative);
                if candidate.is_file() {
                    match std::fs::read(&candidate) {
                        Ok(bytes) => {
                            image = decode_image_bytes(&bytes, Some(&texture.name));
                        }
                        Err(err) => {
                            log::debug!("AIR: 读外部贴图 `{}` 失败：{err}", candidate.display())
                        }
                    }
                }
            }
        }
        if image.is_none() {
            log::debug!(
                "AIR: 贴图 `{}` 无可用像素（embedded={}, 携带={}），回退纯色",
                texture.name,
                texture.embedded,
                texture.data_base64.is_some()
            );
        }

        out.push(TextureInfo {
            index: texture.index,
            // AIR 没有 ufbx 意义上的元素 id，用贴图下标充当，跨材质去重语义不变。
            element_id: texture.index,
            slot: texture.slot.clone(),
            filename: texture.name.clone(),
            relative_filename: texture.source_path.clone().unwrap_or_default(),
            absolute_filename: texture
                .source_path
                .as_deref()
                .and_then(|relative| base_dir.map(|dir| resolve_relative(dir, relative)))
                .map(|path| path.display().to_string())
                .unwrap_or_default(),
            embedded: texture.embedded,
            content_bytes: embedded_bytes
                .as_ref()
                .map(|bytes| bytes.len())
                .unwrap_or(texture.bytes as usize),
            has_file: texture.embedded || texture.source_path.is_some(),
            uv_set: "UV0".to_string(),
            image,
            ktx2: None,
        });
    }
    out
}

fn resolve_relative(dir: &Path, relative: &str) -> std::path::PathBuf {
    // `Path::join` 本就「绝对路径直接替换 base」，与原先手写的是否绝对判断等价。
    dir.join(relative.replace('\\', "/"))
}
