//! FBX 动画提取（从 fbx_extract.rs 拆出）。

use super::*;

pub(crate) fn extract_animations(scene: &ufbx::Scene, nodes: &[NodeAsset]) -> Vec<AnimClip> {
    let mut out: Vec<AnimClip> = Vec::new();
    if scene.anim_stacks.is_empty() {
        return out;
    }

    // ufbx 节点元素 id -> `scene.nodes` 下标（即 `NodeAsset::index`）
    let mut elem_to_index: HashMap<u32, u32> = HashMap::with_capacity(scene.nodes.len());
    for i in 0..scene.nodes.len() {
        elem_to_index.insert(scene.nodes[i].element.element_id, i as u32);
    }

    for si in 0..scene.anim_stacks.len() {
        let stack: &ufbx::AnimStack = &scene.anim_stacks[si];
        let name = stack.element.name.to_string();
        if stack.layers.is_empty() {
            // 空栈（只有名字没有 layer）没有可求值内容，按规划直接降级跳过
            log::debug!("动画栈 `{name}` 无 layer，跳过");
            continue;
        }

        let opts = ufbx::BakeOpts {
            resample_rate: 30.0,
            trim_start_time: true,
            key_reduction_enabled: true,
            key_reduction_threshold: 1e-4,
            ..Default::default()
        };
        let baked = match ufbx::bake_anim(scene, &stack.anim, opts) {
            Ok(b) => b,
            Err(e) => {
                log::warn!("动画栈 `{name}` 烘焙失败: {:?} {}", e.type_, e.description);
                continue;
            }
        };

        let mut tracks: Vec<AnimTrack> = Vec::new();
        for bn in baked.nodes.iter() {
            // `BakedNode::element_id` 对应 ufbx 节点元素 id
            let Some(node_index) = elem_to_index.get(&bn.element_id).copied() else {
                continue;
            };
            let bind = &nodes[node_index as usize];
            let keys = bake_node_keys(bn, bind);
            if keys.len() <= 1 {
                // 常量通道（整段不动）无需参与播放，省下每帧写回
                continue;
            }
            tracks.push(AnimTrack {
                node_path: bind.path.clone(),
                node_index,
                keys,
                step: false,
            });
        }
        if tracks.is_empty() {
            log::debug!("动画栈 `{name}` 没有变化的节点通道，跳过");
            continue;
        }

        let mut clip = AnimClip {
            name,
            duration: 0.0,
            tracks,
        };
        for track in &mut clip.tracks {
            r3e_core::anim::rebase_track(track);
        }
        clip.duration = r3e_core::anim::clip_duration(&clip.tracks);
        log::debug!(
            "动画栈 `{}`：{} 条轨道 / {:.2}s",
            clip.name,
            clip.tracks.len(),
            clip.duration
        );
        out.push(clip);
    }
    out
}

/// 把一个烘焙节点的三通道关键帧合并到统一时间轴，输出引擎侧 `AnimKey`。
///
/// 位移/缩放线性插值，旋转球面插值。某通道缺失时用绑定姿态填充。
pub(crate) fn bake_node_keys(bn: &ufbx::BakedNode, bind: &NodeAsset) -> Vec<r3e_core::AnimKey> {
    use r3e_core::AnimKey;

    let mut times: Vec<f64> = Vec::new();
    times.extend(bn.translation_keys.iter().map(|k| k.time));
    times.extend(bn.rotation_keys.iter().map(|k| k.time));
    times.extend(bn.scale_keys.iter().map(|k| k.time));
    if times.is_empty() {
        return Vec::new();
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    times.dedup_by(|a, b| (*a - *b).abs() < 1e-4);

    let bind_pos = Vec3::new(bind.position[0], bind.position[1], bind.position[2]);
    let bind_rot = r3e_core::Quat::from_xyzw(
        bind.rotation[0],
        bind.rotation[1],
        bind.rotation[2],
        bind.rotation[3],
    );
    let bind_scale = Vec3::new(bind.scale[0], bind.scale[1], bind.scale[2]);

    let mut out: Vec<AnimKey> = Vec::with_capacity(times.len());
    for t in times {
        let position = sample_vec3_keys(&bn.translation_keys, t).unwrap_or(bind_pos);
        let rotation = sample_quat_keys(&bn.rotation_keys, t).unwrap_or(bind_rot);
        let scale = sample_vec3_keys(&bn.scale_keys, t).unwrap_or(bind_scale);
        out.push(AnimKey {
            time: t as f32,
            position,
            rotation,
            scale,
        });
    }
    out
}

pub(crate) fn sample_vec3_keys(keys: &[ufbx::BakedVec3], time: f64) -> Option<Vec3> {
    let first = keys.first()?;
    if keys.len() == 1 || time <= first.time {
        return Some(Vec3::new(
            first.value.x as f32,
            first.value.y as f32,
            first.value.z as f32,
        ));
    }
    let last = keys.last()?;
    if time >= last.time {
        return Some(Vec3::new(
            last.value.x as f32,
            last.value.y as f32,
            last.value.z as f32,
        ));
    }
    let mut lo = 0usize;
    let mut hi = keys.len() - 1;
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if keys[mid].time <= time {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let a = &keys[lo];
    let b = &keys[hi];
    let span = b.time - a.time;
    let t = if span > 1e-9 {
        ((time - a.time) / span) as f32
    } else {
        0.0
    };
    let av = Vec3::new(a.value.x as f32, a.value.y as f32, a.value.z as f32);
    let bv = Vec3::new(b.value.x as f32, b.value.y as f32, b.value.z as f32);
    Some(av.lerp(bv, t))
}

pub(crate) fn sample_quat_keys(keys: &[ufbx::BakedQuat], time: f64) -> Option<r3e_core::Quat> {
    let first = keys.first()?;
    let to_quat = |q: &ufbx::Quat| {
        r3e_core::Quat::from_xyzw(q.x as f32, q.y as f32, q.z as f32, q.w as f32).normalize()
    };
    if keys.len() == 1 || time <= first.time {
        return Some(to_quat(&first.value));
    }
    let last = keys.last()?;
    if time >= last.time {
        return Some(to_quat(&last.value));
    }
    let mut lo = 0usize;
    let mut hi = keys.len() - 1;
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if keys[mid].time <= time {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let a = &keys[lo];
    let b = &keys[hi];
    let span = b.time - a.time;
    let t = if span > 1e-9 {
        ((time - a.time) / span) as f32
    } else {
        0.0
    };
    Some(to_quat(&a.value).slerp(to_quat(&b.value), t))
}
