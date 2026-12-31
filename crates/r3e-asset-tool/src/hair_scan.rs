//! 毛发贴图自动匹配：扫描 OBJ 同级 / 子目录同名素材并按命名归类。
//!
//! 这里只做「候选推荐」，界面仍允许逐个槽位手动覆盖。

use std::path::{Component, Path, PathBuf};

use super::{HairPart, HairSlot};

/// 标准 Base64（带 `=` 填充），用于把贴图字节嵌进 AIR。
pub(super) fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// 计算贴图相对输出目录的路径（不同盘符时退回绝对路径，统一用 `/`）。
pub(super) fn relative_path_string(file: &Path, base_dir: &Path) -> String {
    let file_abs = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let base_abs = std::fs::canonicalize(base_dir).unwrap_or_else(|_| base_dir.to_path_buf());
    let f: Vec<Component<'_>> = file_abs.components().collect();
    let b: Vec<Component<'_>> = base_abs.components().collect();
    let mut common = 0;
    while common < f.len() && common < b.len() && f[common] == b[common] {
        common += 1;
    }
    if common == 0 {
        return file_abs.display().to_string().replace('\\', "/");
    }
    let mut out = PathBuf::new();
    for _ in common..b.len() {
        out.push("..");
    }
    for part in &f[common..] {
        out.push(part.as_os_str());
    }
    out.display().to_string().replace('\\', "/")
}

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "tga", "bmp", "webp", "dds"];

fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| IMAGE_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
}

fn collect_images(dir: &Path, depth: usize, out: &mut Vec<(usize, PathBuf)>) {
    if out.len() >= 500 || depth > 2 {
        return;
    }
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for path in entries {
        if out.len() >= 500 {
            break;
        }
        if path.is_dir() {
            collect_images(&path, depth + 1, out);
        } else if is_image(&path) {
            out.push((depth, path));
        }
    }
}

fn classify_texture_file(path: &Path) -> Option<HairSlot> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())?
        .to_ascii_lowercase();
    let tokens: Vec<&str> = stem
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    let any = |pred: &dyn Fn(&str) -> bool| tokens.iter().any(|t| pred(t));
    if any(&|t| t.starts_with("normal")) {
        Some(HairSlot::Normal)
    } else if any(&|t| t.starts_with("spec")) {
        Some(HairSlot::Specular)
    } else if any(&|t| t.starts_with("alpha") || t.starts_with("opacity")) {
        Some(HairSlot::Alpha)
    } else if any(&|t| t == "ao" || t.starts_with("occlusion")) {
        Some(HairSlot::Occlusion)
    } else if any(&|t| t.starts_with("depth")) {
        Some(HairSlot::Depth)
    } else if any(&|t| t.starts_with("root")) {
        Some(HairSlot::Root)
    } else if any(&|t| t == "id" || t == "hairid" || t == "strandid") {
        Some(HairSlot::Id)
    } else if any(&|t| {
        matches!(
            t,
            "color" | "colour" | "diffuse" | "albedo" | "basecolor" | "col"
        )
    }) {
        Some(HairSlot::BaseColor)
    } else {
        None
    }
}

/// 只读 PNG 头判断是否带 alpha 通道（color type 4/6）。
fn file_has_alpha_channel(path: &Path) -> bool {
    let Ok(head) = std::fs::read(path) else {
        return false;
    };
    head.len() >= 26 && head[0] == 0x89 && &head[1..4] == b"PNG" && matches!(head[25], 4 | 6)
}

/// 扫描 OBJ 同级 / 子目录贴图并按命名归类；基础色 PNG 自带 alpha 时不再自动填 Alpha。
pub fn autofill_slots(obj: &Path) -> [Option<PathBuf>; 8] {
    let mut out = std::array::from_fn(|_| None);
    let Some(dir) = obj.parent() else {
        return out;
    };
    let mut files = Vec::new();
    collect_images(dir, 0, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (_, file) in files {
        let Some(slot) = classify_texture_file(&file) else {
            continue;
        };
        if out[slot.index()].is_none() {
            out[slot.index()] = Some(file);
        }
    }
    if out[HairSlot::BaseColor.index()]
        .as_deref()
        .is_some_and(file_has_alpha_channel)
    {
        out[HairSlot::Alpha.index()] = None;
    }
    out
}

/// 把自动匹配结果填入部件里仍为空的槽位，返回填充数量。
pub fn apply_autofill(part: &mut HairPart) -> usize {
    let found = autofill_slots(&part.obj);
    let mut filled = 0;
    for slot in HairSlot::ALL {
        let idx = slot.index();
        if part.textures[idx].is_none() {
            if let Some(path) = found[idx].clone() {
                part.textures[idx] = Some(path);
                filled += 1;
            }
        }
    }
    filled
}
