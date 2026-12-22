//! glTF `path="weights"` 动画导入（方案 §8 P2：从 `gltf_anim.rs` 整体搬出）。
//!
//! 为什么独立成文件：`gltf_anim.rs` 已经装着 TRS 的三种插值与 CUBICSPLINE 加密，
//! 再塞权重通道的聚合/统计就会撞 800 行门禁；而且权重通道与 TRS 不共享任何状态。
//!
//! 聚合口径（方案 §4.1）：一条 glTF `path="weights"` 通道 = 一条 `MorphChannel`，
//! `times` 只存一份，`values[target][key]` 按 target 分行；目标数取**网格事实**
//! （`meshes[i].morph.len()`），不再出现写死的 2。
//!
//! 计数口径（方案 §4.6）：长度不符 / 目标数取不到 / 缺切线 → **只丢这一条通道**，
//! 明细进 `stats.notes`，由末尾 `warn_if_dropped` 打恰好一条告警。

use super::*;
/// glTF morph 权重动画（path="weights"）→ 引擎 MorphClip。
///
/// 与节点 TRS 动画分开：一条 weights 通道含 `times × target_count` 个 float，按通道
/// 聚合成一条 `MorphChannel`（`values[target][key]`，时间轴只存一份）。node.mesh 决定
/// 写回哪个网格的 MorphInstance，node 下标一并留在通道里（P3 按节点直连）。
///
/// `stats` 是方案 §4.6 的计数出口：这里只负责「通道见了几条 / 留了几条 / 丢了几条」，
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
    use gltf::animation::util::{MorphTargetWeights, ReadOutputs};
    let mut clips = Vec::new();
    for animation in document.animations() {
        let mut channels: Vec<r3e_core::MorphChannel> = Vec::new();
        for channel in animation.channels() {
            let target = channel.target();
            if target.property() != gltf::animation::Property::MorphTargetWeights {
                continue;
            }
            let Some(&mesh) = node_mesh.get(&(target.node().index() as u32)) else {
                // 节点没挂网格 = 目标数取不到：这条通道本应生效，计入丢弃。
                stats.channels_seen += 1;
                stats.channels_skipped += 1;
                log::debug!(
                    "glTF: 动画 `{}` 的 weights 通道指向无网格节点 {}，已跳过",
                    animation.name().unwrap_or("<unnamed>"),
                    target.node().index()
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
                    "glTF: 动画 `{}` 的 weights 通道指向的网格 {} 没有形变形状，已跳过",
                    animation.name().unwrap_or("<unnamed>"),
                    mesh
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
                    target.node().index(),
                    flat.len(),
                    times.len()
                ));
                continue;
            }
            stats.channels_kept += 1;
            let rows = split_morph_channel(&flat, times.len(), target_count, interp);
            channels.push(r3e_core::MorphChannel {
                node: target.node().index() as u32,
                mesh,
                times,
                values: rows.values,
                in_tangents: rows.in_tangents,
                out_tangents: rows.out_tangents,
                interp,
            });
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
