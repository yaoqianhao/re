//! AIR → glTF 2.0 / GLB 导出。
//!
//! 与 [`crate::gltf`] 导入互为逆过程，口径逐条对齐：
//! - AIR 与 glTF 同为右手系、+Y up、米、CCW、UV 原点左上，顶点保持在节点局部空间，
//!   因此**不做任何轴向/单位/UV/绕序换算**，只做数据重排；
//! - 贴图字节从 `AirTexture.data_base64` 解出，写进 BIN chunk（GLB）或 data URI（.gltf），
//!   导出的模型文件自包含，不依赖工作区里的外部图片；
//! - 节点 TRS、蒙皮（joints + inverseBindMatrices）、TRS/morph/pointer 三类动画
//!   按 glTF 的原始表达写回，合并同名片段（glTF 一条 animation 可同时含三类通道）。
//!
//! 写出前会用自己的 [`crate::gltf::import`] 回读一遍做结构自检（见 [`verify`]），
//! 布局写错时直接报错而不是先落盘一个坏文件。

use std::collections::{HashMap, HashSet};

use base64::Engine as _;
use serde_json::{json, Value};

use crate::air::*;
use crate::util;

const GLB_MAGIC: u32 = 0x4654_6C67;
const CHUNK_JSON: u32 = 0x4E4F_534A;
const CHUNK_BIN: u32 = 0x004E_4942;
const TARGET_ARRAY_BUFFER: u32 = 34_962;
const TARGET_ELEMENT_ARRAY_BUFFER: u32 = 34_963;

/// glTF 写入过程中的二进制缓冲与 accessor / bufferView 表。
struct Builder {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Builder {
    fn new() -> Self {
        Self {
            bin: Vec::new(),
            views: Vec::new(),
            accessors: Vec::new(),
        }
    }

    fn push_view(&mut self, data: &[u8], target: Option<u32>) -> usize {
        let pad = (4 - self.bin.len() % 4) % 4;
        self.bin.resize(self.bin.len() + pad, 0);
        let offset = self.bin.len();
        self.bin.extend_from_slice(data);
        let mut view = json!({
            "buffer": 0,
            "byteOffset": offset,
            "byteLength": data.len(),
        });
        if let Some(target) = target {
            view["target"] = json!(target);
        }
        self.views.push(view);
        self.views.len() - 1
    }

    fn push_accessor(
        &mut self,
        data: &[u8],
        component_type: u32,
        ty: &str,
        count: usize,
        bounds: Option<([f64; 3], [f64; 3])>,
        target: Option<u32>,
    ) -> usize {
        let view = self.push_view(data, target);
        let mut accessor = json!({
            "bufferView": view,
            "componentType": component_type,
            "count": count,
            "type": ty,
        });
        if let Some((min, max)) = bounds {
            match ty {
                "VEC2" => {
                    accessor["min"] = json!([min[0], min[1]]);
                    accessor["max"] = json!([max[0], max[1]]);
                }
                _ => {
                    accessor["min"] = json!(min);
                    accessor["max"] = json!(max);
                }
            }
        }
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }

    fn f32_scalar(&mut self, values: &[f32], with_bounds: bool) -> usize {
        let mut bytes = Vec::with_capacity(values.len() * 4);
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for value in values {
            let v = sane(*value);
            bytes.extend_from_slice(&v.to_le_bytes());
            let d = v as f64;
            if d < min {
                min = d;
            }
            if d > max {
                max = d;
            }
        }
        let bounds = if with_bounds && !values.is_empty() {
            Some(([min, min, min], [max, max, max]))
        } else {
            None
        };
        self.push_accessor(&bytes, 5126, "SCALAR", values.len(), bounds, None)
    }

    fn vec2(&mut self, values: &[[f32; 2]], with_bounds: bool, target: Option<u32>) -> usize {
        let mut bytes = Vec::with_capacity(values.len() * 8);
        let mut min = [f64::INFINITY; 2];
        let mut max = [f64::NEG_INFINITY; 2];
        for value in values {
            for c in 0..2 {
                let v = sane(value[c]);
                bytes.extend_from_slice(&v.to_le_bytes());
                min[c] = min[c].min(v as f64);
                max[c] = max[c].max(v as f64);
            }
        }
        let bounds = if with_bounds && !values.is_empty() {
            Some(([min[0], min[1], 0.0], [max[0], max[1], 0.0]))
        } else {
            None
        };
        self.push_accessor(&bytes, 5126, "VEC2", values.len(), bounds, target)
    }

    fn vec3(&mut self, values: &[[f32; 3]], with_bounds: bool, target: Option<u32>) -> usize {
        let mut bytes = Vec::with_capacity(values.len() * 12);
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for value in values {
            for c in 0..3 {
                let v = sane(value[c]);
                bytes.extend_from_slice(&v.to_le_bytes());
                min[c] = min[c].min(v as f64);
                max[c] = max[c].max(v as f64);
            }
        }
        let bounds = if with_bounds && !values.is_empty() {
            Some((min, max))
        } else {
            None
        };
        self.push_accessor(&bytes, 5126, "VEC3", values.len(), bounds, target)
    }

    fn vec4(&mut self, values: &[[f32; 4]], target: Option<u32>) -> usize {
        let mut bytes = Vec::with_capacity(values.len() * 16);
        for value in values {
            for c in 0..4 {
                bytes.extend_from_slice(&sane(value[c]).to_le_bytes());
            }
        }
        self.push_accessor(&bytes, 5126, "VEC4", values.len(), None, target)
    }

    fn u16_vec4(&mut self, values: &[[u16; 4]]) -> usize {
        let mut bytes = Vec::with_capacity(values.len() * 8);
        for value in values {
            for c in 0..4 {
                bytes.extend_from_slice(&value[c].to_le_bytes());
            }
        }
        self.push_accessor(
            &bytes,
            5123,
            "VEC4",
            values.len(),
            None,
            Some(TARGET_ARRAY_BUFFER),
        )
    }

    fn indices(&mut self, values: &[u32]) -> usize {
        let mut bytes = Vec::with_capacity(values.len() * 4);
        for value in values {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        self.push_accessor(
            &bytes,
            5125,
            "SCALAR",
            values.len(),
            None,
            Some(TARGET_ELEMENT_ARRAY_BUFFER),
        )
    }

    fn mat4(&mut self, matrices: &[[f32; 16]]) -> usize {
        let mut bytes = Vec::with_capacity(matrices.len() * 64);
        for matrix in matrices {
            for value in matrix {
                bytes.extend_from_slice(&sane(*value).to_le_bytes());
            }
        }
        self.push_accessor(&bytes, 5126, "MAT4", matrices.len(), None, None)
    }
}

fn sane(value: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

/// 导出的两份数据：glTF JSON 与配套 BIN。
pub struct Built {
    pub json: Value,
    pub bin: Vec<u8>,
    pub warnings: Vec<String>,
}

/// 把 AIR 文档编码成 GLB（二进制 glTF 2.0）。
pub fn encode_glb(doc: &AirDoc) -> Result<Vec<u8>, String> {
    encode_glb_with_warnings(doc).map(|(bytes, _)| bytes)
}

/// 编码 GLB，同时返回降级提示（如缺少内嵌字节的贴图被省略）。
pub fn encode_glb_with_warnings(doc: &AirDoc) -> Result<(Vec<u8>, Vec<String>), String> {
    let built = build(doc)?;
    let bytes = pack_glb(&built.json, &built.bin)?;
    verify(doc, &bytes, "export.glb")?;
    Ok((bytes, built.warnings))
}

/// 把 AIR 文档编码成自包含的 `.gltf`（JSON + data URI 内嵌 buffer）。
pub fn encode_gltf(doc: &AirDoc) -> Result<Vec<u8>, String> {
    encode_gltf_with_warnings(doc).map(|(bytes, _)| bytes)
}

/// 编码 `.gltf`，同时返回降级提示。
pub fn encode_gltf_with_warnings(doc: &AirDoc) -> Result<(Vec<u8>, Vec<String>), String> {
    let built = build(doc)?;
    let mut json = built.json;
    let payload = base64::engine::general_purpose::STANDARD.encode(&built.bin);
    json["buffers"][0]["uri"] = json!(format!("data:application/octet-stream;base64,{payload}"));
    let text = serde_json::to_string_pretty(&json)
        .map_err(|err| format!("序列化 glTF JSON 失败：{err}"))?;
    verify(doc, text.as_bytes(), "export.gltf")?;
    Ok((text.into_bytes(), built.warnings))
}

fn pack_glb(json: &Value, bin: &[u8]) -> Result<Vec<u8>, String> {
    let mut json_bytes =
        serde_json::to_vec(json).map_err(|err| format!("序列化 glTF JSON 失败：{err}"))?;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let mut bin_bytes = bin.to_vec();
    while bin_bytes.len() % 4 != 0 {
        bin_bytes.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin_bytes.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&GLB_MAGIC.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&CHUNK_BIN.to_le_bytes());
    out.extend_from_slice(&bin_bytes);
    Ok(out)
}

/// 贴图与材质的图像收集器：AIR 贴图下标 → glTF texture 下标。
struct ImageBank<'a> {
    doc: &'a AirDoc,
    builder: Builder,
    images: Vec<Value>,
    textures: Vec<Value>,
    /// 每张 AIR 贴图的原始字节（解码后），按 AIR 贴图下标。
    decoded: HashMap<u32, Vec<u8>>,
    mime: HashMap<u32, String>,
    gltf_index: HashMap<u32, usize>,
    /// 独立金属度/粗糙度贴图打包出的 ORM 缓存。
    packed: HashMap<(Option<u32>, Option<u32>), Option<usize>>,
    warnings: Vec<String>,
}

impl<'a> ImageBank<'a> {
    fn new(doc: &'a AirDoc) -> Self {
        let mut bank = Self {
            doc,
            builder: Builder::new(),
            images: Vec::new(),
            textures: Vec::new(),
            decoded: HashMap::new(),
            mime: HashMap::new(),
            gltf_index: HashMap::new(),
            packed: HashMap::new(),
            warnings: Vec::new(),
        };
        for texture in &doc.textures {
            let Some(encoded) = texture.data_base64.as_deref() else {
                continue;
            };
            let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
                bank.warnings.push(format!(
                    "贴图 #{} `{}` 的 base64 解码失败，已跳过",
                    texture.index, texture.name
                ));
                continue;
            };
            if bytes.is_empty() {
                continue;
            }
            let mime = if texture.mime_type.starts_with("image/") {
                texture.mime_type.clone()
            } else {
                util::probe_image_size(&bytes)
                    .map(|(_, _, mime)| mime.to_string())
                    .filter(|mime| !mime.is_empty())
                    .unwrap_or_else(|| "image/png".to_string())
            };
            bank.decoded.insert(texture.index, bytes);
            bank.mime.insert(texture.index, mime);
        }
        bank
    }

    fn push_image(&mut self, bytes: &[u8], mime: &str, name: &str) -> usize {
        let view = self.builder.push_view(bytes, None);
        self.images.push(json!({
            "bufferView": view,
            "mimeType": mime,
            "name": name,
        }));
        self.images.len() - 1
    }

    fn push_texture(&mut self, image: usize) -> usize {
        self.textures.push(json!({"source": image, "sampler": 0}));
        self.textures.len() - 1
    }

    /// 取一张 AIR 贴图对应的 glTF texture 下标；字节缺失时返回 None 并记一条警告。
    fn texture(&mut self, air_index: u32) -> Option<usize> {
        if let Some(&existing) = self.gltf_index.get(&air_index) {
            return Some(existing);
        }
        let meta = self.doc.textures.iter().find(|t| t.index == air_index);
        let Some(bytes) = self.decoded.get(&air_index).cloned() else {
            let name = meta.map(|t| t.name.as_str()).unwrap_or("<未知>");
            let warning = format!(
                "材质引用的贴图 #{air_index} `{name}` 没有内嵌字节（源文件是外部贴图或已丢失），glTF 中已省略"
            );
            if !self.warnings.contains(&warning) {
                self.warnings.push(warning);
            }
            return None;
        };
        let mime = self
            .mime
            .get(&air_index)
            .cloned()
            .unwrap_or_else(|| "image/png".to_string());
        let name = meta
            .map(|t| t.name.clone())
            .unwrap_or_else(|| format!("texture{air_index}"));
        let image = self.push_image(&bytes, &mime, &name);
        let texture = self.push_texture(image);
        self.gltf_index.insert(air_index, texture);
        Some(texture)
    }

    /// glTF 的金属/粗糙度要求打包在 B=金属度、G=粗糙度 的一张图里。AIR 从 FBX/OBJ
    /// 导入时常常是分开的两张灰度图，这里合成为 PNG 再写进 BIN。
    fn packed_orm(&mut self, metallic: Option<u32>, roughness: Option<u32>) -> Option<usize> {
        if let Some(existing) = self.packed.get(&(metallic, roughness)) {
            return *existing;
        }
        let metal = metallic.and_then(|index| decode_image(&self.decoded, index));
        let rough = roughness.and_then(|index| decode_image(&self.decoded, index));
        if metal.is_none() && rough.is_none() {
            self.packed.insert((metallic, roughness), None);
            return None;
        }
        let selected = metal.as_ref().or(rough.as_ref())?;
        let (w, h) = (selected.width() as usize, selected.height() as usize);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let m = sample_luma(&metal, x, y, w, h);
                let r = sample_luma(&rough, x, y, w, h);
                let at = (y * w + x) * 4;
                rgba[at] = 255;
                rgba[at + 1] = r;
                rgba[at + 2] = m;
                rgba[at + 3] = 255;
            }
        }
        let mut png = Vec::new();
        if let Err(err) = encode_png(&rgba, w as u32, h as u32, &mut png) {
            let warning = format!("打包金属/粗糙度贴图失败（{err}），glTF 中已省略该通道");
            if !self.warnings.contains(&warning) {
                self.warnings.push(warning);
            }
            self.packed.insert((metallic, roughness), None);
            return None;
        }
        let image = self.push_image(&png, "image/png", "packed_orm");
        let texture = self.push_texture(image);
        self.packed.insert((metallic, roughness), Some(texture));
        Some(texture)
    }
}

fn decode_image(decoded: &HashMap<u32, Vec<u8>>, index: u32) -> Option<image::DynamicImage> {
    let bytes = decoded.get(&index)?;
    image::load_from_memory(bytes).ok()
}

fn sample_luma(image: &Option<image::DynamicImage>, x: usize, y: usize, w: usize, h: usize) -> u8 {
    let Some(source) = image else {
        return 255;
    };
    let rgba = source.to_rgba8();
    let (sw, sh) = (rgba.width() as usize, rgba.height() as usize);
    if sw == 0 || sh == 0 {
        return 255;
    }
    let sx = (x * sw) / w.max(1);
    let sy = (y * sh) / h.max(1);
    let pixel = rgba.get_pixel(sx.min(sw - 1) as u32, sy.min(sh - 1) as u32);
    let luma =
        (0.2126 * pixel[0] as f32 + 0.7152 * pixel[1] as f32 + 0.0722 * pixel[2] as f32).round();
    luma.clamp(0.0, 255.0) as u8
}

fn encode_png(rgba: &[u8], width: u32, height: u32, out: &mut Vec<u8>) -> Result<(), String> {
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder};
    PngEncoder::new(out)
        .write_image(rgba, width, height, ExtendedColorType::Rgba8)
        .map_err(|err| err.to_string())
}

/// 核心构建：返回 glTF JSON（buffers[0] 暂不带 uri）与 BIN。
fn build(doc: &AirDoc) -> Result<Built, String> {
    let mut bank = ImageBank::new(doc);
    let mut extensions_used: Vec<String> = Vec::new();
    let mut use_extension = |name: &str, used: &mut Vec<String>| {
        if !used.iter().any(|existing| existing == name) {
            used.push(name.to_string());
        }
    };

    // ---- 材质 ----
    let mut material_json: Vec<Value> = Vec::with_capacity(doc.materials.len());
    for (index, material) in doc.materials.iter().enumerate() {
        let ext = doc
            .material_extensions
            .iter()
            .find(|extension| extension.material == material.index as u32)
            .or_else(|| {
                if index != material.index as usize {
                    doc.material_extensions
                        .iter()
                        .find(|extension| extension.material == index as u32)
                } else {
                    None
                }
            });
        let built = build_material(
            doc,
            index as u32,
            material,
            ext,
            &mut bank,
            &mut use_extension,
            &mut extensions_used,
        );
        material_json.push(built);
    }
    if !doc.texture_transforms.is_empty() {
        use_extension("KHR_texture_transform", &mut extensions_used);
    }

    // ---- 网格 / 蒙皮 / 节点 ----
    // 材质构建阶段已经把贴图/图像写进 bank.builder；这里把它整体取出来继续写几何。
    let mut builder = std::mem::replace(&mut bank.builder, Builder::new());

    let mut mesh_json: Vec<Value> = Vec::new();
    let mut mesh_map: Vec<Option<usize>> = vec![None; doc.meshes.len()];
    let morph_by_mesh: HashMap<u32, &AirMorphSet> =
        doc.morph_sets.iter().map(|set| (set.mesh, set)).collect();
    for (mesh_index, mesh) in doc.meshes.iter().enumerate() {
        if mesh.positions.is_empty() || !mesh_has_triangles(mesh) {
            continue;
        }
        let count = mesh.positions.len();
        let morph = morph_by_mesh.get(&(mesh_index as u32)).copied();

        // 材质段 → primitive。glTF 一个 primitive 只能引用一份材质，因此多材质段要拆；
        // 每个 primitive 用「本段引用到的顶点子集」建独立属性。若共用整份顶点数组，
        // 导入端按 primitive 拼接顶点时会把整份顶点重复 N 次，文件也会白白膨胀。
        struct Segment {
            material: Option<u32>,
            start: usize,
            end: usize,
        }
        let total_triangles = mesh.indices.len() / 3;
        let mut raw_segments: Vec<(Option<u32>, u32, u32)> = Vec::new();
        if mesh.material_parts.is_empty() {
            raw_segments.push((None, 0, total_triangles as u32));
        } else {
            for part in &mesh.material_parts {
                raw_segments.push((part.material, part.triangle_offset, part.triangle_count));
            }
        }
        let mut segments: Vec<Segment> = Vec::new();
        for (material, offset, triangles) in raw_segments {
            if triangles == 0 {
                continue;
            }
            let start = (offset as usize).min(total_triangles) * 3;
            let end = (start + (triangles as usize) * 3).min(total_triangles * 3);
            if start >= end {
                continue;
            }
            segments.push(Segment {
                material,
                start,
                end,
            });
        }
        // 单段且覆盖全部三角形：沿用完整顶点数组（保留顶点顺序与未引用顶点）
        let identity =
            segments.len() == 1 && segments[0].start == 0 && segments[0].end == total_triangles * 3;
        let mut primitives: Vec<Value> = Vec::new();
        for segment in &segments {
            let source_indices = &mesh.indices[segment.start..segment.end];
            let (map, local_indices): (Vec<u32>, Vec<u32>) = if identity {
                (Vec::new(), source_indices.to_vec())
            } else {
                let mut used = vec![false; count];
                for &ix in source_indices {
                    if (ix as usize) < count {
                        used[ix as usize] = true;
                    }
                }
                let map: Vec<u32> = (0..count).filter(|&i| used[i]).map(|i| i as u32).collect();
                let mut remap = vec![0u32; count];
                for (local, &original) in map.iter().enumerate() {
                    remap[original as usize] = local as u32;
                }
                let local: Vec<u32> = source_indices
                    .iter()
                    .map(|&ix| remap[(ix as usize).min(count.saturating_sub(1))])
                    .collect();
                (map, local)
            };
            let material_slot = segment
                .material
                .and_then(|material| doc.materials.iter().position(|m| m.index == material));
            primitives.push(push_primitive(
                &mut builder,
                mesh,
                &map,
                &local_indices,
                morph,
                material_slot,
            ));
        }
        if primitives.is_empty() {
            continue;
        }
        let mut mesh_value = json!({
            "name": if mesh.name.is_empty() { format!("mesh{mesh_index}") } else { mesh.name.clone() },
            "primitives": primitives,
        });
        if let Some(set) = morph {
            let names: Vec<String> = set
                .targets
                .iter()
                .enumerate()
                .map(|(i, target)| {
                    if target.name.is_empty() {
                        format!("target{i}")
                    } else {
                        target.name.clone()
                    }
                })
                .collect();
            mesh_value["extras"] = json!({ "targetNames": names });
            if !set.default_weights.is_empty() {
                mesh_value["weights"] = json!(set.default_weights);
            }
        }
        mesh_map[mesh_index] = Some(mesh_json.len());
        mesh_json.push(mesh_value);
    }

    // ---- 皮肤 ----
    let mut skins_json: Vec<Value> = Vec::new();
    let mut skin_map: Vec<Option<usize>> = vec![None; doc.skins.len()];
    for (skin_index, skin) in doc.skins.iter().enumerate() {
        let joints: Vec<u32> = skin
            .joints
            .iter()
            .copied()
            .filter(|joint| (*joint as usize) < doc.nodes.len())
            .collect();
        if joints.is_empty() {
            continue;
        }
        let mut ibm: Vec<[f32; 16]> = skin.inverse_bind_matrices.clone();
        while ibm.len() < joints.len() {
            ibm.push(util::identity4());
        }
        ibm.truncate(joints.len());
        let accessor = builder.mat4(&ibm);
        let name = if skin.name.is_empty() {
            format!("skin{skin_index}")
        } else {
            skin.name.clone()
        };
        skin_map[skin_index] = Some(skins_json.len());
        skins_json.push(json!({
            "name": name,
            "joints": joints,
            "inverseBindMatrices": accessor,
        }));
    }

    // ---- 节点 ----
    let node_count = doc.nodes.len();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); node_count];
    let mut parent_ok: Vec<Option<usize>> = vec![None; node_count];
    for (i, node) in doc.nodes.iter().enumerate() {
        if let Some(parent) = node.parent {
            let p = parent as usize;
            if p < node_count && p != i {
                parent_ok[i] = Some(p);
                children[p].push(i);
            }
        }
    }
    // 防环：从所有根的可达集之外的节点也当根，保证所有节点都进场景（与导入的
    // 「无 scenes 时退回全量」不同，这里始终写 scenes，避免丢失任何节点）。
    let mut roots: Vec<usize> = (0..node_count)
        .filter(|&i| parent_ok[i].is_none())
        .collect();
    let mut reachable = vec![false; node_count];
    let mut stack = roots.clone();
    while let Some(index) = stack.pop() {
        if index >= node_count || reachable[index] {
            continue;
        }
        reachable[index] = true;
        stack.extend(children[index].iter().copied());
    }
    for i in 0..node_count {
        if !reachable[i] {
            roots.push(i);
        }
    }
    roots.sort_unstable();

    let mut node_json: Vec<Value> = Vec::with_capacity(node_count);
    for (index, node) in doc.nodes.iter().enumerate() {
        let mut object = serde_json::Map::new();
        let name = if node.name.is_empty() {
            format!("node{index}")
        } else {
            node.name.clone()
        };
        object.insert("name".to_string(), json!(name));
        if !children[index].is_empty() {
            object.insert("children".to_string(), json!(children[index]));
        }
        if node.position.iter().any(|v| v.abs() > 1e-8) {
            object.insert("translation".to_string(), json!(node.position.map(sane)));
        }
        let rotation = util::normalize_quat(node.rotation);
        if (rotation[0].abs() + rotation[1].abs() + rotation[2].abs() > 1e-6)
            || (rotation[3] - 1.0).abs() > 1e-6
        {
            object.insert("rotation".to_string(), json!(rotation.map(sane)));
        }
        if node.scale.iter().any(|v| (*v - 1.0).abs() > 1e-8) {
            object.insert("scale".to_string(), json!(node.scale.map(sane)));
        }
        if let Some(mesh_slot) = node
            .mesh
            .and_then(|m| mesh_map.get(m as usize).copied().flatten())
        {
            object.insert("mesh".to_string(), json!(mesh_slot));
            let skin_slot = node
                .skin
                .or_else(|| {
                    doc.meshes
                        .get(node.mesh? as usize)
                        .and_then(|mesh| mesh.skin)
                })
                .and_then(|s| skin_map.get(s as usize).copied().flatten());
            if let Some(skin_slot) = skin_slot {
                object.insert("skin".to_string(), json!(skin_slot));
            }
        } else if let Some(skin_slot) = node
            .skin
            .and_then(|s| skin_map.get(s as usize).copied().flatten())
        {
            object.insert("skin".to_string(), json!(skin_slot));
        }
        let mut extensions = serde_json::Map::new();
        if let Some(visibility) = doc
            .node_visibility
            .iter()
            .find(|v| v.node as usize == index)
        {
            extensions.insert(
                "KHR_node_visibility".to_string(),
                json!({ "visible": visibility.visible }),
            );
            use_extension("KHR_node_visibility", &mut extensions_used);
        }
        if let Some(light_index) = doc
            .lights
            .iter()
            .position(|light| light.node as usize == index)
        {
            extensions.insert(
                "KHR_lights_punctual".to_string(),
                json!({ "light": light_index }),
            );
            use_extension("KHR_lights_punctual", &mut extensions_used);
        }
        if !extensions.is_empty() {
            object.insert("extensions".to_string(), Value::Object(extensions));
        }
        node_json.push(Value::Object(object));
    }

    // ---- 动画 ----
    let mut animations_json: Vec<Value> = Vec::new();
    let mut clip_order: Vec<String> = Vec::new();
    for clip in &doc.animations {
        if !clip_order.contains(&clip.name) {
            clip_order.push(clip.name.clone());
        }
    }
    for clip in &doc.morph_animations {
        if !clip_order.contains(&clip.name) {
            clip_order.push(clip.name.clone());
        }
    }
    for clip in &doc.pointer_animations {
        if !clip_order.contains(&clip.name) {
            clip_order.push(clip.name.clone());
        }
    }
    for name in &clip_order {
        let mut samplers: Vec<Value> = Vec::new();
        let mut channels: Vec<Value> = Vec::new();
        for clip in doc.animations.iter().filter(|clip| &clip.name == name) {
            for track in &clip.tracks {
                if track.node as usize >= doc.nodes.len() {
                    continue;
                }
                let components = match track.property.as_str() {
                    "rotation" => 4usize,
                    "translation" | "scale" => 3,
                    _ => continue,
                };
                if track.times.is_empty() || track.times.len() != track.values.len() {
                    continue;
                }
                let input = builder.f32_scalar(&track.times, true);
                let cubic = track.interpolation == INTERPOLATION_CUBIC
                    && track.in_tangents.len() >= track.values.len()
                    && track.out_tangents.len() >= track.values.len();
                let ty = if components == 4 { "VEC4" } else { "VEC3" };
                let output = if cubic {
                    let mut flattened: Vec<[f32; 4]> = Vec::with_capacity(track.times.len() * 3);
                    for i in 0..track.times.len() {
                        flattened.push(track.in_tangents[i]);
                        flattened.push(track.values[i]);
                        flattened.push(track.out_tangents[i]);
                    }
                    if components == 4 {
                        builder.vec4(&flattened, None)
                    } else {
                        let v3: Vec<[f32; 3]> = flattened
                            .iter()
                            .map(|v| [sane(v[0]), sane(v[1]), sane(v[2])])
                            .collect();
                        builder.vec3(&v3, false, None)
                    }
                } else if components == 4 {
                    builder.vec4(&track.values, None)
                } else {
                    let v3: Vec<[f32; 3]> = track
                        .values
                        .iter()
                        .map(|v| [sane(v[0]), sane(v[1]), sane(v[2])])
                        .collect();
                    builder.vec3(&v3, false, None)
                };
                let _ = ty;
                let interpolation = if track.interpolation == INTERPOLATION_STEP {
                    "STEP"
                } else if cubic {
                    "CUBICSPLINE"
                } else {
                    "LINEAR"
                };
                let sampler_index = samplers.len();
                samplers.push(json!({
                    "input": input,
                    "output": output,
                    "interpolation": interpolation,
                }));
                channels.push(json!({
                    "sampler": sampler_index,
                    "target": { "node": track.node, "path": track.property },
                }));
            }
        }
        // morph 权重通道
        for clip in doc
            .morph_animations
            .iter()
            .filter(|clip| &clip.name == name)
        {
            let mut meshes: Vec<u32> = Vec::new();
            for track in &clip.tracks {
                if !meshes.contains(&track.mesh) {
                    meshes.push(track.mesh);
                }
            }
            for mesh_id in meshes {
                let Some(node_index) = doc.nodes.iter().position(|node| node.mesh == Some(mesh_id))
                else {
                    continue;
                };
                let Some(set) = doc.morph_sets.iter().find(|set| set.mesh == mesh_id) else {
                    continue;
                };
                let target_count = set.targets.len();
                if target_count == 0 {
                    continue;
                }
                let tracks: Vec<&AirMorphTrack> = clip
                    .tracks
                    .iter()
                    .filter(|track| track.mesh == mesh_id)
                    .collect();
                let Some(times) = tracks
                    .iter()
                    .map(|track| &track.times)
                    .max_by_key(|times| times.len())
                    .cloned()
                else {
                    continue;
                };
                if times.is_empty() {
                    continue;
                }
                let mut flattened: Vec<f32> = Vec::with_capacity(times.len() * target_count);
                for (frame, time) in times.iter().enumerate() {
                    for target in 0..target_count {
                        let weight = tracks
                            .iter()
                            .find(|track| track.target as usize == target)
                            .map(|track| sample_weight(track, *time, frame))
                            .unwrap_or(0.0);
                        flattened.push(sane(weight));
                    }
                }
                let input = builder.f32_scalar(&times, true);
                let output = builder.f32_scalar(&flattened, false);
                let interpolation = if tracks
                    .iter()
                    .all(|track| track.interpolation == INTERPOLATION_STEP)
                {
                    "STEP"
                } else {
                    "LINEAR"
                };
                let sampler_index = samplers.len();
                samplers.push(json!({
                    "input": input,
                    "output": output,
                    "interpolation": interpolation,
                }));
                channels.push(json!({
                    "sampler": sampler_index,
                    "target": { "node": node_index, "path": "weights" },
                }));
            }
        }
        // KHR_animation_pointer 通道
        for clip in doc
            .pointer_animations
            .iter()
            .filter(|clip| &clip.name == name)
        {
            for track in &clip.tracks {
                if track.pointer.is_empty()
                    || track.times.is_empty()
                    || track.times.len() != track.values.len()
                {
                    continue;
                }
                let components = pointer_components(&track.pointer);
                let input = builder.f32_scalar(&track.times, true);
                let (ty, output) = match components {
                    4 => ("VEC4", builder.vec4(&track.values, None)),
                    3 => ("VEC3", {
                        let v3: Vec<[f32; 3]> = track
                            .values
                            .iter()
                            .map(|v| [sane(v[0]), sane(v[1]), sane(v[2])])
                            .collect();
                        builder.vec3(&v3, false, None)
                    }),
                    2 => ("VEC2", {
                        let v2: Vec<[f32; 2]> = track
                            .values
                            .iter()
                            .map(|v| [sane(v[0]), sane(v[1])])
                            .collect();
                        builder.vec2(&v2, false, None)
                    }),
                    _ => {
                        let v1: Vec<f32> = track.values.iter().map(|v| sane(v[0])).collect();
                        ("SCALAR", builder.f32_scalar(&v1, false))
                    }
                };
                let _ = ty;
                let interpolation = if track.interpolation == INTERPOLATION_STEP {
                    "STEP"
                } else {
                    "LINEAR"
                };
                let sampler_index = samplers.len();
                samplers.push(json!({
                    "input": input,
                    "output": output,
                    "interpolation": interpolation,
                }));
                channels.push(json!({
                    "sampler": sampler_index,
                    "target": {
                        "path": "pointer",
                        "extensions": {
                            "KHR_animation_pointer": { "pointer": track.pointer }
                        }
                    },
                }));
                use_extension("KHR_animation_pointer", &mut extensions_used);
            }
        }
        if channels.is_empty() {
            continue;
        }
        animations_json.push(json!({
            "name": name,
            "samplers": samplers,
            "channels": channels,
        }));
    }

    // ---- 顶层 JSON ----
    let mut pad = (4 - builder.bin.len() % 4) % 4;
    while pad > 0 {
        builder.bin.push(0);
        pad -= 1;
    }
    let mut root = serde_json::Map::new();
    root.insert(
        "asset".to_string(),
        json!({
            "version": "2.0",
            "generator": format!("ai-ide asset3d {} (AIR export)", env!("CARGO_PKG_VERSION")),
        }),
    );
    if !node_json.is_empty() {
        root.insert("scene".to_string(), json!(0));
        root.insert("scenes".to_string(), json!([{ "nodes": roots }]));
        root.insert("nodes".to_string(), json!(node_json));
    }
    if !mesh_json.is_empty() {
        root.insert("meshes".to_string(), json!(mesh_json));
    }
    if !material_json.is_empty() {
        root.insert("materials".to_string(), json!(material_json));
    }
    if !bank.textures.is_empty() {
        root.insert("textures".to_string(), json!(bank.textures));
        root.insert("images".to_string(), json!(bank.images));
        root.insert(
            "samplers".to_string(),
            json!([{ "magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497 }]),
        );
    }
    if !builder.accessors.is_empty() {
        root.insert("accessors".to_string(), json!(builder.accessors));
        root.insert("bufferViews".to_string(), json!(builder.views));
    }
    root.insert(
        "buffers".to_string(),
        json!([{ "byteLength": builder.bin.len() }]),
    );
    if !skins_json.is_empty() {
        root.insert("skins".to_string(), json!(skins_json));
    }
    if !animations_json.is_empty() {
        root.insert("animations".to_string(), json!(animations_json));
    }
    if !doc.lights.is_empty() {
        let lights: Vec<Value> = doc
            .lights
            .iter()
            .map(|light| {
                let mut value = json!({
                    "type": if light.kind.is_empty() { "point" } else { light.kind.as_str() },
                    "name": light.name,
                    "color": light.color.map(sane),
                    "intensity": sane(light.intensity),
                });
                if light.range > 0.0 {
                    value["range"] = json!(sane(light.range));
                }
                if light.kind == "spot" {
                    value["spot"] = json!({
                        "innerConeAngle": sane(light.inner_cone_angle),
                        "outerConeAngle": sane(light.outer_cone_angle),
                    });
                }
                value
            })
            .collect();
        root.insert(
            "extensions".to_string(),
            json!({ "KHR_lights_punctual": { "lights": lights } }),
        );
        use_extension("KHR_lights_punctual", &mut extensions_used);
    }
    if !extensions_used.is_empty() {
        root.insert("extensionsUsed".to_string(), json!(extensions_used));
    }

    let warnings = std::mem::take(&mut bank.warnings);
    Ok(Built {
        json: Value::Object(root),
        bin: builder.bin,
        warnings,
    })
}

/// 构造一个 glTF `textureInfo`（可带 `scale`/`strength` 与 `KHR_texture_transform`）。
fn texture_info(
    doc: &AirDoc,
    bank: &mut ImageBank<'_>,
    material: u32,
    slot: &str,
    texture: Option<u32>,
    extra: Option<(&str, f32)>,
) -> Option<Value> {
    let gltf_texture = bank.texture(texture?)?;
    let mut info = serde_json::Map::new();
    info.insert("index".to_string(), json!(gltf_texture));
    if let Some((key, value)) = extra {
        if (value - 1.0).abs() > 1e-6 {
            info.insert(key.to_string(), json!(value));
        }
    }
    if let Some(transform) = doc
        .texture_transforms
        .iter()
        .find(|t| t.material == material && t.slot == slot)
    {
        info.insert(
            "extensions".to_string(),
            json!({
                "KHR_texture_transform": {
                    "offset": transform.offset,
                    "rotation": transform.rotation,
                    "scale": transform.scale,
                    "texCoord": transform.tex_coord,
                }
            }),
        );
    }
    Some(Value::Object(info))
}

fn sample_weight(track: &AirMorphTrack, time: f32, frame_hint: usize) -> f32 {
    if track.times.len() == track.weights.len() && !track.times.is_empty() {
        if let Some(&exact) = track.times.get(frame_hint) {
            if (exact - time).abs() <= 1e-6 {
                return track.weights[frame_hint];
            }
        }
        // 最近时间点采样（morph 轨道通常共用同一时间轴）。
        let mut best = 0usize;
        let mut best_delta = f32::INFINITY;
        for (i, &t) in track.times.iter().enumerate() {
            let delta = (t - time).abs();
            if delta < best_delta {
                best_delta = delta;
                best = i;
            }
        }
        return track.weights.get(best).copied().unwrap_or(0.0);
    }
    track.weights.first().copied().unwrap_or(0.0)
}

fn pointer_components(pointer: &str) -> usize {
    if pointer.ends_with("/baseColorFactor") {
        4
    } else if pointer.ends_with("ColorFactor") || pointer.ends_with("/emissiveFactor") {
        3
    } else if pointer.ends_with("/offset") || pointer.ends_with("/scale") {
        2
    } else {
        1
    }
}

#[allow(clippy::too_many_arguments)]
fn build_material(
    doc: &AirDoc,
    index: u32,
    material: &AirMaterial,
    ext: Option<&AirMaterialExtension>,
    bank: &mut ImageBank<'_>,
    use_extension: &mut dyn FnMut(&str, &mut Vec<String>),
    extensions_used: &mut Vec<String>,
) -> Value {
    let mut value = serde_json::Map::new();
    value.insert(
        "name".to_string(),
        json!(if material.name.is_empty() {
            format!("material{index}")
        } else {
            material.name.clone()
        }),
    );

    let mut pbr = serde_json::Map::new();
    pbr.insert("baseColorFactor".to_string(), json!(material.base_color));
    pbr.insert("metallicFactor".to_string(), json!(sane(material.metallic)));
    pbr.insert(
        "roughnessFactor".to_string(),
        json!(sane(material.roughness)),
    );
    if let Some(info) = texture_info(
        doc,
        bank,
        index,
        "baseColorTexture",
        material.base_color_texture,
        None,
    ) {
        pbr.insert("baseColorTexture".to_string(), info);
    }
    // 金属/粗糙度：优先用打包 ORM；只有分开的金属度/粗糙度贴图时现场打包一张 PNG。
    let mr_texture = if material.metallic_roughness_texture.is_some() {
        texture_info(
            doc,
            bank,
            index,
            "metallicRoughnessTexture",
            material.metallic_roughness_texture,
            None,
        )
    } else if material.metallic_texture.is_some() || material.roughness_texture.is_some() {
        bank.packed_orm(material.metallic_texture, material.roughness_texture)
            .and_then(|gltf_texture| {
                let mut info = serde_json::Map::new();
                info.insert("index".to_string(), json!(gltf_texture));
                if let Some(transform) = doc
                    .texture_transforms
                    .iter()
                    .find(|t| t.material == index && t.slot == "metallicRoughnessTexture")
                {
                    info.insert(
                        "extensions".to_string(),
                        json!({
                            "KHR_texture_transform": {
                                "offset": transform.offset,
                                "rotation": transform.rotation,
                                "scale": transform.scale,
                                "texCoord": transform.tex_coord,
                            }
                        }),
                    );
                }
                Some(Value::Object(info))
            })
    } else {
        None
    };
    if let Some(info) = mr_texture {
        pbr.insert("metallicRoughnessTexture".to_string(), info);
    }
    value.insert("pbrMetallicRoughness".to_string(), Value::Object(pbr));
    if let Some(info) = texture_info(
        doc,
        bank,
        index,
        "normalTexture",
        material.normal_texture,
        Some(("scale", material.normal_scale)),
    ) {
        value.insert("normalTexture".to_string(), info);
    }
    let mut occlusion = texture_info(
        doc,
        bank,
        index,
        "occlusionTexture",
        material.occlusion_texture,
        Some(("strength", material.occlusion_strength)),
    );
    if let Some(info) = &mut occlusion {
        if let Some(object) = info.as_object_mut() {
            // occlusion_strength 恰好等于 1 时 glTF 缺省即 1，可以省略；但保留无妨。
            object.remove("strength");
            if (material.occlusion_strength - 1.0).abs() > 1e-6 {
                object.insert(
                    "strength".to_string(),
                    json!(sane(material.occlusion_strength)),
                );
            }
        }
        value.insert("occlusionTexture".to_string(), occlusion.clone().unwrap());
    }
    if let Some(info) = texture_info(
        doc,
        bank,
        index,
        "emissiveTexture",
        material.emissive_texture,
        None,
    ) {
        value.insert("emissiveTexture".to_string(), info);
    }
    if material.emissive_factor.iter().any(|v| v.abs() > 1e-6) {
        value.insert(
            "emissiveFactor".to_string(),
            json!(material.emissive_factor.map(sane)),
        );
    }
    if material.double_sided {
        value.insert("doubleSided".to_string(), json!(true));
    }

    let mut extensions = serde_json::Map::new();
    if let Some(ext) = ext {
        if ext.alpha_blend {
            value.insert("alphaMode".to_string(), json!("BLEND"));
        } else if ext.alpha_mask {
            value.insert("alphaMode".to_string(), json!("MASK"));
            value.insert("alphaCutoff".to_string(), json!(sane(ext.alpha_cutoff)));
        }
        if ext.unlit {
            extensions.insert("KHR_materials_unlit".to_string(), json!({}));
            use_extension("KHR_materials_unlit", extensions_used);
        }
        if ext.transmission > 0.0 || ext.transmission_texture.is_some() {
            let mut object = serde_json::Map::new();
            object.insert(
                "transmissionFactor".to_string(),
                json!(sane(ext.transmission)),
            );
            if let Some(info) = texture_info(
                doc,
                bank,
                index,
                "transmissionTexture",
                ext.transmission_texture,
                None,
            ) {
                object.insert("transmissionTexture".to_string(), info);
            }
            extensions.insert(
                "KHR_materials_transmission".to_string(),
                Value::Object(object),
            );
            use_extension("KHR_materials_transmission", extensions_used);
        }
        if ext.thickness > 0.0 || ext.thickness_texture.is_some() {
            let mut object = serde_json::Map::new();
            object.insert("thicknessFactor".to_string(), json!(sane(ext.thickness)));
            if let Some(info) = texture_info(
                doc,
                bank,
                index,
                "thicknessTexture",
                ext.thickness_texture,
                None,
            ) {
                object.insert("thicknessTexture".to_string(), info);
            }
            if ext.attenuation_distance > 0.0 {
                object.insert(
                    "attenuationColor".to_string(),
                    json!(ext.attenuation_color.map(sane)),
                );
                object.insert(
                    "attenuationDistance".to_string(),
                    json!(sane(ext.attenuation_distance)),
                );
            }
            extensions.insert("KHR_materials_volume".to_string(), Value::Object(object));
            use_extension("KHR_materials_volume", extensions_used);
        }
        if ext.ior > 0.0 {
            extensions.insert(
                "KHR_materials_ior".to_string(),
                json!({ "ior": sane(ext.ior) }),
            );
            use_extension("KHR_materials_ior", extensions_used);
        }
        if ext.dispersion > 0.0 {
            extensions.insert(
                "KHR_materials_dispersion".to_string(),
                json!({ "dispersion": sane(ext.dispersion) }),
            );
            use_extension("KHR_materials_dispersion", extensions_used);
        }
        if ext.scatter > 0.0 {
            extensions.insert(
                "KHR_materials_scatter".to_string(),
                json!({
                    "scatterStrengthFactor": sane(ext.scatter),
                    "multiscatterColorFactor": ext.scatter_color.map(sane),
                    "scatterAnisotropy": sane(ext.scatter_anisotropy),
                }),
            );
            use_extension("KHR_materials_scatter", extensions_used);
        }
        if (ext.emissive_strength - 1.0).abs() > 1e-6 || ext.has_emissive_strength {
            extensions.insert(
                "KHR_materials_emissive_strength".to_string(),
                json!({ "emissiveStrength": sane(ext.emissive_strength) }),
            );
            use_extension("KHR_materials_emissive_strength", extensions_used);
        }
        if (ext.specular_factor - 1.0).abs() > 1e-6
            || ext
                .specular_color_factor
                .iter()
                .any(|v| (*v - 1.0).abs() > 1e-6)
        {
            extensions.insert(
                "KHR_materials_specular".to_string(),
                json!({
                    "specularFactor": sane(ext.specular_factor),
                    "specularColorFactor": ext.specular_color_factor.map(sane),
                }),
            );
            use_extension("KHR_materials_specular", extensions_used);
        }
        if ext.sheen_color_factor.iter().any(|v| v.abs() > 1e-6) || ext.sheen_roughness_factor > 0.0
        {
            extensions.insert(
                "KHR_materials_sheen".to_string(),
                json!({
                    "sheenColorFactor": ext.sheen_color_factor.map(sane),
                    "sheenRoughnessFactor": sane(ext.sheen_roughness_factor),
                }),
            );
            use_extension("KHR_materials_sheen", extensions_used);
        }
        if ext.clearcoat_factor > 0.0
            || ext.clearcoat_texture.is_some()
            || ext.clearcoat_roughness_texture.is_some()
            || ext.clearcoat_normal_texture.is_some()
        {
            let mut object = serde_json::Map::new();
            object.insert(
                "clearcoatFactor".to_string(),
                json!(sane(ext.clearcoat_factor)),
            );
            object.insert(
                "clearcoatRoughnessFactor".to_string(),
                json!(sane(ext.clearcoat_roughness_factor)),
            );
            if let Some(info) = texture_info(
                doc,
                bank,
                index,
                "clearcoatTexture",
                ext.clearcoat_texture,
                None,
            ) {
                object.insert("clearcoatTexture".to_string(), info);
            }
            if let Some(info) = texture_info(
                doc,
                bank,
                index,
                "clearcoatRoughnessTexture",
                ext.clearcoat_roughness_texture,
                None,
            ) {
                object.insert("clearcoatRoughnessTexture".to_string(), info);
            }
            if let Some(info) = texture_info(
                doc,
                bank,
                index,
                "clearcoatNormalTexture",
                ext.clearcoat_normal_texture,
                None,
            ) {
                object.insert("clearcoatNormalTexture".to_string(), info);
            }
            extensions.insert("KHR_materials_clearcoat".to_string(), Value::Object(object));
            use_extension("KHR_materials_clearcoat", extensions_used);
        }
        if ext.iridescence_factor > 0.0 || ext.iridescence_texture.is_some() {
            let mut object = serde_json::Map::new();
            object.insert(
                "iridescenceFactor".to_string(),
                json!(sane(ext.iridescence_factor)),
            );
            object.insert(
                "iridescenceIor".to_string(),
                json!(sane(ext.iridescence_ior)),
            );
            object.insert(
                "iridescenceThicknessMinimum".to_string(),
                json!(sane(ext.iridescence_thickness_min)),
            );
            object.insert(
                "iridescenceThicknessMaximum".to_string(),
                json!(sane(ext.iridescence_thickness_max)),
            );
            if let Some(info) = texture_info(
                doc,
                bank,
                index,
                "iridescenceTexture",
                ext.iridescence_texture,
                None,
            ) {
                object.insert("iridescenceTexture".to_string(), info);
            }
            if let Some(info) = texture_info(
                doc,
                bank,
                index,
                "iridescenceThicknessTexture",
                ext.iridescence_thickness_texture,
                None,
            ) {
                object.insert("iridescenceThicknessTexture".to_string(), info);
            }
            extensions.insert(
                "KHR_materials_iridescence".to_string(),
                Value::Object(object),
            );
            use_extension("KHR_materials_iridescence", extensions_used);
        }
        if ext.anisotropy_strength > 0.0 {
            let mut object = serde_json::Map::new();
            object.insert(
                "anisotropyStrength".to_string(),
                json!(sane(ext.anisotropy_strength)),
            );
            object.insert(
                "anisotropyRotation".to_string(),
                json!(sane(ext.anisotropy_rotation)),
            );
            if let Some(info) = texture_info(
                doc,
                bank,
                index,
                "anisotropyTexture",
                ext.anisotropy_texture,
                None,
            ) {
                object.insert("anisotropyTexture".to_string(), info);
            }
            extensions.insert(
                "KHR_materials_anisotropy".to_string(),
                Value::Object(object),
            );
            use_extension("KHR_materials_anisotropy", extensions_used);
        }
        if ext.diffuse_transmission_factor > 0.0 || ext.diffuse_transmission_texture.is_some() {
            let mut object = serde_json::Map::new();
            object.insert(
                "diffuseTransmissionFactor".to_string(),
                json!(sane(ext.diffuse_transmission_factor)),
            );
            object.insert(
                "diffuseTransmissionColorFactor".to_string(),
                json!(ext.diffuse_transmission_color_factor.map(sane)),
            );
            if let Some(info) = texture_info(
                doc,
                bank,
                index,
                "diffuseTransmissionTexture",
                ext.diffuse_transmission_texture,
                None,
            ) {
                object.insert("diffuseTransmissionTexture".to_string(), info);
            }
            if let Some(info) = texture_info(
                doc,
                bank,
                index,
                "diffuseTransmissionColorTexture",
                ext.diffuse_transmission_color_texture,
                None,
            ) {
                object.insert("diffuseTransmissionColorTexture".to_string(), info);
            }
            extensions.insert(
                "KHR_materials_diffuse_transmission".to_string(),
                Value::Object(object),
            );
            use_extension("KHR_materials_diffuse_transmission", extensions_used);
        }
        if ext.retroreflection_factor > 0.0 {
            let mut object = serde_json::Map::new();
            object.insert(
                "retroreflectionFactor".to_string(),
                json!(sane(ext.retroreflection_factor)),
            );
            if let Some(info) = texture_info(
                doc,
                bank,
                index,
                "retroreflectionTexture",
                ext.retroreflection_texture,
                None,
            ) {
                object.insert("retroreflectionTexture".to_string(), info);
            }
            extensions.insert(
                "KHR_materials_retroreflection".to_string(),
                Value::Object(object),
            );
            use_extension("KHR_materials_retroreflection", extensions_used);
        }
    }
    if !extensions.is_empty() {
        value.insert("extensions".to_string(), Value::Object(extensions));
    }
    Value::Object(value)
}

/// 生成一个 primitive：`map` 为空表示沿用 mesh 的完整顶点数组，否则
/// `map[local] = 原始顶点下标`，属性按子集重建。
fn push_primitive(
    builder: &mut Builder,
    mesh: &AirMesh,
    map: &[u32],
    local_indices: &[u32],
    morph: Option<&AirMorphSet>,
    material_slot: Option<usize>,
) -> Value {
    let original_count = mesh.positions.len();
    let count = if map.is_empty() {
        original_count
    } else {
        map.len()
    };
    let positions: Vec<[f32; 3]> = if map.is_empty() {
        mesh.positions.clone()
    } else {
        map.iter()
            .map(|&i| {
                mesh.positions
                    .get(i as usize)
                    .copied()
                    .unwrap_or([0.0, 0.0, 0.0])
            })
            .collect()
    };
    let mut attributes = serde_json::Map::new();
    let position = builder.vec3(&positions, true, Some(TARGET_ARRAY_BUFFER));
    attributes.insert("POSITION".to_string(), json!(position));
    if mesh.normals.len() == original_count {
        let normals: Vec<[f32; 3]> = (0..count)
            .map(|i| {
                let original = if map.is_empty() { i } else { map[i] as usize };
                let v = util::normalize(mesh.normals[original], [0.0, 1.0, 0.0]);
                [sane(v[0]), sane(v[1]), sane(v[2])]
            })
            .collect();
        let accessor = builder.vec3(&normals, false, Some(TARGET_ARRAY_BUFFER));
        attributes.insert("NORMAL".to_string(), json!(accessor));
    }
    if mesh.uvs.len() == original_count {
        let uvs: Vec<[f32; 2]> = (0..count)
            .map(|i| {
                let original = if map.is_empty() { i } else { map[i] as usize };
                mesh.uvs[original]
            })
            .collect();
        let accessor = builder.vec2(&uvs, false, Some(TARGET_ARRAY_BUFFER));
        attributes.insert("TEXCOORD_0".to_string(), json!(accessor));
    }
    if mesh.colors.len() == original_count {
        let colors: Vec<[f32; 4]> = (0..count)
            .map(|i| {
                let original = if map.is_empty() { i } else { map[i] as usize };
                mesh.colors[original]
            })
            .collect();
        let accessor = builder.vec4(&colors, Some(TARGET_ARRAY_BUFFER));
        attributes.insert("COLOR_0".to_string(), json!(accessor));
    }
    if mesh.joints.len() == original_count && mesh.weights.len() == original_count {
        let joints: Vec<[u16; 4]> = (0..count)
            .map(|i| {
                let original = if map.is_empty() { i } else { map[i] as usize };
                mesh.joints[original]
            })
            .collect();
        let joints = builder.u16_vec4(&joints);
        attributes.insert("JOINTS_0".to_string(), json!(joints));
        let weights: Vec<[f32; 4]> = (0..count)
            .map(|i| {
                let original = if map.is_empty() { i } else { map[i] as usize };
                let w = mesh.weights[original];
                [sane(w[0]), sane(w[1]), sane(w[2]), sane(w[3])]
            })
            .collect();
        let weights = builder.vec4(&weights, Some(TARGET_ARRAY_BUFFER));
        attributes.insert("WEIGHTS_0".to_string(), json!(weights));
    }
    let mut targets: Vec<Value> = Vec::new();
    if let Some(set) = morph {
        for target in &set.targets {
            let deltas: Vec<[f32; 3]> = (0..count)
                .map(|i| {
                    let original = if map.is_empty() { i } else { map[i] as usize };
                    target
                        .positions
                        .get(original)
                        .copied()
                        .unwrap_or([0.0, 0.0, 0.0])
                })
                .collect();
            let accessor = builder.vec3(&deltas, false, Some(TARGET_ARRAY_BUFFER));
            targets.push(json!({"POSITION": accessor}));
        }
    }
    let index_accessor = builder.indices(local_indices);
    let mut primitive = json!({
        "attributes": attributes,
        "indices": index_accessor,
        "mode": 4,
    });
    if let Some(slot) = material_slot {
        primitive["material"] = json!(slot);
    }
    if !targets.is_empty() {
        primitive["targets"] = json!(targets);
    }
    primitive
}

/// 用自己的 glTF 导入器回读校验：结构、网格规模与抽样顶点必须与源 AIR 对得上。
pub fn verify(doc: &AirDoc, bytes: &[u8], hint: &str) -> Result<(), String> {
    let mut imported = AirDoc::new("glb", hint);
    let mut fetch = |_path: &str| -> Option<Vec<u8>> { None };
    crate::gltf::import(&mut imported, bytes, hint, true, false, &mut fetch)
        .map_err(|err| format!("glTF 回读自检失败（不会写出坏文件）：{err}"))?;
    let expected_meshes: Vec<&AirMesh> = doc
        .meshes
        .iter()
        .filter(|mesh| !mesh.positions.is_empty() && mesh_has_triangles(mesh))
        .collect();
    if imported.meshes.len() != expected_meshes.len() {
        return Err(format!(
            "glTF 回读自检失败：网格数 {} → {}",
            expected_meshes.len(),
            imported.meshes.len()
        ));
    }
    if imported.materials.len() != doc.materials.len() {
        return Err(format!(
            "glTF 回读自检失败：材质数 {} → {}",
            doc.materials.len(),
            imported.materials.len()
        ));
    }
    if imported.nodes.len() != doc.nodes.len() && !doc.nodes.is_empty() {
        return Err(format!(
            "glTF 回读自检失败：节点数 {} → {}",
            doc.nodes.len(),
            imported.nodes.len()
        ));
    }
    for (a, b) in expected_meshes.iter().zip(imported.meshes.iter()) {
        // 多材质网格导出时会把顶点按 primitive 拆开，回读顶点数可能变化；
        // 这里逐三角形角点比对几何（角点顺序在「按段拆分 + 按段拼回」后保持不变）。
        let total_triangles = a.indices.len() / 3;
        let mut raw_segments: Vec<(Option<u32>, u32, u32)> = Vec::new();
        if a.material_parts.is_empty() {
            raw_segments.push((None, 0, total_triangles as u32));
        } else {
            for part in &a.material_parts {
                raw_segments.push((part.material, part.triangle_offset, part.triangle_count));
            }
        }
        let mut cursor = 0usize;
        let mut expected_parts: Vec<(usize, Option<u32>)> = Vec::new();
        for (material, offset, triangles) in raw_segments {
            if triangles == 0 {
                continue;
            }
            let start = (offset as usize).min(total_triangles) * 3;
            let end = (start + (triangles as usize) * 3).min(total_triangles * 3);
            if start >= end {
                continue;
            }
            let material_slot =
                material.and_then(|m| doc.materials.iter().position(|mat| mat.index == m));
            expected_parts.push(((end - start) / 3, material_slot.map(|s| s as u32)));
            for &index in &a.indices[start..end] {
                if cursor >= b.indices.len() {
                    return Err(format!(
                        "glTF 回读自检失败：网格 `{}` 三角形数量不足（期望至少 {} 个角点，回读 {}）",
                        a.name,
                        cursor + 1,
                        b.indices.len()
                    ));
                }
                let expected_index = index as usize;
                let actual_index = b.indices[cursor] as usize;
                let (Some(pa), Some(pb)) = (
                    a.positions.get(expected_index),
                    b.positions.get(actual_index),
                ) else {
                    return Err(format!(
                        "glTF 回读自检失败：网格 `{}` 角点索引越界（{} / {}）",
                        a.name, expected_index, actual_index
                    ));
                };
                if (0..3).any(|c| (pa[c] - pb[c]).abs() > 1e-4) {
                    return Err(format!(
                        "glTF 回读自检失败：网格 `{}` 第 {} 个角点位置不一致 {pa:?} → {pb:?}",
                        a.name, cursor
                    ));
                }
                if a.uvs.len() == a.positions.len() && b.uvs.len() == b.positions.len() {
                    let ua = a.uvs[expected_index];
                    let ub = b.uvs[actual_index];
                    if (ua[0] - ub[0]).abs() > 1e-4 || (ua[1] - ub[1]).abs() > 1e-4 {
                        return Err(format!(
                            "glTF 回读自检失败：网格 `{}` 第 {} 个角点 UV 不一致 {ua:?} → {ub:?}",
                            a.name, cursor
                        ));
                    }
                }
                cursor += 1;
            }
        }
        if cursor != b.indices.len() {
            return Err(format!(
                "glTF 回读自检失败：网格 `{}` 三角形角点数 {} → {}",
                a.name,
                cursor,
                b.indices.len()
            ));
        }
        if b.material_parts.len() != expected_parts.len() {
            return Err(format!(
                "glTF 回读自检失败：网格 `{}` 材质分段数 {} → {}",
                a.name,
                expected_parts.len(),
                b.material_parts.len()
            ));
        }
        for (slot, (triangles, material)) in expected_parts.iter().enumerate() {
            let got = &b.material_parts[slot];
            if got.triangle_count as usize != *triangles || got.material != *material {
                return Err(format!(
                    "glTF 回读自检失败：网格 `{}` 第 {} 个材质段不一致（{} 三角形 / 材质 {:?}）",
                    a.name, slot, triangles, material
                ));
            }
        }
    }
    // 检查动画名至少都写进去了（空轨道片段会被归一化丢弃，不强制一一对应）。
    let names: HashSet<&str> = imported
        .animations
        .iter()
        .map(|clip| clip.name.as_str())
        .chain(
            imported
                .morph_animations
                .iter()
                .map(|clip| clip.name.as_str()),
        )
        .chain(
            imported
                .pointer_animations
                .iter()
                .map(|clip| clip.name.as_str()),
        )
        .collect();
    for clip in &doc.animations {
        if !clip.tracks.is_empty() && !names.contains(clip.name.as_str()) {
            return Err(format!(
                "glTF 回读自检失败：动画 `{}` 没有出现在回读结果里",
                clip.name
            ));
        }
    }
    Ok(())
}

fn mesh_has_triangles(mesh: &AirMesh) -> bool {
    let total_triangles = mesh.indices.len() / 3;
    if total_triangles == 0 {
        return false;
    }
    if mesh.material_parts.is_empty() {
        return true;
    }
    mesh.material_parts
        .iter()
        .any(|part| part.triangle_count > 0 && (part.triangle_offset as usize) < total_triangles)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn triangle_doc() -> AirDoc {
        let mut doc = AirDoc::new("glb", "tri.glb");
        doc.nodes.push(AirNode {
            index: 0,
            name: "Root".to_string(),
            path: "Root".to_string(),
            parent: None,
            position: [1.0, 2.0, 3.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            mesh: Some(0),
            skin: None,
        });
        doc.materials.push(AirMaterial {
            index: 0,
            name: "Skin".to_string(),
            base_color: [0.5, 0.25, 0.125, 1.0],
            metallic: 0.0,
            roughness: 0.75,
            ..Default::default()
        });
        let mut mesh = AirMesh::default();
        mesh.name = "tri".to_string();
        mesh.node = "Root".to_string();
        mesh.positions = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        mesh.normals = vec![[0.0, 0.0, 1.0]; 3];
        mesh.uvs = vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
        mesh.indices = vec![0, 1, 2];
        mesh.material_parts.push(MaterialPart {
            material: Some(0),
            material_name: "Skin".to_string(),
            triangle_offset: 0,
            triangle_count: 1,
        });
        mesh.aabb_min = [0.0, 0.0, 0.0];
        mesh.aabb_max = [1.0, 1.0, 0.0];
        mesh.source_vertex_count = 3;
        mesh.source_face_count = 1;
        mesh.source_triangle_count = 1;
        doc.meshes.push(mesh);
        doc.finalize();
        doc
    }

    #[test]
    fn glb_round_trips_geometry_and_node_transform() {
        let doc = triangle_doc();
        let bytes = encode_glb(&doc).expect("编码 GLB");
        assert_eq!(&bytes[0..4], b"glTF");
        let mut back = AirDoc::new("glb", "export.glb");
        let mut fetch = |_: &str| None;
        crate::gltf::import(&mut back, &bytes, "export.glb", true, false, &mut fetch)
            .expect("回读");
        assert_eq!(back.meshes.len(), 1);
        assert_eq!(back.meshes[0].positions, doc.meshes[0].positions);
        assert_eq!(back.meshes[0].uvs, doc.meshes[0].uvs);
        assert_eq!(back.meshes[0].indices, doc.meshes[0].indices);
        assert_eq!(back.materials[0].base_color, [0.5, 0.25, 0.125, 1.0]);
        assert_eq!(back.nodes[0].position, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn gltf_round_trips_via_data_uri() {
        let doc = triangle_doc();
        let bytes = encode_gltf(&doc).expect("编码 gltf");
        let mut back = AirDoc::new("gltf", "export.gltf");
        let mut fetch = |_: &str| None;
        crate::gltf::import(&mut back, &bytes, "export.gltf", true, false, &mut fetch)
            .expect("回读");
        assert_eq!(back.meshes.len(), 1);
        assert_eq!(back.meshes[0].positions.len(), 3);
    }

    #[test]
    fn skinned_mesh_with_animation_round_trips() {
        let mut doc = triangle_doc();
        doc.meshes[0].joints = vec![[0, 1, 0, 0]; 3];
        doc.meshes[0].weights = vec![[1.0, 0.0, 0.0, 0.0]; 3];
        doc.meshes[0].skin = Some(0);
        doc.nodes[0].skin = Some(0);
        doc.nodes.push(AirNode {
            index: 1,
            name: "Bone".to_string(),
            path: "Root/Bone".to_string(),
            parent: Some(0),
            position: [0.0, 0.5, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            mesh: None,
            skin: None,
        });
        doc.skins.push(AirSkin {
            index: 0,
            name: "Rig".to_string(),
            joints: vec![0, 1],
            inverse_bind_matrices: vec![util::identity4(); 2],
        });
        doc.animations.push(AirAnimation {
            name: "Walk".to_string(),
            duration: 1.0,
            tracks: vec![AirTrack {
                node: 1,
                property: "rotation".to_string(),
                interpolation: INTERPOLATION_LINEAR.to_string(),
                times: vec![0.0, 1.0],
                values: vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.7071068, 0.7071068]],
                ..Default::default()
            }],
            notifies: Vec::new(),
            root_motion: None,
        });
        doc.finalize();
        let bytes = encode_glb(&doc).expect("编码 GLB");
        let mut back = AirDoc::new("glb", "export.glb");
        let mut fetch = |_: &str| None;
        crate::gltf::import(&mut back, &bytes, "export.glb", true, false, &mut fetch)
            .expect("回读");
        assert_eq!(back.skins.len(), 1);
        assert_eq!(back.skins[0].joints, vec![0, 1]);
        assert_eq!(back.animations.len(), 1);
        assert_eq!(back.animations[0].name, "Walk");
        assert_eq!(back.animations[0].tracks.len(), 1);
        assert_eq!(back.animations[0].tracks[0].values.len(), 2);
    }

    #[test]
    fn embeds_texture_bytes_and_material_reference() {
        let mut doc = triangle_doc();
        // 1x1 PNG
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        doc.textures.push(AirTexture {
            index: 0,
            name: "base.png".to_string(),
            slot: slot::BASE_COLOR.to_string(),
            mime_type: "image/png".to_string(),
            width: Some(1),
            height: Some(1),
            bytes: 68,
            embedded: true,
            data_base64: Some(PNG.to_string()),
            source_path: None,
        });
        doc.materials[0].base_color_texture = Some(0);
        doc.finalize();
        let bytes = encode_glb(&doc).expect("编码 GLB");
        let mut back = AirDoc::new("glb", "export.glb");
        let mut fetch = |_: &str| None;
        crate::gltf::import(&mut back, &bytes, "export.glb", true, false, &mut fetch)
            .expect("回读");
        assert_eq!(back.textures.len(), 1);
        assert_eq!(back.materials[0].base_color_texture, Some(0));
        assert!(back.textures[0].data_base64.is_some() || back.textures[0].bytes > 0);
    }

    #[test]
    fn morph_targets_round_trip() {
        let mut doc = triangle_doc();
        doc.morph_sets.push(AirMorphSet {
            mesh: 0,
            targets: vec![AirMorphTarget {
                name: "smile".to_string(),
                positions: vec![[0.0, 0.0, 0.0], [0.0, 0.1, 0.0], [0.0, 0.0, 0.0]],
                ..Default::default()
            }],
            default_weights: vec![0.0],
        });
        doc.finalize();
        let bytes = encode_glb(&doc).expect("编码 GLB");
        let mut back = AirDoc::new("glb", "export.glb");
        let mut fetch = |_: &str| None;
        crate::gltf::import(&mut back, &bytes, "export.glb", true, false, &mut fetch)
            .expect("回读");
        assert_eq!(back.morph_sets.len(), 1);
        assert_eq!(back.morph_sets[0].targets[0].name, "smile");
    }
}
