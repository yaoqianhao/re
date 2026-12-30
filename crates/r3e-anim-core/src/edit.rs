//! 关键帧编辑的纯函数：插入、替换、删除、移动。
//!
//! UI 只通过这些函数改轨道，改完由 `EditCommand` 包成一条可撤销命令。

use crate::doc::{
    AnimClip, AnimKey, AnimTrack, Channel, Extrapolation, Interp, KeyId, KeyValue, NodeId, Tangent,
    TangentMode, TargetRef, TrackId,
};
use crate::eval::NodePose;

/// 插入或替换同一时刻的关键帧（时间误差 < 1e-6 视为同一帧），保持时间有序。
pub fn insert_key(track: &mut AnimTrack, key: AnimKey) {
    track
        .keys
        .retain(|existing| (existing.time - key.time).abs() > 1.0e-6);
    track.keys.push(key);
    track.normalize_keys();
}

/// 按 ID 替换关键帧（改值 / 改插值时用）。
pub fn replace_key(track: &mut AnimTrack, key: AnimKey) -> bool {
    let Some(existing) = track.keys.iter_mut().find(|existing| existing.id == key.id) else {
        return false;
    };
    *existing = key;
    track.normalize_keys();
    true
}

/// 按 ID 删除，返回是否删到。
pub fn remove_key(track: &mut AnimTrack, id: KeyId) -> bool {
    let before = track.keys.len();
    track.keys.retain(|key| key.id != id);
    track.keys.len() != before
}

/// 改关键帧时间并重新排序；`time` 负值夹到 0。
pub fn move_key(track: &mut AnimTrack, id: KeyId, time: f32) -> bool {
    let Some(key) = track.keys.iter_mut().find(|key| key.id == id) else {
        return false;
    };
    key.time = time.max(0.0);
    track.normalize_keys();
    true
}

/// 改某个分量的值（曲线编辑器竖直拖动用）。
pub fn set_key_component(track: &mut AnimTrack, id: KeyId, component: usize, value: f32) -> bool {
    let Some(key) = track.keys.iter_mut().find(|key| key.id == id) else {
        return false;
    };
    let count = usize::from(key.value.components());
    if component >= count {
        return false;
    }
    let mut values = key.value.to_array();
    values[component] = value;
    key.value = KeyValue::from_array(key.value.components(), values);
    true
}

/// 切线手柄的拖拽结果：`dx` 是时间长度（秒），`slope` 是值/秒。
pub fn set_handle(
    track: &mut AnimTrack,
    id: KeyId,
    outgoing: bool,
    component: usize,
    dx: f32,
    slope: f32,
) -> bool {
    let Some(key) = track.keys.iter_mut().find(|key| key.id == id) else {
        return false;
    };
    let count = usize::from(key.value.components());
    if component >= count {
        return false;
    }
    let tangent = if outgoing {
        &mut key.out_tangent
    } else {
        &mut key.in_tangent
    };
    tangent.dx = dx.max(1.0e-4);
    tangent.slope[component] = slope;
    true
}

/// Auto Key / 记录姿态时允许写入的通道集合。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyingSet {
    pub translation: bool,
    pub rotation: bool,
    pub scale: bool,
}

impl KeyingSet {
    #[must_use]
    pub const fn all() -> Self {
        Self {
            translation: true,
            rotation: true,
            scale: true,
        }
    }

    #[must_use]
    pub fn any(&self) -> bool {
        self.translation || self.rotation || self.scale
    }
}

/// 把选中节点的 TRS 写成当前时刻的关键帧（Auto Key / 记录姿态）。
///
/// `keying` 决定写哪些通道；只触碰该节点自己的轨道：缺轨道就新建，
/// 已有键则替换同时刻的值。新 ID 从 `start_id` 递增（最多用 6 个，调用方预留）。
pub fn write_node_trs_keys(
    clip: &mut AnimClip,
    node: NodeId,
    path: &str,
    time: f32,
    pose: NodePose,
    keying: KeyingSet,
    start_id: u64,
) -> usize {
    let mut next_id = start_id;
    let mut written = 0;
    let mut write = |clip: &mut AnimClip, channel: Channel, value: KeyValue| {
        let track_index = clip.tracks.iter().position(|track| {
            track.channel == channel
                && matches!(track.target, TargetRef::Node { id, .. } if id == node)
        });
        let track_index = match track_index {
            Some(index) => index,
            None => {
                let index = clip.tracks.len();
                clip.tracks.push(AnimTrack {
                    id: TrackId(next_id),
                    target: TargetRef::Node {
                        id: node,
                        path: path.to_string(),
                    },
                    channel,
                    keys: Vec::new(),
                    muted: false,
                    locked: false,
                    extrapolation: Extrapolation::Constant,
                });
                next_id += 1;
                index
            }
        };
        let key_id = KeyId(next_id);
        next_id += 1;
        let track = &mut clip.tracks[track_index];
        insert_key(
            track,
            AnimKey {
                id: key_id,
                time: time.max(0.0),
                value,
                interp: Interp::Linear,
                tangent_mode: TangentMode::Linear,
                in_tangent: Tangent::default(),
                out_tangent: Tangent::default(),
                weight: 1.0,
            },
        );
        written += 1;
    };
    if keying.translation {
        write(clip, Channel::Translation, KeyValue::Vec3(pose.translation));
    }
    if keying.rotation {
        write(
            clip,
            Channel::Rotation,
            KeyValue::Quat(normalize_quat(pose.rotation)),
        );
    }
    if keying.scale {
        write(clip, Channel::Scale, KeyValue::Vec3(pose.scale));
    }
    written
}

fn normalize_quat(quat: [f32; 4]) -> [f32; 4] {
    let length =
        (quat[0] * quat[0] + quat[1] * quat[1] + quat[2] * quat[2] + quat[3] * quat[3]).sqrt();
    if length <= 1.0e-8 || !length.is_finite() {
        return [0.0, 0.0, 0.0, 1.0];
    }
    [
        quat[0] / length,
        quat[1] / length,
        quat[2] / length,
        quat[3] / length,
    ]
}
/// 按切线模式重算选中键的入/出切线。
pub fn set_tangent_mode(track: &mut AnimTrack, id: KeyId, mode: TangentMode) -> bool {
    let Some(index) = track.keys.iter().position(|key| key.id == id) else {
        return false;
    };
    track.keys[index].tangent_mode = mode;
    recompute_tangents(track, index);
    true
}

/// 给选中键套一个 easing 预设（统一转成 Bezier，斜率按预设给）。
pub fn apply_easing(track: &mut AnimTrack, id: KeyId, easing: Easing) -> bool {
    let Some(index) = track.keys.iter().position(|key| key.id == id) else {
        return false;
    };
    let (dx_in, dx_out) = handle_lengths(track, index);
    let in_secant = secant(track, index, false);
    let out_secant = secant(track, index, true);
    let key = &mut track.keys[index];
    key.interp = Interp::Bezier;
    key.tangent_mode = TangentMode::Free;
    key.in_tangent.dx = dx_in;
    key.out_tangent.dx = dx_out;
    key.in_tangent.slope = [0.0; 4];
    key.out_tangent.slope = [0.0; 4];
    match easing {
        Easing::EaseIn | Easing::EaseInOut => {
            key.in_tangent.slope = in_secant;
        }
        Easing::EaseOut => {
            key.out_tangent.slope = out_secant;
        }
        Easing::Linear => {
            key.in_tangent.slope = in_secant;
            key.out_tangent.slope = out_secant;
        }
    }
    true
}

/// easing 预设。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Easing {
    EaseIn,
    EaseOut,
    EaseInOut,
    Linear,
}

/// 按 `fps` 把整条轨道烘焙成线性关键帧；新键 ID 从 `start_id` 递增。
pub fn bake_track(track: &mut AnimTrack, duration: f32, fps: f32, start_id: u64) -> usize {
    if track.keys.is_empty() || !(fps.is_finite() && fps > 0.0) {
        return 0;
    }
    let duration = duration
        .max(track.keys.last().map_or(0.0, |key| key.time))
        .max(0.0);
    if duration <= 0.0 {
        return 0;
    }
    let steps = (duration * fps).ceil() as usize;
    let mut keys = Vec::with_capacity(steps + 1);
    for index in 0..=steps {
        let time = (index as f32 / fps).min(duration);
        let Some(value) = crate::eval::sample_track(track, time) else {
            continue;
        };
        keys.push(AnimKey {
            id: KeyId(start_id.saturating_add(index as u64)),
            time,
            value,
            interp: Interp::Linear,
            tangent_mode: TangentMode::Linear,
            in_tangent: Default::default(),
            out_tangent: Default::default(),
            weight: 1.0,
        });
    }
    if keys.len() < 2 {
        return 0;
    }
    let count = keys.len();
    track.keys = keys;
    track.normalize_keys();
    count
}

/// 贪心简化：删除「用左右邻键线性插值也看不出差别」的中间键。
pub fn simplify_track(track: &mut AnimTrack, tolerance: f32) -> usize {
    if track.keys.len() <= 2 || !(tolerance.is_finite() && tolerance >= 0.0) {
        return 0;
    }
    let mut removed = 0;
    loop {
        let mut changed = false;
        let mut index = 1;
        while index + 1 < track.keys.len() {
            let previous = track.keys[index - 1].clone();
            let current = track.keys[index].clone();
            let next = track.keys[index + 1].clone();
            let dt = next.time - previous.time;
            if dt <= 1.0e-6 {
                index += 1;
                continue;
            }
            let alpha = ((current.time - previous.time) / dt).clamp(0.0, 1.0);
            let from = previous.value.to_array();
            let to = next.value.to_array();
            let value = current.value.to_array();
            let components = usize::from(current.value.components());
            let error = (0..components)
                .map(|component| {
                    (from[component] + (to[component] - from[component]) * alpha - value[component])
                        .abs()
                })
                .fold(0.0f32, f32::max);
            if error <= tolerance {
                track.keys.remove(index);
                removed += 1;
                changed = true;
            } else {
                index += 1;
            }
        }
        if !changed {
            break;
        }
    }
    removed
}

fn handle_lengths(track: &AnimTrack, index: usize) -> (f32, f32) {
    let current = &track.keys[index];
    let dt_in = index
        .checked_sub(1)
        .map_or(current.time.abs().max(1.0) / 3.0, |prev| {
            (current.time - track.keys[prev].time).max(1.0e-4) / 3.0
        });
    let dt_out = track
        .keys
        .get(index + 1)
        .map_or(dt_in, |next| (next.time - current.time).max(1.0e-4) / 3.0);
    (dt_in.max(1.0e-4), dt_out.max(1.0e-4))
}

fn secant(track: &AnimTrack, index: usize, outgoing: bool) -> [f32; 4] {
    let current = &track.keys[index];
    let neighbour = if outgoing {
        track.keys.get(index + 1)
    } else {
        index.checked_sub(1).map(|prev| &track.keys[prev])
    };
    let Some(neighbour) = neighbour else {
        return [0.0; 4];
    };
    let dt = (neighbour.time - current.time).abs().max(1.0e-4);
    let a = current.value.to_array();
    let b = neighbour.value.to_array();
    let mut slope = [0.0f32; 4];
    for component in 0..usize::from(current.value.components()) {
        slope[component] = (b[component] - a[component]) / dt;
    }
    slope
}

fn recompute_tangents(track: &mut AnimTrack, index: usize) {
    let mode = track.keys[index].tangent_mode;
    let (dx_in, dx_out) = handle_lengths(track, index);
    let count = usize::from(track.keys[index].value.components());
    let mut in_slope = [0.0f32; 4];
    let mut out_slope = [0.0f32; 4];
    match mode {
        TangentMode::Step => {}
        TangentMode::Linear => {
            in_slope = secant(track, index, false);
            out_slope = secant(track, index, true);
        }
        TangentMode::Auto | TangentMode::AutoClamped | TangentMode::Weighted => {
            let current = &track.keys[index];
            let previous = index.checked_sub(1).map(|prev| &track.keys[prev]);
            let next = track.keys.get(index + 1);
            let current_values = current.value.to_array();
            for component in 0..count {
                let mut slope = match (previous, next) {
                    (Some(previous), Some(next)) => {
                        let dt = next.time - previous.time;
                        if dt.abs() < 1.0e-6 {
                            0.0
                        } else {
                            (next.value.to_array()[component]
                                - previous.value.to_array()[component])
                                / dt
                        }
                    }
                    (None, Some(next)) => {
                        let dt = (next.time - current.time).max(1.0e-4);
                        (next.value.to_array()[component] - current_values[component]) / dt
                    }
                    (Some(previous), None) => {
                        let dt = (current.time - previous.time).max(1.0e-4);
                        (current_values[component] - previous.value.to_array()[component]) / dt
                    }
                    (None, None) => 0.0,
                };
                if mode == TangentMode::AutoClamped {
                    let is_extreme = match (previous, next) {
                        (Some(previous), Some(next)) => {
                            let a = previous.value.to_array()[component];
                            let b = next.value.to_array()[component];
                            (current_values[component] >= a && current_values[component] >= b)
                                || (current_values[component] <= a
                                    && current_values[component] <= b)
                        }
                        _ => false,
                    };
                    if is_extreme {
                        slope = 0.0;
                    }
                }
                in_slope[component] = slope;
                out_slope[component] = slope;
            }
        }
        TangentMode::Free => {
            in_slope = track.keys[index].in_tangent.slope;
            out_slope = track.keys[index].out_tangent.slope;
        }
    }
    let key = &mut track.keys[index];
    key.in_tangent.dx = dx_in;
    key.in_tangent.slope = in_slope;
    key.out_tangent.dx = dx_out;
    key.out_tangent.slope = out_slope;
}

/// 取时间点前后各若干关键帧时间（去重、升序，不含 `time` 本身）。
#[must_use]
pub fn neighbor_key_times(times: &[f32], time: f32, before: usize, after: usize) -> Vec<f32> {
    let mut sorted: Vec<f32> = times.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted.dedup_by(|a, b| (*a - *b).abs() < 1.0e-6);
    let mut previous: Vec<f32> = sorted
        .iter()
        .copied()
        .filter(|candidate| *candidate < time - 1.0e-6)
        .rev()
        .take(before)
        .collect();
    previous.reverse();
    let next: Vec<f32> = sorted
        .into_iter()
        .filter(|candidate| *candidate > time + 1.0e-6)
        .take(after)
        .collect();
    previous.extend(next);
    previous
}

#[cfg(test)]
mod tests {
    use super::{
        bake_track, insert_key, move_key, remove_key, replace_key, set_handle, set_key_component,
        set_tangent_mode, simplify_track, write_node_trs_keys, KeyingSet,
    };
    use crate::doc::{
        AnimClip, AnimKey, AnimTrack, Channel, ClipId, Interp, KeyId, KeyValue, LoopMode, NodeId,
        Tangent, TangentMode, TargetRef, TrackId,
    };
    use crate::eval::NodePose;

    fn key(id: u64, time: f32) -> AnimKey {
        AnimKey {
            id: KeyId(id),
            time,
            value: KeyValue::Scalar(id as f32),
            interp: Interp::Linear,
            tangent_mode: TangentMode::Linear,
            in_tangent: Tangent::default(),
            out_tangent: Tangent::default(),
            weight: 1.0,
        }
    }

    fn track() -> AnimTrack {
        AnimTrack {
            id: TrackId(1),
            target: TargetRef::Node {
                id: crate::doc::NodeId(0),
                path: "Root".to_string(),
            },
            channel: Channel::Translation,
            keys: vec![key(1, 0.0), key(2, 1.0)],
            muted: false,
            locked: false,
            extrapolation: crate::doc::Extrapolation::Constant,
        }
    }

    #[test]
    fn insert_replaces_same_time_and_sorts() {
        let mut track = track();
        insert_key(&mut track, key(3, 0.5));
        assert_eq!(track.keys.len(), 3);
        insert_key(&mut track, key(4, 0.5));
        assert_eq!(track.keys.len(), 3);
        assert_eq!(track.keys[1].id, KeyId(4));
    }

    #[test]
    fn replace_and_remove_by_id() {
        let mut track = track();
        let mut replacement = key(2, 1.0);
        replacement.value = KeyValue::Scalar(9.0);
        assert!(replace_key(&mut track, replacement));
        assert_eq!(track.keys[1].value, KeyValue::Scalar(9.0));
        assert!(remove_key(&mut track, KeyId(1)));
        assert!(!remove_key(&mut track, KeyId(99)));
    }

    #[test]
    fn move_key_sorts_and_clamps() {
        let mut track = track();
        assert!(move_key(&mut track, KeyId(1), 2.0));
        assert_eq!(track.keys[1].id, KeyId(1));
        assert!(move_key(&mut track, KeyId(1), -5.0));
        assert_eq!(track.keys[0].time, 0.0);
    }

    #[test]
    fn auto_clamped_flattens_local_extremum() {
        let mut track = track();
        track.keys[1].value = KeyValue::Scalar(1.0);
        track.keys.push(key(3, 2.0));
        set_tangent_mode(&mut track, KeyId(2), TangentMode::AutoClamped);
        let middle = track.keys.iter().find(|key| key.id == KeyId(2)).unwrap();
        assert_eq!(middle.out_tangent.slope[0], 0.0);
        assert_eq!(middle.in_tangent.slope[0], 0.0);
    }

    #[test]
    fn linear_mode_uses_secant_slope() {
        let mut track = track();
        track.keys[1].value = KeyValue::Scalar(3.0);
        set_tangent_mode(&mut track, KeyId(1), TangentMode::Linear);
        let first = &track.keys[0];
        assert!((first.out_tangent.slope[0] - 2.0).abs() < 1e-6);
    }

    #[test]
    fn component_and_handle_edits_are_bounded() {
        let mut track = track();
        assert!(set_key_component(&mut track, KeyId(1), 0, 5.0));
        assert_eq!(track.keys[0].value, KeyValue::Scalar(5.0));
        assert!(!set_key_component(&mut track, KeyId(1), 2, 5.0));
        assert!(set_handle(&mut track, KeyId(1), true, 0, -1.0, 3.0));
        assert!(track.keys[0].out_tangent.dx > 0.0);
        assert_eq!(track.keys[0].out_tangent.slope[0], 3.0);
    }

    #[test]
    fn bake_track_samples_at_fps() {
        let mut track = track();
        let count = bake_track(&mut track, 1.0, 10.0, 100);
        assert_eq!(count, 11);
        assert_eq!(track.keys.len(), 11);
        assert!(track
            .keys
            .windows(2)
            .all(|pair| pair[1].time > pair[0].time));
        assert!(track.keys.iter().all(|key| key.interp == Interp::Linear));
    }

    #[test]
    fn simplify_removes_collinear_middle_key() {
        let mut track = track();
        track.keys[1].value = KeyValue::Scalar(1.5);
        track.keys.push(key(3, 2.0));
        track.keys[2].value = KeyValue::Scalar(2.0);
        let removed = simplify_track(&mut track, 1.0e-4);
        assert_eq!(removed, 1);
        assert_eq!(track.keys.len(), 2);
    }

    #[test]
    fn write_node_trs_keys_creates_and_replaces_channels() {
        let mut clip = AnimClip {
            id: ClipId(1),
            name: "Walk".to_string(),
            duration: 1.0,
            loop_mode: LoopMode::Loop,
            tracks: Vec::new(),
            notifies: Vec::new(),
            root_motion: None,
            color: [0, 0, 0],
        };
        let pose = NodePose {
            translation: [1.0, 2.0, 3.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
        };
        assert_eq!(
            write_node_trs_keys(
                &mut clip,
                NodeId(2),
                "Root/Hips",
                0.5,
                pose,
                KeyingSet::all(),
                100
            ),
            3
        );
        assert_eq!(clip.tracks.len(), 3);
        assert!(clip
            .tracks
            .iter()
            .all(|track| track.keys.len() == 1 && track.keys[0].time == 0.5));

        let moved = NodePose {
            translation: [4.0, 5.0, 6.0],
            ..pose
        };
        write_node_trs_keys(
            &mut clip,
            NodeId(2),
            "Root/Hips",
            0.5,
            moved,
            KeyingSet::all(),
            200,
        );
        assert_eq!(clip.tracks.len(), 3);
        let translation = clip
            .tracks
            .iter()
            .find(|track| track.channel == Channel::Translation)
            .unwrap();
        assert_eq!(translation.keys.len(), 1);
        assert_eq!(translation.keys[0].value, KeyValue::Vec3([4.0, 5.0, 6.0]));
    }

    #[test]
    fn neighbor_key_times_picks_before_and_after() {
        let times = [0.0, 1.0, 2.0, 3.0];
        let picked = super::neighbor_key_times(&times, 1.5, 2, 1);
        assert_eq!(picked, vec![0.0, 1.0, 2.0]);
        let none = super::neighbor_key_times(&times, 0.0, 2, 2);
        assert_eq!(none, vec![1.0, 2.0]);
    }

    #[test]
    fn keying_set_limits_written_channels() {
        let mut clip = AnimClip {
            id: ClipId(1),
            name: "Walk".to_string(),
            duration: 1.0,
            loop_mode: LoopMode::Loop,
            tracks: Vec::new(),
            notifies: Vec::new(),
            root_motion: None,
            color: [0, 0, 0],
        };
        let keying = KeyingSet {
            translation: true,
            rotation: false,
            scale: false,
        };
        let written = write_node_trs_keys(
            &mut clip,
            NodeId(2),
            "Root/Hips",
            0.5,
            NodePose::identity(),
            keying,
            400,
        );
        assert_eq!(written, 1);
        assert_eq!(clip.tracks.len(), 1);
        assert_eq!(clip.tracks[0].channel, Channel::Translation);
    }

    #[test]
    fn write_node_trs_keys_leaves_other_nodes_alone() {
        let mut clip = AnimClip {
            id: ClipId(1),
            name: "Walk".to_string(),
            duration: 1.0,
            loop_mode: LoopMode::Loop,
            tracks: vec![track()],
            notifies: Vec::new(),
            root_motion: None,
            color: [0, 0, 0],
        };
        clip.tracks[0].target = TargetRef::Node {
            id: NodeId(9),
            path: "Other".to_string(),
        };
        let before = clip.tracks[0].clone();
        write_node_trs_keys(
            &mut clip,
            NodeId(2),
            "Root/Hips",
            0.25,
            NodePose::identity(),
            KeyingSet::all(),
            300,
        );
        assert_eq!(clip.tracks[0].target, before.target);
        assert_eq!(clip.tracks[0].keys, before.keys);
        assert_eq!(clip.tracks.len(), 4);
    }
}
