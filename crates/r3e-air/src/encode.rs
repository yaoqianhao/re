//! AIRB 编码、AIR JSON/AIRB 写出与回读自检。

use std::path::{Path, PathBuf};

use crate::*;

pub struct Encoded {
    pub bytes: Vec<u8>,
    pub meta: AirbMeta,
}

/// 把 AIR 文档编码成 AIRB。
pub fn encode(doc: &AirDoc) -> Encoded {
    let mut head = doc.clone();
    let mut blob: Vec<u8> = Vec::new();
    let mut spans: Vec<MeshSpans> = Vec::with_capacity(head.meshes.len());

    for (i, mesh) in head.meshes.iter_mut().enumerate() {
        let src = &doc.meshes[i];
        let span = MeshSpans {
            positions: push_f32x3(&mut blob, &src.positions),
            normals: push_f32x3(&mut blob, &src.normals),
            uvs: push_f32x2(&mut blob, &src.uvs),
            indices: push_u32(&mut blob, &src.indices),
            joints: push_u16x4(&mut blob, &src.joints),
            weights: push_f32x4(&mut blob, &src.weights),
        };
        // 几何已经在 blob 里了，JSON 头不要再带一份。
        mesh.positions.clear();
        mesh.normals.clear();
        mesh.uvs.clear();
        mesh.indices.clear();
        mesh.joints.clear();
        mesh.weights.clear();
        spans.push(span);
    }

    let meta = AirbMeta {
        format: AIRB_FORMAT_TAG.to_string(),
        airb_version: AIRB_VERSION,
        blob_bytes: blob.len() as u64,
        meshes: spans,
        air: head,
    };
    let meta_bytes = serde_json::to_vec(&meta).unwrap_or_default();

    let mut out = Vec::with_capacity(AIRB_HEADER_LEN + meta_bytes.len() + blob.len());
    out.extend_from_slice(&AIRB_MAGIC);
    out.extend_from_slice(&AIRB_VERSION.to_le_bytes());
    out.extend_from_slice(&(meta_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&(blob.len() as u64).to_le_bytes());
    out.extend_from_slice(&meta_bytes);
    out.extend_from_slice(&blob);

    Encoded { bytes: out, meta }
}

// ---------------------------------------------------------------------------
// blob 写入
// ---------------------------------------------------------------------------

fn align4(blob: &mut Vec<u8>) {
    while blob.len() % 4 != 0 {
        blob.push(0);
    }
}

fn push_f32x3(blob: &mut Vec<u8>, values: &[[f32; 3]]) -> Span {
    align4(blob);
    let offset = blob.len() as u32;
    for v in values {
        for c in v {
            blob.extend_from_slice(&c.to_le_bytes());
        }
    }
    Span {
        offset,
        count: values.len() as u32,
    }
}

fn push_f32x2(blob: &mut Vec<u8>, values: &[[f32; 2]]) -> Span {
    align4(blob);
    let offset = blob.len() as u32;
    for v in values {
        for c in v {
            blob.extend_from_slice(&c.to_le_bytes());
        }
    }
    Span {
        offset,
        count: values.len() as u32,
    }
}

fn push_f32x4(blob: &mut Vec<u8>, values: &[[f32; 4]]) -> Span {
    align4(blob);
    let offset = blob.len() as u32;
    for v in values {
        for c in v {
            blob.extend_from_slice(&c.to_le_bytes());
        }
    }
    Span {
        offset,
        count: values.len() as u32,
    }
}

fn push_u16x4(blob: &mut Vec<u8>, values: &[[u16; 4]]) -> Span {
    align4(blob);
    let offset = blob.len() as u32;
    for v in values {
        for c in v {
            blob.extend_from_slice(&c.to_le_bytes());
        }
    }
    Span {
        offset,
        count: values.len() as u32,
    }
}

fn push_u32(blob: &mut Vec<u8>, values: &[u32]) -> Span {
    align4(blob);
    let offset = blob.len() as u32;
    for v in values {
        blob.extend_from_slice(&v.to_le_bytes());
    }
    Span {
        offset,
        count: values.len() as u32,
    }
}

// ---------------------------------------------------------------------------
// AIR 写出：编码 + 回读自检 + 落盘（引擎与工具唯一写入口）
// ---------------------------------------------------------------------------

/// 编码 AIRB 并回读自检，返回可直接落盘的字节。
pub fn encode_bin(doc: &AirDoc) -> Result<Vec<u8>, String> {
    let encoded = encode(doc);
    let check = decode_airb(&encoded.bytes)
        .map_err(|err| format!("AIRB 自检失败（不会写出坏文件）：{err}"))?;
    verify(doc, &check)?;
    Ok(encoded.bytes)
}

/// 编码 AIR JSON（pretty）并回读自检，返回可直接落盘的文本。
pub fn encode_json(doc: &AirDoc) -> Result<String, String> {
    let text =
        serde_json::to_string_pretty(doc).map_err(|err| format!("序列化 JSON 失败：{err}"))?;
    let check: AirDoc =
        serde_json::from_str(&text).map_err(|err| format!("AIR JSON 自检失败：{err}"))?;
    verify(doc, &check)?;
    Ok(text)
}

/// 把内存里的 AIR 按 `format`（bin / json / both）编码并写盘，返回写出的路径与字节数。
///
/// 这是全引擎唯一的 AIR 写入口：阻断级问题拒绝落盘，编码后立即回读自检。
pub fn write_air_doc(
    doc: &AirDoc,
    format: &str,
    out_bin: Option<&Path>,
    out_json: Option<&Path>,
) -> Result<Vec<(PathBuf, u64)>, String> {
    if !matches!(format, "bin" | "json" | "both") {
        return Err(format!("format 只能是 bin / json / both，收到 `{format}`"));
    }
    // 阻断级问题一律不落盘：写出「能读但画不对」的资产，比直接报错难查一个数量级。
    if doc.has_errors() {
        return Err(format!(
            "存在 {} 条阻断级问题，已拒绝写出 AIR：\n{}",
            doc.errors.len(),
            doc.error_report()
        ));
    }
    let mut paths: Vec<(PathBuf, u64)> = Vec::new();
    if format == "bin" || format == "both" {
        let target = out_bin.ok_or_else(|| "缺少 .air.bin 目标路径".to_string())?;
        let bytes = encode_bin(doc)?;
        write_bytes(target, &bytes)?;
        paths.push((target.to_path_buf(), bytes.len() as u64));
    }
    if format == "json" || format == "both" {
        let target = out_json.ok_or_else(|| "缺少 .air.json 目标路径".to_string())?;
        let text = encode_json(doc)?;
        write_bytes(target, text.as_bytes())?;
        paths.push((target.to_path_buf(), text.len() as u64));
    }
    Ok(paths)
}

fn write_bytes(target: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("创建目录 {} 失败：{err}", parent.display()))?;
        }
    }
    std::fs::write(target, bytes).map_err(|err| format!("写入 {} 失败：{err}", target.display()))
}

pub fn verify(expected: &AirDoc, actual: &AirDoc) -> Result<(), String> {
    if expected.meshes.len() != actual.meshes.len() {
        return Err(format!(
            "自检失败：网格数 {} → {}",
            expected.meshes.len(),
            actual.meshes.len()
        ));
    }
    if expected.nodes.len() != actual.nodes.len()
        || expected.materials.len() != actual.materials.len()
        || expected.textures.len() != actual.textures.len()
        || expected.skins.len() != actual.skins.len()
        || expected.animations.len() != actual.animations.len()
        || expected.morph_animations.len() != actual.morph_animations.len()
        || expected.pointer_animations.len() != actual.pointer_animations.len()
        || expected.texture_transforms.len() != actual.texture_transforms.len()
        || expected.material_extensions.len() != actual.material_extensions.len()
        || expected.node_visibility.len() != actual.node_visibility.len()
    {
        return Err(format!(
            "自检失败：结构长度不一致（节点 {}→{}、材质 {}→{}、贴图 {}→{}、蒙皮 {}→{}、动画 {}→{}）",
            expected.nodes.len(),
            actual.nodes.len(),
            expected.materials.len(),
            actual.materials.len(),
            expected.textures.len(),
            actual.textures.len(),
            expected.skins.len(),
            actual.skins.len(),
            expected.animations.len(),
            actual.animations.len()
        ));
    }
    for (i, (a, b)) in expected.meshes.iter().zip(actual.meshes.iter()).enumerate() {
        if a.positions.len() != b.positions.len() || a.indices.len() != b.indices.len() {
            return Err(format!(
                "自检失败：网格 #{i} 顶点 {} → {}、索引 {} → {}",
                a.positions.len(),
                b.positions.len(),
                a.indices.len(),
                b.indices.len()
            ));
        }
        if a.joints.len() != b.joints.len() || a.weights.len() != b.weights.len() {
            return Err(format!("自检失败：网格 #{i} 的关节/权重长度不一致"));
        }
        // 抽样逐分量比对：首、中、末三个顶点足以抓住整体错位，又不用遍历全量。
        for probe in sample_indices(a.positions.len()) {
            // 位置用位模式比：回读必须是逐比特还原，带容差反而会漏掉低位写坏。
            let same_position = a.positions[probe]
                .iter()
                .map(|v| v.to_bits())
                .eq(b.positions[probe].iter().map(|v| v.to_bits()));
            if !same_position {
                return Err(format!(
                    "自检失败：网格 #{i} 顶点 #{probe} 位置不一致 {:?} → {:?}",
                    a.positions[probe], b.positions[probe]
                ));
            }
            if let (Some(na), Some(nb)) = (a.normals.get(probe), b.normals.get(probe)) {
                if !approx_eq3(na, nb, 1e-6) {
                    return Err(format!(
                        "自检失败：网格 #{i} 顶点 #{probe} 法线不一致 {na:?} → {nb:?}"
                    ));
                }
            }
            if let (Some(ua), Some(ub)) = (a.uvs.get(probe), b.uvs.get(probe)) {
                if !approx_eq2(ua, ub, 1e-6) {
                    return Err(format!(
                        "自检失败：网格 #{i} 顶点 #{probe} UV 不一致 {ua:?} → {ub:?}"
                    ));
                }
            }
            if let (Some(wa), Some(wb)) = (a.weights.get(probe), b.weights.get(probe)) {
                if !approx_eq4(wa, wb, 1e-5) {
                    return Err(format!(
                        "自检失败：网格 #{i} 顶点 #{probe} 权重不一致 {wa:?} → {wb:?}"
                    ));
                }
            }
            if let (Some(ja), Some(jb)) = (a.joints.get(probe), b.joints.get(probe)) {
                if ja != jb {
                    return Err(format!(
                        "自检失败：网格 #{i} 顶点 #{probe} 关节索引不一致 {ja:?} → {jb:?}"
                    ));
                }
            }
        }
        // 索引比首尾：索引用 `u32` 定长写，错位会直接表现成首尾元素对不上。
        if a.indices.first() != b.indices.first() || a.indices.last() != b.indices.last() {
            return Err(format!(
                "自检失败：网格 #{i} 索引首尾不一致 {:?}/{:?} → {:?}/{:?}",
                a.indices.first(),
                a.indices.last(),
                b.indices.first(),
                b.indices.last()
            ));
        }
        // AABB 重算：包围盒是导出时算好写死的，回读后用顶点重算一遍才能真正对上。
        let (min, max) = recompute_aabb(&b.positions);
        if !approx_eq3(&min, &b.aabb_min, 1e-4) || !approx_eq3(&max, &b.aabb_max, 1e-4) {
            return Err(format!(
                "自检失败：网格 #{i} AABB 与顶点不符（重算 {min:?}~{max:?}，文件存 {:?}~{:?}）",
                b.aabb_min, b.aabb_max
            ));
        }
    }
    // 蒙皮：关节表逐项比，IBM 抽首/末两个矩阵（单次导出最多几十根骨，抽检够用）。
    for (i, (a, b)) in expected.skins.iter().zip(actual.skins.iter()).enumerate() {
        if a.joints != b.joints {
            return Err(format!(
                "自检失败：蒙皮 #{i} 关节表不一致（{} → {} 项）",
                a.joints.len(),
                b.joints.len()
            ));
        }
        if a.inverse_bind_matrices.len() != b.inverse_bind_matrices.len() {
            return Err(format!(
                "自检失败：蒙皮 #{i} IBM 数量 {} → {}",
                a.inverse_bind_matrices.len(),
                b.inverse_bind_matrices.len()
            ));
        }
        for probe in sample_indices(a.inverse_bind_matrices.len()) {
            let (ma, mb) = (
                &a.inverse_bind_matrices[probe],
                &b.inverse_bind_matrices[probe],
            );
            if !approx_eq16(ma, mb, 1e-5) {
                return Err(format!(
                    "自检失败：蒙皮 #{i} 第 {probe} 个 IBM 不一致 {ma:?} → {mb:?}"
                ));
            }
        }
    }
    Ok(())
}

/// 抽样下标：首、中、末（去重后返回，空集返回空）。
fn sample_indices(len: usize) -> Vec<usize> {
    match len {
        0 => Vec::new(),
        1 => vec![0],
        2 => vec![0, 1],
        _ => vec![0, len / 2, len - 1],
    }
}

fn approx_eq3(a: &[f32; 3], b: &[f32; 3], tol: f32) -> bool {
    a.iter()
        .zip(b.iter())
        .all(|(x, y)| (x - y).abs() <= tol * x.abs().max(1.0))
}

fn approx_eq2(a: &[f32; 2], b: &[f32; 2], tol: f32) -> bool {
    a.iter()
        .zip(b.iter())
        .all(|(x, y)| (x - y).abs() <= tol * x.abs().max(1.0))
}

fn approx_eq4(a: &[f32; 4], b: &[f32; 4], tol: f32) -> bool {
    a.iter()
        .zip(b.iter())
        .all(|(x, y)| (x - y).abs() <= tol * x.abs().max(1.0))
}

fn approx_eq16(a: &[f32; 16], b: &[f32; 16], tol: f32) -> bool {
    a.iter()
        .zip(b.iter())
        .all(|(x, y)| (x - y).abs() <= tol * x.abs().max(1.0))
}

/// 用顶点重算 AABB；空网格回零盒（与导出侧口径一致）。
fn recompute_aabb(positions: &[[f32; 3]]) -> ([f32; 3], [f32; 3]) {
    if positions.is_empty() {
        return ([0.0; 3], [0.0; 3]);
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in positions {
        for axis in 0..3 {
            min[axis] = min[axis].min(p[axis]);
            max[axis] = max[axis].max(p[axis]);
        }
    }
    (min, max)
}
