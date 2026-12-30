//! 导入：源资产 -> `AssetSnapshot` + `AnimDocument`。
//!
//! 映射规则见 `docs/11-air-mapping.md`：片段按 `(name, kind, 出现序)` 配对，
//! 目标存稳定 ID，cubic 切线按「值/秒」逐分量导入，旋转做半球连续。

use std::collections::HashMap;
use std::path::Path;

use asset3d_core::air::{AirDoc, AirMorphTrack, AirPointerTrack, AirTrack};
use r3e_anim_core::doc::{
    AnimClip, AnimDocument, AnimKey, AnimTrack, Channel, ClipId, Extrapolation, Interp, KeyId,
    KeyValue, LoopMode, MaterialId, MeshId, NodeId, NotifyId, RootMotion, RootMotionSample,
    SourceRef, Tangent, TangentMode, TargetRef, TrackId,
};
use r3e_anim_core::notify::{Notify, NotifyCategory};

use crate::snapshot::AssetSnapshot;
use crate::AssetError;

fn parse_category(value: &str) -> NotifyCategory {
    match value {
        "audio" => NotifyCategory::Audio,
        "vfx" => NotifyCategory::Vfx,
        "gameplay" => NotifyCategory::Gameplay,
        "camera" => NotifyCategory::Camera,
        other => NotifyCategory::Custom(other.to_string()),
    }
}

pub fn import_air(path: &Path) -> Result<AirDoc, AssetError> {
    asset3d_core::export_core::import_doc(path).map_err(AssetError::Import)
}

/// 一次导入的结果。
#[derive(Debug)]
pub struct ImportedAsset {
    pub doc: AnimDocument,
    pub snapshot: AssetSnapshot,
    /// 导入期发现、但不阻断的问题。
    pub warnings: Vec<String>,
}

/// 导入源资产，产出编辑文档与只读快照。
pub fn import_asset(path: &Path) -> Result<ImportedAsset, AssetError> {
    let air = import_air(path)?;
    let source = SourceRef {
        path: path.to_string_lossy().to_string(),
        sha256: sha256_file(path)?,
        container: container_of(path),
    };
    Ok(import_document(air, source))
}

/// 从已解析的 AIR 构造编辑文档（不读文件，便于单测与批处理）。
#[must_use]
pub fn import_document(air: AirDoc, source: SourceRef) -> ImportedAsset {
    let snapshot = AssetSnapshot::from_air(air);
    let mut doc = AnimDocument::new(source);
    let mut warnings = Vec::new();

    let pending = group_clips(&snapshot, &mut warnings);
    for clip in pending {
        let clip_id = ClipId(doc.alloc_id());
        let mut tracks = Vec::new();

        if let Some(index) = clip.trs {
            let animation = &snapshot.air.animations[index];
            for track in &animation.tracks {
                if let Some(track) = build_trs_track(track, &snapshot, &mut doc, &mut warnings) {
                    tracks.push(track);
                }
            }
        }
        if let Some(index) = clip.morph {
            let animation = &snapshot.air.morph_animations[index];
            for track in &animation.tracks {
                if let Some(track) = build_morph_track(track, &snapshot, &mut doc, &mut warnings) {
                    tracks.push(track);
                }
            }
        }
        if let Some(index) = clip.pointer {
            let animation = &snapshot.air.pointer_animations[index];
            for track in &animation.tracks {
                if let Some(track) = build_pointer_track(track, &snapshot, &mut doc, &mut warnings)
                {
                    tracks.push(track);
                }
            }
        }

        let mut notifies = Vec::new();
        let mut root_motion = None;
        if let Some(index) = clip.trs {
            let animation = &snapshot.air.animations[index];
            for notify in &animation.notifies {
                notifies.push(Notify {
                    id: NotifyId(doc.alloc_id()),
                    time: notify.time,
                    end_time: notify.end_time,
                    name: notify.name.clone(),
                    category: parse_category(&notify.category),
                    payload: notify.payload.clone(),
                    once_per_loop: notify.once_per_loop,
                    target: None,
                    color: None,
                });
            }
            root_motion = animation.root_motion.as_ref().map(|root| RootMotion {
                bone: NodeId(u64::from(root.bone)),
                extract_yaw: root.extract_yaw,
                bake_into_clip: false,
                samples: root
                    .samples
                    .iter()
                    .map(|sample| RootMotionSample {
                        time: sample.time,
                        translation: sample.translation,
                        yaw: sample.yaw,
                    })
                    .collect(),
            });
        }

        doc.clips.push(AnimClip {
            id: clip_id,
            name: clip.name,
            duration: clip.duration,
            loop_mode: LoopMode::Once,
            tracks,
            notifies,
            root_motion,
            color: [0, 0, 0],
        });
    }

    if let Some(active) = doc.clips.first() {
        doc.active_clip = Some(active.id);
    }

    ImportedAsset {
        doc,
        snapshot,
        warnings,
    }
}

/// 三个 AIR 动画数组按 `(name, 出现序)` 配对后的片段骨架。
struct PendingClip {
    name: String,
    occurrence: usize,
    trs: Option<usize>,
    morph: Option<usize>,
    pointer: Option<usize>,
    duration: f32,
}

fn group_clips(snapshot: &AssetSnapshot, warnings: &mut Vec<String>) -> Vec<PendingClip> {
    let mut pendings: Vec<PendingClip> = Vec::new();
    let mut counters: HashMap<(String, String), usize> = HashMap::new();

    for (index, animation) in snapshot.air.animations.iter().enumerate() {
        let occurrence = next_occurrence(&mut counters, "trs", &animation.name);
        let at = get_or_push(&mut pendings, &animation.name, occurrence);
        pendings[at].trs = Some(index);
        pendings[at].duration = pendings[at].duration.max(animation.effective_duration());
    }
    for (index, animation) in snapshot.air.morph_animations.iter().enumerate() {
        let occurrence = next_occurrence(&mut counters, "morph", &animation.name);
        let at = get_or_push(&mut pendings, &animation.name, occurrence);
        pendings[at].morph = Some(index);
        pendings[at].duration = pendings[at]
            .duration
            .max(animation.duration.max(track_tail(&animation.tracks)));
    }
    for (index, animation) in snapshot.air.pointer_animations.iter().enumerate() {
        let occurrence = next_occurrence(&mut counters, "pointer", &animation.name);
        let at = get_or_push(&mut pendings, &animation.name, occurrence);
        pendings[at].pointer = Some(index);
        pendings[at].duration = pendings[at]
            .duration
            .max(animation.duration.max(pointer_tail(&animation.tracks)));
    }

    if pendings.is_empty() && !snapshot.air.nodes.is_empty() {
        warnings.push("源资产没有动画片段".to_string());
    }
    pendings
}

fn next_occurrence(
    counters: &mut HashMap<(String, String), usize>,
    kind: &str,
    name: &str,
) -> usize {
    let key = (kind.to_string(), name.to_string());
    let slot = counters.entry(key).or_insert(0);
    let value = *slot;
    *slot += 1;
    value
}

fn get_or_push(pendings: &mut Vec<PendingClip>, name: &str, occurrence: usize) -> usize {
    if let Some(index) = pendings
        .iter()
        .position(|clip| clip.name == name && clip.occurrence == occurrence)
    {
        return index;
    }
    pendings.push(PendingClip {
        name: name.to_string(),
        occurrence,
        trs: None,
        morph: None,
        pointer: None,
        duration: 0.0,
    });
    pendings.len() - 1
}

fn track_tail(tracks: &[AirMorphTrack]) -> f32 {
    tracks
        .iter()
        .filter_map(|track| track.times.last().copied())
        .fold(0.0, f32::max)
}

fn pointer_tail(tracks: &[AirPointerTrack]) -> f32 {
    tracks
        .iter()
        .filter_map(|track| track.times.last().copied())
        .fold(0.0, f32::max)
}

fn build_trs_track(
    air: &AirTrack,
    snapshot: &AssetSnapshot,
    doc: &mut AnimDocument,
    warnings: &mut Vec<String>,
) -> Option<AnimTrack> {
    let channel = match air.property.as_str() {
        "translation" => Channel::Translation,
        "rotation" => Channel::Rotation,
        "scale" => Channel::Scale,
        other => {
            warnings.push(format!("跳过未知 TRS 通道 `{other}`"));
            return None;
        }
    };

    let node = NodeId(u64::from(air.node));
    let path = match snapshot.node(node) {
        Some(meta) => meta.path.clone(),
        None => {
            warnings.push(format!("轨道引用了不存在的节点 #{}", air.node));
            String::new()
        }
    };

    let count = air.times.len().min(air.values.len());
    if count == 0 {
        return None;
    }
    if air.times.len() != air.values.len() {
        warnings.push(format!(
            "轨道 `{}` 的时间轴数量与关键帧不一致，已按较短一侧截断",
            path
        ));
    }

    let cubic = air.interpolation == asset3d_core::air::INTERPOLATION_CUBIC
        && air.in_tangents.len() >= count
        && air.out_tangents.len() >= count;
    let interp = if air.is_step() {
        Interp::Constant
    } else if cubic {
        Interp::CubicHermite
    } else {
        Interp::Linear
    };
    let tangent_mode = match interp {
        Interp::CubicHermite => TangentMode::Free,
        Interp::Constant => TangentMode::Step,
        _ => TangentMode::Linear,
    };

    let mut values: Vec<[f32; 4]> = air.values[..count].to_vec();
    let mut in_tangents: Vec<[f32; 4]> = if cubic {
        air.in_tangents[..count].to_vec()
    } else {
        Vec::new()
    };
    let mut out_tangents: Vec<[f32; 4]> = if cubic {
        air.out_tangents[..count].to_vec()
    } else {
        Vec::new()
    };

    if matches!(channel, Channel::Rotation) {
        normalize_hemisphere(&mut values, &mut in_tangents, &mut out_tangents);
    }

    let second = if count > 1 {
        (air.times[1] - air.times[0]).max(0.0)
    } else {
        0.0
    };
    let last = if count > 1 {
        (air.times[count - 1] - air.times[count - 2]).max(0.0)
    } else {
        0.0
    };

    let mut keys = Vec::with_capacity(count);
    for index in 0..count {
        let value = match channel {
            Channel::Rotation => KeyValue::Quat(values[index]),
            _ => KeyValue::Vec3([values[index][0], values[index][1], values[index][2]]),
        };
        let dt_in = if index > 0 {
            (air.times[index] - air.times[index - 1]).max(0.0)
        } else {
            second
        };
        let dt_out = if index + 1 < count {
            (air.times[index + 1] - air.times[index]).max(0.0)
        } else {
            last
        };
        let (in_tangent, out_tangent) = if cubic {
            (
                Tangent {
                    dx: dt_in,
                    slope: in_tangents[index],
                },
                Tangent {
                    dx: dt_out,
                    slope: out_tangents[index],
                },
            )
        } else {
            (Tangent::default(), Tangent::default())
        };
        keys.push(AnimKey {
            id: KeyId(doc.alloc_id()),
            time: air.times[index],
            value,
            interp,
            tangent_mode,
            in_tangent,
            out_tangent,
            weight: 1.0,
        });
    }

    Some(AnimTrack {
        id: TrackId(doc.alloc_id()),
        target: TargetRef::Node { id: node, path },
        channel,
        keys,
        muted: false,
        locked: false,
        extrapolation: Extrapolation::Constant,
    })
}

/// 四元数半球连续：相邻 `dot < 0` 时翻转后一个值及其切线。
fn normalize_hemisphere(
    values: &mut [[f32; 4]],
    in_tangents: &mut [[f32; 4]],
    out_tangents: &mut [[f32; 4]],
) {
    for index in 1..values.len() {
        let previous = values[index - 1];
        let current = values[index];
        let dot = previous[0] * current[0]
            + previous[1] * current[1]
            + previous[2] * current[2]
            + previous[3] * current[3];
        if dot >= 0.0 {
            continue;
        }
        for component in 0..4 {
            values[index][component] = -values[index][component];
            if index < in_tangents.len() {
                in_tangents[index][component] = -in_tangents[index][component];
            }
            if index < out_tangents.len() {
                out_tangents[index][component] = -out_tangents[index][component];
            }
        }
    }
}

fn build_morph_track(
    air: &AirMorphTrack,
    snapshot: &AssetSnapshot,
    doc: &mut AnimDocument,
    warnings: &mut Vec<String>,
) -> Option<AnimTrack> {
    let count = air.times.len().min(air.weights.len());
    if count == 0 {
        return None;
    }
    let mesh = MeshId(u64::from(air.mesh));
    let target_name = snapshot
        .morph_target(mesh, air.target)
        .map(str::to_string)
        .unwrap_or_else(|| format!("#{}", air.target));

    if air.interpolation == asset3d_core::air::INTERPOLATION_CUBIC {
        warnings.push(format!(
            "morph 轨道 mesh {}/{} 标为 cubic 但没有切线，按 linear 读取（值可能已错位，见 11 §9.3）",
            mesh.get(),
            target_name
        ));
    }
    let interp = if air.interpolation == asset3d_core::air::INTERPOLATION_STEP {
        Interp::Constant
    } else {
        Interp::Linear
    };

    let keys = (0..count)
        .map(|index| AnimKey {
            id: KeyId(doc.alloc_id()),
            time: air.times[index],
            value: KeyValue::Scalar(air.weights[index]),
            interp,
            tangent_mode: if interp == Interp::Constant {
                TangentMode::Step
            } else {
                TangentMode::Linear
            },
            in_tangent: Tangent::default(),
            out_tangent: Tangent::default(),
            weight: 1.0,
        })
        .collect();

    Some(AnimTrack {
        id: TrackId(doc.alloc_id()),
        target: TargetRef::Morph {
            mesh,
            target: target_name,
        },
        channel: Channel::MorphWeight,
        keys,
        muted: false,
        locked: false,
        extrapolation: Extrapolation::Constant,
    })
}

fn build_pointer_track(
    air: &AirPointerTrack,
    snapshot: &AssetSnapshot,
    doc: &mut AnimDocument,
    warnings: &mut Vec<String>,
) -> Option<AnimTrack> {
    let count = air.times.len().min(air.values.len());
    if count == 0 {
        return None;
    }

    if air.interpolation == asset3d_core::air::INTERPOLATION_CUBIC {
        warnings.push(format!(
            "pointer 轨道 `{}` 标为 cubic 但没有切线，按 linear 读取",
            air.pointer
        ));
    }
    let step = air.interpolation == asset3d_core::air::INTERPOLATION_STEP;
    let visibility = air.pointer.starts_with("/nodes/") && air.pointer.ends_with("/visible");
    let components = if visibility {
        1
    } else {
        pointer_components(&air.pointer, &air.values)
    };

    let (target, channel) = if visibility {
        let id = parse_index(&air.pointer, "/nodes/").unwrap_or(0);
        let node = NodeId(u64::from(id));
        let path = snapshot
            .node(node)
            .map(|meta| meta.path.clone())
            .unwrap_or_default();
        (
            TargetRef::NodeVisibility { id: node, path },
            Channel::Visibility,
        )
    } else if let Some(id) = parse_index(&air.pointer, "/materials/") {
        let material = MaterialId(u64::from(id));
        if snapshot.material(material).is_none() {
            warnings.push(format!("pointer 引用了不存在的材质 #{id}"));
        }
        (
            TargetRef::Material {
                id: material,
                pointer: air.pointer.clone(),
            },
            Channel::Pointer { components },
        )
    } else {
        (
            TargetRef::Pointer {
                pointer: air.pointer.clone(),
            },
            Channel::Pointer { components },
        )
    };

    let interp = if step || visibility {
        Interp::Constant
    } else {
        Interp::Linear
    };
    let keys = (0..count)
        .map(|index| {
            let value = if visibility {
                KeyValue::Scalar(if air.values[index][0] >= 0.5 {
                    1.0
                } else {
                    0.0
                })
            } else {
                KeyValue::from_array(components, air.values[index])
            };
            AnimKey {
                id: KeyId(doc.alloc_id()),
                time: air.times[index],
                value,
                interp,
                tangent_mode: if interp == Interp::Constant {
                    TangentMode::Step
                } else {
                    TangentMode::Linear
                },
                in_tangent: Tangent::default(),
                out_tangent: Tangent::default(),
                weight: 1.0,
            }
        })
        .collect();

    Some(AnimTrack {
        id: TrackId(doc.alloc_id()),
        target,
        channel,
        keys,
        muted: false,
        locked: false,
        extrapolation: Extrapolation::Constant,
    })
}

/// 从 `/materials/12/...` 这类 pointer 里取出数字下标。
fn parse_index(pointer: &str, prefix: &str) -> Option<u32> {
    let rest = pointer.strip_prefix(prefix)?;
    let digits: String = rest
        .chars()
        .take_while(|ch: &char| ch.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

/// AIR 的 pointer 轨道不存分量数；按后缀表 + 值形状推断。
fn pointer_components(pointer: &str, values: &[[f32; 4]]) -> u8 {
    if pointer.ends_with("/offset") || pointer.ends_with("/scale") {
        return 2;
    }
    if pointer.ends_with("/rotation") || pointer.ends_with("/visible") {
        return 1;
    }
    if pointer.ends_with("baseColorFactor") {
        return 4;
    }
    if pointer.ends_with("emissiveFactor") {
        return 3;
    }
    if pointer.ends_with("Factor")
        || pointer.ends_with("/ior")
        || pointer.ends_with("alphaCutoff")
        || pointer.ends_with("/strength")
    {
        return 1;
    }

    let mut used = 0u8;
    for value in values {
        for (component, raw) in value.iter().enumerate() {
            if raw.abs() > 1.0e-8 {
                used = used.max(component as u8 + 1);
            }
        }
    }
    if used == 0 {
        4
    } else {
        used
    }
}

fn sha256_file(path: &Path) -> Result<String, AssetError> {
    r3e_anim_core::hash::sha256_file(path)
        .map_err(|err| AssetError::Import(format!("读取源资产失败: {err}")))
}

fn container_of(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name.ends_with(".air.bin") || name.ends_with(".air.json") {
        return "air".to_string();
    }
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("glb") => "glb".to_string(),
        Some("gltf") => "gltf".to_string(),
        Some("fbx") => "fbx".to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::import_document;
    use crate::compile::compile;
    use crate::verify::compare;
    use asset3d_core::air::{
        AirAnimation, AirDoc, AirMaterial, AirMorphAnimation, AirMorphSet, AirMorphTarget, AirNode,
        AirNotify, AirPointerAnimation, AirPointerTrack, AirRootMotion, AirRootMotionSample,
        AirSource, AirTrack, AirUnits,
    };
    use r3e_anim_core::compile::CompileOptions;
    use r3e_anim_core::doc::{Channel, KeyValue, NodeId, SourceRef, TargetRef};

    fn source() -> SourceRef {
        SourceRef {
            path: "test.glb".to_string(),
            sha256: String::new(),
            container: "glb".to_string(),
        }
    }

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
            materials: vec![AirMaterial {
                index: 0,
                name: "mat".to_string(),
                ..AirMaterial::default()
            }],
            textures: Vec::new(),
            skins: Vec::new(),
            animations: Vec::new(),
            morph_sets: vec![AirMorphSet {
                mesh: 0,
                targets: vec![AirMorphTarget {
                    name: "Smile".to_string(),
                    ..AirMorphTarget::default()
                }],
                default_weights: Vec::new(),
            }],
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

    fn trs_track(node: u32, property: &str, values: Vec<[f32; 4]>) -> AirTrack {
        let times = (0..values.len()).map(|index| index as f32).collect();
        AirTrack {
            node,
            property: property.to_string(),
            interpolation: asset3d_core::air::INTERPOLATION_LINEAR.to_string(),
            times,
            values,
            in_tangents: Vec::new(),
            out_tangents: Vec::new(),
        }
    }

    #[test]
    fn air_notifies_and_root_motion_import() {
        let mut air = empty_air();
        air.animations.push(AirAnimation {
            name: "Walk".to_string(),
            duration: 1.0,
            tracks: vec![trs_track(
                0,
                "translation",
                vec![[0.0; 4], [1.0, 0.0, 0.0, 0.0]],
            )],
            notifies: vec![AirNotify {
                time: 0.5,
                end_time: None,
                name: "Footstep".to_string(),
                category: "audio".to_string(),
                payload: serde_json::json!({"foot": "left"}),
                once_per_loop: true,
            }],
            root_motion: Some(AirRootMotion {
                bone: 0,
                extract_yaw: true,
                samples: vec![
                    AirRootMotionSample {
                        time: 0.0,
                        translation: [0.0, 0.0, 0.0],
                        yaw: 0.0,
                    },
                    AirRootMotionSample {
                        time: 1.0,
                        translation: [2.0, 0.0, 0.0],
                        yaw: 0.5,
                    },
                ],
            }),
        });
        let imported = import_document(air, source());
        let clip = &imported.doc.clips[0];
        assert_eq!(clip.notifies.len(), 1);
        assert_eq!(clip.notifies[0].name, "Footstep");
        assert!(clip.notifies[0].once_per_loop);
        let root = clip.root_motion.as_ref().expect("root motion");
        assert_eq!(root.bone, NodeId(0));
        assert!(root.extract_yaw);
        assert_eq!(root.samples.len(), 2);
        assert_eq!(root.samples[1].translation, [2.0, 0.0, 0.0]);
        assert_eq!(root.samples[1].yaw, 0.5);
    }

    #[test]
    fn linear_rotation_is_made_hemisphere_continuous() {
        let mut air = empty_air();
        air.animations.push(AirAnimation {
            name: "Walk".to_string(),
            duration: 1.0,
            tracks: vec![trs_track(
                0,
                "rotation",
                vec![[0.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, -4.371_139e-8]],
            )],
            notifies: Vec::new(),
            root_motion: None,
        });

        let imported = import_document(air.clone(), source());
        let track = &imported.doc.clips[0].tracks[0];
        let Some(KeyValue::Quat(quat)) = track.keys.get(1).map(|key| key.value) else {
            panic!("expected quaternion");
        };
        assert!(quat[3] >= 0.0, "second key must be in the same hemisphere");
        assert!(quat[1] < 0.0, "value should be negated");

        let compiled = compile(
            &imported.doc,
            &imported.snapshot,
            &CompileOptions::default(),
        )
        .expect("compile");
        let report = compare(&air, &compiled, 64);
        assert!(report.is_ok(1.0e-4, 0.01), "report: {report:?}");
    }

    #[test]
    fn cubic_slopes_roundtrip() {
        let mut air = empty_air();
        let mut track = trs_track(
            0,
            "translation",
            vec![
                [0.0, 0.0, 0.0, 0.0],
                [1.0, 2.0, 3.0, 0.0],
                [2.0, 4.0, 6.0, 0.0],
            ],
        );
        track.interpolation = asset3d_core::air::INTERPOLATION_CUBIC.to_string();
        track.in_tangents = vec![[0.1, 0.2, 0.3, 0.0]; 3];
        track.out_tangents = vec![[0.4, 0.5, 0.6, 0.0]; 3];
        air.animations.push(AirAnimation {
            name: "Move".to_string(),
            duration: 2.0,
            tracks: vec![track],
            notifies: Vec::new(),
            root_motion: None,
        });

        let imported = import_document(air.clone(), source());
        let track = &imported.doc.clips[0].tracks[0];
        assert!(track
            .keys
            .iter()
            .all(|key| key.interp == r3e_anim_core::doc::Interp::CubicHermite));
        assert_eq!(track.keys[1].out_tangent.slope, [0.4, 0.5, 0.6, 0.0]);

        let compiled = compile(
            &imported.doc,
            &imported.snapshot,
            &CompileOptions::default(),
        )
        .expect("compile");
        assert_eq!(
            compiled.animations[0].tracks[0].out_tangents[1],
            [0.4, 0.5, 0.6, 0.0]
        );
        assert!(compare(&air, &compiled, 64).is_ok(1.0e-4, 0.01));
    }

    #[test]
    fn duplicate_names_pair_by_occurrence() {
        let mut air = empty_air();
        air.nodes.push(AirNode {
            index: 1,
            name: "Hips".to_string(),
            path: "Root/Hips".to_string(),
            parent: Some(0),
            ..AirNode::default()
        });
        air.animations.push(AirAnimation {
            name: "Walk".to_string(),
            duration: 1.0,
            tracks: vec![trs_track(0, "translation", vec![[0.0; 4], [1.0; 4]])],
            notifies: Vec::new(),
            root_motion: None,
        });
        air.animations.push(AirAnimation {
            name: "Walk".to_string(),
            duration: 1.0,
            tracks: vec![trs_track(1, "rotation", vec![[0.0, 0.0, 0.0, 1.0]; 2])],
            notifies: Vec::new(),
            root_motion: None,
        });
        air.morph_animations.push(AirMorphAnimation {
            name: "Walk".to_string(),
            duration: 1.0,
            tracks: vec![asset3d_core::air::AirMorphTrack {
                mesh: 0,
                target: 0,
                times: vec![0.0, 1.0],
                weights: vec![0.0, 1.0],
                interpolation: asset3d_core::air::INTERPOLATION_LINEAR.to_string(),
            }],
        });

        let imported = import_document(air, source());
        assert_eq!(imported.doc.clips.len(), 2);
        assert_eq!(
            imported.doc.clips[0].tracks.len(),
            2,
            "first Walk gets the morph"
        );
        assert_eq!(imported.doc.clips[1].tracks.len(), 1);
        assert!(imported.doc.clips[0]
            .tracks
            .iter()
            .any(|track| matches!(track.target, TargetRef::Morph { .. })));
        assert!(matches!(
            imported.doc.clips[0].tracks[0].target,
            TargetRef::Node { .. }
        ));
    }

    #[test]
    fn pointer_components_and_visibility_are_mapped() {
        let mut air = empty_air();
        air.pointer_animations.push(AirPointerAnimation {
            name: "Fx".to_string(),
            duration: 1.0,
            tracks: vec![
                AirPointerTrack {
                    pointer: "/materials/0/pbrMetallicRoughness/baseColorTexture/extensions/KHR_texture_transform/offset".to_string(),
                    interpolation: asset3d_core::air::INTERPOLATION_LINEAR.to_string(),
                    times: vec![0.0, 1.0],
                    values: vec![[0.1, 0.2, 0.0, 0.0], [0.3, 0.4, 0.0, 0.0]],
                },
                AirPointerTrack {
                    pointer: "/nodes/0/extensions/KHR_node_visibility/visible".to_string(),
                    interpolation: asset3d_core::air::INTERPOLATION_STEP.to_string(),
                    times: vec![0.0, 1.0],
                    values: vec![[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0]],
                },
            ],
        });

        let imported = import_document(air, source());
        let clip = &imported.doc.clips[0];
        let offset = clip
            .tracks
            .iter()
            .find(|track| matches!(track.channel, Channel::Pointer { components: 2 }))
            .expect("offset track");
        assert_eq!(offset.keys[0].value, KeyValue::Vec2([0.1, 0.2]));

        let visibility = clip
            .tracks
            .iter()
            .find(|track| matches!(track.target, TargetRef::NodeVisibility { .. }))
            .expect("visibility track");
        assert_eq!(visibility.channel, Channel::Visibility);
        assert_eq!(visibility.keys[0].value, KeyValue::Scalar(1.0));
        assert_eq!(visibility.keys[1].value, KeyValue::Scalar(0.0));
        assert_eq!(
            visibility.keys[0].interp,
            r3e_anim_core::doc::Interp::Constant
        );
    }
}
