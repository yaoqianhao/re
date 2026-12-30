//! 按「预览里穿了哪几件」裁剪导出的 GLB：**导出 = 预览所见**。
//!
//! ## 为什么需要它
//!
//! 女性基座（`female_base_tifa_master.glb`）把 37 件服装 + 4 种发型都烘在**同一个
//! mesh 的 97 个 primitive** 里，用材质名分组（`Wardrobe|套|件` / `Hair|风格|件`）。
//! 预览侧按 `MeshSection` 剔除非当前穿着再光栅化；但导出走的是「源 GLB 重新起一份 →
//! 叠补丁 → 落盘」，**不做这一步就会把全部衣物一起写进产物**：宿主打开时 37 套衣服
//! 叠着画，文件也还是 1 GB。
//!
//! 本模块把「预览里被隐藏的材质」从 GLB 里真正裁掉，并把因此变成死数据的东西一并
//! 剪干净（材质 / 贴图 / 图像 / 采样器 / accessor / bufferView / BIN 字节）。
//! 只删 primitive 不剪二进制的话，文件大小一点不变，等于没做。
//!
//! ## 边界
//!
//! - **按材质名匹配，不按下标**：`apply_face_shape` 会重排材质表，导出中途的材质下标
//!   与载入时不一致；名字才是稳定的锚点。
//! - **只动 primitive，不动骨骼 / 蒙皮 / 动画 / 节点层级**：骨架、joints、IBM、权重
//!   全部原样保留，被丢材质的件只是不再被引用。
//! - 某个 mesh 的全部 primitive 都被丢掉时，连 mesh 一起删，并把引用它的节点上的
//!   `mesh` / `skin` / `weights` 摘掉（空 mesh 不是合法 glTF）。节点本身保留：它可能
//!   还有子节点或动画轨道指着它，删节点要连带重排所有索引，得不偿失。
//! - 保留下来的 primitive / accessor 数据**逐字节原样拷贝**，不重新计算任何几何。

use std::collections::BTreeSet;

use nh_core::{Error, Result};
use serde_json::{json, Value};

use crate::glb::GlbFile;

/// 记账 schema。
pub const GARMENT_FILTER_SCHEMA: &str = "nh-garment-filter/1";

/// 裁剪回执（配方与界面回执共用）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GarmentFilterReport {
    /// 调用方请求丢掉的材质名。
    pub requested: Vec<String>,
    /// 真的在 GLB 里命中并丢掉的材质名（去重、字典序）。
    pub dropped: Vec<String>,
    /// 请求了但 GLB 材质表里没有的名字（多半是资产换版后的旧分组，不算错）。
    pub missing: Vec<String>,
    pub primitives_before: usize,
    pub primitives_after: usize,
    pub materials_before: usize,
    pub materials_after: usize,
    pub textures_before: usize,
    pub textures_after: usize,
    pub images_before: usize,
    pub images_after: usize,
    pub accessors_before: usize,
    pub accessors_after: usize,
    pub buffer_views_before: usize,
    pub buffer_views_after: usize,
    /// 裁剪前后的 BIN 字节数（GLB 体积的主体）。
    pub bytes_before: usize,
    pub bytes_after: usize,
}

impl GarmentFilterReport {
    /// 是否真的裁掉了东西。
    pub fn changed(&self) -> bool {
        self.primitives_after < self.primitives_before
    }

    pub fn freed_bytes(&self) -> usize {
        self.bytes_before.saturating_sub(self.bytes_after)
    }

    /// 一行回执（界面状态行 / 命令行走同一句）。
    pub fn summary(&self) -> String {
        if !self.changed() {
            return "衣物筛选：没有需要裁掉的件（产物保持完整）".to_string();
        }
        format!(
            "衣物筛选：隐去 {} 组材质 / {} 个 primitive，{:.1} MB → {:.1} MB",
            self.dropped.len(),
            self.primitives_before - self.primitives_after,
            self.bytes_before as f64 / (1024.0 * 1024.0),
            self.bytes_after as f64 / (1024.0 * 1024.0),
        )
    }

    pub fn to_json(&self) -> Value {
        json!({
            "schema": GARMENT_FILTER_SCHEMA,
            "dropped_materials": self.dropped,
            "missing_materials": self.missing,
            "primitives": {"before": self.primitives_before, "after": self.primitives_after},
            "materials": {"before": self.materials_before, "after": self.materials_after},
            "textures": {"before": self.textures_before, "after": self.textures_after},
            "images": {"before": self.images_before, "after": self.images_after},
            "accessors": {"before": self.accessors_before, "after": self.accessors_after},
            "buffer_views": {"before": self.buffer_views_before, "after": self.buffer_views_after},
            "bytes": {"before": self.bytes_before, "after": self.bytes_after},
        })
    }
}

/// 把 `drop_names` 指到的材质连同其 primitive 从 GLB 里裁掉，并剪掉由此产生的死数据。
///
/// `file` 按值传入：没有可裁的东西时原样返回，不做一次 1 GB 的 BIN 拷贝。
pub fn retain_garments(
    file: GlbFile,
    drop_names: &BTreeSet<String>,
) -> Result<(GlbFile, GarmentFilterReport)> {
    let mut report = GarmentFilterReport {
        requested: drop_names.iter().cloned().collect(),
        primitives_before: count_primitives(&file.json),
        materials_before: file.array("materials").len(),
        textures_before: file.array("textures").len(),
        images_before: file.array("images").len(),
        accessors_before: file.array("accessors").len(),
        buffer_views_before: file.array("bufferViews").len(),
        bytes_before: file.bin.len(),
        ..Default::default()
    };

    if drop_names.is_empty() || report.materials_before == 0 {
        finish_unchanged(&mut report);
        return Ok((file, report));
    }

    let GlbFile {
        mut json,
        bin,
        version,
    } = file;

    // 材质名 → 下标。重名材质一并丢（同名即同一件，分组本来就按名字算）。
    let names: Vec<Option<String>> = json["materials"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| row["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut dropped_indices: BTreeSet<usize> = BTreeSet::new();
    let mut dropped: BTreeSet<String> = BTreeSet::new();
    for (index, name) in names.iter().enumerate() {
        let Some(name) = name else { continue };
        if drop_names.contains(name) {
            dropped_indices.insert(index);
            dropped.insert(name.clone());
        }
    }
    report.missing = drop_names
        .iter()
        .filter(|name| !names.iter().flatten().any(|existing| existing == *name))
        .cloned()
        .collect();
    report.dropped = dropped.into_iter().collect();

    if dropped_indices.is_empty() {
        finish_unchanged(&mut report);
        return Ok((GlbFile { json, bin, version }, report));
    }

    // ---- 1. 按材质丢 primitive ----
    let mesh_count = json["meshes"].as_array().map(Vec::len).unwrap_or(0);
    let mut empty_meshes: BTreeSet<usize> = BTreeSet::new();
    for mesh_index in 0..mesh_count {
        let Some(primitives) = json["meshes"][mesh_index]["primitives"].as_array_mut() else {
            continue;
        };
        primitives.retain(|primitive| !primitive_dropped(primitive, &dropped_indices));
        if primitives.is_empty() {
            empty_meshes.insert(mesh_index);
        }
    }

    // ---- 2. 空 mesh 连节点引用一起摘掉 ----
    if !empty_meshes.is_empty() {
        let mut remap: Vec<Option<usize>> = Vec::with_capacity(mesh_count);
        let mut kept: Vec<Value> = Vec::with_capacity(mesh_count - empty_meshes.len());
        for mesh_index in 0..mesh_count {
            if empty_meshes.contains(&mesh_index) {
                remap.push(None);
            } else {
                remap.push(Some(kept.len()));
                kept.push(json["meshes"][mesh_index].clone());
            }
        }
        if kept.is_empty() {
            return Err(Error::Gltf(
                "裁剪后没有任何网格：当前选择把所有衣物连同本体网格都隐藏了".into(),
            ));
        }
        json["meshes"] = Value::Array(kept);
        if let Some(nodes) = json["nodes"].as_array_mut() {
            for node in nodes.iter_mut() {
                let Some(object) = node.as_object_mut() else {
                    continue;
                };
                let Some(old) = object.get("mesh").and_then(Value::as_u64) else {
                    continue;
                };
                match remap.get(old as usize).copied().flatten() {
                    Some(new) => {
                        object.insert("mesh".into(), json!(new));
                    }
                    None => {
                        // 空 mesh 的节点没有几何，`skin` / `weights` 也就没有意义。
                        object.remove("mesh");
                        object.remove("skin");
                        object.remove("weights");
                    }
                }
            }
        }
    }

    // ---- 3. 剪掉不再被引用的材质 ----
    let mut used_materials: BTreeSet<usize> = BTreeSet::new();
    for mesh in json["meshes"].as_array().into_iter().flatten() {
        for primitive in mesh["primitives"].as_array().into_iter().flatten() {
            if let Some(index) = primitive["material"].as_u64() {
                used_materials.insert(index as usize);
            }
            for mapping in primitive["extensions"]["KHR_materials_variants"]["mappings"]
                .as_array()
                .into_iter()
                .flatten()
            {
                if let Some(index) = mapping["material"].as_u64() {
                    used_materials.insert(index as usize);
                }
            }
        }
    }
    let material_map = remap_table(used_materials.iter().copied(), report.materials_before);
    replace_array(&mut json, "materials", &material_map);
    for mesh in json["meshes"].as_array_mut().into_iter().flatten() {
        for primitive in mesh["primitives"].as_array_mut().into_iter().flatten() {
            if let Some(object) = primitive.as_object_mut() {
                if let Some(index) = object.get("material").and_then(Value::as_u64) {
                    if let Some(new) = material_map.get(index as usize).copied().flatten() {
                        object.insert("material".into(), json!(new));
                    }
                }
                if let Some(mappings) = object
                    .get_mut("extensions")
                    .and_then(|ext| ext.get_mut("KHR_materials_variants"))
                    .and_then(|variants| variants.get_mut("mappings"))
                    .and_then(Value::as_array_mut)
                {
                    mappings.retain_mut(|mapping| {
                        let Some(index) = mapping["material"].as_u64() else {
                            return false;
                        };
                        match material_map.get(index as usize).copied().flatten() {
                            Some(new) => {
                                mapping["material"] = json!(new);
                                true
                            }
                            None => false,
                        }
                    });
                }
            }
        }
    }

    // ---- 4. 剪贴图 / 图像 / 采样器 ----
    let mut used_textures: BTreeSet<usize> = BTreeSet::new();
    for material in json["materials"].as_array().into_iter().flatten() {
        gather_texture_refs(material, &mut used_textures);
    }
    let texture_map = remap_table(used_textures.iter().copied(), report.textures_before);
    for material in json["materials"].as_array_mut().into_iter().flatten() {
        rewrite_texture_refs(material, &texture_map);
    }
    replace_array(&mut json, "textures", &texture_map);

    let mut used_images: BTreeSet<usize> = BTreeSet::new();
    let mut used_samplers: BTreeSet<usize> = BTreeSet::new();
    for texture in json["textures"].as_array().into_iter().flatten() {
        if let Some(index) = texture["source"].as_u64() {
            used_images.insert(index as usize);
        }
        if let Some(index) = texture["sampler"].as_u64() {
            used_samplers.insert(index as usize);
        }
        // `KHR_texture_basisu` 这类扩展把图源挂在 texture.extensions 下。
        for extension in texture["extensions"].as_object().into_iter().flatten() {
            if let Some(index) = extension.1["source"].as_u64() {
                used_images.insert(index as usize);
            }
        }
    }
    let image_map = remap_table(used_images.iter().copied(), report.images_before);
    let sampler_total = json["samplers"].as_array().map(Vec::len).unwrap_or(0);
    let sampler_map = remap_table(used_samplers.iter().copied(), sampler_total);
    for texture in json["textures"].as_array_mut().into_iter().flatten() {
        let Some(object) = texture.as_object_mut() else {
            continue;
        };
        if let Some(index) = object.get("source").and_then(Value::as_u64) {
            match image_map.get(index as usize).copied().flatten() {
                Some(new) => {
                    object.insert("source".into(), json!(new));
                }
                None => {
                    object.remove("source");
                }
            }
        }
        if let Some(index) = object.get("sampler").and_then(Value::as_u64) {
            match sampler_map.get(index as usize).copied().flatten() {
                Some(new) => {
                    object.insert("sampler".into(), json!(new));
                }
                None => {
                    object.remove("sampler");
                }
            }
        }
        if let Some(extensions) = object.get_mut("extensions").and_then(Value::as_object_mut) {
            for extension in extensions.values_mut() {
                if let Some(index) = extension["source"].as_u64() {
                    if let Some(new) = image_map.get(index as usize).copied().flatten() {
                        extension["source"] = json!(new);
                    }
                }
            }
        }
    }
    replace_array(&mut json, "images", &image_map);
    replace_array(&mut json, "samplers", &sampler_map);

    // ---- 5. 剪 accessor：只留还在被 primitive / skin / animation 引用的 ----
    let mut used_accessors: BTreeSet<usize> = BTreeSet::new();
    for mesh in json["meshes"].as_array().into_iter().flatten() {
        for primitive in mesh["primitives"].as_array().into_iter().flatten() {
            for accessor in primitive["attributes"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(_, value)| value.as_u64())
            {
                used_accessors.insert(accessor as usize);
            }
            if let Some(index) = primitive["indices"].as_u64() {
                used_accessors.insert(index as usize);
            }
            for target in primitive["targets"].as_array().into_iter().flatten() {
                for accessor in target
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter_map(|(_, value)| value.as_u64())
                {
                    used_accessors.insert(accessor as usize);
                }
            }
        }
    }
    for skin in json["skins"].as_array().into_iter().flatten() {
        if let Some(index) = skin["inverseBindMatrices"].as_u64() {
            used_accessors.insert(index as usize);
        }
    }
    for animation in json["animations"].as_array().into_iter().flatten() {
        for sampler in animation["samplers"].as_array().into_iter().flatten() {
            for key in ["input", "output"] {
                if let Some(index) = sampler[key].as_u64() {
                    used_accessors.insert(index as usize);
                }
            }
        }
    }
    let accessor_map = remap_table(used_accessors.iter().copied(), report.accessors_before);
    replace_array(&mut json, "accessors", &accessor_map);
    rewrite_accessor_refs(&mut json, &accessor_map);

    // ---- 6. 剪 bufferView，并把 BIN 重排 ----
    let mut used_views: BTreeSet<usize> = BTreeSet::new();
    for accessor in json["accessors"].as_array().into_iter().flatten() {
        if let Some(index) = accessor["bufferView"].as_u64() {
            used_views.insert(index as usize);
        }
        for sparse_key in ["indices", "values"] {
            if let Some(index) = accessor["sparse"][sparse_key]["bufferView"].as_u64() {
                used_views.insert(index as usize);
            }
        }
    }
    for image in json["images"].as_array().into_iter().flatten() {
        if let Some(index) = image["bufferView"].as_u64() {
            used_views.insert(index as usize);
        }
    }
    let views: Vec<Value> = json["bufferViews"].as_array().cloned().unwrap_or_default();
    let view_map = remap_table(used_views.iter().copied(), views.len());
    let kept_views: Vec<(usize, &Value)> = views
        .iter()
        .enumerate()
        .filter(|(old, _)| view_map.get(*old).copied().flatten().is_some())
        .collect();
    let kept_bytes: usize = kept_views
        .iter()
        .map(|(_, view)| view["byteLength"].as_u64().unwrap_or(0) as usize + 4)
        .sum();
    let mut packed: Vec<u8> = Vec::with_capacity(kept_bytes);
    let mut new_views: Vec<Value> = Vec::with_capacity(kept_views.len());
    for (old, view) in kept_views {
        let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize;
        let length = view["byteLength"].as_u64().unwrap_or(0) as usize;
        let end = offset.checked_add(length).ok_or_else(|| {
            Error::Gltf(format!("bufferView {old} 的 byteOffset + byteLength 溢出"))
        })?;
        if end > bin.len() {
            return Err(Error::Gltf(format!(
                "bufferView {old} 越界（{end} > {}）",
                bin.len()
            )));
        }
        // glTF 要求 bufferView 起点按 accessor 分量对齐；统一按 4 字节对齐最稳。
        while !packed.len().is_multiple_of(4) {
            packed.push(0);
        }
        let mut moved = view.clone();
        moved["byteOffset"] = json!(packed.len());
        packed.extend_from_slice(&bin[offset..end]);
        new_views.push(moved);
    }
    json["bufferViews"] = Value::Array(new_views);
    rewrite_buffer_view_refs(&mut json, &view_map);
    if let Some(buffer) = json["buffers"]
        .as_array_mut()
        .and_then(|buffers| buffers.first_mut())
        .and_then(Value::as_object_mut)
    {
        buffer.insert("byteLength".into(), json!(packed.len()));
    }

    report.primitives_after = count_primitives(&json);
    report.materials_after = json["materials"].as_array().map(Vec::len).unwrap_or(0);
    report.textures_after = json["textures"].as_array().map(Vec::len).unwrap_or(0);
    report.images_after = json["images"].as_array().map(Vec::len).unwrap_or(0);
    report.accessors_after = json["accessors"].as_array().map(Vec::len).unwrap_or(0);
    report.buffer_views_after = json["bufferViews"].as_array().map(Vec::len).unwrap_or(0);
    report.bytes_after = packed.len();

    Ok((
        GlbFile {
            json,
            bin: packed,
            version,
        },
        report,
    ))
}

fn finish_unchanged(report: &mut GarmentFilterReport) {
    report.primitives_after = report.primitives_before;
    report.materials_after = report.materials_before;
    report.textures_after = report.textures_before;
    report.images_after = report.images_before;
    report.accessors_after = report.accessors_before;
    report.buffer_views_after = report.buffer_views_before;
    report.bytes_after = report.bytes_before;
}

fn count_primitives(json: &Value) -> usize {
    json["meshes"]
        .as_array()
        .map(|meshes| {
            meshes
                .iter()
                .map(|mesh| {
                    mesh["primitives"]
                        .as_array()
                        .map(Vec::len)
                        .unwrap_or_default()
                })
                .sum()
        })
        .unwrap_or_default()
}

/// primitive 是否该丢：基础材质被丢，且（若有变体映射）变体也全被丢。
fn primitive_dropped(primitive: &Value, dropped: &BTreeSet<usize>) -> bool {
    let base = primitive["material"]
        .as_u64()
        .map(|index| dropped.contains(&(index as usize)));
    let variants: Vec<bool> = primitive["extensions"]["KHR_materials_variants"]["mappings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|mapping| mapping["material"].as_u64())
        .map(|index| dropped.contains(&(index as usize)))
        .collect();
    match (base, variants.is_empty()) {
        (Some(base), true) => base,
        (_, false) => base.unwrap_or(true) && variants.iter().all(|dropped| *dropped),
        _ => false,
    }
}

/// old → new 的下标映射表；未被选中的位置是 `None`。
fn remap_table(kept: impl Iterator<Item = usize>, total: usize) -> Vec<Option<usize>> {
    let mut map: Vec<Option<usize>> = vec![None; total];
    let mut next = 0usize;
    for old in kept {
        if let Some(slot) = map.get_mut(old) {
            if slot.is_none() {
                *slot = Some(next);
                next += 1;
            }
        }
    }
    map
}

/// 按映射表原地替换数组（保留原有字段名，数组不存在时不动它）。
fn replace_array(json: &mut Value, key: &str, map: &[Option<usize>]) {
    let Some(rows) = json[key].as_array().cloned() else {
        return;
    };
    let mut kept: Vec<Value> = Vec::with_capacity(rows.len());
    for (old, row) in rows.into_iter().enumerate() {
        if map.get(old).copied().flatten().is_some() {
            kept.push(row);
        }
    }
    json[key] = Value::Array(kept);
}

/// 递归收集材质里所有 `xxxTexture.index`。
fn gather_texture_refs(value: &Value, out: &mut BTreeSet<usize>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if key.ends_with("Texture") {
                    if let Some(index) = child["index"].as_u64() {
                        out.insert(index as usize);
                    }
                }
                gather_texture_refs(child, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| gather_texture_refs(item, out)),
        _ => {}
    }
}

/// 就地重写材质里所有 `xxxTexture.index`。
fn rewrite_texture_refs(value: &mut Value, map: &[Option<usize>]) {
    match value {
        Value::Object(object) => {
            let keys: Vec<String> = object.keys().cloned().collect();
            for key in keys {
                if !key.ends_with("Texture") {
                    continue;
                }
                let Some(index) = object.get(&key).and_then(|info| info["index"].as_u64()) else {
                    continue;
                };
                let Some(new) = map.get(index as usize).copied().flatten() else {
                    // 引用了被剪掉的贴图：整个 textureInfo 一起去掉，
                    // 让材质退回纯因子，而不是留一个悬空下标。
                    object.remove(&key);
                    continue;
                };
                if let Some(info) = object.get_mut(&key).and_then(Value::as_object_mut) {
                    info.insert("index".into(), json!(new));
                }
            }
            for child in object.values_mut() {
                rewrite_texture_refs(child, map);
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| rewrite_texture_refs(item, map)),
        _ => {}
    }
}

/// 重写所有 accessor 引用（primitive 属性 / 索引 / morph target / skin / animation）。
fn rewrite_accessor_refs(json: &mut Value, map: &[Option<usize>]) {
    for mesh in json["meshes"].as_array_mut().into_iter().flatten() {
        for primitive in mesh["primitives"].as_array_mut().into_iter().flatten() {
            if let Some(attributes) = primitive
                .get_mut("attributes")
                .and_then(Value::as_object_mut)
            {
                for value in attributes.values_mut() {
                    remap_index(value, map);
                }
            }
            if let Some(indices) = primitive.get_mut("indices") {
                remap_index(indices, map);
            }
            if let Some(targets) = primitive.get_mut("targets").and_then(Value::as_array_mut) {
                for target in targets {
                    if let Some(object) = target.as_object_mut() {
                        for value in object.values_mut() {
                            remap_index(value, map);
                        }
                    }
                }
            }
        }
    }
    for skin in json["skins"].as_array_mut().into_iter().flatten() {
        if let Some(ibm) = skin.get_mut("inverseBindMatrices") {
            remap_index(ibm, map);
        }
    }
    for animation in json["animations"].as_array_mut().into_iter().flatten() {
        for sampler in animation["samplers"].as_array_mut().into_iter().flatten() {
            for key in ["input", "output"] {
                if let Some(value) = sampler.get_mut(key) {
                    remap_index(value, map);
                }
            }
        }
    }
}

/// 重写 accessor / image 对 bufferView 的引用。
fn rewrite_buffer_view_refs(json: &mut Value, map: &[Option<usize>]) {
    for accessor in json["accessors"].as_array_mut().into_iter().flatten() {
        if let Some(view) = accessor.get_mut("bufferView") {
            remap_index(view, map);
        }
        if let Some(sparse) = accessor.get_mut("sparse") {
            for key in ["indices", "values"] {
                if let Some(part) = sparse.get_mut(key) {
                    if let Some(view) = part.get_mut("bufferView") {
                        remap_index(view, map);
                    }
                }
            }
        }
    }
    for image in json["images"].as_array_mut().into_iter().flatten() {
        if let Some(view) = image.get_mut("bufferView") {
            remap_index(view, map);
        }
    }
}

/// 单个下标就地重映射。`map` 里没有的位置保持原样（悬空引用由体检报）。
fn remap_index(value: &mut Value, map: &[Option<usize>]) {
    if let Some(old) = value.as_u64() {
        if let Some(new) = map.get(old as usize).copied().flatten() {
            *value = json!(new);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|name| (*name).to_string()).collect()
    }

    /// 两件材质（本体 / 裙子）、一条贴图、一条图像、一条采样器，BIN 里五个 bufferView。
    ///
    /// 裙子带贴图，本体不带：这样丢掉裙子时，贴图 / 图像 / 采样器必须一起被剪掉，
    /// 而本体的顶点与索引必须逐字节留在原处。
    fn fixture() -> GlbFile {
        let mut bin = Vec::new();
        for vertex in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for component in vertex {
                bin.extend_from_slice(&component.to_le_bytes());
            }
        }
        for index in [0u16, 1, 2] {
            bin.extend_from_slice(&index.to_le_bytes());
        }
        bin.extend_from_slice(b"IMG0");
        for vertex in [[2.0f32, 0.0, 0.0], [3.0, 0.0, 0.0], [2.0, 1.0, 0.0]] {
            for component in vertex {
                bin.extend_from_slice(&component.to_le_bytes());
            }
        }
        for index in [0u16, 1, 2] {
            bin.extend_from_slice(&index.to_le_bytes());
        }
        let json = json!({
            "asset": {"version": "2.0", "generator": "test"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": 36, "target": 34962},
                {"buffer": 0, "byteOffset": 36, "byteLength": 6, "target": 34963},
                {"buffer": 0, "byteOffset": 42, "byteLength": 4},
                {"buffer": 0, "byteOffset": 46, "byteLength": 36, "target": 34962},
                {"buffer": 0, "byteOffset": 82, "byteLength": 6, "target": 34963}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"},
                {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"},
                {"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC3"},
                {"bufferView": 4, "componentType": 5123, "count": 3, "type": "SCALAR"}
            ],
            "materials": [
                {"name": "body", "pbrMetallicRoughness": {"baseColorFactor": [1, 1, 1, 1]}},
                {
                    "name": "Wardrobe|Classic|skirt",
                    "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}
                }
            ],
            "textures": [{"source": 0, "sampler": 0}],
            "images": [{"bufferView": 2, "mimeType": "image/png"}],
            "samplers": [{"magFilter": 9729}],
            "meshes": [{
                "name": "body",
                "primitives": [
                    {"attributes": {"POSITION": 0}, "indices": 1, "material": 0},
                    {"attributes": {"POSITION": 2}, "indices": 3, "material": 1}
                ]
            }],
            "nodes": [{"name": "body", "mesh": 0, "skin": 0}],
            "skins": [{"joints": [0]}],
            "scenes": [{"nodes": [0]}],
            "scene": 0
        });
        GlbFile {
            json,
            bin,
            version: 2,
        }
    }

    #[test]
    fn drops_material_and_repacks_bin() {
        let before = fixture();
        let before_bin = before.bin.clone();
        let (after, report) = retain_garments(before, &names(&["Wardrobe|Classic|skirt"])).unwrap();

        assert!(report.changed());
        assert_eq!(report.dropped, vec!["Wardrobe|Classic|skirt".to_string()]);
        assert!(report.missing.is_empty());
        assert_eq!((report.primitives_before, report.primitives_after), (2, 1));
        assert_eq!((report.materials_before, report.materials_after), (2, 1));
        assert_eq!((report.textures_before, report.textures_after), (1, 0));
        assert_eq!((report.images_before, report.images_after), (1, 0));
        assert_eq!((report.accessors_before, report.accessors_after), (4, 2));
        assert_eq!(
            (report.buffer_views_before, report.buffer_views_after),
            (5, 2)
        );

        // 本体那两段（36 + 6 字节）原样留在新 BIN 的开头，贴图与裙子数据不再占位。
        assert_eq!(report.bytes_after, 42);
        assert_eq!(after.bin.len(), 42);
        assert_eq!(&after.bin[..36], &before_bin[..36]);
        assert_eq!(&after.bin[36..42], &before_bin[36..42]);
        assert_eq!(
            after.json["buffers"][0]["byteLength"].as_u64().unwrap() as usize,
            42
        );

        // primitive 下标重排：留下的本体还是 0 号 accessor，材质表里只剩本体。
        let primitives = after.json["meshes"][0]["primitives"].as_array().unwrap();
        assert_eq!(primitives.len(), 1);
        assert_eq!(primitives[0]["material"], json!(0));
        assert_eq!(primitives[0]["attributes"]["POSITION"], json!(0));
        assert_eq!(primitives[0]["indices"], json!(1));
        assert_eq!(after.json["materials"][0]["name"], json!("body"));
        assert!(after.json["textures"].as_array().unwrap().is_empty());

        // 数据还能按新下标读回来（不是只改了 JSON）。
        let (_, positions) = after.accessor_f32(0).unwrap();
        assert_eq!(positions, vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        assert!(report.summary().contains("衣物筛选"));
    }

    #[test]
    fn removes_mesh_whose_primitives_are_all_dropped() {
        let mut file = fixture();
        file.json["meshes"].as_array_mut().unwrap().push(json!({
            "name": "skirt_only",
            "primitives": [{"attributes": {"POSITION": 2}, "indices": 3, "material": 1}]
        }));
        file.json["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name": "skirt", "mesh": 1, "skin": 0}));
        file.json["scenes"][0]["nodes"] = json!([0, 1]);

        let (after, report) = retain_garments(file, &names(&["Wardrobe|Classic|skirt"])).unwrap();
        assert_eq!(report.primitives_before, 3);
        assert_eq!(report.primitives_after, 1);
        assert_eq!(after.json["meshes"].as_array().unwrap().len(), 1);

        // 节点本身保留（可能有子节点/动画指着它），但空 mesh 的引用必须摘掉。
        let node = &after.json["nodes"][1];
        assert!(node.get("mesh").is_none(), "空 mesh 的节点不该再引用 mesh");
        assert!(node.get("skin").is_none(), "没有几何的节点不该留 skin");
        assert!(node.get("weights").is_none());
        assert_eq!(after.json["scenes"][0]["nodes"], json!([0, 1]));
        // 保留下来的节点 mesh 下标要跟着重排（这里 0 号保留，仍是 0）。
        assert_eq!(after.json["nodes"][0]["mesh"], json!(0));
    }

    #[test]
    fn missing_material_is_reported_and_file_untouched() {
        let before = fixture();
        let before_json = before.json.clone();
        let before_bin = before.bin.clone();
        let (after, report) = retain_garments(before, &names(&["Wardrobe|Nope"])).unwrap();

        assert!(!report.changed());
        assert_eq!(report.missing, vec!["Wardrobe|Nope".to_string()]);
        assert!(report.dropped.is_empty());
        assert_eq!(after.json, before_json);
        assert_eq!(after.bin, before_bin);
        assert_eq!(report.bytes_before, report.bytes_after);
    }

    #[test]
    fn empty_selection_is_a_noop() {
        let before = fixture();
        let before_json = before.json.clone();
        let (after, report) = retain_garments(before, &BTreeSet::new()).unwrap();
        assert!(!report.changed());
        assert!(report.requested.is_empty());
        assert_eq!(after.json, before_json);
    }

    #[test]
    fn shared_texture_survives_when_a_kept_material_still_uses_it() {
        let mut file = fixture();
        // 本体也引用同一条贴图：丢裙子不能把本体还在用的图剪掉。
        file.json["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index": 0});
        let (after, report) = retain_garments(file, &names(&["Wardrobe|Classic|skirt"])).unwrap();

        assert!(report.changed());
        assert_eq!(report.textures_after, 1);
        assert_eq!(report.images_after, 1);
        assert_eq!(report.images_before, 1);
        assert_eq!(
            after.json["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"],
            json!(0)
        );
        // 图像唯一的 4 字节仍在新 BIN 里（不能因为引用计数写错就丢图）。
        assert!(after.bin.ends_with(b"IMG0"));
    }

    #[test]
    fn absent_optional_fields_are_not_materialized_as_null() {
        let mut file = fixture();
        // 零填充 accessor（合法：没有 bufferView）挂在本体上，剪枝后不能变成 "bufferView": null
        // ——glTF 里 null 不是合法整数，Blender / 校验器会直接拒。
        file.json["accessors"]
            .as_array_mut()
            .unwrap()
            .push(json!({"componentType": 5126, "count": 1, "type": "VEC3"}));
        file.json["meshes"][0]["primitives"][0]["attributes"]["NORMAL"] = json!(4);

        let (after, _) = retain_garments(file, &names(&["Wardrobe|Classic|skirt"])).unwrap();
        let accessor = after.json["accessors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["componentType"] == json!(5126) && row["count"] == json!(1))
            .expect("零填充 accessor 应被保留");
        assert!(
            !accessor.as_object().unwrap().contains_key("bufferView"),
            "缺失的 bufferView 不能补成 null：{accessor}"
        );
        assert!(!accessor.as_object().unwrap().contains_key("sparse"));
        // 引用了零填充 accessor 的 primitive 属性下标也要跟着重排：
        // 旧 4 号（pos/idx 各两条之后）→ 新 2 号。
        assert_eq!(
            after.json["meshes"][0]["primitives"][0]["attributes"]["NORMAL"],
            json!(2)
        );
    }
}
