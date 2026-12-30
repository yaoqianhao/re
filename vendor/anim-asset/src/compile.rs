//! 编译：`AnimDocument` -> `AirDoc`。
//!
//! 能直通的直接写回（整条轨道同一种 `linear` / `step` / `cubic`）；
//! 混合插值或 Bezier 按 `bake_fps` 采样成线性关键帧，保证导出永远可消费。

use r3e_anim_core::blend;
use r3e_anim_core::compile::CompileOptions;
use r3e_anim_core::doc::{
    AnimDocument, AnimKey, AnimTrack, Channel, ClipId, Interp, KeyValue, MeshId, TargetRef,
};
use r3e_anim_core::eval::{evaluate, sample_track, MorphLookup, NodePose};

use asset3d_core::air::{
    AirAnimation, AirDoc, AirMorphAnimation, AirMorphTrack, AirNotify, AirPointerAnimation,
    AirPointerTrack, AirRootMotion, AirRootMotionSample, AirTrack, INTERPOLATION_CUBIC,
    INTERPOLATION_LINEAR, INTERPOLATION_STEP,
};

use crate::snapshot::AssetSnapshot;
use crate::AssetError;

/// 混合层烘焙导出：把 base 与 layer 按权重混成一条 AIR 动画（TRS/morph/visibility）。
pub fn compile_blended(
    doc: &AnimDocument,
    snapshot: &AssetSnapshot,
    options: &CompileOptions,
    base_id: ClipId,
    layer_id: ClipId,
    weight: f32,
    additive: bool,
) -> Result<AirDoc, AssetError> {
    let base = doc
        .clip(base_id)
        .ok_or_else(|| AssetError::Compile(format!("找不到片段 #{base_id:?}")))?;
    let layer = doc
        .clip(layer_id)
        .ok_or_else(|| AssetError::Compile(format!("找不到混合片段 #{layer_id:?}")))?;
    let duration = base.duration.max(layer.duration).max(0.0);
    let fps = if options.bake_fps > 1.0e-3 {
        options.bake_fps
    } else {
        30.0
    };
    let steps = (duration * fps).ceil().max(1.0) as usize;
    let times: Vec<f32> = (0..=steps)
        .map(|step| duration * step as f32 / steps as f32)
        .collect();
    let bind: Vec<NodePose> = snapshot
        .nodes
        .iter()
        .map(|node| NodePose {
            translation: node.bind_translation,
            rotation: node.bind_rotation,
            scale: node.bind_scale,
        })
        .collect();
    let mut morph_defaults = Vec::new();
    let mut morph_lookup = MorphLookup::new();
    let mut morph_slots: Vec<(u32, u32)> = Vec::new();
    for set in &snapshot.air.morph_sets {
        for (index, target) in set.targets.iter().enumerate() {
            let flat = morph_defaults.len();
            morph_lookup.insert((MeshId(u64::from(set.mesh)), target.name.clone()), flat);
            morph_defaults.push(set.default_weights.get(index).copied().unwrap_or(0.0));
            morph_slots.push((set.mesh, index as u32));
        }
    }
    let mut poses = Vec::with_capacity(times.len());
    for time in &times {
        let base_pose = evaluate(doc, base_id, *time, &bind, &morph_defaults, &morph_lookup);
        let layer_pose = evaluate(doc, layer_id, *time, &bind, &morph_defaults, &morph_lookup);
        poses.push(if additive {
            blend::additive(&base_pose, &layer_pose, &bind, weight)
        } else {
            blend::crossfade(&base_pose, &layer_pose, weight)
        });
    }

    let mut tracks = Vec::new();
    for node in 0..snapshot.nodes.len() {
        let mut translation = Vec::with_capacity(times.len());
        let mut rotation = Vec::with_capacity(times.len());
        let mut scale = Vec::with_capacity(times.len());
        for (index, _time) in times.iter().enumerate() {
            let pose = poses[index].nodes.get(node).copied().unwrap_or_default();
            translation.push([
                pose.translation[0],
                pose.translation[1],
                pose.translation[2],
                0.0,
            ]);
            rotation.push([
                pose.rotation[0],
                pose.rotation[1],
                pose.rotation[2],
                pose.rotation[3],
            ]);
            scale.push([pose.scale[0], pose.scale[1], pose.scale[2], 0.0]);
        }
        tracks.push(AirTrack {
            node: u32::try_from(node).unwrap_or(0),
            property: "translation".to_string(),
            interpolation: INTERPOLATION_LINEAR.to_string(),
            times: times.clone(),
            values: translation,
            in_tangents: Vec::new(),
            out_tangents: Vec::new(),
        });
        tracks.push(AirTrack {
            node: u32::try_from(node).unwrap_or(0),
            property: "rotation".to_string(),
            interpolation: INTERPOLATION_LINEAR.to_string(),
            times: times.clone(),
            values: rotation,
            in_tangents: Vec::new(),
            out_tangents: Vec::new(),
        });
        tracks.push(AirTrack {
            node: u32::try_from(node).unwrap_or(0),
            property: "scale".to_string(),
            interpolation: INTERPOLATION_LINEAR.to_string(),
            times: times.clone(),
            values: scale,
            in_tangents: Vec::new(),
            out_tangents: Vec::new(),
        });
    }

    let mut morph_tracks = Vec::new();
    for (slot, (mesh, target)) in morph_slots.iter().enumerate() {
        let weights: Vec<f32> = poses
            .iter()
            .map(|pose| pose.morph_weights.get(slot).copied().unwrap_or(0.0))
            .collect();
        if weights.iter().all(|weight| weight.abs() < 1.0e-6) {
            continue;
        }
        morph_tracks.push(AirMorphTrack {
            mesh: *mesh,
            target: *target,
            times: times.clone(),
            weights,
            interpolation: INTERPOLATION_LINEAR.to_string(),
        });
    }

    let mut pointer_tracks = Vec::new();
    for node in 0..snapshot.nodes.len() {
        let visible: Vec<f32> = poses
            .iter()
            .map(|pose| {
                if pose.node_visible.get(node).copied().unwrap_or(true) {
                    1.0
                } else {
                    0.0
                }
            })
            .collect();
        if visible.iter().all(|value| *value > 0.5) {
            continue;
        }
        pointer_tracks.push(AirPointerTrack {
            pointer: format!("/nodes/{node}/extensions/KHR_node_visibility/visible"),
            interpolation: INTERPOLATION_STEP.to_string(),
            times: times.clone(),
            values: visible
                .iter()
                .map(|value| [*value, 0.0, 0.0, 0.0])
                .collect(),
        });
    }

    let name = format!("{}+{}", base.name, layer.name);
    let notifies: Vec<AirNotify> = base
        .notifies
        .iter()
        .map(|notify| AirNotify {
            time: notify.time,
            end_time: notify.end_time,
            name: notify.name.clone(),
            category: notify.category.as_air_str().to_string(),
            payload: notify.payload.clone(),
            once_per_loop: notify.once_per_loop,
        })
        .collect();
    let mut air = snapshot.air.clone();
    air.animations = vec![AirAnimation {
        name: name.clone(),
        duration,
        tracks,
        notifies,
        root_motion: base.root_motion.as_ref().map(|root| AirRootMotion {
            bone: u32::try_from(root.bone.get()).unwrap_or(0),
            extract_yaw: root.extract_yaw,
            samples: root
                .samples
                .iter()
                .map(|sample| AirRootMotionSample {
                    time: sample.time,
                    translation: sample.translation,
                    yaw: sample.yaw,
                })
                .collect(),
        }),
    }];
    air.morph_animations = if morph_tracks.is_empty() {
        Vec::new()
    } else {
        vec![AirMorphAnimation {
            name: name.clone(),
            duration,
            tracks: morph_tracks,
        }]
    };
    air.pointer_animations = if pointer_tracks.is_empty() {
        Vec::new()
    } else {
        vec![AirPointerAnimation {
            name,
            duration,
            tracks: pointer_tracks,
        }]
    };
    Ok(air)
}

/// 把编辑文档编译回 AIR；几何直接沿用快照里的 `AirDoc`。
pub fn compile(
    doc: &AnimDocument,
    snapshot: &AssetSnapshot,
    options: &CompileOptions,
) -> Result<AirDoc, AssetError> {
    let mut air = snapshot.air.clone();
    air.animations.clear();
    air.morph_animations.clear();
    air.pointer_animations.clear();

    for clip in &doc.clips {
        let duration = clip_duration(clip);
        let mut trs: Vec<AirTrack> = Vec::new();
        let mut morph: Vec<AirMorphTrack> = Vec::new();
        let mut pointer: Vec<AirPointerTrack> = Vec::new();

        for track in &clip.tracks {
            match &track.target {
                TargetRef::Node { .. } => {
                    if let Some(compiled) = compile_trs(track, snapshot, options, duration)? {
                        trs.push(compiled);
                    }
                }
                TargetRef::Morph { mesh, target } => {
                    if let Some(compiled) =
                        compile_morph(track, snapshot, options, duration, *mesh, target)?
                    {
                        morph.push(compiled);
                    }
                }
                TargetRef::Material { .. }
                | TargetRef::Pointer { .. }
                | TargetRef::NodeVisibility { .. } => {
                    if let Some(compiled) = compile_pointer(track, snapshot, options, duration)? {
                        pointer.push(compiled);
                    }
                }
            }
        }

        trs.sort_by(|a, b| (a.node, &a.property).cmp(&(b.node, &b.property)));
        morph.sort_by_key(|a| (a.mesh, a.target));
        pointer.sort_by(|a, b| a.pointer.cmp(&b.pointer));

        let notifies: Vec<AirNotify> = clip
            .notifies
            .iter()
            .map(|notify| AirNotify {
                time: notify.time,
                end_time: notify.end_time,
                name: notify.name.clone(),
                category: notify.category.as_air_str().to_string(),
                payload: notify.payload.clone(),
                once_per_loop: notify.once_per_loop,
            })
            .collect();
        if !trs.is_empty() || !notifies.is_empty() {
            let root_motion = clip.root_motion.as_ref().map(|root| AirRootMotion {
                bone: u32::try_from(root.bone.get()).unwrap_or(0),
                extract_yaw: root.extract_yaw,
                samples: root
                    .samples
                    .iter()
                    .map(|sample| AirRootMotionSample {
                        time: sample.time,
                        translation: sample.translation,
                        yaw: sample.yaw,
                    })
                    .collect(),
            });
            air.animations.push(AirAnimation {
                name: clip.name.clone(),
                duration,
                tracks: trs,
                notifies,
                root_motion,
            });
        }
        if !morph.is_empty() {
            air.morph_animations.push(AirMorphAnimation {
                name: clip.name.clone(),
                duration,
                tracks: morph,
            });
        }
        if !pointer.is_empty() {
            air.pointer_animations.push(AirPointerAnimation {
                name: clip.name.clone(),
                duration,
                tracks: pointer,
            });
        }
    }

    Ok(air)
}

fn clip_duration(clip: &r3e_anim_core::doc::AnimClip) -> f32 {
    let tail = clip
        .tracks
        .iter()
        .filter_map(|track| track.keys.last().map(|key| key.time))
        .fold(0.0f32, f32::max);
    clip.duration.max(tail)
}

fn compile_trs(
    track: &AnimTrack,
    snapshot: &AssetSnapshot,
    options: &CompileOptions,
    duration: f32,
) -> Result<Option<AirTrack>, AssetError> {
    let TargetRef::Node { id, .. } = &track.target else {
        return Ok(None);
    };
    let node = u32::try_from(id.get())
        .map_err(|_| AssetError::Compile(format!("节点 ID 超出 u32: {}", id.get())))?;
    if snapshot.node(*id).is_none() {
        return Err(AssetError::Compile(format!(
            "轨道引用了不存在的节点 #{}",
            id.get()
        )));
    }
    let property = match track.channel {
        Channel::Translation => "translation",
        Channel::Rotation => "rotation",
        Channel::Scale => "scale",
        _ => return Ok(None),
    };
    let Some(keys) = normalized_keys(track) else {
        return Ok(None);
    };

    let direct = direct_interp(&keys);
    if let Some(interp) = direct.filter(|interp| *interp != Interp::Bezier) {
        check_value_dimensions(&keys, track.channel)?;
        let mut air = AirTrack {
            node,
            property: property.to_string(),
            interpolation: match interp {
                Interp::Constant => INTERPOLATION_STEP.to_string(),
                Interp::CubicHermite => INTERPOLATION_CUBIC.to_string(),
                _ => INTERPOLATION_LINEAR.to_string(),
            },
            times: keys.iter().map(|key| key.time).collect(),
            values: keys.iter().map(|key| key.value.to_array()).collect(),
            in_tangents: Vec::new(),
            out_tangents: Vec::new(),
        };
        if interp == Interp::CubicHermite {
            air.in_tangents = keys.iter().map(|key| key.in_tangent.slope).collect();
            air.out_tangents = keys.iter().map(|key| key.out_tangent.slope).collect();
        }
        return Ok(Some(air));
    }

    let times = bake_times(duration, options)?;
    let values: Vec<[f32; 4]> = times
        .iter()
        .map(|time| {
            sample_track(track, *time)
                .unwrap_or_else(|| default_value(track.channel))
                .to_array()
        })
        .collect();
    Ok(Some(AirTrack {
        node,
        property: property.to_string(),
        interpolation: INTERPOLATION_LINEAR.to_string(),
        times,
        values,
        in_tangents: Vec::new(),
        out_tangents: Vec::new(),
    }))
}

fn compile_morph(
    track: &AnimTrack,
    snapshot: &AssetSnapshot,
    options: &CompileOptions,
    duration: f32,
    mesh: r3e_anim_core::doc::MeshId,
    target: &str,
) -> Result<Option<AirMorphTrack>, AssetError> {
    let Some(targets) = snapshot.morph_targets.get(&mesh_index(mesh)?) else {
        return Err(AssetError::Compile(format!(
            "网格 #{} 没有 morph target",
            mesh.get()
        )));
    };
    let Some(target_index) = targets.iter().position(|name| name == target) else {
        return Err(AssetError::Compile(format!(
            "网格 #{} 找不到 morph target `{target}`",
            mesh.get()
        )));
    };
    let Some(keys) = normalized_keys(track) else {
        return Ok(None);
    };

    let direct = direct_interp(&keys);
    if let Some(interp) =
        direct.filter(|interp| matches!(interp, Interp::Linear | Interp::Constant))
    {
        check_scalar_values(&keys)?;
        return Ok(Some(AirMorphTrack {
            mesh: mesh_index(mesh)?,
            target: target_index as u32,
            times: keys.iter().map(|key| key.time).collect(),
            weights: scalar_values(&keys)?,
            interpolation: if interp == Interp::Constant {
                INTERPOLATION_STEP
            } else {
                INTERPOLATION_LINEAR
            }
            .to_string(),
        }));
    }

    let times = bake_times(duration, options)?;
    let weights = times
        .iter()
        .map(|time| match sample_track(track, *time) {
            Some(KeyValue::Scalar(weight)) => weight,
            _ => 0.0,
        })
        .collect();
    Ok(Some(AirMorphTrack {
        mesh: mesh_index(mesh)?,
        target: target_index as u32,
        times,
        weights,
        interpolation: INTERPOLATION_LINEAR.to_string(),
    }))
}

fn compile_pointer(
    track: &AnimTrack,
    snapshot: &AssetSnapshot,
    options: &CompileOptions,
    duration: f32,
) -> Result<Option<AirPointerTrack>, AssetError> {
    let pointer = match &track.target {
        TargetRef::Material { pointer, .. } | TargetRef::Pointer { pointer } => pointer.clone(),
        TargetRef::NodeVisibility { id, .. } => {
            let node = u32::try_from(id.get())
                .map_err(|_| AssetError::Compile(format!("节点 ID 超出 u32: {}", id.get())))?;
            if snapshot.node(*id).is_none() {
                return Err(AssetError::Compile(format!(
                    "可见性轨道引用了不存在的节点 #{}",
                    id.get()
                )));
            }
            format!("/nodes/{node}/extensions/KHR_node_visibility/visible")
        }
        _ => return Ok(None),
    };
    let Some(keys) = normalized_keys(track) else {
        return Ok(None);
    };

    let direct = direct_interp(&keys);
    if let Some(interp) =
        direct.filter(|interp| matches!(interp, Interp::Linear | Interp::Constant))
    {
        return Ok(Some(AirPointerTrack {
            pointer,
            interpolation: if interp == Interp::Constant {
                INTERPOLATION_STEP
            } else {
                INTERPOLATION_LINEAR
            }
            .to_string(),
            times: keys.iter().map(|key| key.time).collect(),
            values: keys.iter().map(|key| key.value.to_array()).collect(),
        }));
    }

    let times = bake_times(duration, options)?;
    let values = times
        .iter()
        .map(|time| {
            sample_track(track, *time)
                .unwrap_or(KeyValue::Scalar(0.0))
                .to_array()
        })
        .collect();
    Ok(Some(AirPointerTrack {
        pointer,
        interpolation: INTERPOLATION_LINEAR.to_string(),
        times,
        values,
    }))
}

fn bake_times(duration: f32, options: &CompileOptions) -> Result<Vec<f32>, AssetError> {
    let fps = options.bake_fps;
    if !(fps.is_finite() && fps > 0.0) {
        return Err(AssetError::Compile(
            "混合插值/Bezier 需要 bake_fps > 0（导出选项里设置采样率）".to_string(),
        ));
    }
    if duration <= 0.0 {
        return Ok(vec![0.0]);
    }
    let steps = (duration * fps).ceil() as usize;
    Ok((0..=steps)
        .map(|index| (index as f32 / fps).min(duration))
        .collect())
}

fn direct_interp(keys: &[AnimKey]) -> Option<Interp> {
    let first = keys.first()?.interp;
    keys.iter().all(|key| key.interp == first).then_some(first)
}

fn check_value_dimensions(keys: &[AnimKey], channel: Channel) -> Result<(), AssetError> {
    let ok = match channel {
        Channel::Rotation => keys
            .iter()
            .all(|key| matches!(key.value, KeyValue::Quat(_))),
        Channel::Translation | Channel::Scale => keys
            .iter()
            .all(|key| matches!(key.value, KeyValue::Vec3(_))),
        Channel::MorphWeight | Channel::Visibility => keys
            .iter()
            .all(|key| matches!(key.value, KeyValue::Scalar(_))),
        Channel::Pointer { components } => keys
            .iter()
            .all(|key| key.value.components() == components || key.value.components() == 4),
    };
    if ok {
        Ok(())
    } else {
        Err(AssetError::Compile(
            "关键帧的值维度与通道不一致".to_string(),
        ))
    }
}

fn check_scalar_values(keys: &[AnimKey]) -> Result<(), AssetError> {
    keys.iter()
        .all(|key| matches!(key.value, KeyValue::Scalar(_)))
        .then_some(())
        .ok_or_else(|| AssetError::Compile("morph 轨道的值必须是标量".to_string()))
}

fn scalar_values(keys: &[AnimKey]) -> Result<Vec<f32>, AssetError> {
    keys.iter()
        .map(|key| match key.value {
            KeyValue::Scalar(value) => Ok(value),
            _ => Err(AssetError::Compile("morph 轨道的值必须是标量".to_string())),
        })
        .collect()
}

fn mesh_index(mesh: r3e_anim_core::doc::MeshId) -> Result<u32, AssetError> {
    u32::try_from(mesh.get())
        .map_err(|_| AssetError::Compile(format!("网格 ID 超出 u32: {}", mesh.get())))
}

fn default_value(channel: Channel) -> KeyValue {
    match channel {
        Channel::Translation | Channel::Scale => KeyValue::Vec3([0.0, 0.0, 0.0]),
        Channel::Rotation => KeyValue::Quat([0.0, 0.0, 0.0, 1.0]),
        Channel::MorphWeight | Channel::Visibility => KeyValue::Scalar(0.0),
        Channel::Pointer { components } => KeyValue::from_array(components, [0.0; 4]),
    }
}

/// 排序、去重（同时间保留最后写入）后的关键帧副本。
fn normalized_keys(track: &AnimTrack) -> Option<Vec<AnimKey>> {
    if track.keys.is_empty() {
        return None;
    }
    let mut keys = track.keys.clone();
    keys.sort_by(|a, b| a.time.total_cmp(&b.time));
    let mut deduped: Vec<AnimKey> = Vec::with_capacity(keys.len());
    for key in keys {
        match deduped.last_mut() {
            Some(last) if last.time == key.time => *last = key,
            _ => deduped.push(key),
        }
    }
    Some(deduped)
}

#[cfg(test)]
mod tests {
    use super::{compile, compile_blended};
    use crate::snapshot::AssetSnapshot;
    use asset3d_core::air::{AirDoc, AirNode, AirSource, AirUnits};
    use r3e_anim_core::compile::CompileOptions;
    use r3e_anim_core::doc::{
        AnimClip, AnimDocument, AnimKey, AnimTrack, Channel, ClipId, Interp, KeyId, KeyValue,
        LoopMode, NodeId, SourceRef, Tangent, TangentMode, TargetRef, TrackId,
    };

    fn empty_air() -> AirDoc {
        AirDoc {
            format: "air".to_string(),
            air_version: 2,
            generator: "test".to_string(),
            source: AirSource::default(),
            units: AirUnits::default(),
            nodes: vec![AirNode {
                index: 0,
                name: "Root".to_string(),
                path: "Root".to_string(),
                ..AirNode::default()
            }],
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
        }
    }

    fn key(id: u64, time: f32, interp: Interp) -> AnimKey {
        AnimKey {
            id: KeyId(id),
            time,
            value: KeyValue::Vec3([time, 0.0, 0.0]),
            interp,
            tangent_mode: TangentMode::Linear,
            in_tangent: Tangent::default(),
            out_tangent: Tangent::default(),
            weight: 1.0,
        }
    }

    fn document(track: AnimTrack) -> (AnimDocument, AssetSnapshot) {
        let air = empty_air();
        let snapshot = AssetSnapshot::from_air(air);
        let mut doc = AnimDocument::new(SourceRef {
            path: "a.glb".to_string(),
            sha256: String::new(),
            container: "glb".to_string(),
        });
        let clip_id = ClipId(doc.alloc_id());
        doc.clips.push(AnimClip {
            id: clip_id,
            name: "Walk".to_string(),
            duration: 1.0,
            loop_mode: LoopMode::Loop,
            tracks: vec![track],
            notifies: Vec::new(),
            root_motion: None,
            color: [0, 0, 0],
        });
        (doc, snapshot)
    }

    #[test]
    fn notifies_are_exported_to_air() {
        let track = AnimTrack {
            id: TrackId(1),
            target: TargetRef::Node {
                id: NodeId(0),
                path: "Root".to_string(),
            },
            channel: Channel::Translation,
            keys: vec![key(1, 0.0, Interp::Linear), key(2, 1.0, Interp::Linear)],
            muted: false,
            locked: false,
            extrapolation: r3e_anim_core::doc::Extrapolation::Constant,
        };
        let (mut doc, snapshot) = document(track);
        doc.clips[0].notifies.push(r3e_anim_core::notify::Notify {
            id: r3e_anim_core::doc::NotifyId(10),
            time: 0.5,
            end_time: None,
            name: "Footstep".to_string(),
            category: r3e_anim_core::notify::NotifyCategory::Audio,
            payload: serde_json::json!({"foot": "left"}),
            once_per_loop: false,
            target: None,
            color: None,
        });
        let options = CompileOptions {
            bake_fps: 30.0,
            simplify_tolerance: 0.0,
        };
        let air = compile(&doc, &snapshot, &options).expect("compile");
        let notifies = &air.animations[0].notifies;
        assert_eq!(notifies.len(), 1);
        assert_eq!(notifies[0].name, "Footstep");
        assert_eq!(notifies[0].category, "audio");
        assert_eq!(notifies[0].time, 0.5);
    }

    #[test]
    fn blended_export_mixes_trs_at_weight() {
        let track = AnimTrack {
            id: TrackId(1),
            target: TargetRef::Node {
                id: NodeId(0),
                path: "Root".to_string(),
            },
            channel: Channel::Translation,
            keys: vec![key(1, 0.0, Interp::Linear), key(2, 2.0, Interp::Linear)],
            muted: false,
            locked: false,
            extrapolation: r3e_anim_core::doc::Extrapolation::Constant,
        };
        let (mut doc, snapshot) = document(track);
        let mut second = doc.clips[0].clone();
        second.id = ClipId(2);
        second.name = "B".to_string();
        for key in &mut second.tracks[0].keys {
            if let KeyValue::Vec3(value) = &mut key.value {
                value[0] += 2.0;
            }
        }
        doc.clips.push(second);
        let options = CompileOptions {
            bake_fps: 4.0,
            simplify_tolerance: 0.0,
        };
        let air = compile_blended(&doc, &snapshot, &options, ClipId(1), ClipId(2), 0.5, false)
            .expect("blend compile");
        assert_eq!(air.animations.len(), 1);
        assert_eq!(air.animations[0].name, "Walk+B");
        let track = &air.animations[0].tracks[0];
        assert!((track.values[0][0] - 1.0).abs() < 1e-5);
        assert!((track.values[track.values.len() - 1][0] - 2.0).abs() < 1e-5);
    }

    #[test]
    fn root_motion_track_is_exported_unchanged() {
        let track = AnimTrack {
            id: TrackId(1),
            target: TargetRef::Node {
                id: NodeId(0),
                path: "Root".to_string(),
            },
            channel: Channel::Translation,
            keys: vec![key(1, 0.0, Interp::Linear), key(2, 1.0, Interp::Linear)],
            muted: false,
            locked: false,
            extrapolation: r3e_anim_core::doc::Extrapolation::Constant,
        };
        let (mut doc, snapshot) = document(track);
        doc.clips[0].root_motion = Some(r3e_anim_core::doc::RootMotion {
            bone: NodeId(0),
            extract_yaw: true,
            bake_into_clip: true,
            samples: vec![
                r3e_anim_core::doc::RootMotionSample {
                    time: 0.0,
                    translation: [0.0, 0.0, 0.0],
                    yaw: 0.0,
                },
                r3e_anim_core::doc::RootMotionSample {
                    time: 1.0,
                    translation: [2.0, 0.0, 0.0],
                    yaw: 0.5,
                },
            ],
        });
        let options = CompileOptions {
            bake_fps: 30.0,
            simplify_tolerance: 0.0,
        };
        let air = compile(&doc, &snapshot, &options).expect("compile");
        let root_motion = air.animations[0].root_motion.as_ref().expect("root motion");
        assert_eq!(root_motion.bone, 0);
        assert!(root_motion.extract_yaw);
        assert_eq!(root_motion.samples.len(), 2);
        assert_eq!(root_motion.samples[1].translation, [2.0, 0.0, 0.0]);
        assert_eq!(root_motion.samples[1].yaw, 0.5);
        let root = &air.animations[0].tracks[0];
        assert_eq!(root.node, 0);
        assert_eq!(root.property, "translation");
        assert_eq!(root.values[0], [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(root.values[1], [1.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn uv_pointer_and_notify_compile() {
        let pointer = "/materials/0/pbrMetallicRoughness/baseColorTexture/extensions/KHR_texture_transform/offset";
        let track = AnimTrack {
            id: TrackId(1),
            target: TargetRef::Material {
                id: r3e_anim_core::doc::MaterialId(0),
                pointer: pointer.to_string(),
            },
            channel: Channel::Pointer { components: 2 },
            keys: vec![
                AnimKey {
                    id: KeyId(1),
                    time: 0.0,
                    value: KeyValue::Vec2([0.0, 0.0]),
                    interp: Interp::Linear,
                    tangent_mode: TangentMode::Linear,
                    in_tangent: Tangent::default(),
                    out_tangent: Tangent::default(),
                    weight: 1.0,
                },
                AnimKey {
                    id: KeyId(2),
                    time: 1.0,
                    value: KeyValue::Vec2([1.0, 0.0]),
                    interp: Interp::Linear,
                    tangent_mode: TangentMode::Linear,
                    in_tangent: Tangent::default(),
                    out_tangent: Tangent::default(),
                    weight: 1.0,
                },
            ],
            muted: false,
            locked: false,
            extrapolation: r3e_anim_core::doc::Extrapolation::Constant,
        };
        let (mut doc, snapshot) = document(track);
        doc.clips[0].notifies.push(r3e_anim_core::notify::Notify {
            id: r3e_anim_core::doc::NotifyId(1),
            time: 0.4,
            end_time: None,
            name: "VFX.Footstep.Dust".to_string(),
            category: r3e_anim_core::notify::NotifyCategory::Vfx,
            payload: serde_json::json!({"effect": "dust_burst"}),
            once_per_loop: false,
            target: None,
            color: None,
        });
        let options = CompileOptions {
            bake_fps: 30.0,
            simplify_tolerance: 0.0,
        };
        let air = compile(&doc, &snapshot, &options).expect("compile");
        assert_eq!(air.animations[0].notifies.len(), 1);
        assert_eq!(air.pointer_animations.len(), 1);
        assert_eq!(air.pointer_animations[0].tracks[0].pointer, pointer);
        assert_eq!(
            air.pointer_animations[0].tracks[0].values[0],
            [0.0, 0.0, 0.0, 0.0]
        );
    }

    #[test]
    fn mixed_interp_is_baked_at_bake_fps() {
        let track = AnimTrack {
            id: TrackId(1),
            target: TargetRef::Node {
                id: NodeId(0),
                path: "Root".to_string(),
            },
            channel: Channel::Translation,
            keys: vec![key(1, 0.0, Interp::Linear), key(2, 0.5, Interp::Constant)],
            muted: false,
            locked: false,
            extrapolation: r3e_anim_core::doc::Extrapolation::Constant,
        };
        let (doc, snapshot) = document(track);
        let options = CompileOptions {
            bake_fps: 10.0,
            simplify_tolerance: 0.0,
        };
        let air = compile(&doc, &snapshot, &options).expect("compile");
        let track = &air.animations[0].tracks[0];
        assert_eq!(track.interpolation, asset3d_core::air::INTERPOLATION_LINEAR);
        assert_eq!(track.times.len(), 11);
        assert!((track.times[10] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn bake_fps_zero_is_rejected_for_mixed_tracks() {
        let track = AnimTrack {
            id: TrackId(1),
            target: TargetRef::Node {
                id: NodeId(0),
                path: "Root".to_string(),
            },
            channel: Channel::Translation,
            keys: vec![key(1, 0.0, Interp::Linear), key(2, 0.5, Interp::Bezier)],
            muted: false,
            locked: false,
            extrapolation: r3e_anim_core::doc::Extrapolation::Constant,
        };
        let (doc, snapshot) = document(track);
        let options = CompileOptions {
            bake_fps: 0.0,
            simplify_tolerance: 0.0,
        };
        assert!(compile(&doc, &snapshot, &options).is_err());
    }
}
