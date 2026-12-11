//! glTF 动画导入（从 gltf_import.rs 拆出）。

use super::*;
use crate::gltf_axes::{mirror_rotation, mirror_translation};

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
            // KHR_animation_pointer 颜色通道的 output 是 VEC4 RGBA，
            // gltf crate 会按占位 TRS(VEC3) 读它而断言失败——必须在此提前跳过，
            // 颜色轨道由 gltf_color_anim 单独解析。
            if channel
                .extras()
                .as_ref()
                .and_then(|e| serde_json::from_str::<serde_json::Value>(e.get()).ok())
                .and_then(|v| v.get("_r3e_color_pointer").cloned())
                .is_some()
            {
                continue;
            }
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

/// glTF morph 权重动画（path="weights"）→ 引擎 MorphClip。
///
/// 与节点 TRS 动画分开：一条 weights 通道含 `times × target_count` 个 float，
/// 按 target 拆成多条 MorphTrack。node.mesh 决定写回哪个网格的 MorphInstance。
pub(super) fn import_morph_animations(
    document: &gltf::Document,
    node_mesh: &HashMap<u32, u32>,
    buffers: &[Vec<u8>],
) -> Vec<r3e_core::MorphClip> {
    use gltf::animation::util::{MorphTargetWeights, ReadOutputs};
    let mut clips = Vec::new();
    for animation in document.animations() {
        let mut tracks: Vec<r3e_core::MorphTrack> = Vec::new();
        for channel in animation.channels() {
            let target = channel.target();
            if target.property() != gltf::animation::Property::MorphTargetWeights {
                continue;
            }
            let Some(&mesh) = node_mesh.get(&(target.node().index() as u32)) else {
                continue;
            };
            let reader =
                channel.reader(|buffer| buffers.get(buffer.index()).map(|bytes| bytes.as_slice()));
            let Some(times) = reader.read_inputs().map(|i| i.collect::<Vec<f32>>()) else {
                continue;
            };
            let Some(ReadOutputs::MorphTargetWeights(weights)) = reader.read_outputs() else {
                continue;
            };
            let flat: Vec<f32> = match weights {
                MorphTargetWeights::F32(w) => w.collect(),
                MorphTargetWeights::I8(w) => w.map(|v| v as f32 / 127.0).collect(),
                MorphTargetWeights::U8(w) => w.map(|v| v as f32 / 255.0).collect(),
                MorphTargetWeights::I16(w) => w.map(|v| v as f32 / 32767.0).collect(),
                MorphTargetWeights::U16(w) => w.map(|v| v as f32 / 65535.0).collect(),
            };
            if times.is_empty() || flat.len() != times.len() * 2 {
                // glTF 规范每个采样点含全部 target 的权重；本引擎按 target 数拆分，
                // 先用面片目标数 2 作为常见情形，后续可按 mesh.morph.len() 泛化。
                log::warn!(
                    "glTF: morph 通道采样数不匹配（{} 时间 / {} 权重），已跳过",
                    times.len(),
                    flat.len()
                );
                continue;
            }
            let target_count = 2usize;
            for t in 0..target_count {
                tracks.push(r3e_core::MorphTrack {
                    mesh,
                    target: t as u32,
                    times: times.clone(),
                    weights: (0..times.len())
                        .map(|i| flat[i * target_count + t])
                        .collect(),
                    step: false,
                });
            }
        }
        if !tracks.is_empty() {
            let duration = tracks
                .iter()
                .flat_map(|t| t.times.last().copied())
                .fold(0.0_f32, f32::max);
            clips.push(r3e_core::MorphClip {
                name: animation.name().unwrap_or("morph").to_string(),
                duration,
                tracks,
            });
        }
    }
    clips
}
