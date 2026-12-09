//! glTF 动画导入（从 gltf_import.rs 拆出）。

use super::*;

/// 动画：把 glTF 通道按节点合并成统一时间轴的 `AnimKey`。
pub(super) fn import_animations(
    document: &gltf::Document,
    nodes: &[NodeAsset],
    buffers: &[Vec<u8>],
    path_of: &HashMap<u32, String>,
) -> Vec<AnimClip> {
    let mut clips: Vec<AnimClip> = Vec::new();
    for animation in document.animations() {
        // node → 三通道采样表
        #[derive(Default)]
        struct Channels {
            times: Vec<f32>,
            translation: Option<(Vec<f32>, Vec<[f32; 3]>)>,
            rotation: Option<(Vec<f32>, Vec<[f32; 4]>)>,
            scale: Option<(Vec<f32>, Vec<[f32; 3]>)>,
        }
        let mut per_node: HashMap<usize, Channels> = HashMap::new();

        for channel in animation.channels() {
            let target = channel.target();
            let node = target.node();
            let reader =
                channel.reader(|buffer| buffers.get(buffer.index()).map(|bytes| bytes.as_slice()));
            let Some(times) = reader.read_inputs().map(|i| i.collect::<Vec<f32>>()) else {
                continue;
            };
            if times.is_empty() {
                continue;
            }
            let Some(outputs) = reader.read_outputs() else {
                continue;
            };
            let entry = per_node.entry(node.index()).or_default();
            entry.times.extend(times.iter().copied());
            match (target.property(), outputs) {
                (
                    gltf::animation::Property::Translation,
                    gltf::animation::util::ReadOutputs::Translations(t),
                ) => {
                    entry.translation = Some((times, t.collect()));
                }
                (
                    gltf::animation::Property::Rotation,
                    gltf::animation::util::ReadOutputs::Rotations(r),
                ) => {
                    // glTF 输出是 (x, y, z, w)
                    entry.rotation = Some((times, r.into_f32().collect()));
                }
                (
                    gltf::animation::Property::Scale,
                    gltf::animation::util::ReadOutputs::Scales(s),
                ) => {
                    entry.scale = Some((times, s.collect()));
                }
                (property, _) => {
                    log::debug!("glTF: 动画通道 {property:?} 不支持，已跳过");
                }
            }
        }

        let mut tracks: Vec<AnimTrack> = Vec::new();
        for (node_index, channels) in per_node {
            let Some(bind) = nodes.get(node_index) else {
                continue;
            };
            let mut times = channels.times.clone();
            times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            times.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
            if times.len() < 2 {
                continue; // 常量通道不参与播放
            }
            let mut keys: Vec<AnimKey> = Vec::with_capacity(times.len());
            for t in &times {
                let position = channels
                    .translation
                    .as_ref()
                    .and_then(|(kt, kv)| sample_vec3(kt, kv, *t))
                    .map(mirror_translation)
                    .unwrap_or(bind.position);
                let rotation = channels
                    .rotation
                    .as_ref()
                    .and_then(|(kt, kv)| sample_quat(kt, kv, *t))
                    .map(|q| mirror_rotation([q[0], q[1], q[2], q[3]]))
                    .unwrap_or(bind.rotation);
                let scale = channels
                    .scale
                    .as_ref()
                    .and_then(|(kt, kv)| sample_vec3(kt, kv, *t))
                    .unwrap_or(bind.scale);
                let (rx, ry, rz, rw) = (rotation[0], rotation[1], rotation[2], rotation[3]);
                keys.push(AnimKey {
                    time: *t,
                    position: Vec3::from(position),
                    rotation: Quat::from_xyzw(rx, ry, rz, rw).normalize(),
                    scale: Vec3::from(scale),
                });
            }
            tracks.push(AnimTrack {
                node_path: path_of
                    .get(&(node_index as u32))
                    .cloned()
                    .unwrap_or_else(|| bind.path.clone()),
                node_index: node_index as u32,
                keys,
            });
        }

        if tracks.is_empty() {
            log::debug!(
                "glTF: 动画 `{}` 没有变化的通道，跳过",
                animation.name().unwrap_or("<unnamed>")
            );
            continue;
        }
        let mut clip = AnimClip {
            name: animation
                .name()
                .map(|n| n.to_string())
                .unwrap_or_else(|| format!("anim{}", animation.index())),
            duration: 0.0,
            tracks,
        };
        for track in &mut clip.tracks {
            r3e_core::anim::rebase_track(track);
        }
        clip.duration = r3e_core::anim::clip_duration(&clip.tracks);
        clips.push(clip);
    }
    clips
}

/// 线性/阶梯采样 vec3 通道。
fn sample_vec3(times: &[f32], values: &[[f32; 3]], t: f32) -> Option<[f32; 3]> {
    if times.is_empty() || values.is_empty() {
        return None;
    }
    if t <= times[0] {
        return values.first().copied();
    }
    let last = times.len().min(values.len()) - 1;
    if t >= times[last] {
        return values.get(last).copied();
    }
    for i in 0..last {
        if t >= times[i] && t <= times[i + 1] {
            let span = times[i + 1] - times[i];
            let w = if span.abs() < 1e-9 {
                0.0
            } else {
                (t - times[i]) / span
            };
            let (a, b) = (values[i], values[i + 1]);
            return Some([
                a[0] + (b[0] - a[0]) * w,
                a[1] + (b[1] - a[1]) * w,
                a[2] + (b[2] - a[2]) * w,
            ]);
        }
    }
    values.get(last).copied()
}

/// 线性采样四元数通道（nlerp，关键帧已重采样到统一时间轴，误差可忽略）。
fn sample_quat(times: &[f32], values: &[[f32; 4]], t: f32) -> Option<[f32; 4]> {
    if times.is_empty() || values.is_empty() {
        return None;
    }
    if t <= times[0] {
        return values.first().copied();
    }
    let last = times.len().min(values.len()) - 1;
    if t >= times[last] {
        return values.get(last).copied();
    }
    for i in 0..last {
        if t >= times[i] && t <= times[i + 1] {
            let span = times[i + 1] - times[i];
            let w = if span.abs() < 1e-9 {
                0.0
            } else {
                (t - times[i]) / span
            };
            let a = Quat::from_xyzw(values[i][0], values[i][1], values[i][2], values[i][3]);
            let b = Quat::from_xyzw(
                values[i + 1][0],
                values[i + 1][1],
                values[i + 1][2],
                values[i + 1][3],
            );
            let q = a.slerp(b, w).normalize();
            return Some([q.x, q.y, q.z, q.w]);
        }
    }
    values.get(last).copied()
}
