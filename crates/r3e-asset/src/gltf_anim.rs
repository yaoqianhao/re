//! glTF 动画导入（从 gltf_import.rs 拆出）。

use super::*;
use crate::gltf_axes::{to_engine_rotation, to_engine_translation};

/// glTF sampler 的插值语义。
///
/// `CUBICSPLINE` 的切线只活在这一层：`AnimKey` 装不下切线，曲线必须先在
/// **原始区间内部**加密成更多关键帧，再交给运行时的线性插值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Interp {
    Linear,
    Step,
    Cubic,
}

impl Interp {
    fn of(i: gltf::animation::Interpolation) -> Self {
        match i {
            gltf::animation::Interpolation::Linear => Self::Linear,
            gltf::animation::Interpolation::Step => Self::Step,
            gltf::animation::Interpolation::CubicSpline => Self::Cubic,
        }
    }

    fn is_step(self) -> bool {
        self == Self::Step
    }
}

/// CUBICSPLINE 每条原始区间的内插点数。
///
/// 4 份在 `InterpolationTest`（5 个关键帧、弧度级旋转）上与参考曲线肉眼无差；
/// 再密只是线性膨胀关键帧表，不会更像。
const CUBIC_SUBDIV: usize = 4;

/// CUBICSPLINE 的切线对 `(入, 出)`，与 `values` 等长。
///
/// 单独起个别名是因为 `Option<(Vec<[f32; N]>, Vec<[f32; N]>)>` 直接当字段类型会被
/// clippy 判成「类型过于复杂」—— 而它确实是两个平行数组，不是该拆的结构。
type Tangents<const N: usize> = (Vec<[f32; N]>, Vec<[f32; N]>);

/// 单条通道的采样数据（时间升序，`values` 与 `times` 等长）。
struct Channel<const N: usize> {
    times: Vec<f32>,
    values: Vec<[f32; N]>,
    /// CUBICSPLINE 的三段式切线 `(in, out)`，与 `values` 等长；其余插值为 `None`。
    tangents: Option<Tangents<N>>,
    interp: Interp,
}

impl<const N: usize> Channel<N> {
    /// 把一条通道的原始输出切成 `(times, values, tangents)`。
    ///
    /// `CUBICSPLINE` 每个采样点占 **3 个输出**（入切线、顶点、出切线），
    /// gltf crate 按 accessor 的 count 原样吐出来 —— 分组得自己做，
    /// 直接当线性通道用会让旋转在每 3 帧里跳一次。
    fn new(times: Vec<f32>, raw: Vec<[f32; N]>, interp: Interp) -> Option<Self> {
        let n = times.len();
        if n == 0 {
            return None;
        }
        let (values, tangents) = match interp {
            Interp::Cubic => {
                if raw.len() < n * 3 {
                    log::warn!(
                        "glTF: CUBICSPLINE 输出 {} 项 != 3 × {n}，按线性处理",
                        raw.len()
                    );
                    return Some(Self {
                        times,
                        values: raw,
                        tangents: None,
                        interp: Interp::Linear,
                    });
                }
                let mut values = Vec::with_capacity(n);
                let mut ins = Vec::with_capacity(n);
                let mut outs = Vec::with_capacity(n);
                for i in 0..n {
                    ins.push(raw[i * 3]);
                    values.push(raw[i * 3 + 1]);
                    outs.push(raw[i * 3 + 2]);
                }
                (values, Some((ins, outs)))
            }
            _ => (raw, None),
        };
        if values.len() < n {
            log::warn!("glTF: 通道输出 {} 项 < 时间 {n} 项，跳过", values.len());
            return None;
        }
        Some(Self {
            times,
            values,
            tangents,
            interp,
        })
    }

    /// 采样 `[f32; N]`（位置 / 缩放）。旋转走 [`sample_quat`]，它需要 slerp。
    fn sample(&self, t: f32) -> Option<[f32; N]> {
        let (times, values) = (&self.times, &self.values);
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
            // STEP 的区间是**左闭右开**：`t` 恰好落在关键帧时刻时归下一段，
            // 用闭区间会让 `sample(0.5)` 命中 `[0, 0.5]` 并返回第 0 帧的值 ——
            // 那样整条轨道会整体晚一个关键帧才跳变。
            let hit = if self.interp == Interp::Step {
                t >= times[i] && t < times[i + 1]
            } else {
                t >= times[i] && t <= times[i + 1]
            };
            if hit {
                let span = times[i + 1] - times[i];
                let s = if span.abs() < 1e-9 {
                    0.0
                } else {
                    (t - times[i]) / span
                };
                return Some(match self.interp {
                    Interp::Step => values[i],
                    Interp::Linear => lerp_arr(values[i], values[i + 1], s),
                    Interp::Cubic => match &self.tangents {
                        Some((ins, outs)) => {
                            let zero = [0.0_f32; N];
                            let m0 = outs.get(i).copied().unwrap_or(zero);
                            let m1 = ins.get(i + 1).copied().unwrap_or(zero);
                            hermite_arr(values[i], values[i + 1], m0, m1, span, s)
                        }
                        None => lerp_arr(values[i], values[i + 1], s),
                    },
                });
            }
        }
        values.get(last).copied()
    }

    /// 把 CUBICSPLINE 区间内部的加密点写进合并时间轴。
    fn cubic_fill(&self, out: &mut Vec<f32>) {
        if self.interp != Interp::Cubic {
            return;
        }
        for i in 0..self.times.len().saturating_sub(1) {
            let (a, b) = (self.times[i], self.times[i + 1]);
            let span = b - a;
            if span.abs() < 1e-9 {
                continue;
            }
            for k in 1..CUBIC_SUBDIV {
                out.push(a + span * k as f32 / CUBIC_SUBDIV as f32);
            }
        }
    }
}

fn lerp_arr<const N: usize>(a: [f32; N], b: [f32; N], s: f32) -> [f32; N] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * s)
}

/// glTF 附录 C 的三次 Hermite：`m0` / `m1` 是 p0 的出切线与 p1 的入切线
/// （单位是「值 / 秒」，所以乘区间长度 `td`）。
fn hermite_arr<const N: usize>(
    p0: [f32; N],
    p1: [f32; N],
    m0: [f32; N],
    m1: [f32; N],
    td: f32,
    s: f32,
) -> [f32; N] {
    let s2 = s * s;
    let s3 = s2 * s;
    let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
    let h10 = s3 - 2.0 * s2 + s;
    let h01 = -2.0 * s3 + 3.0 * s2;
    let h11 = s3 - s2;
    std::array::from_fn(|i| h00 * p0[i] + h10 * td * m0[i] + h01 * p1[i] + h11 * td * m1[i])
}

/// 采样旋转通道：LINEAR 用 slerp，STEP 取左侧，CUBICSPLINE 逐分量 Hermite 后归一化。
///
/// 规范附录 C 明确要求三次曲线求出的四元数**重新归一化** —— 逐分量插值的结果
/// 不再是单位四元数，不归一化会让缩放慢慢漂移。
fn sample_quat(ch: &Channel<4>, t: f32) -> Option<[f32; 4]> {
    let (times, values) = (&ch.times, &ch.values);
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
        // 与 [`Channel::sample`] 同口径：STEP 左闭右开，连续插值闭区间。
        let hit = if ch.interp == Interp::Step {
            t >= times[i] && t < times[i + 1]
        } else {
            t >= times[i] && t <= times[i + 1]
        };
        if hit {
            let span = times[i + 1] - times[i];
            let s = if span.abs() < 1e-9 {
                0.0
            } else {
                (t - times[i]) / span
            };
            return Some(match ch.interp {
                Interp::Step => values[i],
                Interp::Linear => {
                    let a = Quat::from_xyzw(values[i][0], values[i][1], values[i][2], values[i][3]);
                    let b = Quat::from_xyzw(
                        values[i + 1][0],
                        values[i + 1][1],
                        values[i + 1][2],
                        values[i + 1][3],
                    );
                    let q = a.slerp(b, s).normalize();
                    [q.x, q.y, q.z, q.w]
                }
                Interp::Cubic => {
                    let v = match &ch.tangents {
                        Some((ins, outs)) => {
                            let zero = [0.0_f32; 4];
                            let m0 = outs.get(i).copied().unwrap_or(zero);
                            let m1 = ins.get(i + 1).copied().unwrap_or(zero);
                            hermite_arr(values[i], values[i + 1], m0, m1, span, s)
                        }
                        None => lerp_arr(values[i], values[i + 1], s),
                    };
                    let q = Quat::from_xyzw(v[0], v[1], v[2], v[3]).normalize();
                    // 退化（切线把曲线拉到零向量）时退回左端点，别把 NaN 传下去。
                    if q.is_finite() {
                        [q.x, q.y, q.z, q.w]
                    } else {
                        values[i]
                    }
                }
            });
        }
    }
    values.get(last).copied()
}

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
            translation: Option<Channel<3>>,
            rotation: Option<Channel<4>>,
            scale: Option<Channel<3>>,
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
            let interp = Interp::of(channel.sampler().interpolation());
            let entry = per_node.entry(node.index()).or_default();
            // 采样时间只在**真正收下**这条通道时才并进节点时间轴。放在 match 之前会让
            // weights / pointer 这类不归 TRS 管的通道也把时间推进来，凭空造出一条
            // 全绑定姿态的节点轨（`MorphStressTest` 的三条 weights 片段就是这么来的）。
            match (target.property(), outputs) {
                (
                    gltf::animation::Property::Translation,
                    gltf::animation::util::ReadOutputs::Translations(t),
                ) => {
                    let raw: Vec<[f32; 3]> = t.collect();
                    entry.times.extend(times.iter().copied());
                    entry.translation = Channel::new(times, raw, interp);
                }
                (
                    gltf::animation::Property::Rotation,
                    gltf::animation::util::ReadOutputs::Rotations(r),
                ) => {
                    // glTF 输出是 (x, y, z, w)
                    let raw: Vec<[f32; 4]> = r.into_f32().collect();
                    entry.times.extend(times.iter().copied());
                    entry.rotation = Channel::new(times, raw, interp);
                }
                (
                    gltf::animation::Property::Scale,
                    gltf::animation::util::ReadOutputs::Scales(s),
                ) => {
                    let raw: Vec<[f32; 3]> = s.collect();
                    entry.times.extend(times.iter().copied());
                    entry.scale = Channel::new(times, raw, interp);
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
            // CUBICSPLINE 的曲线只能在区间内部加密（切线进不了 `AnimKey`），
            // 这些内插点同时进合并时间轴，让同节点的其它通道也在这些时刻求值。
            let mut times = channels.times.clone();
            if let Some(ch) = &channels.translation {
                ch.cubic_fill(&mut times);
            }
            if let Some(ch) = &channels.rotation {
                ch.cubic_fill(&mut times);
            }
            if let Some(ch) = &channels.scale {
                ch.cubic_fill(&mut times);
            }
            times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            times.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
            if times.len() < 2 {
                continue; // 常量通道不参与播放
            }
            // `AnimTrack` 只有一个 step 标志：同节点三通道的插值方式**全都**是 STEP
            // 才标 step（`InterpolationTest` 每个片段只有一条通道，正常命中）。
            // 混合插值没有布尔表达力，按线性处理并留一条日志 —— 规范允许，样本里没有。
            let mut interps: Vec<Interp> = Vec::new();
            if let Some(ch) = &channels.translation {
                interps.push(ch.interp);
            }
            if let Some(ch) = &channels.rotation {
                interps.push(ch.interp);
            }
            if let Some(ch) = &channels.scale {
                interps.push(ch.interp);
            }
            let step = !interps.is_empty() && interps.iter().all(|i| i.is_step());
            if !step && interps.iter().any(|i| i.is_step()) {
                log::warn!("glTF: 节点 {node_index} 的 TRS 通道混用 STEP 与连续插值，按线性处理");
            }
            let mut keys: Vec<AnimKey> = Vec::with_capacity(times.len());
            for t in &times {
                let position = channels
                    .translation
                    .as_ref()
                    .and_then(|ch| ch.sample(*t))
                    .map(to_engine_translation)
                    .unwrap_or(bind.position);
                let rotation = channels
                    .rotation
                    .as_ref()
                    .and_then(|ch| sample_quat(ch, *t))
                    .map(|q| to_engine_rotation([q[0], q[1], q[2], q[3]]))
                    .unwrap_or(bind.rotation);
                let scale = channels
                    .scale
                    .as_ref()
                    .and_then(|ch| ch.sample(*t))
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
                step,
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
