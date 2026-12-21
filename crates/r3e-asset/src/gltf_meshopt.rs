//! `EXT_meshopt_compression` / `KHR_meshopt_compression` 的导入期展开。
//!
//! **为什么是「展开 JSON」而不是「给访问器加一条读取分支」**：meshopt 压缩的是
//! **bufferView**（`bufferViews[i].extensions.<ext>` 给出压缩流的位置、元素数、步长、
//! 模式与滤镜），解压后每个 view 的内容是连续字节。如果改成运行期分支，仓库里
//! **十二处** `view.buffer().index()` 的读取点（属性 / 索引 / 动画 / 实例 / float64 /
//! Draco 回退 …）全都要多认一条「这个 view 的数据其实是虚拟的」—— 一处漏改就是
//! 静默读错数据。展开成普通 view 之后，下游一行都不用动。
//!
//! 展开方式与 `gltf_strict_repair` 同构：读原始 JSON → 解压每个 view 的字节 →
//! 按**声明好的** `byteOffset` 填回它的 fallback 缓冲 → 序列化回字节再解析。
//! fallback 缓冲在 JSON 里本来就有条目（只有 `byteLength`、没有 `uri`，因为内容要靠
//! 解压才能得到），这里给它补一个**虚拟 uri**（`r3e-meshopt:<下标>`），真实字节由
//! `import_gltf` 的缓冲加载段从 [`Expanded::virtual_buffers`] 取 —— 不落盘、不 base64。
//!
//! **不支持 `.glb`**：GLB 里压缩流在 BIN 块中，展开要把 JSON 与 BIN 一起重排并改
//! chunk 长度，风险远大于收益。带 meshopt 的 `.glb` 样本一个都没有（5 个失败变体
//! 全是 `.gltf` 外挂 `.bin`），故这里显式返回 `None` 让主流程走原路径并告警。

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

/// 展开结果：可解析的 JSON 字节 + 虚拟缓冲（uri → 解压后的字节）。
pub(crate) struct Expanded {
    pub(crate) bytes: Vec<u8>,
    pub(crate) virtual_buffers: HashMap<String, Vec<u8>>,
}

const PREFIXES: [&str; 2] = ["EXT_meshopt_compression", "KHR_meshopt_compression"];

/// 若该文件用了 meshopt 压缩则展开；否则返回 `None`（主流程走原路径，零迁移）。
pub(crate) fn expand(path: &Path) -> Result<Option<Expanded>, String> {
    let raw = std::fs::read(path).map_err(|e| format!("读不到文件: {e}"))?;
    if raw.starts_with(b"glTF") {
        return Err("GLB + meshopt 暂不支持（样本里没有这种组合）".to_string());
    }
    let mut root: Value =
        serde_json::from_slice(&raw).map_err(|e| format!("JSON 解析失败: {e}"))?;
    let Some(names) = root.get("extensionsUsed").and_then(Value::as_array) else {
        return Ok(None);
    };
    let names: Vec<&str> = names.iter().filter_map(Value::as_str).collect();
    let Some(prefix) = PREFIXES.iter().find(|p| names.contains(*p)).copied() else {
        return Ok(None);
    };

    // 压缩流所在的缓冲：data URI / 外挂文件。GLB 已在上面对掉，这里不需要 BIN 块。
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut buffers: Vec<Vec<u8>> = Vec::new();
    if let Some(list) = root.get("buffers").and_then(Value::as_array) {
        for buffer in list {
            let uri = buffer
                .get("uri")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let bytes = if uri.starts_with("data:") {
                crate::gltf_data_uri::decode_buffer_uri(uri)
            } else if uri.is_empty() {
                Vec::new() // fallback 占位缓冲：内容由解压填充
            } else {
                std::fs::read(crate::gltf_data_uri::resolve_uri(base_dir, uri)).unwrap_or_default()
            };
            buffers.push(bytes);
        }
    }

    // 缓冲长度先取出来：下面要可变借 `bufferViews`，不能再借 `root`。
    let lengths: Vec<usize> = root
        .get("buffers")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|b| b.get("byteLength").and_then(Value::as_u64).unwrap_or(0) as usize)
                .collect()
        })
        .unwrap_or_default();

    // 逐 view 解压，按声明的 byteOffset 填回它所属的 fallback 缓冲。
    let mut fallback: HashMap<usize, Vec<u8>> = HashMap::new();
    let mut decoded_views = 0usize;
    if let Some(views) = root.get_mut("bufferViews").and_then(Value::as_array_mut) {
        for (index, view) in views.iter_mut().enumerate() {
            let Some(entry) = view.get("extensions").and_then(|e| e.get(prefix)) else {
                continue;
            };
            let Some(target) = view.get("buffer").and_then(Value::as_u64) else {
                log::warn!("glTF: bufferView #{index} 有 meshopt 但没有 fallback 缓冲，跳过");
                continue;
            };
            let offset = view.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
            let bytes = decode_view(entry, &buffers, index)
                .map_err(|reason| format!("bufferView #{index}: {reason}"))?;
            let length = lengths.get(target as usize).copied().unwrap_or(0);
            let slot = fallback
                .entry(target as usize)
                .or_insert_with(|| vec![0u8; length]);
            if offset + bytes.len() > slot.len() {
                return Err(format!(
                    "bufferView #{index} 解压后 {}+{} 越出 fallback 缓冲 {}",
                    offset,
                    bytes.len(),
                    slot.len()
                ));
            }
            slot[offset..offset + bytes.len()].copy_from_slice(&bytes);
            decoded_views += 1;

            // 摘掉扩展，并把空掉的 `extensions` 容器一起删（不让 gltf crate 看到空对象）。
            let keep = {
                let exts = view
                    .get_mut("extensions")
                    .and_then(Value::as_object_mut)
                    .expect("上面刚读到 extensions");
                exts.remove(prefix);
                exts.is_empty()
            };
            if keep {
                view.as_object_mut().map(|o| o.remove("extensions"));
            }
        }
    }

    // fallback 缓冲补虚拟 uri：真实字节由主流程的缓冲加载段取。
    let mut virtual_buffers: HashMap<String, Vec<u8>> = HashMap::new();
    let mut ordered: Vec<(usize, Vec<u8>)> = fallback.into_iter().collect();
    ordered.sort_by_key(|(index, _)| *index);
    for (index, bytes) in ordered {
        let uri = format!("r3e-meshopt:{index}");
        if let Some(buffer) = root
            .get_mut("buffers")
            .and_then(Value::as_array_mut)
            .and_then(|list| list.get_mut(index))
            .and_then(Value::as_object_mut)
        {
            buffer.insert("uri".to_string(), Value::String(uri.clone()));
            buffer.remove("extensions");
        }
        virtual_buffers.insert(uri, bytes);
    }

    strip_extension_names(&mut root, prefix);
    log::info!(
        "glTF: `{}` 展开 {decoded_views} 个 meshopt bufferView（{prefix}）",
        path.display()
    );
    let bytes = serde_json::to_vec(&root).map_err(|e| format!("序列化失败: {e}"))?;
    Ok(Some(Expanded {
        bytes,
        virtual_buffers,
    }))
}

/// 从 `extensionsUsed` / `extensionsRequired` 里去掉该扩展：展开之后它已经不存在，
/// 留着只会让后续「按 extensionsUsed 分支」的代码误判。
fn strip_extension_names(root: &mut Value, prefix: &str) {
    for key in ["extensionsUsed", "extensionsRequired"] {
        if let Some(list) = root.get_mut(key).and_then(Value::as_array_mut) {
            list.retain(|v| v.as_str() != Some(prefix));
        }
    }
}

/// 解一个 view，返回解压 + 反滤镜之后的连续字节（长度 = count × byteStride）。
fn decode_view(entry: &Value, buffers: &[Vec<u8>], index: usize) -> Result<Vec<u8>, String> {
    let field = |name: &str| entry.get(name).and_then(Value::as_u64);
    let buffer = field("buffer").ok_or("缺 buffer")? as usize;
    let offset = field("byteOffset").unwrap_or(0) as usize;
    let length = field("byteLength").ok_or("缺 byteLength")? as usize;
    let count = field("count").ok_or("缺 count")? as usize;
    let stride = field("byteStride").ok_or("缺 byteStride")? as usize;
    let mode = entry
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("ATTRIBUTES");
    let filter = entry
        .get("filter")
        .and_then(Value::as_str)
        .unwrap_or("NONE");

    let source = buffers
        .get(buffer)
        .ok_or(format!("缓冲 #{buffer} 不存在"))?;
    let end = offset
        .checked_add(length)
        .ok_or("byteOffset + byteLength 溢出")?;
    let compressed = source.get(offset..end).ok_or(format!(
        "压缩流越界（缓冲 {} 字节，需要 {}..{}）",
        source.len(),
        offset,
        end
    ))?;
    if count == 0 || stride == 0 {
        return Err(format!("count={count} / byteStride={stride} 不合法"));
    }

    let mut out = vec![0u8; count * stride];
    match mode {
        "ATTRIBUTES" => {
            crate::meshopt_vertex::decode(&mut out, stride, compressed)
                .map_err(|reason| format!("步长 {stride} 的顶点流解码失败：{reason}"))?;
            if !apply_filter(&mut out, stride, filter, index) {
                return Err(format!("滤镜 {filter}（步长 {stride}）不受支持"));
            }
        }
        // TRIANGLES 与 INDICES 是**两个不同**的解码器（头部 0xE0 / 0xD0），别混用。
        "INDICES" => {
            let indices = crate::meshopt_index::decode_sequence(compressed, count)?;
            write_indices(&mut out, &indices, stride, index)?;
        }
        _ => {
            if count % 3 != 0 {
                return Err(format!("索引数 {count} 不是 3 的倍数"));
            }
            let mut indices: Vec<u32> = vec![0; count];
            if meshopt_rs::index::buffer::decode_index_buffer(&mut indices, compressed).is_err() {
                return Err("索引流解码失败".to_string());
            }
            write_indices(&mut out, &indices, stride, index)?;
        }
    }
    Ok(out)
}

/// 把解出来的 u32 索引按视图步长窄化写回。
fn write_indices(
    out: &mut [u8],
    indices: &[u32],
    stride: usize,
    index: usize,
) -> Result<(), String> {
    if stride == 4 {
        for (i, v) in indices.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        return Ok(());
    }
    if stride == 2 {
        for (i, v) in indices.iter().enumerate() {
            let v = *v as u16;
            out[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
        }
        return Ok(());
    }
    Err(format!("bufferView #{index} 的索引步长 {stride} 不受支持"))
}

/// 反滤镜。整套算法来自 meshoptimizer 的 `vertexfilter.cpp`：
/// OCTAHEDRAL 还八面体法线、QUATERNION 还四元数、EXPONENTIAL 还浮点指数、
/// COLOR 还 YCoCg 颜色（这一支 meshopt-rs 没实现，故就地按上游标量版补上）。
fn apply_filter(out: &mut [u8], stride: usize, filter: &str, index: usize) -> bool {
    match filter {
        "NONE" => true,
        "OCTAHEDRAL" if stride == 4 => {
            let mut data: Vec<[u8; 4]> = out
                .chunks_exact(4)
                .map(|c| [c[0], c[1], c[2], c[3]])
                .collect();
            meshopt_rs::vertex::filter::decode_filter_oct_8(&mut data);
            write_back(out, 4, data.iter().map(|e| e.as_slice()));
            true
        }
        "OCTAHEDRAL" if stride == 8 => {
            let mut data = to_u16_quads(out, 8);
            meshopt_rs::vertex::filter::decode_filter_oct_16(&mut data);
            write_u16(out, 8, &data);
            true
        }
        "QUATERNION" if stride == 8 => {
            decode_quat(out);
            true
        }
        // 指数滤镜按 u32 逐分量作用，步长可以是 4 / 8 / 12 …（上游是 `count * stride/4`）。
        "EXPONENTIAL" => {
            let mut data: Vec<u32> = out
                .chunks_exact(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            meshopt_rs::vertex::filter::decode_filter_exp(&mut data);
            for (slot, value) in out.chunks_exact_mut(4).zip(data) {
                slot.copy_from_slice(&value.to_le_bytes());
            }
            true
        }
        "COLOR" if stride == 4 || stride == 8 => {
            if stride == 4 {
                decode_color8(out);
            } else {
                decode_color16(out);
            }
            true
        }
        other => {
            log::warn!("glTF: bufferView #{index} 的滤镜 `{other}`（步长 {stride}）不受支持");
            false
        }
    }
}

fn to_u16_quads(out: &[u8], stride: usize) -> Vec<[u16; 4]> {
    out.chunks_exact(stride)
        .map(|c| {
            let mut quad = [0u16; 4];
            for (i, slot) in quad.iter_mut().enumerate() {
                *slot = u16::from_le_bytes([c[i * 2], c[i * 2 + 1]]);
            }
            quad
        })
        .collect()
}

fn write_back<'a>(out: &mut [u8], stride: usize, elems: impl Iterator<Item = &'a [u8]>) {
    for (slot, elem) in out.chunks_exact_mut(stride).zip(elems) {
        slot.copy_from_slice(elem);
    }
}

fn write_u16(out: &mut [u8], stride: usize, data: &[[u16; 4]]) {
    for (slot, quad) in out.chunks_exact_mut(stride).zip(data) {
        for (i, value) in quad.iter().enumerate() {
            slot[i * 2..i * 2 + 2].copy_from_slice(&value.to_le_bytes());
        }
    }
}

/// QUATERNION 滤镜（步长 8，四个 i16）。
///
/// **不能用 `meshopt-rs` 的同名函数**：它把分量读成 `u16` 再转 `f32`，负数分量
/// （例如 `-222`）会变成 `65314`，`w` 被算成 0，整条旋转轨塌成垃圾 —— `BrainStem`
/// 的 meshopt 变体就是这么渲染成一团的原因。上游 `decodeFilterQuat` 的分量是
/// **有符号** `short`，这里按上游逐句重写。
///
/// 编解码要点：第 4 个分量同时存「比例」与「序号」——`sf = q[3] | 3` 是比例，
/// `qc = q[3] & 3` 说明 w 落在哪个槽位；x/y/z 是未缩放的定点值，w 由四元数
/// 单位长度反解（`2·sf² - x² - y² - z²` 开方，负数钳到 0 防 NaN）。
fn decode_quat(out: &mut [u8]) {
    /// 上游 `32767.f / sqrtf(2.f)`。
    const SCALE: f32 = 32767.0 / std::f32::consts::SQRT_2;

    for slot in out.chunks_exact_mut(8) {
        let mut q = [0i16; 4];
        for (i, value) in q.iter_mut().enumerate() {
            *value = i16::from_le_bytes([slot[i * 2], slot[i * 2 + 1]]);
        }
        let sf = (q[3] | 3) as f32;
        let (x, y, z) = (q[0] as f32, q[1] as f32, q[2] as f32);
        let ww = sf * sf * 2.0 - x * x - y * y - z * z;
        let w = if ww >= 0.0 { ww.sqrt() } else { 0.0 };
        let ss = SCALE / sf;
        // C 的 `int(v + 0.5)` / `int(v - 0.5)` 是「朝零截断」，`as i32` 在 Rust 同义。
        let rounded = |v: f32| (v + if v >= 0.0 { 0.5 } else { -0.5 }) as i16;
        let qc = (q[3] & 3) as usize;
        q[(qc + 1) & 3] = rounded(x * ss);
        q[(qc + 2) & 3] = rounded(y * ss);
        q[(qc + 3) & 3] = rounded(z * ss);
        q[qc] = rounded(w * ss);
        for (i, value) in q.iter().enumerate() {
            slot[i * 2..i * 2 + 2].copy_from_slice(&value.to_le_bytes());
        }
    }
}

/// COLOR 滤镜（8 位）。算法逐句对应 `meshoptimizer/src/vertexfilter.cpp`：
/// 存的是「亮度 / 橙 / 绿 + 缩放藏在 alpha 高位」，还原成 RGBA。
fn decode_color8(out: &mut [u8]) {
    for px in out.chunks_exact_mut(4) {
        let mut a = px[3];
        let mut scale = a;
        scale |= scale >> 1;
        scale |= scale >> 2;
        scale |= scale >> 4;
        let y = px[0] as i32;
        let co = px[1] as i8 as i32;
        let cg = px[2] as i8 as i32;
        let r = y + co - cg;
        let g = y + cg;
        let b = y - co - cg;
        a = ((a << 1) & scale) | (a & 1);
        let ss = 255.0 / scale as f32;
        px[0] = (r as f32 * ss + 0.5) as u8;
        px[1] = (g as f32 * ss + 0.5) as u8;
        px[2] = (b as f32 * ss + 0.5) as u8;
        px[3] = (a as f32 * ss + 0.5) as u8;
    }
}

/// COLOR 滤镜（16 位）：同一套式子，只是 `max = 65535` 且 co/cg 是 `i16`。
fn decode_color16(out: &mut [u8]) {
    for px in out.chunks_exact_mut(8) {
        let word = |i: usize| u16::from_le_bytes([px[i * 2], px[i * 2 + 1]]);
        let mut a = word(3) as i32;
        let mut scale = a;
        scale |= scale >> 1;
        scale |= scale >> 2;
        scale |= scale >> 4;
        scale |= scale >> 8;
        let y = word(0) as i32;
        let co = word(1) as i16 as i32;
        let cg = word(2) as i16 as i32;
        let r = y + co - cg;
        let g = y + cg;
        let b = y - co - cg;
        a = ((a << 1) & scale) | (a & 1);
        let ss = 65535.0 / scale as f32;
        for (i, value) in [r, g, b, a].into_iter().enumerate() {
            let v = (value as f32 * ss + 0.5) as u16;
            px[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(model: &str, variant: &str) -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("glTF-Sample-Assets/Models")
            .join(model)
            .join(variant)
            .join(format!("{model}.gltf"))
    }

    fn hex(bytes: &[u8]) -> String {
        bytes
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// 把索引数组按三角形「旋转归一化」：每个三角形循环右移到最小值开头。
    ///
    /// **为什么要归一化**：meshopt 的索引编码器在压缩时会选一个旋转（`rotateTriangle`
    /// 挑出能被边 FIFO 复用的那个顶点），解码器如实输出旋转后的三元组 —— 官方测试向量
    /// `0xe0/0xe1` 与 C 的实现逐位一致，但同一个三角形的**起始顶点**可能与压缩前不同。
    /// 旋转不改变三角形与绕序，渲染结果逐像素相同；fallback 文件存的是压缩前的原始顺序，
    /// 所以拿它当参考时必须按归一化后的三角形集合比，而不是直接比字节。
    fn canonical_tris(bytes: &[u8], stride: usize) -> Vec<[u32; 3]> {
        let read = |i: usize| -> u32 {
            let at = i * stride;
            if stride == 2 {
                u16::from_le_bytes([bytes[at], bytes[at + 1]]) as u32
            } else {
                u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
            }
        };
        let count = bytes.len() / stride;
        (0..count / 3)
            .map(|t| {
                let tri = [read(t * 3), read(t * 3 + 1), read(t * 3 + 2)];
                let pivot = (0..3).min_by_key(|i| tri[*i]).unwrap_or(0);
                [tri[pivot], tri[(pivot + 1) % 3], tri[(pivot + 2) % 3]]
            })
            .collect()
    }

    /// 逐视图对照：`MeshoptCubeTest/glTF` 自带**未压缩的 fallback 文件**，我们解出来的
    /// 每个字节都必须与它在该视图偏移处的内容相等。这一条先钉住位编码 + 反滤镜
    /// （v0），v1 的控制字 / 通道表由下一个用例单独钉。
    ///
    /// `TRIANGLES` 视图按「旋转归一化后的三角形」比（见 `canonical_tris` 的说明）；
    /// 顶点视图仍是**逐字节**相等，没有任何放宽。
    #[test]
    fn cube_test_matches_fallback_file_per_view() {
        let path = sample("MeshoptCubeTest", "glTF");
        let expanded = expand(&path)
            .expect("展开不应失败")
            .expect("应识别出 meshopt");
        let fallback = std::fs::read(path.parent().unwrap().join("MeshoptCubeTestFallback.bin"))
            .expect("应有 fallback 文件");
        let json: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let mut checked = 0usize;
        for view in json["bufferViews"].as_array().unwrap() {
            let Some(ext) = view["extensions"].get("KHR_meshopt_compression") else {
                continue;
            };
            let target = view["buffer"].as_u64().unwrap() as usize;
            let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize;
            let count = ext["count"].as_u64().unwrap() as usize;
            let stride = ext["byteStride"].as_u64().unwrap() as usize;
            let mode = ext["mode"].as_str().unwrap_or("ATTRIBUTES");
            let uri = format!("r3e-meshopt:{target}");
            let span = offset..offset + count * stride;
            let ours = &expanded.virtual_buffers[&uri][span.clone()];
            let theirs = &fallback[span];
            if mode == "TRIANGLES" {
                assert_eq!(
                    canonical_tris(ours, stride),
                    canonical_tris(theirs, stride),
                    "{uri} 偏移 {offset} 起的三角形（旋转归一化后）不一致"
                );
                checked += 1;
                continue;
            }
            if let Some(d) = ours.iter().zip(theirs).position(|(a, b)| a != b) {
                panic!(
                    "{uri} 偏移 {offset} 起的视图在 +{d} 处不一致\n我们: {}\n参考: {}",
                    hex(&ours[d.saturating_sub(8)..(d + 16).min(ours.len())]),
                    hex(&theirs[d.saturating_sub(8)..(d + 16).min(theirs.len())])
                );
            }
            checked += 1;
        }
        assert!(checked >= 60, "应校验到至少 60 个压缩视图，实际 {checked}");
    }

    /// 与现成 crate 的 v0 解码逐字节对照：把「位编码 / 差分」这层单独钉住。
    #[test]
    fn v0_vertex_streams_match_meshopt_rs() {
        let path = sample("MeshoptCubeTest", "glTF");
        let json: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let bin = std::fs::read(path.parent().unwrap().join("MeshoptCubeTest.bin")).unwrap();
        let mut compared = 0usize;
        for (index, view) in json["bufferViews"].as_array().unwrap().iter().enumerate() {
            let Some(ext) = view["extensions"].get("KHR_meshopt_compression") else {
                continue;
            };
            if ext["mode"].as_str() != Some("ATTRIBUTES") {
                continue;
            }
            let off = ext["byteOffset"].as_u64().unwrap() as usize;
            let len = ext["byteLength"].as_u64().unwrap() as usize;
            let count = ext["count"].as_u64().unwrap() as usize;
            let stride = ext["byteStride"].as_u64().unwrap() as usize;
            let stream = &bin[off..off + len];
            if stream[0] & 0x0f != 0 {
                continue;
            }
            let mut ours = vec![0u8; count * stride];
            if let Err(e) = crate::meshopt_vertex::decode(&mut ours, stride, stream) {
                panic!("view #{index} 我们的解码失败：{e}");
            }
            let mut theirs = vec![0u8; count * stride];
            match stride {
                4 => {
                    let mut v = vec![[0u8; 4]; count];
                    meshopt_rs::vertex::buffer::decode_vertex_buffer(&mut v, stream).unwrap();
                    for (slot, e) in theirs.chunks_exact_mut(4).zip(v) {
                        slot.copy_from_slice(&e);
                    }
                }
                8 => {
                    let mut v = vec![[0u8; 8]; count];
                    meshopt_rs::vertex::buffer::decode_vertex_buffer(&mut v, stream).unwrap();
                    for (slot, e) in theirs.chunks_exact_mut(8).zip(v) {
                        slot.copy_from_slice(&e);
                    }
                }
                12 => {
                    let mut v = vec![[0u8; 12]; count];
                    meshopt_rs::vertex::buffer::decode_vertex_buffer(&mut v, stream).unwrap();
                    for (slot, e) in theirs.chunks_exact_mut(12).zip(v) {
                        slot.copy_from_slice(&e);
                    }
                }
                16 => {
                    let mut v = vec![[0u8; 16]; count];
                    meshopt_rs::vertex::buffer::decode_vertex_buffer(&mut v, stream).unwrap();
                    for (slot, e) in theirs.chunks_exact_mut(16).zip(v) {
                        slot.copy_from_slice(&e);
                    }
                }
                20 => {
                    let mut v = vec![[0u8; 20]; count];
                    meshopt_rs::vertex::buffer::decode_vertex_buffer(&mut v, stream).unwrap();
                    for (slot, e) in theirs.chunks_exact_mut(20).zip(v) {
                        slot.copy_from_slice(&e);
                    }
                }
                _ => continue,
            }
            let diff = ours.iter().zip(&theirs).position(|(a, b)| a != b);
            if let Some(d) = diff {
                panic!(
                    "view #{index}（步长 {stride}）在 +{d} 处与 meshopt-rs 不一致\n我们: {}\n参考: {}",
                    hex(&ours[d.saturating_sub(8)..(d + 16).min(ours.len())]),
                    hex(&theirs[d.saturating_sub(8)..(d + 16).min(theirs.len())])
                );
            }
            compared += 1;
        }
        assert!(compared > 0, "没有比对到任何 v0 顶点流");
    }

    #[test]
    fn expands_brain_stem() {
        let path = sample("BrainStem", "glTF-Meshopt");
        let expanded = expand(&path)
            .expect("展开不应失败")
            .expect("应识别出 meshopt");
        assert_eq!(
            expanded.virtual_buffers.len(),
            1,
            "{:?}",
            expanded.virtual_buffers.keys()
        );
        for (uri, bytes) in &expanded.virtual_buffers {
            let nonzero = bytes.iter().filter(|b| **b != 0).count();
            println!("{uri}: {} 字节，其中非零 {nonzero}", bytes.len());
            assert!(nonzero > 0, "解压结果全是 0，说明展开没生效");
        }
    }

    /// QUATERNION 反滤镜的符号判据：四个分量是 **i16**，负值必须按补码解释。
    /// 用 `u16` 读（`meshopt-rs` 0.1.2 就是这样）会把 `-222` 变成 `65314`，
    /// `w = sqrt(2·sf² − x² − y² − z²)` 随即恒为 0，整条旋转轨塌掉。
    /// 四元数单位长度是这条滤镜最直接的红线：只要符号错，模长立刻偏离 1。
    #[test]
    fn quaternion_filtered_streams_stay_unit_length() {
        let path = sample("BrainStem", "glTF-Meshopt");
        let json: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let expanded = expand(&path)
            .expect("展开不应失败")
            .expect("应识别出 meshopt");
        let mut checked = 0usize;
        for view in json["bufferViews"].as_array().unwrap() {
            let Some(ext) = view["extensions"].get("KHR_meshopt_compression") else {
                continue;
            };
            if ext["filter"].as_str() != Some("QUATERNION") {
                continue;
            }
            let target = view["buffer"].as_u64().unwrap() as usize;
            let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize;
            let count = ext["count"].as_u64().unwrap() as usize;
            let stride = ext["byteStride"].as_u64().unwrap() as usize;
            assert_eq!(stride, 8, "QUATERNION 只出现在步长 8 的流上");
            let bytes = &expanded.virtual_buffers[&format!("r3e-meshopt:{target}")]
                [offset..offset + count * stride];
            let mut worst = 0.0f64;
            for i in 0..count {
                let norm: f64 = (0..4)
                    .map(|k| {
                        let at = i * stride + k * 2;
                        let v = i16::from_le_bytes([bytes[at], bytes[at + 1]]) as f64;
                        v * v
                    })
                    .sum::<f64>()
                    .sqrt()
                    / 32767.0;
                worst = worst.max((norm - 1.0).abs());
            }
            assert!(
                worst < 2e-3,
                "{count} 个四元数的最大模长偏差 {worst:.5}，反滤镜的符号或比例算错了"
            );
            checked += count;
        }
        assert!(checked > 0, "样本里没有 QUATERNION 滤镜的流");
    }
}
