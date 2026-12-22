//! glTF `path="weights"` 与 `KHR_animation_pointer` 权重动画导入（方案 §8 P2）。
//!
//! 为什么从 `gltf_anim.rs` 整体搬出：那个文件已经装着 TRS 的三种插值与 CUBICSPLINE
//! 加密，再塞权重通道的聚合/统计会撞 800 行门禁；而权重通道与 TRS 不共享任何状态。
//!
//! 聚合口径（方案 §4.1）：一条 glTF `path="weights"` 通道 = 一条 `MorphChannel`，
//! `times` 只存一份，`values[target][key]` 按 target 分行；目标数取**网格事实**
//! （`meshes[i].morph.len()`），不再出现写死的 2。
//!
//! 计数口径（方案 §4.6）：长度不符 / 目标数取不到 / 缺切线 → **只丢这一条通道**，
//! 明细进 `stats.notes`，由末尾 `warn_if_dropped` 打恰好一条告警。
//!
//! P2 新增：`KHR_animation_pointer` 的权重通道并入同一片段。pointer 是**逐 target**
//! 寻址，而 [`r3e_core::MorphChannel`] 的 `values` 下标就是 target 下标，所以两种
//! 写法必须按节点合并成一条通道（否则 target1 的数值会被写回 target0）。

use super::*;

/// glTF 插值枚举 → 引擎 `MorphInterp`（权重与 TRS 共用同一套语义）。
fn morph_interp_of(i: gltf::animation::Interpolation) -> r3e_core::MorphInterp {
    match i {
        gltf::animation::Interpolation::Linear => r3e_core::MorphInterp::Linear,
        gltf::animation::Interpolation::Step => r3e_core::MorphInterp::Step,
        gltf::animation::Interpolation::CubicSpline => r3e_core::MorphInterp::Cubic,
    }
}

/// 一条 weights 通道按 target 拆开后的三段行：`[target][key]`。
struct WeightRows {
    values: Vec<Vec<f32>>,
    in_tangents: Vec<Vec<f32>>,
    out_tangents: Vec<Vec<f32>>,
}

/// 从扁平输出里拆出**全部目标**的行，行按目标下标排。
///
/// 排列口径（规范 §3.11）：每个关键帧一段，段内 CUBICSPLINE 是
/// `[in × targets, value × targets, out × targets]`，其余插值只有 `[value × targets]`。
/// 线性 / STEP 的切线为空 —— 求值不走 Hermite，留着只会让采样分支多一条判断。
fn split_morph_channel(
    flat: &[f32],
    keys: usize,
    targets: usize,
    interp: r3e_core::MorphInterp,
) -> WeightRows {
    let rows = |capacity: usize| -> Vec<Vec<f32>> {
        (0..targets).map(|_| Vec::with_capacity(capacity)).collect()
    };
    let mut values = rows(keys);
    match interp {
        r3e_core::MorphInterp::Cubic => {
            let block = targets * 3;
            let mut ins = rows(keys);
            let mut outs = rows(keys);
            for k in 0..keys {
                let base = k * block;
                for t in 0..targets {
                    ins[t].push(flat[base + t]);
                    values[t].push(flat[base + targets + t]);
                    outs[t].push(flat[base + 2 * targets + t]);
                }
            }
            WeightRows {
                values,
                in_tangents: ins,
                out_tangents: outs,
            }
        }
        _ => {
            for k in 0..keys {
                for t in 0..targets {
                    values[t].push(flat[k * targets + t]);
                }
            }
            WeightRows {
                values,
                in_tangents: Vec::new(),
                out_tangents: Vec::new(),
            }
        }
    }
}

/// glTF morph 权重动画（`path="weights"` + `KHR_animation_pointer`）→ 引擎 `MorphClip`。
///
/// `stats` 是方案 §4.6 的计数出口：这里负责「通道见了几条 / 留了几条 / 丢了几条」，
/// 形状侧的截断与 primitive 补齐由 `gltf_morph::assemble` 的调用方累加。
pub(super) fn import_morph_animations(
    document: &gltf::Document,
    node_mesh: &HashMap<u32, u32>,
    meshes: &[crate::MeshAsset],
    buffers: &[Vec<u8>],
    stats: &mut crate::gltf_morph_stats::MorphImportStats,
    asset: &str,
) -> Vec<r3e_core::MorphClip> {
    // 目标数取**导入后的形状数**（= 截断上限内的真实数量），不做二次推算。
    let mesh_target_counts: Vec<u32> = meshes.iter().map(|m| m.morph.len() as u32).collect();
    // P2：pointer 通道先解析成逐 (node,target) 序列，再与 path="weights" 合并。
    let pointer = super::gltf_morph_pointer::scan(
        document,
        node_mesh,
        &mesh_target_counts,
        buffers,
        stats,
        asset,
    );
    use gltf::animation::util::{MorphTargetWeights, ReadOutputs};
    let mut clips = Vec::new();
    for (anim_index, animation) in document.animations().enumerate() {
        // 每个节点至多一条 path="weights" 通道（规范约束）；重复时后者胜，前者记为丢弃。
        let mut base: std::collections::BTreeMap<u32, BaseChannel> = Default::default();
        // 保留 glTF 通道的出现顺序：输出顺序变化会让「多条通道写同一网格」时的
        // 后写者胜关系跟着变（既有资产必须逐字节不变）。
        let mut base_order: Vec<u32> = Vec::new();
        for channel in animation.channels() {
            let target = channel.target();
            if target.property() != gltf::animation::Property::MorphTargetWeights {
                continue;
            }
            let node = target.node().index() as u32;
            let Some(&mesh) = node_mesh.get(&node) else {
                // 节点没挂网格 = 目标数取不到：这条通道本应生效，计入丢弃。
                stats.channels_seen += 1;
                stats.channels_skipped += 1;
                log::debug!(
                    "glTF: 动画 `{}` 的 weights 通道指向无网格节点 {node}，已跳过",
                    animation.name().unwrap_or("<unnamed>")
                );
                continue;
            };
            // 目标数取**网格事实**（格子里真有几个形状），不再写死 2。
            //
            // 0 目标（节点网格没有形状）按规范是无意义通道：debug 后跳过，
            // 既不计数也不告警 —— 它不属于「本应生效却被丢」。
            let target_count = mesh_target_counts.get(mesh as usize).copied().unwrap_or(0) as usize;
            if target_count == 0 {
                log::debug!(
                    "glTF: 动画 `{}` 的 weights 通道指向的网格 {mesh} 没有形变形状，已跳过",
                    animation.name().unwrap_or("<unnamed>")
                );
                continue;
            }
            stats.channels_seen += 1;
            let reader =
                channel.reader(|buffer| buffers.get(buffer.index()).map(|bytes| bytes.as_slice()));
            let Some(times) = reader.read_inputs().map(|i| i.collect::<Vec<f32>>()) else {
                stats.channels_skipped += 1;
                continue;
            };
            let Some(ReadOutputs::MorphTargetWeights(weights)) = reader.read_outputs() else {
                stats.channels_skipped += 1;
                continue;
            };
            let flat: Vec<f32> = match weights {
                MorphTargetWeights::F32(w) => w.collect(),
                MorphTargetWeights::I8(w) => w.map(|v| v as f32 / 127.0).collect(),
                MorphTargetWeights::U8(w) => w.map(|v| v as f32 / 255.0).collect(),
                MorphTargetWeights::I16(w) => w.map(|v| v as f32 / 32767.0).collect(),
                MorphTargetWeights::U16(w) => w.map(|v| v as f32 / 65535.0).collect(),
            };
            // 规范 §3.11：每个采样点含**全部** target 的权重；CUBICSPLINE 每点再乘 3
            // （按 `[in × targets, value × targets, out × targets]` 排列）。
            let interp = morph_interp_of(channel.sampler().interpolation());
            let stride = if interp == r3e_core::MorphInterp::Cubic {
                3
            } else {
                1
            };
            let expected = times.len() * target_count * stride;
            if times.is_empty() || flat.len() != expected {
                // 只丢这一条通道：同动画的其它通道照常导入（方案 §4.2.1）。
                // 明细进 notes，由末尾 `warn_if_dropped` 打**恰好一条**告警（§4.6）。
                stats.record_channel_skipped(format!(
                    "通道 animation=`{}` node={} 期望 {expected} 实际 {}（{} 时间 × {target_count} 目标 × {stride}）",
                    animation.name().unwrap_or("<unnamed>"),
                    node,
                    flat.len(),
                    times.len()
                ));
                continue;
            }
            let rows = split_morph_channel(&flat, times.len(), target_count, interp);
            let candidate = BaseChannel {
                mesh,
                times,
                rows,
                interp,
            };
            if base.insert(node, candidate).is_some() {
                // 规范要求同一 (node,weights) 只有一条通道；重复写的后者胜。
                stats.record_channel_skipped(format!(
                    "通道 animation=`{}` node={node} 重复定义（同一节点只有一条 weights 通道），保留最后一条",
                    animation.name().unwrap_or("<unnamed>")
                ));
            } else {
                base_order.push(node);
            }
        }

        // 该动画里的 pointer 权重绑定（已被 `gltf_morph_pointer::scan` 展开成逐节点）。
        let mut pointer_by_node: std::collections::BTreeMap<u32, Vec<PointerSeries>> =
            Default::default();
        for binding in pointer
            .bindings
            .iter()
            .filter(|b| b.animation == anim_index)
        {
            pointer_by_node
                .entry(binding.node)
                .or_default()
                .push(PointerSeries {
                    mesh: binding.mesh,
                    target: binding.target,
                    times: binding.times.clone(),
                    values: binding.values.clone(),
                    in_tangents: binding.in_tangents.clone(),
                    out_tangents: binding.out_tangents.clone(),
                    interp: binding.interp,
                });
        }

        let mut channels: Vec<r3e_core::MorphChannel> = Vec::new();
        let mut nodes: Vec<u32> = base_order.clone();
        for node in pointer_by_node.keys() {
            if !base.contains_key(node) {
                nodes.push(*node);
            }
        }
        for node in nodes {
            let base_channel = base.remove(&node);
            let series = pointer_by_node.remove(&node).unwrap_or_default();
            if let Some(channel) = merge_node_channel(
                node,
                base_channel,
                series,
                meshes,
                &mesh_target_counts,
                stats,
                animation.name().unwrap_or("<unnamed>"),
            ) {
                channels.push(channel);
            }
        }
        if !channels.is_empty() {
            let duration = channels
                .iter()
                .filter_map(|c| c.times.last().copied())
                .fold(0.0_f32, f32::max);
            clips.push(r3e_core::MorphClip {
                name: animation.name().unwrap_or("morph").to_string(),
                duration,
                channels,
            });
        }
    }
    // 方案 §4.6 约定二：dropped > 0 时**恰好一条**告警（带资产名与三类计数），
    // 放在这里而不是每条通道各喊一次 —— 144 网格的资产否则刷一屏。
    stats.warn_if_dropped(asset);
    clips
}

/// 一条 `path="weights"` 通道的解析结果（尚未计入 `channels_kept`）。
struct BaseChannel {
    mesh: u32,
    times: Vec<f32>,
    rows: WeightRows,
    interp: r3e_core::MorphInterp,
}

/// 一条 pointer 权重绑定：某个节点、某个 target 的时间序列。
#[derive(Clone)]
struct PointerSeries {
    mesh: u32,
    target: u32,
    times: Vec<f32>,
    values: Vec<f32>,
    in_tangents: Vec<f32>,
    out_tangents: Vec<f32>,
    interp: r3e_core::MorphInterp,
}

/// 把一个节点上的两种写法合成**一条** `MorphChannel`。
///
/// 为什么必须按节点聚合：`MorphChannel.values` 的下标就是 target 下标（运行期按
/// `(mesh,target)` 逐个写回），pointer 却是逐 target 寻址。若不聚合，target1 的
/// 数值会被写到 target0。
///
/// 优先级（方案 §4.2.5）：同一 target 同时有 `path="weights"` 与 pointer 时 pointer 胜。
/// * pointer 覆盖该节点的**全部** target → 整条 weights 通道冗余，丢它（计入
///   `channels_skipped`，由唯一告警带出）—— 这正是 C-6b 的口径；
/// * 只覆盖一部分 → 保留 weights 通道做底，被覆盖的行换成 pointer 的行，
///   并打一条「pointer 优先」告警（不计数，因为通道本身没被丢）。
#[allow(clippy::too_many_arguments)]
fn merge_node_channel(
    node: u32,
    base: Option<BaseChannel>,
    series: Vec<PointerSeries>,
    meshes: &[crate::MeshAsset],
    mesh_target_counts: &[u32],
    stats: &mut crate::gltf_morph_stats::MorphImportStats,
    animation: &str,
) -> Option<r3e_core::MorphChannel> {
    let mesh = match (&base, series.first()) {
        (Some(b), _) => b.mesh,
        (None, Some(s)) => s.mesh,
        (None, None) => return None,
    };
    let target_count = mesh_target_counts.get(mesh as usize).copied().unwrap_or(0) as usize;
    if target_count == 0 {
        return None;
    }
    let covered: std::collections::BTreeSet<u32> = series.iter().map(|s| s.target).collect();
    let all_covered = (0..target_count as u32).all(|t| covered.contains(&t));
    let mut base = base;
    if base.is_some() && all_covered {
        stats.record_channel_skipped(format!(
            "通道 animation=`{animation}` node={node} 的全部目标已被 KHR_animation_pointer 覆盖，以 pointer 为准"
        ));
        base = None;
    } else if base.is_some() && !covered.is_empty() {
        log::warn!(
            "glTF: 动画 `{animation}` 的节点 {node} 同时有 weights 与 KHR_animation_pointer，\
             重叠目标以 pointer 为准（{} 个）",
            covered.len()
        );
    }
    let defaults = meshes
        .get(mesh as usize)
        .map(|m| m.morph_weights.clone())
        .unwrap_or_default();
    let channel = assemble_channel(
        node,
        mesh,
        target_count,
        base.as_ref(),
        &series,
        &defaults,
        animation,
    );
    // base 被保留（整条或部分合并）时算一条「留住的 weights 通道」；只有 pointer
    // 的情况由 `gltf_morph_pointer::scan` 自己计数。
    if base.is_some() {
        stats.channels_kept += 1;
    }
    Some(channel)
}

/// 构造聚合通道：时间轴与插值全一致时逐行原样保留，否则合并后线性重采样。
fn assemble_channel(
    node: u32,
    mesh: u32,
    target_count: usize,
    base: Option<&BaseChannel>,
    series: &[PointerSeries],
    defaults: &[f32],
    animation: &str,
) -> r3e_core::MorphChannel {
    let mut times: Vec<f32> = Vec::new();
    if let Some(b) = base {
        times.extend(b.times.iter().copied());
    }
    for s in series {
        times.extend(s.times.iter().copied());
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    times.dedup_by(|a, b| (*a - *b).abs() < 1e-6);

    if !same_axis(base, series) {
        log::warn!(
            "glTF: 动画 `{animation}` 的节点 {node} 的 weights 与 KHR_animation_pointer \
             时间轴/插值不一致，合并后按线性重采样"
        );
        return resample_channel(node, mesh, target_count, base, series, defaults, times);
    }

    let keys = times.len();
    let interp = base
        .map(|b| b.interp)
        .or_else(|| series.first().map(|s| s.interp))
        .unwrap_or_default();
    let cubic = interp == r3e_core::MorphInterp::Cubic;
    let mut values: Vec<Vec<f32>> = vec![Vec::new(); target_count];
    let mut ins: Vec<Vec<f32>> = if cubic {
        vec![Vec::new(); target_count]
    } else {
        Vec::new()
    };
    let mut outs: Vec<Vec<f32>> = if cubic {
        vec![Vec::new(); target_count]
    } else {
        Vec::new()
    };
    for (t, row) in values.iter_mut().enumerate() {
        if let Some(s) = series.iter().find(|s| s.target as usize == t) {
            *row = s.values.iter().copied().take(keys).collect();
            if cubic {
                ins[t] = s.in_tangents.iter().copied().take(keys).collect();
                outs[t] = s.out_tangents.iter().copied().take(keys).collect();
            }
            continue;
        }
        if let Some(base_row) = base.and_then(|b| b.rows.values.get(t)) {
            *row = base_row.iter().copied().take(keys).collect();
            if cubic {
                if let Some(r) = base.and_then(|b| b.rows.in_tangents.get(t)) {
                    ins[t] = r.iter().copied().take(keys).collect();
                }
                if let Some(r) = base.and_then(|b| b.rows.out_tangents.get(t)) {
                    outs[t] = r.iter().copied().take(keys).collect();
                }
            }
            continue;
        }
        // 两种写法都没覆盖的 target：保持默认权重（glTF「未被动画化即保持默认」）。
        *row = vec![default_weight(defaults, t); keys];
        if cubic {
            ins[t] = vec![0.0; keys];
            outs[t] = vec![0.0; keys];
        }
    }
    r3e_core::MorphChannel {
        node,
        mesh,
        times,
        values,
        in_tangents: ins,
        out_tangents: outs,
        interp,
    }
}

/// 所有源的时间轴与插值是否一致（一致就能保住 STEP 跳变与 Cubic 切线）。
fn same_axis(base: Option<&BaseChannel>, series: &[PointerSeries]) -> bool {
    let mut interp: Option<r3e_core::MorphInterp> = base.map(|b| b.interp);
    let mut times: Option<&[f32]> = base.map(|b| b.times.as_slice());
    for s in series {
        if let Some(i) = interp {
            if i != s.interp {
                return false;
            }
        } else {
            interp = Some(s.interp);
        }
        match times {
            None => times = Some(s.times.as_slice()),
            Some(t) => {
                if t.len() != s.times.len()
                    || t.iter()
                        .zip(s.times.iter())
                        .any(|(a, b)| (a - b).abs() > 1e-6)
                {
                    return false;
                }
            }
        }
    }
    true
}

fn default_weight(defaults: &[f32], target: usize) -> f32 {
    defaults
        .get(target)
        .copied()
        .filter(|v| v.is_finite())
        .unwrap_or(0.0)
}

/// 时间轴/插值不一致时的合并：统一时间轴 + 逐点求值，落成线性通道。
///
/// 这是**显式**的近似（不是静默降级）：pointer 与 weights 用不同时间轴时无法在
/// `MorphChannel` 的单一时间轴上同时保留 STEP 跳变或 Cubic 切线，故按各源自有的
/// 插值语义求值到合并后的时间轴，再线性连接，并由调用方打一条 warn。
fn resample_channel(
    node: u32,
    mesh: u32,
    target_count: usize,
    base: Option<&BaseChannel>,
    series: &[PointerSeries],
    defaults: &[f32],
    times: Vec<f32>,
) -> r3e_core::MorphChannel {
    let mut values: Vec<Vec<f32>> = Vec::with_capacity(target_count);
    for t in 0..target_count {
        if let Some(s) = series.iter().find(|s| s.target as usize == t) {
            values.push(
                times
                    .iter()
                    .map(|time| {
                        sample_one(
                            *time,
                            &s.times,
                            &s.values,
                            Some(&s.in_tangents),
                            Some(&s.out_tangents),
                            s.interp,
                        )
                    })
                    .collect(),
            );
        } else if let Some(b) = base {
            let row = b.rows.values.get(t);
            let ins = b.rows.in_tangents.get(t);
            let outs = b.rows.out_tangents.get(t);
            values.push(
                times
                    .iter()
                    .map(|time| match row {
                        Some(row) => sample_one(
                            *time,
                            &b.times,
                            row,
                            ins.map(Vec::as_slice),
                            outs.map(Vec::as_slice),
                            b.interp,
                        ),
                        None => default_weight(defaults, t),
                    })
                    .collect(),
            );
        } else {
            values.push(vec![default_weight(defaults, t); times.len()]);
        }
    }
    r3e_core::MorphChannel {
        node,
        mesh,
        times,
        values,
        in_tangents: Vec::new(),
        out_tangents: Vec::new(),
        interp: r3e_core::MorphInterp::Linear,
    }
}

/// 单点求值（与 `MorphChannel::sample_into` 同口径：端点钳制、STEP 左闭右开）。
fn sample_one(
    time: f32,
    times: &[f32],
    values: &[f32],
    in_tangents: Option<&[f32]>,
    out_tangents: Option<&[f32]>,
    interp: r3e_core::MorphInterp,
) -> f32 {
    if times.is_empty() || values.is_empty() {
        return 0.0;
    }
    if time <= times[0] {
        return values[0];
    }
    let last = times.len().min(values.len()) - 1;
    if time >= times[last] {
        return values[last];
    }
    let mut i = 0usize;
    while i + 1 < times.len() && times[i + 1] <= time {
        i += 1;
    }
    match interp {
        r3e_core::MorphInterp::Step => values[i],
        r3e_core::MorphInterp::Linear => {
            let span = (times[i + 1] - times[i]).max(1e-6);
            let s = ((time - times[i]) / span).clamp(0.0, 1.0);
            values[i] + (values[i + 1] - values[i]) * s
        }
        r3e_core::MorphInterp::Cubic => {
            let span = times[i + 1] - times[i];
            let s = if span.abs() < 1e-9 {
                0.0
            } else {
                (time - times[i]) / span
            };
            let m0 = out_tangents.and_then(|v| v.get(i)).copied().unwrap_or(0.0);
            let m1 = in_tangents
                .and_then(|v| v.get(i + 1))
                .copied()
                .unwrap_or(0.0);
            let (p0, p1) = (values[i], values[i + 1]);
            let s2 = s * s;
            let s3 = s2 * s;
            (2.0 * s3 - 3.0 * s2 + 1.0) * p0
                + (s3 - 2.0 * s2 + s) * span * m0
                + (-2.0 * s3 + 3.0 * s2) * p1
                + (s3 - s2) * span * m1
        }
    }
}
