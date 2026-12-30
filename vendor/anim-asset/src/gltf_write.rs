//! glTF/GLB 回写：只改动画，不改 mesh / material / skin。
//!
//! 做法：读取源 GLB 的 JSON 与 BIN，保留原 BIN 前缀与所有非动画数据；把
//! 每条 `AnimClip` 的 TRS（以及可解析的 morph weights）按 `bake_fps` 采样，
//! 追加新的 bufferView/accessor 与 animation 条目。原文件不覆盖。
//!
//! 限制：只支持带内嵌 BIN 的 `.glb`；材质 pointer / 可见性轨道没有 glTF
//! 对应，会记录 warning 并跳过。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use r3e_anim_core::compile::CompileOptions;
use r3e_anim_core::doc::{AnimDocument, AnimTrack, Channel, KeyValue, TargetRef};
use r3e_anim_core::eval::sample_track;
use serde_json::{json, Value};

use crate::snapshot::AssetSnapshot;
use crate::AssetError;

const GLB_MAGIC: u32 = 0x4654_6C67;
const CHUNK_JSON: u32 = 0x4E4F_534A;
const CHUNK_BIN: u32 = 0x004E_4942;

/// 回写结果。
#[derive(Debug, Clone)]
pub struct GlbWriteReport {
    pub animations: usize,
    pub channels: usize,
    pub bytes: u64,
    pub warnings: Vec<String>,
}

/// 把编辑文档写回 GLB；`out` 不能与 `source` 相同。
pub fn write_glb(
    doc: &AnimDocument,
    snapshot: &AssetSnapshot,
    options: &CompileOptions,
    source: &Path,
    out: &Path,
) -> Result<GlbWriteReport, AssetError> {
    if same_path(source, out) {
        return Err(AssetError::Export(
            "回写目标不能是源文件（源 GLB 必须保留）".to_string(),
        ));
    }
    if source.extension().and_then(|ext| ext.to_str()) != Some("glb") {
        return Err(AssetError::Export(
            "glTF 回写目前只支持 .glb（内嵌 BIN）".to_string(),
        ));
    }
    let bytes = std::fs::read(source)
        .map_err(|err| AssetError::Export(format!("读取源 GLB 失败: {err}")))?;
    let (mut json, mut bin) = parse_glb(&bytes)?;
    let requested: HashSet<String> = doc.clips.iter().map(clip_animation_name).collect();
    let mut existing: Vec<Value> = json
        .get("animations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (index, animation) in existing.iter_mut().enumerate() {
        if animation.get("name").is_none() {
            animation["name"] = json!(format!("animation{index}"));
        }
    }
    let before = existing.len();
    existing.retain(|animation| {
        animation
            .get("name")
            .and_then(Value::as_str)
            .is_none_or(|name| !requested.contains(name))
    });
    let replaced = existing.len() != before;
    json["animations"] = Value::Array(existing.clone());
    if replaced {
        prune_unused(&mut json, &mut bin)?;
    }
    let base_len = bin.len();
    let mut views: Vec<Value> = json
        .get("bufferViews")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut accessors: Vec<Value> = json
        .get("accessors")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut appended: Vec<u8> = Vec::new();
    let mut warnings = Vec::new();
    let mut new_animations = Vec::new();

    let nodes = json
        .get("nodes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut mesh_nodes: HashMap<u32, usize> = HashMap::new();
    for (index, node) in nodes.iter().enumerate() {
        if let Some(mesh) = node.get("mesh").and_then(Value::as_u64) {
            mesh_nodes.entry(mesh as u32).or_insert(index);
        }
    }

    let fps = if options.bake_fps > 1.0e-3 {
        options.bake_fps
    } else {
        30.0
    };
    let mut channel_count = 0usize;
    for clip in &doc.clips {
        let duration = clip_duration(clip);
        let times = bake_times(duration, fps);
        let mut samplers = Vec::new();
        let mut channels = Vec::new();
        let mut morph_tracks: BTreeMap<u32, Vec<&AnimTrack>> = BTreeMap::new();
        for track in &clip.tracks {
            match &track.target {
                TargetRef::Node { id, .. } => {
                    let node = usize::try_from(id.get()).unwrap_or(usize::MAX);
                    if node >= nodes.len() {
                        warnings.push(format!(
                            "跳过 `{}`：节点 #{} 不在 GLB 里",
                            clip.name,
                            id.get()
                        ));
                        continue;
                    }
                    let property = match track.channel {
                        Channel::Translation => "translation",
                        Channel::Rotation => "rotation",
                        Channel::Scale => "scale",
                        _ => {
                            warnings.push(format!("跳过 `{}` 的非 TRS 节点轨道", clip.name));
                            continue;
                        }
                    };
                    let components = if property == "rotation" { 4 } else { 3 };
                    let values: Vec<f32> = times
                        .iter()
                        .flat_map(|time| {
                            let value = sample_track(track, *time)
                                .unwrap_or_else(|| default_value(track.channel));
                            value.to_array()[..components].to_vec()
                        })
                        .collect();
                    let input = add_accessor(
                        &mut views,
                        &mut accessors,
                        &mut appended,
                        base_len,
                        &times,
                        times.len(),
                        "SCALAR",
                        1,
                        true,
                    );
                    let output = add_accessor(
                        &mut views,
                        &mut accessors,
                        &mut appended,
                        base_len,
                        &values,
                        values.len() / components,
                        if components == 4 { "VEC4" } else { "VEC3" },
                        components,
                        false,
                    );
                    let sampler = samplers.len();
                    samplers.push(json!({
                        "input": input,
                        "output": output,
                        "interpolation": "LINEAR",
                    }));
                    channels.push(json!({
                        "sampler": sampler,
                        "target": { "node": node, "path": property },
                    }));
                    channel_count += 1;
                }
                TargetRef::Morph { mesh, .. } => {
                    morph_tracks.entry(mesh.0 as u32).or_default().push(track);
                }
                TargetRef::Material { .. }
                | TargetRef::Pointer { .. }
                | TargetRef::NodeVisibility { .. } => {
                    warnings.push(format!(
                        "跳过 `{}` 的材质/visibility 轨道（glTF 无对应）",
                        clip.name
                    ));
                }
            }
        }

        for (mesh, tracks) in morph_tracks {
            let Some(node) = mesh_nodes.get(&mesh).copied() else {
                warnings.push(format!("跳过 morph：网格 #{mesh} 没有对应节点"));
                continue;
            };
            let targets = snapshot
                .morph_targets
                .get(&mesh)
                .cloned()
                .unwrap_or_default();
            if targets.is_empty() {
                warnings.push(format!("跳过 morph：网格 #{mesh} 没有 target 名"));
                continue;
            }
            let defaults = snapshot
                .air
                .morph_sets
                .iter()
                .find(|set| set.mesh == mesh)
                .map(|set| set.default_weights.clone())
                .unwrap_or_else(|| vec![0.0; targets.len()]);
            let values: Vec<f32> = times
                .iter()
                .flat_map(|time| {
                    let mut row = vec![0.0f32; targets.len()];
                    for (index, default) in defaults.iter().enumerate() {
                        if let Some(slot) = row.get_mut(index) {
                            *slot = *default;
                        }
                    }
                    for track in &tracks {
                        if let TargetRef::Morph { target, .. } = &track.target {
                            if let Some(index) = targets.iter().position(|name| name == target) {
                                if let Some(slot) = row.get_mut(index) {
                                    *slot = match sample_track(track, *time) {
                                        Some(KeyValue::Scalar(value)) => value,
                                        _ => *slot,
                                    };
                                }
                            }
                        }
                    }
                    row
                })
                .collect();
            let input = add_accessor(
                &mut views,
                &mut accessors,
                &mut appended,
                base_len,
                &times,
                times.len(),
                "SCALAR",
                1,
                true,
            );
            let output = add_accessor(
                &mut views,
                &mut accessors,
                &mut appended,
                base_len,
                &values,
                values.len(),
                "SCALAR",
                1,
                false,
            );
            let sampler = samplers.len();
            samplers.push(json!({
                "input": input,
                "output": output,
                "interpolation": "LINEAR",
            }));
            channels.push(json!({
                "sampler": sampler,
                "target": { "node": node, "path": "weights" },
            }));
            channel_count += 1;
        }

        if channels.is_empty() {
            continue;
        }
        let name = clip_animation_name(clip);
        new_animations.push(json!({
            "name": name,
            "samplers": samplers,
            "channels": channels,
        }));
    }

    existing.extend(new_animations);
    let animation_count = existing.len();

    bin.extend(appended);
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    json["bufferViews"] = Value::Array(views);
    json["accessors"] = Value::Array(accessors);
    if !existing.is_empty() || json.get("animations").is_some() {
        json["animations"] = Value::Array(existing);
    }
    if let Some(buffer) = json
        .get_mut("buffers")
        .and_then(Value::as_array_mut)
        .and_then(|buffers| buffers.first_mut())
    {
        buffer["byteLength"] = json!(bin.len());
    } else {
        json["buffers"] = json!([{ "byteLength": bin.len() }]);
    }

    let out_bytes = build_glb(&json, &bin)?;
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| AssetError::Export(format!("创建输出目录失败: {err}")))?;
    }
    std::fs::write(out, &out_bytes)
        .map_err(|err| AssetError::Export(format!("写入 GLB 失败: {err}")))?;
    Ok(GlbWriteReport {
        animations: animation_count,
        channels: channel_count,
        bytes: out_bytes.len() as u64,
        warnings,
    })
}

fn same_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn clip_duration(clip: &r3e_anim_core::doc::AnimClip) -> f32 {
    let last = clip
        .tracks
        .iter()
        .flat_map(|track| track.keys.iter().map(|key| key.time))
        .fold(0.0f32, f32::max);
    clip.duration.max(last)
}

fn bake_times(duration: f32, fps: f32) -> Vec<f32> {
    let steps = (duration * fps).ceil().max(1.0) as usize;
    (0..=steps)
        .map(|step| duration * step as f32 / steps as f32)
        .collect()
}

fn default_value(channel: Channel) -> KeyValue {
    match channel {
        Channel::Translation | Channel::Scale => KeyValue::Vec3([0.0; 3]),
        Channel::Rotation => KeyValue::Quat([0.0, 0.0, 0.0, 1.0]),
        _ => KeyValue::Scalar(0.0),
    }
}

#[allow(clippy::too_many_arguments)]
fn add_accessor(
    views: &mut Vec<Value>,
    accessors: &mut Vec<Value>,
    appended: &mut Vec<u8>,
    base_len: usize,
    values: &[f32],
    count: usize,
    ty: &str,
    component_count: usize,
    with_minmax: bool,
) -> usize {
    while !appended.len().is_multiple_of(4) {
        appended.push(0);
    }
    let offset = appended.len();
    for value in values {
        appended.extend_from_slice(&value.to_le_bytes());
    }
    let view_index = views.len();
    views.push(json!({
        "buffer": 0,
        "byteOffset": base_len + offset,
        "byteLength": values.len() * 4,
    }));
    let mut accessor = json!({
        "bufferView": view_index,
        "componentType": 5126,
        "count": count,
        "type": ty,
    });
    if with_minmax {
        let min = values.iter().copied().fold(f32::INFINITY, f32::min);
        let max = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        accessor["min"] = json!([min]);
        accessor["max"] = json!([max]);
        let _ = component_count;
    }
    let index = accessors.len();
    accessors.push(accessor);
    index
}

fn clip_animation_name(clip: &r3e_anim_core::doc::AnimClip) -> String {
    if clip.name.is_empty() {
        format!("Clip {}", clip.id.0)
    } else {
        clip.name.clone()
    }
}

/// 删除只被已替换动画引用的 accessor / bufferView，并裁掉 BIN 尾部的孤立数据。
fn prune_unused(json: &mut Value, bin: &mut Vec<u8>) -> Result<(), AssetError> {
    let accessors = json
        .get("accessors")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let views = json
        .get("bufferViews")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if accessors.is_empty() {
        return Ok(());
    }
    let mut used_accessors = HashSet::new();
    if let Some(meshes) = json.get("meshes").and_then(Value::as_array) {
        for mesh in meshes {
            let Some(primitives) = mesh.get("primitives").and_then(Value::as_array) else {
                continue;
            };
            for primitive in primitives {
                if let Some(attributes) = primitive.get("attributes").and_then(Value::as_object) {
                    for value in attributes.values() {
                        if let Some(index) = value.as_u64() {
                            used_accessors.insert(index as usize);
                        }
                    }
                }
                if let Some(index) = primitive.get("indices").and_then(Value::as_u64) {
                    used_accessors.insert(index as usize);
                }
                if let Some(targets) = primitive.get("targets").and_then(Value::as_array) {
                    for target in targets {
                        if let Some(attributes) = target.as_object() {
                            for value in attributes.values() {
                                if let Some(index) = value.as_u64() {
                                    used_accessors.insert(index as usize);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(skins) = json.get("skins").and_then(Value::as_array) {
        for skin in skins {
            if let Some(index) = skin.get("inverseBindMatrices").and_then(Value::as_u64) {
                used_accessors.insert(index as usize);
            }
        }
    }
    if let Some(animations) = json.get("animations").and_then(Value::as_array) {
        for animation in animations {
            let Some(samplers) = animation.get("samplers").and_then(Value::as_array) else {
                continue;
            };
            for sampler in samplers {
                for key in ["input", "output"] {
                    if let Some(index) = sampler.get(key).and_then(Value::as_u64) {
                        used_accessors.insert(index as usize);
                    }
                }
            }
        }
    }

    let mut used_views = HashSet::new();
    for index in &used_accessors {
        let Some(accessor) = accessors.get(*index) else {
            continue;
        };
        if let Some(view) = accessor.get("bufferView").and_then(Value::as_u64) {
            used_views.insert(view as usize);
        }
        if let Some(sparse) = accessor.get("sparse") {
            for key in ["indices", "values"] {
                if let Some(view) = sparse
                    .get(key)
                    .and_then(|value| value.get("bufferView"))
                    .and_then(Value::as_u64)
                {
                    used_views.insert(view as usize);
                }
            }
        }
    }
    if let Some(images) = json.get("images").and_then(Value::as_array) {
        for image in images {
            if let Some(view) = image.get("bufferView").and_then(Value::as_u64) {
                used_views.insert(view as usize);
            }
        }
    }

    let mut sorted_accessors: Vec<usize> = used_accessors
        .iter()
        .copied()
        .filter(|index| *index < accessors.len())
        .collect();
    sorted_accessors.sort_unstable();
    let accessor_map: HashMap<usize, usize> = sorted_accessors
        .iter()
        .enumerate()
        .map(|(new_index, old_index)| (*old_index, new_index))
        .collect();
    let mut sorted_views: Vec<usize> = used_views
        .iter()
        .copied()
        .filter(|index| *index < views.len())
        .collect();
    sorted_views.sort_unstable();
    let view_map: HashMap<usize, usize> = sorted_views
        .iter()
        .enumerate()
        .map(|(new_index, old_index)| (*old_index, new_index))
        .collect();

    remap_animation_accessors(json, &accessor_map);
    remap_mesh_accessors(json, &accessor_map);
    if let Some(skins) = json.get_mut("skins").and_then(Value::as_array_mut) {
        for skin in skins {
            if let Some(index) = skin.get("inverseBindMatrices").and_then(Value::as_u64) {
                if let Some(mapped) = accessor_map.get(&(index as usize)) {
                    skin["inverseBindMatrices"] = json!(*mapped);
                }
            }
        }
    }
    remap_buffer_views(json, &view_map);

    let mut new_accessors = Vec::new();
    for (index, accessor) in accessors.iter().enumerate() {
        if !used_accessors.contains(&index) {
            continue;
        }
        let mut accessor = accessor.clone();
        if let Some(view) = accessor.get("bufferView").and_then(Value::as_u64) {
            if let Some(mapped) = view_map.get(&(view as usize)) {
                accessor["bufferView"] = json!(*mapped);
            }
        }
        if let Some(sparse) = accessor.get_mut("sparse") {
            for key in ["indices", "values"] {
                if let Some(view) = sparse
                    .get(key)
                    .and_then(|value| value.get("bufferView"))
                    .and_then(Value::as_u64)
                {
                    if let Some(mapped) = view_map.get(&(view as usize)) {
                        sparse[key]["bufferView"] = json!(*mapped);
                    }
                }
            }
        }
        new_accessors.push(accessor);
    }
    let mut new_views = Vec::new();
    let mut max_end = 0usize;
    let mut external = false;
    for (index, view) in views.iter().enumerate() {
        if !used_views.contains(&index) {
            continue;
        }
        if view.get("buffer").and_then(Value::as_u64).unwrap_or(0) != 0 {
            external = true;
        }
        let offset = view.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let length = view.get("byteLength").and_then(Value::as_u64).unwrap_or(0) as usize;
        max_end = max_end.max(offset.saturating_add(length));
        new_views.push(view.clone());
    }
    if !external {
        let len = (max_end + 3) & !3;
        if len < bin.len() {
            bin.truncate(len);
        }
    }
    json["accessors"] = Value::Array(new_accessors);
    json["bufferViews"] = Value::Array(new_views);
    Ok(())
}

fn remap_animation_accessors(json: &mut Value, map: &HashMap<usize, usize>) {
    let Some(animations) = json.get_mut("animations").and_then(Value::as_array_mut) else {
        return;
    };
    for animation in animations {
        let Some(samplers) = animation.get_mut("samplers").and_then(Value::as_array_mut) else {
            continue;
        };
        for sampler in samplers {
            for key in ["input", "output"] {
                if let Some(index) = sampler.get(key).and_then(Value::as_u64) {
                    if let Some(mapped) = map.get(&(index as usize)) {
                        sampler[key] = json!(*mapped);
                    }
                }
            }
        }
    }
}

fn remap_mesh_accessors(json: &mut Value, map: &HashMap<usize, usize>) {
    let Some(meshes) = json.get_mut("meshes").and_then(Value::as_array_mut) else {
        return;
    };
    for mesh in meshes {
        let Some(primitives) = mesh.get_mut("primitives").and_then(Value::as_array_mut) else {
            continue;
        };
        for primitive in primitives {
            if let Some(attributes) = primitive
                .get_mut("attributes")
                .and_then(Value::as_object_mut)
            {
                for value in attributes.values_mut() {
                    if let Some(index) = value.as_u64() {
                        if let Some(mapped) = map.get(&(index as usize)) {
                            *value = json!(*mapped);
                        }
                    }
                }
            }
            if let Some(index) = primitive.get("indices").and_then(Value::as_u64) {
                if let Some(mapped) = map.get(&(index as usize)) {
                    primitive["indices"] = json!(*mapped);
                }
            }
            if let Some(targets) = primitive.get_mut("targets").and_then(Value::as_array_mut) {
                for target in targets {
                    if let Some(attributes) = target.as_object_mut() {
                        for value in attributes.values_mut() {
                            if let Some(index) = value.as_u64() {
                                if let Some(mapped) = map.get(&(index as usize)) {
                                    *value = json!(*mapped);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn remap_buffer_views(value: &mut Value, map: &HashMap<usize, usize>) {
    match value {
        Value::Object(object) => {
            if let Some(view) = object.get_mut("bufferView") {
                if let Some(index) = view.as_u64() {
                    if let Some(mapped) = map.get(&(index as usize)) {
                        *view = json!(*mapped);
                    }
                }
            }
            for child in object.values_mut() {
                remap_buffer_views(child, map);
            }
        }
        Value::Array(array) => {
            for child in array {
                remap_buffer_views(child, map);
            }
        }
        _ => {}
    }
}

fn parse_glb(bytes: &[u8]) -> Result<(Value, Vec<u8>), AssetError> {
    if bytes.len() < 12 {
        return Err(AssetError::Export("GLB 太短".to_string()));
    }
    let magic = u32::from_le_bytes(bytes[0..4].try_into().expect("magic"));
    if magic != GLB_MAGIC {
        return Err(AssetError::Export("不是 GLB 文件".to_string()));
    }
    let mut offset = 12usize;
    let mut json = None;
    let mut bin = Vec::new();
    while offset + 8 <= bytes.len() {
        let length = u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("chunk length"))
            as usize;
        let chunk_type = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .expect("chunk type"),
        );
        let start = offset + 8;
        let end = start.saturating_add(length);
        if end > bytes.len() {
            return Err(AssetError::Export("GLB chunk 越界".to_string()));
        }
        match chunk_type {
            CHUNK_JSON => {
                json = Some(
                    serde_json::from_slice::<Value>(&bytes[start..end])
                        .map_err(|err| AssetError::Export(format!("GLB JSON 解析失败: {err}")))?,
                );
            }
            CHUNK_BIN => bin = bytes[start..end].to_vec(),
            _ => {}
        }
        offset = end;
    }
    let json = json.ok_or_else(|| AssetError::Export("GLB 缺少 JSON chunk".to_string()))?;
    Ok((json, bin))
}

fn build_glb(json: &Value, bin: &[u8]) -> Result<Vec<u8>, AssetError> {
    let mut json_bytes = serde_json::to_vec(json)
        .map_err(|err| AssetError::Export(format!("GLB JSON 序列化失败: {err}")))?;
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let mut bin_bytes = bin.to_vec();
    while !bin_bytes.len().is_multiple_of(4) {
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

#[cfg(test)]
mod tests {
    use super::{build_glb, parse_glb, write_glb};
    use crate::snapshot::AssetSnapshot;
    use asset3d_core::air::{AirDoc, AirSource, AirUnits};
    use r3e_anim_core::compile::CompileOptions;
    use r3e_anim_core::doc::{
        AnimClip, AnimDocument, AnimKey, AnimTrack, Channel, ClipId, Extrapolation, Interp, KeyId,
        KeyValue, LoopMode, NodeId, SourceRef, Tangent, TangentMode, TargetRef, TrackId,
    };
    use serde_json::Value;

    fn empty_snapshot() -> AssetSnapshot {
        AssetSnapshot::from_air(AirDoc {
            format: "air".to_string(),
            air_version: 2,
            generator: "test".to_string(),
            source: AirSource::default(),
            units: AirUnits::default(),
            nodes: Vec::new(),
            meshes: Vec::new(),
            materials: Vec::new(),
            textures: Vec::new(),
            skins: Vec::new(),
            animations: Vec::new(),
            morph_sets: Vec::new(),
            expressions: Vec::new(),
            expression_presets: Vec::new(),
            morph_animations: Vec::new(),
            pointer_animations: Vec::new(),
            texture_transforms: Vec::new(),
            material_extensions: Vec::new(),
            node_visibility: Vec::new(),
            soft_chains: Vec::new(),
            colliders: Vec::new(),
            garment_groups: Vec::new(),
            lights: Vec::new(),
            meta: None,
            notifies: Vec::new(),
            motions: Vec::new(),
            stats: Default::default(),
            issues: Vec::new(),
            errors: Vec::new(),
            vrm: None,
        })
    }

    fn document() -> AnimDocument {
        let mut doc = AnimDocument::new(SourceRef {
            path: "source.glb".to_string(),
            sha256: String::new(),
            container: "glb".to_string(),
        });
        let key = |id: u64, time: f32, value: f32| AnimKey {
            id: KeyId(id),
            time,
            value: KeyValue::Vec3([value, 0.0, 0.0]),
            interp: Interp::Linear,
            tangent_mode: TangentMode::Linear,
            in_tangent: Tangent::default(),
            out_tangent: Tangent::default(),
            weight: 1.0,
        };
        doc.clips.push(AnimClip {
            id: ClipId(1),
            name: "Move".to_string(),
            duration: 1.0,
            loop_mode: LoopMode::Once,
            tracks: vec![AnimTrack {
                id: TrackId(1),
                target: TargetRef::Node {
                    id: NodeId(0),
                    path: "Root".to_string(),
                },
                channel: Channel::Translation,
                keys: vec![key(1, 0.0, 0.0), key(2, 1.0, 2.0)],
                muted: false,
                locked: false,
                extrapolation: Extrapolation::Constant,
            }],
            notifies: Vec::new(),
            root_motion: None,
            color: [0, 0, 0],
        });
        doc
    }

    fn source_glb() -> Vec<u8> {
        let json = serde_json::json!({
            "asset": { "version": "2.0" },
            "scene": 0,
            "scenes": [{ "nodes": [0] }],
            "nodes": [{ "name": "Root" }],
            "meshes": [{ "name": "Cube" }],
            "materials": [{ "name": "Mat" }],
            "skins": [],
            "buffers": [{ "byteLength": 16 }],
            "bufferViews": [],
            "accessors": []
        });
        build_glb(&json, &[0u8; 16]).expect("glb")
    }

    #[test]
    fn writeback_adds_animation_and_keeps_scene_data() {
        let dir = std::env::temp_dir().join(format!("anim-gltf-write-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let source = dir.join("source.glb");
        let out = dir.join("out.glb");
        std::fs::write(&source, source_glb()).expect("write source");
        let doc = document();
        let snapshot = empty_snapshot();
        let options = CompileOptions {
            bake_fps: 2.0,
            simplify_tolerance: 0.0,
        };
        let report = write_glb(&doc, &snapshot, &options, &source, &out).expect("writeback");
        assert_eq!(report.animations, 1);
        assert_eq!(report.channels, 1);

        let bytes = std::fs::read(&out).expect("read out");
        let (json, _bin) = parse_glb(&bytes).expect("parse");
        assert_eq!(json["meshes"], serde_json::json!([{ "name": "Cube" }]));
        assert_eq!(json["materials"], serde_json::json!([{ "name": "Mat" }]));
        let animation = &json["animations"][0];
        assert_eq!(animation["name"], "Move");
        let accessor_index = animation["samplers"][0]["output"].as_u64().expect("acc") as usize;
        let accessor = &json["accessors"][accessor_index];
        assert_eq!(accessor["type"], "VEC3");
        assert_eq!(accessor["count"], 3);
        let input_index = animation["samplers"][0]["input"].as_u64().expect("input") as usize;
        let input = &json["accessors"][input_index];
        assert_eq!(input["type"], "SCALAR");
        assert_eq!(input["count"], 3);
        assert_eq!(input["min"], serde_json::json!([0.0]));
        assert_eq!(input["max"], serde_json::json!([1.0]));

        let (_json, bin) = parse_glb(&std::fs::read(&out).expect("read")).expect("parse");
        let values = read_accessor(&json, &bin, accessor_index);
        assert_eq!(values.len(), 9);
        assert!((values[0] - 0.0).abs() < 1e-6, "{values:?}");
        assert!((values[3] - 1.0).abs() < 1e-6, "{values:?}");
        assert!((values[6] - 2.0).abs() < 1e-6, "{values:?}");
    }

    fn read_accessor(json: &Value, bin: &[u8], index: usize) -> Vec<f32> {
        let accessor = &json["accessors"][index];
        let view = &json["bufferViews"][accessor["bufferView"].as_u64().expect("view") as usize];
        let start = view["byteOffset"].as_u64().expect("offset") as usize;
        let count = accessor["count"].as_u64().expect("count") as usize;
        let components = match accessor["type"].as_str().expect("type") {
            "VEC3" => 3,
            "VEC4" => 4,
            _ => 1,
        };
        let mut values = Vec::with_capacity(count * components);
        for index in 0..count * components {
            let offset = start + index * 4;
            values.push(f32::from_le_bytes(
                bin[offset..offset + 4].try_into().expect("f32"),
            ));
        }
        values
    }

    #[test]
    fn writeback_prunes_replaced_animation_accessors() {
        let dir = std::env::temp_dir().join(format!("anim-gltf-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let source = dir.join("source.glb");
        let out = dir.join("out.glb");
        let json = serde_json::json!({
            "asset": { "version": "2.0" },
            "scenes": [{ "nodes": [0] }],
            "nodes": [{ "name": "Root" }],
            "buffers": [{ "byteLength": 16 }],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 8 }],
            "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0.0], "max": [1.0] }],
            "animations": [{ "name": "Move", "samplers": [{ "input": 0, "output": 0 }], "channels": [] }]
        });
        std::fs::write(&source, build_glb(&json, &[0u8; 16]).expect("glb")).expect("source");
        let doc = document();
        let snapshot = empty_snapshot();
        let options = CompileOptions {
            bake_fps: 2.0,
            simplify_tolerance: 0.0,
        };
        write_glb(&doc, &snapshot, &options, &source, &out).expect("writeback");
        let (json, bin) = parse_glb(&std::fs::read(&out).expect("out")).expect("parse");
        assert_eq!(json["animations"].as_array().expect("animations").len(), 1);
        assert_eq!(json["accessors"].as_array().expect("accessors").len(), 2);
        assert_eq!(json["bufferViews"].as_array().expect("views").len(), 2);
        assert!(bin.len() < 16 + 64);
    }

    #[test]
    fn writeback_replaces_animation_with_same_name() {
        let dir = std::env::temp_dir().join(format!("anim-gltf-replace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let source = dir.join("source.glb");
        let out = dir.join("out.glb");
        let json = serde_json::json!({
            "asset": { "version": "2.0" },
            "scenes": [{ "nodes": [0] }],
            "nodes": [{ "name": "Root" }],
            "buffers": [{ "byteLength": 16 }],
            "animations": [{ "name": "Move", "samplers": [], "channels": [] }]
        });
        std::fs::write(&source, build_glb(&json, &[0u8; 16]).expect("glb")).expect("source");
        let doc = document();
        let snapshot = empty_snapshot();
        let options = CompileOptions {
            bake_fps: 2.0,
            simplify_tolerance: 0.0,
        };
        write_glb(&doc, &snapshot, &options, &source, &out).expect("writeback");
        let (json, _) = parse_glb(&std::fs::read(&out).expect("out")).expect("parse");
        assert_eq!(json["animations"].as_array().expect("animations").len(), 1);
        assert_eq!(json["animations"][0]["name"], "Move");
    }
}
