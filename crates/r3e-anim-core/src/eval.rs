//! 求值：`AnimDocument` -> 某一时刻的 `PoseState`。

use std::collections::HashMap;

use crate::curve::{hermite, normalize_quat, slerp};
use crate::doc::{
    AnimDocument, AnimKey, AnimTrack, Channel, ClipId, Interp, KeyValue, MeshId, NodeId, TargetRef,
};
use crate::notify::NotifyHit;

/// 一个节点的姿态（TRS）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodePose {
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

impl NodePose {
    /// 单位姿态。
    #[must_use]
    pub const fn identity() -> Self {
        Self {
            translation: [0.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
        }
    }
}

impl Default for NodePose {
    fn default() -> Self {
        Self::identity()
    }
}

/// 一次求值的完整产出，渲染层直接消费。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PoseState {
    pub nodes: Vec<NodePose>,
    pub morph_weights: Vec<f32>,
    pub node_visible: Vec<bool>,
    /// 本帧跨过的 Notify（M3 起填充）。
    pub notifies: Vec<NotifyHit>,
}

impl PoseState {
    /// 以 `node_count` 个节点、全可见、零 morph 权重开始。
    #[must_use]
    pub fn with_nodes(node_count: usize) -> Self {
        Self {
            nodes: vec![NodePose::identity(); node_count],
            morph_weights: Vec::new(),
            node_visible: vec![true; node_count],
            notifies: Vec::new(),
        }
    }
}

/// morph 目标的扁平下标：`(mesh, target 名) -> weight 下标`。
pub type MorphLookup = HashMap<(MeshId, String), usize>;

/// 求某个片段在 `time` 时刻的姿态。
///
/// `bind` 是绑定姿态（结构体节点顺序与 AIR 一致）；`morph_lookup` 把
/// `(mesh, target 名)` 映射到扁平权重下标，与 `Scene::morph_sets` 的顺序一致。
#[must_use]
pub fn evaluate(
    doc: &AnimDocument,
    clip_id: ClipId,
    time: f32,
    bind: &[NodePose],
    morph_defaults: &[f32],
    morph_lookup: &MorphLookup,
) -> PoseState {
    let mut pose = PoseState {
        nodes: bind.to_vec(),
        morph_weights: morph_defaults.to_vec(),
        node_visible: vec![true; bind.len()],
        notifies: Vec::new(),
    };
    if pose.nodes.is_empty() {
        return pose;
    }

    let Some(clip) = doc.clip(clip_id) else {
        return pose;
    };

    for track in &clip.tracks {
        if track.muted {
            continue;
        }
        let Some(value) = sample_track(track, time) else {
            continue;
        };
        apply_value(&mut pose, track, value, morph_lookup);
    }
    pose
}

fn apply_value(pose: &mut PoseState, track: &AnimTrack, value: KeyValue, lookup: &MorphLookup) {
    match (&track.target, track.channel) {
        (TargetRef::Node { id, .. }, Channel::Translation) => {
            if let (Some(node), Some(KeyValue::Vec3(translation))) =
                (node_mut(pose, *id), Some(value))
            {
                node.translation = translation;
            }
        }
        (TargetRef::Node { id, .. }, Channel::Scale) => {
            if let (Some(node), Some(KeyValue::Vec3(scale))) = (node_mut(pose, *id), Some(value)) {
                node.scale = scale;
            }
        }
        (TargetRef::Node { id, .. }, Channel::Rotation) => {
            if let (Some(node), Some(KeyValue::Quat(rotation))) = (node_mut(pose, *id), Some(value))
            {
                node.rotation = normalize_quat(rotation);
            }
        }
        (TargetRef::Morph { mesh, target }, Channel::MorphWeight) => {
            if let KeyValue::Scalar(weight) = value {
                if let Some(index) = lookup.get(&(*mesh, target.clone())) {
                    if let Some(slot) = pose.morph_weights.get_mut(*index) {
                        *slot = weight;
                    }
                }
            }
        }
        (TargetRef::NodeVisibility { id, .. }, Channel::Visibility) => {
            if let KeyValue::Scalar(visible) = value {
                if let Some(slot) = node_visible_mut(pose, *id) {
                    *slot = visible >= 0.5;
                }
            }
        }
        _ => {}
    }
}

fn node_mut(pose: &mut PoseState, id: NodeId) -> Option<&mut NodePose> {
    pose.nodes.get_mut(usize::try_from(id.get()).ok()?)
}

fn node_visible_mut(pose: &mut PoseState, id: NodeId) -> Option<&mut bool> {
    pose.node_visible.get_mut(usize::try_from(id.get()).ok()?)
}

/// 一个材质的可动画状态（指针动画只改基色 / 自发光 / UV 变换）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialPose {
    pub base_color: [f32; 4],
    pub emissive: [f32; 3],
    pub uv: [UvPose; UV_SLOT_COUNT],
}

/// 单个贴图槽位的 `KHR_texture_transform`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UvPose {
    pub offset: [f32; 2],
    pub scale: [f32; 2],
    pub rotation: f32,
}

impl Default for UvPose {
    fn default() -> Self {
        Self {
            offset: [0.0, 0.0],
            scale: [1.0, 1.0],
            rotation: 0.0,
        }
    }
}

impl Default for MaterialPose {
    fn default() -> Self {
        Self {
            base_color: [1.0, 1.0, 1.0, 1.0],
            emissive: [0.0, 0.0, 0.0],
            uv: [UvPose::default(); UV_SLOT_COUNT],
        }
    }
}

/// 与 asset3d `scene::UV_*` 下标一致。
pub const UV_SLOT_COUNT: usize = 8;
pub const UV_BASE_COLOR: usize = 0;
pub const UV_NORMAL: usize = 1;
pub const UV_METALLIC_ROUGHNESS: usize = 2;
pub const UV_OCCLUSION: usize = 5;
pub const UV_EMISSIVE: usize = 6;
pub const UV_THICKNESS: usize = 7;

/// 求值材质指针动画；`base` 是绑定姿态的材质状态（来自 `Scene::parts`）。
#[must_use]
pub fn evaluate_materials(
    doc: &AnimDocument,
    clip: ClipId,
    time: f32,
    base: &[MaterialPose],
) -> Vec<MaterialPose> {
    let mut states = base.to_vec();
    let Some(clip) = doc.clip(clip) else {
        return states;
    };
    for track in &clip.tracks {
        let pointer = match &track.target {
            TargetRef::Material { pointer, .. } | TargetRef::Pointer { pointer } => pointer.clone(),
            _ => continue,
        };
        let Some(value) = sample_track(track, time) else {
            continue;
        };
        apply_pointer(&pointer, value.to_array(), &mut states);
    }
    states
}

fn apply_pointer(pointer: &str, value: [f32; 4], materials: &mut [MaterialPose]) {
    let Some(rest) = pointer.strip_prefix("/materials/") else {
        return;
    };
    let Some((material, tail)) = rest.split_once('/') else {
        return;
    };
    let Ok(index) = material.parse::<usize>() else {
        return;
    };
    let Some(state) = materials.get_mut(index) else {
        return;
    };
    if tail == "pbrMetallicRoughness/baseColorFactor" {
        state.base_color = [
            value[0].clamp(0.0, 1.0),
            value[1].clamp(0.0, 1.0),
            value[2].clamp(0.0, 1.0),
            if value[3] > 0.0 {
                value[3].clamp(0.0, 1.0)
            } else {
                1.0
            },
        ];
        return;
    }
    if tail == "emissiveFactor" {
        state.emissive = [value[0].max(0.0), value[1].max(0.0), value[2].max(0.0)];
        return;
    }
    let Some(slot) = pointer_uv_slot(tail, pointer) else {
        return;
    };
    let transform = &mut state.uv[slot];
    if tail.ends_with("/offset") {
        transform.offset = [value[0], value[1]];
    } else if tail.ends_with("/scale") {
        transform.scale = [value[0], value[1]];
    } else if tail.ends_with("/rotation") {
        transform.rotation = value[0];
    }
}

fn pointer_uv_slot(tail: &str, pointer: &str) -> Option<usize> {
    let slot = if pointer.contains("/pbrMetallicRoughness/baseColorTexture/extensions/") {
        UV_BASE_COLOR
    } else if pointer.contains("/normalTexture/extensions/") {
        UV_NORMAL
    } else if pointer.contains("/pbrMetallicRoughness/metallicRoughnessTexture/extensions/") {
        UV_METALLIC_ROUGHNESS
    } else if pointer.contains("/occlusionTexture/extensions/") {
        UV_OCCLUSION
    } else if pointer.contains("/emissiveTexture/extensions/") {
        UV_EMISSIVE
    } else if pointer.contains("/thicknessTexture/extensions/") {
        UV_THICKNESS
    } else {
        return None;
    };
    let _ = tail;
    Some(slot)
}

#[must_use]
pub fn sample_track(track: &AnimTrack, time: f32) -> Option<KeyValue> {
    let keys = &track.keys;
    let first = keys.first()?;
    let last = keys.last()?;
    if time <= first.time || keys.len() == 1 {
        return Some(first.value);
    }
    if time >= last.time {
        return Some(last.value);
    }

    let right = keys
        .partition_point(|key| key.time <= time)
        .min(keys.len() - 1);
    if right == 0 {
        return Some(keys[0].value);
    }
    let left = right - 1;
    let (k0, k1) = (&keys[left], &keys[right]);
    let dt = k1.time - k0.time;
    if dt <= 0.0 {
        return Some(k1.value);
    }
    let alpha = ((time - k0.time) / dt).clamp(0.0, 1.0);

    match k0.interp {
        Interp::Constant => Some(k0.value),
        Interp::Linear => Some(lerp_value(k0.value, k1.value, alpha)),
        Interp::Bezier => Some(bezier_value(k0, k1, time)),
        Interp::CubicHermite => Some(hermite_value(k0, k1, dt, alpha)),
    }
}

fn bezier_value(k0: &AnimKey, k1: &AnimKey, time: f32) -> KeyValue {
    if matches!(k0.value, KeyValue::Quat(_)) {
        // 四元数不走时间-值 Bezier（分量曲线没有旋转语义），退回最短弧插值。
        let alpha = ((time - k0.time) / (k1.time - k0.time).max(1.0e-6)).clamp(0.0, 1.0);
        return lerp_value(k0.value, k1.value, alpha);
    }
    let components = usize::from(k0.value.components());
    let mut from = k0.value.to_array();
    let to = k1.value.to_array();
    let x0 = k0.time;
    let x3 = k1.time;
    let x1 = (x0 + k0.out_tangent.dx).clamp(x0, x3);
    let x2 = (x3 - k1.in_tangent.dx).clamp(x0, x3);
    let u = solve_bezier_time(x0, x1, x2, x3, time);
    for component in 0..components {
        let y0 = from[component];
        let y3 = to[component];
        let y1 = y0 + k0.out_tangent.slope[component] * k0.out_tangent.dx;
        let y2 = y3 - k1.in_tangent.slope[component] * k1.in_tangent.dx;
        let inv = 1.0 - u;
        from[component] = inv * inv * inv * y0
            + 3.0 * inv * inv * u * y1
            + 3.0 * inv * u * u * y2
            + u * u * u * y3;
    }
    KeyValue::from_array(k0.value.components(), from)
}

fn solve_bezier_time(x0: f32, x1: f32, x2: f32, x3: f32, time: f32) -> f32 {
    let (mut low, mut high) = (0.0f32, 1.0f32);
    for _ in 0..24 {
        let mid = (low + high) * 0.5;
        let inv = 1.0 - mid;
        let x = inv * inv * inv * x0
            + 3.0 * inv * inv * mid * x1
            + 3.0 * inv * mid * mid * x2
            + mid * mid * mid * x3;
        if x < time {
            low = mid;
        } else {
            high = mid;
        }
    }
    (low + high) * 0.5
}

fn lerp_value(a: KeyValue, b: KeyValue, t: f32) -> KeyValue {
    match (a, b) {
        (KeyValue::Scalar(x), KeyValue::Scalar(y)) => KeyValue::Scalar(x + (y - x) * t),
        (KeyValue::Vec2(x), KeyValue::Vec2(y)) => {
            KeyValue::Vec2([x[0] + (y[0] - x[0]) * t, x[1] + (y[1] - x[1]) * t])
        }
        (KeyValue::Vec3(x), KeyValue::Vec3(y)) => KeyValue::Vec3([
            x[0] + (y[0] - x[0]) * t,
            x[1] + (y[1] - x[1]) * t,
            x[2] + (y[2] - x[2]) * t,
        ]),
        (KeyValue::Vec4(x), KeyValue::Vec4(y)) => {
            let mut out = [0.0; 4];
            for (index, slot) in out.iter_mut().enumerate() {
                *slot = x[index] + (y[index] - x[index]) * t;
            }
            KeyValue::Vec4(out)
        }
        (KeyValue::Color(x), KeyValue::Color(y)) => {
            let mut out = [0.0; 4];
            for (index, slot) in out.iter_mut().enumerate() {
                *slot = x[index] + (y[index] - x[index]) * t;
            }
            KeyValue::Color(out)
        }
        (KeyValue::Quat(x), KeyValue::Quat(y)) => KeyValue::Quat(slerp(x, y, t)),
        (value, _) => value,
    }
}

fn hermite_value(k0: &AnimKey, k1: &AnimKey, dt: f32, alpha: f32) -> KeyValue {
    let m0 = k0.out_tangent.slope;
    let m1 = k1.in_tangent.slope;
    match (k0.value, k1.value) {
        (KeyValue::Scalar(v0), KeyValue::Scalar(v1)) => {
            KeyValue::Scalar(hermite(v0, v1, m0[0], m1[0], dt, alpha))
        }
        (KeyValue::Vec2(a), KeyValue::Vec2(b)) => KeyValue::Vec2([
            hermite(a[0], b[0], m0[0], m1[0], dt, alpha),
            hermite(a[1], b[1], m0[1], m1[1], dt, alpha),
        ]),
        (KeyValue::Vec3(a), KeyValue::Vec3(b)) => KeyValue::Vec3([
            hermite(a[0], b[0], m0[0], m1[0], dt, alpha),
            hermite(a[1], b[1], m0[1], m1[1], dt, alpha),
            hermite(a[2], b[2], m0[2], m1[2], dt, alpha),
        ]),
        (KeyValue::Vec4(a), KeyValue::Vec4(b)) => {
            let mut out = [0.0; 4];
            for (index, slot) in out.iter_mut().enumerate() {
                *slot = hermite(a[index], b[index], m0[index], m1[index], dt, alpha);
            }
            KeyValue::Vec4(out)
        }
        (KeyValue::Color(a), KeyValue::Color(b)) => {
            let mut out = [0.0; 4];
            for (index, slot) in out.iter_mut().enumerate() {
                *slot = hermite(a[index], b[index], m0[index], m1[index], dt, alpha);
            }
            KeyValue::Color(out)
        }
        (KeyValue::Quat(a), KeyValue::Quat(b)) => {
            let mut out = [0.0; 4];
            for (index, slot) in out.iter_mut().enumerate() {
                *slot = hermite(a[index], b[index], m0[index], m1[index], dt, alpha);
            }
            KeyValue::Quat(normalize_quat(out))
        }
        (value, _) => value,
    }
}

#[cfg(test)]
mod tests {
    use super::{evaluate, evaluate_materials, sample_track, MaterialPose, MorphLookup};
    use crate::doc::{
        AnimClip, AnimDocument, AnimKey, AnimTrack, Channel, ClipId, Extrapolation, Interp, KeyId,
        KeyValue, LoopMode, MaterialId, MeshId, NodeId, SourceRef, Tangent, TargetRef, TrackId,
    };
    use std::collections::HashMap;

    fn doc_with(track: AnimTrack, duration: f32) -> (AnimDocument, ClipId) {
        let mut doc = AnimDocument::new(SourceRef {
            path: "a.glb".to_string(),
            sha256: String::new(),
            container: "glb".to_string(),
        });
        let clip_id = ClipId(doc.alloc_id());
        doc.clips.push(AnimClip {
            id: clip_id,
            name: "Walk".to_string(),
            duration,
            loop_mode: LoopMode::Loop,
            tracks: vec![track],
            notifies: Vec::new(),
            root_motion: None,
            color: [0, 0, 0],
        });
        (doc, clip_id)
    }

    fn key(time: f32, value: KeyValue, interp: Interp) -> AnimKey {
        AnimKey {
            id: KeyId(1),
            time,
            value,
            interp,
            tangent_mode: crate::doc::TangentMode::Linear,
            in_tangent: Tangent::default(),
            out_tangent: Tangent::default(),
            weight: 1.0,
        }
    }

    fn bind() -> Vec<super::NodePose> {
        vec![super::NodePose::identity()]
    }

    #[test]
    fn linear_translation_midpoint() {
        let track = AnimTrack {
            id: TrackId(1),
            target: TargetRef::Node {
                id: NodeId(0),
                path: "Root".to_string(),
            },
            channel: Channel::Translation,
            keys: vec![
                key(0.0, KeyValue::Vec3([0.0, 0.0, 0.0]), Interp::Linear),
                key(1.0, KeyValue::Vec3([2.0, 4.0, 6.0]), Interp::Linear),
            ],
            muted: false,
            locked: false,
            extrapolation: Extrapolation::Constant,
        };
        let (doc, clip) = doc_with(track, 1.0);
        let pose = evaluate(&doc, clip, 0.5, &bind(), &[], &MorphLookup::new());
        assert_eq!(pose.nodes[0].translation, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn rotation_slerp_at_half() {
        let half = std::f32::consts::FRAC_PI_4;
        let q = [0.0, half.sin(), 0.0, half.cos()];
        let track = AnimTrack {
            id: TrackId(1),
            target: TargetRef::Node {
                id: NodeId(0),
                path: "Root".to_string(),
            },
            channel: Channel::Rotation,
            keys: vec![
                key(0.0, KeyValue::Quat([0.0, 0.0, 0.0, 1.0]), Interp::Linear),
                key(1.0, KeyValue::Quat(q), Interp::Linear),
            ],
            muted: false,
            locked: false,
            extrapolation: Extrapolation::Constant,
        };
        let (doc, clip) = doc_with(track, 1.0);
        let pose = evaluate(&doc, clip, 0.5, &bind(), &[], &MorphLookup::new());
        let rotation = pose.nodes[0].rotation;
        let expected_angle = std::f32::consts::FRAC_PI_8;
        let expected = [0.0, expected_angle.sin(), 0.0, expected_angle.cos()];
        for index in 0..4 {
            assert!((rotation[index] - expected[index]).abs() < 1e-5);
        }
    }

    #[test]
    fn cubic_matches_hermite() {
        let mut first = key(0.0, KeyValue::Scalar(0.0), Interp::CubicHermite);
        first.out_tangent.slope = [1.0, 0.0, 0.0, 0.0];
        let mut second = key(1.0, KeyValue::Scalar(1.0), Interp::CubicHermite);
        second.in_tangent.slope = [1.0, 0.0, 0.0, 0.0];
        let track = AnimTrack {
            id: TrackId(1),
            target: TargetRef::Morph {
                mesh: MeshId(0),
                target: "Smile".to_string(),
            },
            channel: Channel::MorphWeight,
            keys: vec![first, second],
            muted: false,
            locked: false,
            extrapolation: Extrapolation::Constant,
        };
        let (doc, clip) = doc_with(track, 1.0);
        let mut lookup = HashMap::new();
        lookup.insert((MeshId(0), "Smile".to_string()), 0);
        let pose = evaluate(&doc, clip, 0.25, &bind(), &[0.0], &lookup);
        let expected = crate::curve::hermite(0.0, 1.0, 1.0, 1.0, 1.0, 0.25);
        assert!((pose.morph_weights[0] - expected).abs() < 1e-6);
    }

    #[test]
    fn visibility_is_step_like() {
        let track = AnimTrack {
            id: TrackId(1),
            target: TargetRef::NodeVisibility {
                id: NodeId(0),
                path: "Root".to_string(),
            },
            channel: Channel::Visibility,
            keys: vec![
                key(0.0, KeyValue::Scalar(1.0), Interp::Constant),
                key(0.5, KeyValue::Scalar(0.0), Interp::Constant),
            ],
            muted: false,
            locked: false,
            extrapolation: Extrapolation::Constant,
        };
        let (doc, clip) = doc_with(track, 1.0);
        let early = evaluate(&doc, clip, 0.2, &bind(), &[], &MorphLookup::new());
        let late = evaluate(&doc, clip, 0.8, &bind(), &[], &MorphLookup::new());
        assert!(early.node_visible[0]);
        assert!(!late.node_visible[0]);
    }

    #[test]
    fn material_pointer_updates_base_color() {
        let track = AnimTrack {
            id: TrackId(1),
            target: TargetRef::Material {
                id: MaterialId(0),
                pointer: "/materials/0/pbrMetallicRoughness/baseColorFactor".to_string(),
            },
            channel: Channel::Pointer { components: 4 },
            keys: vec![key(
                0.0,
                KeyValue::Vec4([0.2, 0.4, 0.6, 0.8]),
                Interp::Linear,
            )],
            muted: false,
            locked: false,
            extrapolation: Extrapolation::Constant,
        };
        let (doc, clip) = doc_with(track, 1.0);
        let states = evaluate_materials(&doc, clip, 0.5, &[MaterialPose::default()]);
        assert_eq!(states[0].base_color, [0.2, 0.4, 0.6, 0.8]);
    }

    #[test]
    fn material_pointer_updates_uv_offset() {
        let track = AnimTrack {
            id: TrackId(1),
            target: TargetRef::Material {
                id: MaterialId(0),
                pointer: "/materials/0/pbrMetallicRoughness/baseColorTexture/extensions/KHR_texture_transform/offset".to_string(),
            },
            channel: Channel::Pointer { components: 2 },
            keys: vec![key(0.0, KeyValue::Vec2([0.25, 0.5]), Interp::Linear)],
            muted: false,
            locked: false,
            extrapolation: Extrapolation::Constant,
        };
        let (doc, clip) = doc_with(track, 1.0);
        let states = evaluate_materials(&doc, clip, 0.5, &[MaterialPose::default()]);
        assert_eq!(states[0].uv[super::UV_BASE_COLOR].offset, [0.25, 0.5]);
    }

    #[test]
    fn bezier_ease_in_out_hits_midpoint() {
        let mut first = key(0.0, KeyValue::Scalar(0.0), Interp::Bezier);
        first.out_tangent.dx = 0.5;
        first.out_tangent.slope = [0.0; 4];
        let mut second = key(1.0, KeyValue::Scalar(1.0), Interp::Linear);
        second.in_tangent.dx = 0.5;
        second.in_tangent.slope = [0.0; 4];
        let mut track = AnimTrack {
            id: TrackId(1),
            target: TargetRef::Node {
                id: NodeId(0),
                path: "Root".to_string(),
            },
            channel: Channel::Translation,
            keys: vec![first, second],
            muted: false,
            locked: false,
            extrapolation: Extrapolation::Constant,
        };
        track.normalize_keys();
        let value = sample_track(&track, 0.5).expect("sample");
        match value {
            KeyValue::Scalar(value) => assert!((value - 0.5).abs() < 1e-3),
            other => panic!("unexpected value {other:?}"),
        }
    }

    #[test]
    fn with_nodes_starts_identity_and_visible() {
        let pose = super::PoseState::with_nodes(3);
        assert_eq!(pose.nodes.len(), 3);
        assert!(pose.node_visible.iter().all(|visible| *visible));
        assert_eq!(pose.nodes[1], super::NodePose::identity());
    }
}
