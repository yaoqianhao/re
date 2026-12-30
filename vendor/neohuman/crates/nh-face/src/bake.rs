//! 自动面部权重 + 程序化 BlendShape 烘焙。
//!
//! 解决的问题：UE 导出的标准骨骼网格体 `morphs == 0`，只有骨骼没有 BlendShape，
//! 于是「表情」只能靠骨骼旋转，而 ARKit 风格的制作流程（MetaHuman、Live Link Face）
//! 全部按 BlendShape 交付。本模块用面骨本身的位置，反推出一套面部顶点权重，
//! 再把「骨旋转」烘焙成 52 个 morph target，让零 morph 资产直接获得 BlendShape 通道。
//!
//! 关键取舍：
//! 1. **权重中心取自面骨位置**，不做人工圈选。`FaceRig` 里的 `face_*` 骨本身就在眉眼口鼻的
//!    解剖位上，把它们当作 RBF 中心比手画区域稳，且换了头型也不用改参数。
//! 2. **半径自适应**。每根骨的半径取其到最近邻面骨距离的 0.7 倍，再给 3.5cm 下限，
//!    这样唇周密集的骨不会被「大半径」糊成一片。
//! 3. **权重与身体蒙皮分开存**。`FaceWeights` 只描述面骨权重，导出时再与身体权重合并
//!    （UE 每个顶点上限 4 影响，合并时保留身体 2 + 面部 2），避免破坏原有蒙皮。

use crate::channel::{FaceChannel, ARKIT_52};
use crate::rig::FaceRig;
use glam::{Quat, Vec3};
use nh_core::BoneIndex;
use nh_mesh::{MeshLod, MorphDelta, MorphTarget, SkinWeights};
use nh_skeleton::Skeleton;

/// 烘焙参数。默认值针对人体头部（耳距约 15cm）标定。
#[derive(Clone, Copy, Debug)]
pub struct BakeOptions {
    /// 每个顶点保留的面骨影响数（与 UE 上限一致）。
    pub max_influences: usize,
    /// 半径倍率：1.0 = 邻近距离的 0.7；调大则影响范围更宽、更软。
    pub falloff: f32,
    /// 半径下限（米）。太小会让嘴角/眼睑出现硬边。
    pub min_radius: f32,
    /// 权重截断阈值，低于此值视为不受影响。
    pub cutoff: f32,
    /// 烘焙角度缩放：1.0 = 使用 `FaceRig` 声明的最大角度；>1 表情更夸张。
    pub angle_scale: f32,
    /// 是否只保留有主通道的骨（`false` 时 aux 驱动的骨也参与）。
    pub include_aux: bool,
}

impl Default for BakeOptions {
    fn default() -> Self {
        Self {
            max_influences: 4,
            falloff: 4.0,
            min_radius: 0.085,
            cutoff: 0.01,
            angle_scale: 1.0,
            include_aux: true,
        }
    }
}

/// 面部权重烘焙结果。
#[derive(Clone, Debug, Default)]
pub struct FaceWeights {
    /// 与 `MeshLod::vertices` 一一对应；无面部影响的顶点为 `SkinWeights::none()`。
    pub weights: Vec<SkinWeights>,
    /// 受影响（至少命中 1 根面骨）的顶点数。
    pub covered: usize,
    /// 每根面骨被多少顶点引用，用于体检「某根骨没刷到权重」。
    pub per_bone: Vec<(String, usize)>,
    /// 覆盖到的面骨数量。
    pub bones_used: usize,
}

impl FaceWeights {
    pub fn total(&self) -> usize {
        self.weights.len()
    }

    /// 覆盖率 0..1。
    pub fn coverage(&self) -> f32 {
        if self.weights.is_empty() {
            return 0.0;
        }
        self.covered as f32 / self.weights.len() as f32
    }
}

/// 面骨半径与位置（模型空间）。
struct BoneKernel {
    bone: BoneIndex,
    name: String,
    position: Vec3,
    radius: f32,
}

fn build_kernels(skeleton: &Skeleton, rig: &FaceRig, opts: &BakeOptions) -> Vec<BoneKernel> {
    let mut raw: Vec<(BoneIndex, String, Vec3)> = Vec::new();
    for b in &rig.bindings {
        let global = skeleton.rest_global_of(b.bone);
        raw.push((b.bone, b.name.clone(), global.translation));
    }
    let mut out = Vec::with_capacity(raw.len());
    for (bone, name, position) in &raw {
        // 到最近邻面骨的距离决定该骨的影响半径
        let mut nearest = f32::MAX;
        for (other, _, p) in &raw {
            if other == bone {
                continue;
            }
            let d = p.distance(*position);
            if d > 1e-6 && d < nearest {
                nearest = d;
            }
        }
        let radius = (nearest * 0.7 * opts.falloff).max(opts.min_radius);
        out.push(BoneKernel {
            bone: *bone,
            name: name.clone(),
            position: *position,
            radius,
        });
    }
    out
}

/// 按面骨位置给顶点自动刷面部权重。
///
/// 只读取网格顶点位置，不修改网格本身；结果写进 `FaceWeights` 供 `bake_arkit_morphs` 使用。
pub fn auto_weight_face(
    mesh: &MeshLod,
    skeleton: &Skeleton,
    rig: &FaceRig,
    opts: &BakeOptions,
) -> FaceWeights {
    let kernels = build_kernels(skeleton, rig, opts);
    let mut weights = Vec::with_capacity(mesh.vertices.len());
    let mut per_bone = vec![0usize; kernels.len()];
    let mut covered = 0usize;

    for v in &mesh.vertices {
        let mut scored: Vec<(usize, f32)> = Vec::with_capacity(kernels.len());
        for (ki, k) in kernels.iter().enumerate() {
            let d = v.position.distance(k.position);
            // 高斯核：d == radius 时约剩 0.14，再乘 cutoff 截断形成软边
            let w = (-2.0 * (d / k.radius).powi(2)).exp();
            if w >= opts.cutoff {
                scored.push((ki, w));
            }
        }
        if scored.is_empty() {
            weights.push(SkinWeights::none());
            continue;
        }
        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        scored.truncate(opts.max_influences.max(1));
        let pairs: Vec<(BoneIndex, f32)> = scored
            .iter()
            .map(|(ki, w)| (kernels[*ki].bone, *w))
            .collect();
        for (ki, _) in &scored {
            per_bone[*ki] += 1;
        }
        weights.push(SkinWeights::from_pairs(&pairs));
        covered += 1;
    }

    let bones_used = per_bone.iter().filter(|c| **c > 0).count();
    FaceWeights {
        weights,
        covered,
        per_bone: kernels
            .iter()
            .zip(per_bone)
            .map(|(k, c)| (k.name.clone(), c))
            .collect(),
        bones_used,
    }
}

/// 给「一个顶点都没刷到」的面骨做保底绑定。
///
/// 典型受害者是 `face_eye_l/r`：它位于眼球球心，而 UE4 人体基座**没有眼球几何**，
/// 眼窝表皮顶点离眼睛骨永远比离眼睑骨远，高斯核排序时被稳定挤出 top-N，
/// 于是 `eye_spacing` / `eye_width` 这两项纯骨驱动参数在基座上完全空转。
///
/// 这里对每根 0 覆盖的骨取网格上离它最近的 `nearest_verts` 个顶点，补一份受限权重
/// （`cap` 上限，其余已有面骨权重按比例缩放共存），把它们拉进骨骼链路。
/// 权重被刻意压低——目的是让参数「能动」，而不是让眼周跟着眼球乱转。
///
/// 返回补绑成功的骨名，便于调用方打印与体检。
pub fn guarantee_bone_coverage(
    mesh: &MeshLod,
    skeleton: &Skeleton,
    rig: &FaceRig,
    weights: &mut FaceWeights,
    nearest_verts: usize,
    cap: f32,
) -> Vec<String> {
    let cap = cap.clamp(0.05, 1.0);
    let nearest_verts = nearest_verts.max(1);
    let mut filled = Vec::new();
    for binding in &rig.bindings {
        let Some(slot) = weights
            .per_bone
            .iter()
            .position(|(name, _)| *name == binding.name)
        else {
            continue;
        };
        if weights.per_bone[slot].1 > 0 {
            continue;
        }
        let center = skeleton.rest_global_of(binding.bone).translation;
        let mut order: Vec<(usize, f32)> = mesh
            .vertices
            .iter()
            .enumerate()
            .map(|(i, v)| (i, v.position.distance_squared(center)))
            .collect();
        order.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));

        let mut touched = 0usize;
        for (vi, _) in order.into_iter().take(nearest_verts) {
            let existing: Vec<(BoneIndex, f32)> = weights.weights[vi]
                .iter()
                .filter(|inf| inf.weight > 1e-4)
                .map(|inf| (inf.bone, inf.weight))
                .collect();
            if existing.iter().any(|(bone, _)| *bone == binding.bone) {
                continue;
            }
            if existing.is_empty() {
                // 原本完全没被面骨命中：直接独占，避免再摊薄成 0.35 的弱权重。
                weights.weights[vi] = SkinWeights::from_pairs(&[(binding.bone, 1.0)]);
            } else {
                let scale = 1.0 - cap;
                let mut pairs: Vec<(BoneIndex, f32)> = existing
                    .iter()
                    .map(|(bone, weight)| (*bone, weight * scale))
                    .collect();
                pairs.push((binding.bone, cap));
                weights.weights[vi] = SkinWeights::from_pairs(&pairs);
            }
            touched += 1;
        }
        if touched > 0 {
            weights.per_bone[slot].1 = touched;
            filled.push(binding.name.clone());
        }
    }
    if !filled.is_empty() {
        weights.bones_used = weights.per_bone.iter().filter(|(_, c)| *c > 0).count();
        weights.covered = weights
            .weights
            .iter()
            .filter(|w| w.iter().any(|inf| inf.weight > 1e-4))
            .count();
    }
    filled
}

/// 把面部权重合并进现有蒙皮权重：保留身体 influence，追加面部 influence，总和归一化。
///
/// UE 每顶点上限 4 影响，这里按「身体保留 2 + 面部 2」处理；若原点自身已含面骨
/// （重复烘焙场景），先剥离旧的面骨影响再合并，保证幂等。
pub fn merge_weights(
    original: &[SkinWeights],
    face: &FaceWeights,
    face_bones: &[BoneIndex],
    keep_body: usize,
) -> Vec<SkinWeights> {
    let mut out = Vec::with_capacity(original.len());
    for (i, orig) in original.iter().enumerate() {
        let mut body: Vec<(BoneIndex, f32)> = orig
            .iter()
            .filter(|inf| !face_bones.contains(&inf.bone) && inf.weight > 1e-4)
            .map(|inf| (inf.bone, inf.weight))
            .collect();
        body.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        body.truncate(keep_body);

        let face_pairs: Vec<(BoneIndex, f32)> = face
            .weights
            .get(i)
            .map(|w| w.iter().map(|inf| (inf.bone, inf.weight)).collect())
            .unwrap_or_default();
        let face_room = 4usize.saturating_sub(body.len());
        let mut merged = body;
        merged.extend(face_pairs.into_iter().take(face_room));
        out.push(SkinWeights::from_pairs(&merged));
    }
    out
}

/// 与 [`merge_weights`] 相同的合并规则，但**只动真正被面部骨影响的顶点**。
///
/// [`merge_weights`] 会把每个顶点的身体影响统一裁到 `keep_body`：对「原本就只有 2 影响」
/// 的资产无感，但对本身就是 4 影响的标准人体基座（UE4 Mannequin 之类）是全身蒙皮降质。
/// 给基座补权重必须走这个版本——没有面部权重的顶点按字节原样保留。
pub fn merge_weights_touched(
    original: &[SkinWeights],
    face: &FaceWeights,
    face_bones: &[BoneIndex],
    keep_body: usize,
) -> Vec<SkinWeights> {
    let mut out = Vec::with_capacity(original.len());
    for (i, orig) in original.iter().enumerate() {
        let touched = face
            .weights
            .get(i)
            .is_some_and(|w| w.iter().any(|inf| inf.weight > 1e-4));
        if !touched {
            out.push(*orig);
            continue;
        }
        let mut body: Vec<(BoneIndex, f32)> = orig
            .iter()
            .filter(|inf| !face_bones.contains(&inf.bone) && inf.weight > 1e-4)
            .map(|inf| (inf.bone, inf.weight))
            .collect();
        body.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        body.truncate(keep_body);

        let face_pairs: Vec<(BoneIndex, f32)> = face
            .weights
            .get(i)
            .map(|w| w.iter().map(|inf| (inf.bone, inf.weight)).collect())
            .unwrap_or_default();
        let face_room = 4usize.saturating_sub(body.len());
        let mut merged = body;
        merged.extend(face_pairs.into_iter().take(face_room));
        out.push(SkinWeights::from_pairs(&merged));
    }
    out
}

/// 某通道对应的旋转驱动：(骨骼, 轴, 角度弧度, 相对强度)。
fn drives_for(
    channel: FaceChannel,
    rig: &FaceRig,
    opts: &BakeOptions,
) -> Vec<(BoneIndex, Vec3, f32, f32)> {
    let mut out = Vec::new();
    for b in &rig.bindings {
        if b.channel == Some(channel) {
            let angle = b.max_angle_rad * opts.angle_scale * if b.invert { -1.0 } else { 1.0 };
            out.push((b.bone, b.axis, angle, 1.0));
        }
        if opts.include_aux {
            for aux in &b.aux {
                if aux.channel == channel {
                    out.push((
                        b.bone,
                        aux.axis,
                        b.max_angle_rad * opts.angle_scale * aux.weight,
                        1.0,
                    ));
                }
            }
        }
    }
    out
}

/// 把每个 ARKit 通道的骨旋转烘焙成 morph target（位置 + 法线 + 切线增量）。
pub fn bake_arkit_morphs(
    mesh: &MeshLod,
    skeleton: &Skeleton,
    rig: &FaceRig,
    face: &FaceWeights,
    opts: &BakeOptions,
) -> Vec<MorphTarget> {
    let mut targets = Vec::new();
    for name in ARKIT_52 {
        let channel = match FaceChannel::from_name(name) {
            Some(c) => c,
            None => continue,
        };
        let drives = drives_for(channel, rig, opts);
        if drives.is_empty() {
            continue;
        }
        let mut target = MorphTarget::new(name, mesh.vertices.len());
        let mut touched = 0usize;
        for (vi, vtx) in mesh.vertices.iter().enumerate() {
            let Some(fw) = face.weights.get(vi) else {
                continue;
            };
            let mut dpos = Vec3::ZERO;
            let mut dnrm = Vec3::ZERO;
            for inf in fw.iter() {
                if inf.weight <= 1e-4 {
                    continue;
                }
                for (bone, axis, angle, gain) in &drives {
                    if *bone != inf.bone {
                        continue;
                    }
                    let rest = skeleton.rest_global_of(*bone);
                    let rot_inv = rest.rotation.inverse();
                    let rel = rot_inv * (vtx.position - rest.translation);
                    let n_rel = rot_inv * vtx.normal;
                    let q = Quat::from_axis_angle(axis.normalize_or_zero(), *angle * gain);
                    let moved = rest.rotation * (q * rel - rel);
                    let moved_n = rest.rotation * (q * n_rel - n_rel);
                    dpos += moved * inf.weight;
                    dnrm += moved_n * inf.weight;
                }
            }
            if dpos.length_squared() > 1e-12 || dnrm.length_squared() > 1e-12 {
                target.deltas[vi] = MorphDelta {
                    position: dpos,
                    normal: dnrm,
                    tangent: Vec3::ZERO,
                };
                touched += 1;
            }
        }
        if touched > 0 {
            targets.push(target);
        }
    }
    targets
}

/// 只允许作用在脸上的 ARKit 通道。
///
/// 这几条通道驱动的是下颌 / 舌 / 口轮匝肌 / 颊部，解剖上只有面部一侧该动。但自动权重
/// 是按「骨到顶点的距离 RBF」摊出来的，面上权重会顺着头皮漏到后脑（实测 `jawOpen`
/// 有 21.3% 的位移量落在后脑），于是捏一下嘴，默认视角看到的是后脑勺在鼓。
/// 这里给出名单，由 [`clip_backside_deltas`] 把这些通道在「后脑侧」的位移清零。
///
/// 眼、眉、鼻等通道不在此列：它们本来就在面部前侧，漏过去的量级不足 1mm，
/// 且眼睑/眉梢有绕过耳前的顶点，粗略裁剪反而会把合法形变切掉。
pub const FACE_ONLY_CHANNELS: &[&str] = &[
    "jawOpen",
    "jawLeft",
    "jawRight",
    "jawForward",
    "tongueOut",
    "mouthClose",
    "mouthFunnel",
    "mouthPucker",
    "cheekPuff",
];

/// 后方裁剪的结果记账。
#[derive(Clone, Debug, Default)]
pub struct BacksideClip {
    /// 命中的通道数。
    pub channels: usize,
    /// 被清零的「顶点 × 通道」条目总数。
    pub zeroed: usize,
    /// 每个通道的清零条目数（通道名, 条目数），只含有命中的通道。
    pub per_channel: Vec<(String, usize)>,
}

impl BacksideClip {
    /// 一句话摘要，供预览状态行 / 体检报告打印。
    pub fn summary(&self) -> String {
        if self.channels == 0 {
            "后方裁剪：无命中（名单内通道无后脑位移）".to_string()
        } else {
            format!(
                "后方裁剪：{} 条通道共清零 {} 个顶点位移（{}）",
                self.channels,
                self.zeroed,
                self.per_channel
                    .iter()
                    .map(|(name, n)| format!("{name}={n}"))
                    .collect::<Vec<_>>()
                    .join(" / ")
            )
        }
    }
}

/// 把「只应作用在面部」的通道在**后脑侧**的位移清零。
///
/// 判据是头部局部系下的前后分区：`rest` 顶点 `p` 若满足
/// `dot(p - origin, front) < -behind`，即视为后脑（`behind` 是允许越界的余量，米）。
/// `origin` 一般取头部取景中心、`front` 取资产前向、`behind` 取头半径的一个小比例，
/// 这样耳朵前后的过渡带不会被硬切，而后枕骨一定能清干净。
///
/// 只清位移、不删顶点、不改权重：morph 通道数、顶点数、索引全部不变，
/// 因此下游（GLB 导出、UE 导入）看到的仍是标准 52 通道资产。
pub fn clip_backside_deltas(
    targets: &mut [MorphTarget],
    rest: &[Vec3],
    origin: Vec3,
    front: Vec3,
    behind: f32,
) -> BacksideClip {
    let mut report = BacksideClip::default();
    let front = front.normalize_or_zero();
    if front == Vec3::ZERO || rest.is_empty() {
        return report;
    }
    let behind = behind.max(0.0);
    for target in targets.iter_mut() {
        if !FACE_ONLY_CHANNELS
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&target.name))
        {
            continue;
        }
        let mut zeroed = 0usize;
        for (vi, delta) in target.deltas.iter_mut().enumerate() {
            if delta.position == Vec3::ZERO
                && delta.normal == Vec3::ZERO
                && delta.tangent == Vec3::ZERO
            {
                continue;
            }
            let Some(p) = rest.get(vi) else {
                continue;
            };
            if (*p - origin).dot(front) >= -behind {
                continue;
            }
            *delta = MorphDelta::default();
            zeroed += 1;
        }
        if zeroed > 0 {
            report.channels += 1;
            report.zeroed += zeroed;
            report.per_channel.push((target.name.clone(), zeroed));
        }
    }
    report
}

/// 只清位移、不删顶点、不改权重：morph 通道数、顶点数、索引全部不变，
pub fn max_displacement(target: &MorphTarget) -> f32 {
    target
        .deltas
        .iter()
        .map(|d| d.position.length())
        .fold(0.0f32, f32::max)
}

/// morph 位移质心（模型空间），用于校验「这个通道是不是动在了正确的器官上」。
pub fn morph_centroid(target: &MorphTarget, vertices: &[nh_mesh::Vertex]) -> Option<Vec3> {
    let mut sum = Vec3::ZERO;
    let mut wsum = 0.0f32;
    for (i, d) in target.deltas.iter().enumerate() {
        let w = d.position.length();
        if w <= 1e-9 {
            continue;
        }
        if let Some(v) = vertices.get(i) {
            sum += v.position * w;
            wsum += w;
        }
    }
    if wsum <= 1e-9 {
        None
    } else {
        Some(sum / wsum)
    }
}

/// 体检摘要：(名称, 最大位移 mm, 受影响顶点数)。
/// 单个通道的幅度整形记录。
#[derive(Clone, Debug)]
pub struct ChannelGain {
    pub name: String,
    /// 整形前最大位移（米）。
    pub before: f32,
    /// 整形后最大位移（米）。
    pub after: f32,
    /// 实际应用倍率（1.0 = 未改动）。
    pub gain: f32,
}

/// 默认的「最小可见位移」：3mm。低于它在 UE 里基本看不出表情。
pub const DEFAULT_MIN_VISIBLE_DELTA: f32 = 0.003;
/// 单通道最大放大倍率，防止把噪声通道吹成畸形。
pub const DEFAULT_MAX_CHANNEL_GAIN: f32 = 4.0;

/// 表情幅度整形：把过弱的通道等比放大到「最小可见位移」。
///
/// 起因：骨驱动烘焙的位移量正比于「受影响顶点到骨轴的半径」。鼻翼、酒窝、
/// 眼轮匝肌这类骨的影响半径天然只有 1~2mm，如果原样烘进 morph，UE 里
/// 权重推满也看不出表情。这里只做**保形等比缩放**（不改方向、不改顶点集合），
/// 并给倍率设上限，避免把本该细腻的小表情放大成抽搐。
///
/// 死通道（最大位移为 0）不参与缩放，原样返回 `gain = 1.0`，交由 verify 报错。
pub fn normalize_amplitudes(
    targets: &mut [MorphTarget],
    min_visible: f32,
    max_gain: f32,
) -> Vec<ChannelGain> {
    let mut report = Vec::with_capacity(targets.len());
    for t in targets.iter_mut() {
        let before = max_displacement(t);
        let gain = if before > 1e-6 && before < min_visible {
            (min_visible / before).min(max_gain.max(1.0))
        } else {
            1.0
        };
        if (gain - 1.0).abs() > 1e-6 {
            for d in t.deltas.iter_mut() {
                d.position *= gain;
                d.normal *= gain;
                d.tangent *= gain;
            }
        }
        report.push(ChannelGain {
            name: t.name.clone(),
            before,
            after: before * gain,
            gain,
        });
    }
    report
}

/// 单个通道的「口径对齐」记录。
#[derive(Clone, Debug)]
pub struct AlignRow {
    pub name: String,
    /// 骨投影烘出的最大位移（米）。
    pub baked: f32,
    /// 参照资产同名 morph 的实测最大位移（米）；无同名 target 时为 `None`。
    pub reference: Option<f32>,
    /// 实际应用倍率（1.0 = 未改动）。
    pub gain: f32,
    /// 对齐后的最大位移（米）= `baked × gain`，即进入 `verify` 的口径。
    pub after: f32,
}

/// 口径对齐的可调边界。
#[derive(Clone, Copy, Debug)]
pub struct AlignOptions {
    /// 参照值低于该阈值视为「资产侧无有效形变」，不参与对齐（米）。
    pub min_reference: f32,
    /// 倍率下限，防止把通道压成不可见。
    pub min_gain: f32,
    /// 倍率上限，防止把通道吹成畸形。
    pub max_gain: f32,
}

impl Default for AlignOptions {
    fn default() -> Self {
        Self {
            // 0.5mm：低于此幅度美术通常只是做了防塌陷的微扰，拿来当标尺会把通道压死
            min_reference: 0.0005,
            min_gain: 0.1,
            max_gain: 3.0,
        }
    }
}

/// 以参照资产的同名 morph 为唯一标尺，等比标定重烘通道的幅度。
///
/// 起因（P3-0 ②）：骨投影烘焙的位移 = `2 · |rel| · sin(θ/2)`，量纲由「骨到顶点的半径」
/// 与「代码里的 `max_angle_rad`」共同决定；美术雕刻的 morph 量纲由「美术实际推了多少」
/// 决定。两套量纲互不相干，于是同一通道重烘出 15.68mm、资产实测只有 5.48mm，
/// 差近 3 倍，任何按毫米写死的阈值（`MORPH_TOO_WEAK` / `MORPH_OVERDRIVE`）都会失真。
///
/// 这里不发明第三套量纲，只把资产当权威标尺做**保形等比缩放**（方向、顶点集合不变），
/// 使重烘产物与资产同量级；资产没有的通道原样保留并在报告里标注 `reference=None`。
pub fn align_amplitudes_to_reference(
    targets: &mut [MorphTarget],
    reference: &[MorphTarget],
    opts: &AlignOptions,
) -> Vec<AlignRow> {
    let mut rows = Vec::with_capacity(targets.len());
    for t in targets.iter_mut() {
        let baked = max_displacement(t);
        let hit = reference
            .iter()
            .find(|r| r.name == t.name)
            .map(max_displacement)
            .filter(|v| *v >= opts.min_reference);
        let gain = match hit {
            Some(r) if baked > 1e-6 => (r / baked).clamp(opts.min_gain, opts.max_gain.max(0.1)),
            _ => 1.0,
        };
        if (gain - 1.0).abs() > 1e-6 {
            for d in t.deltas.iter_mut() {
                d.position *= gain;
                d.normal *= gain;
                d.tangent *= gain;
            }
        }
        rows.push(AlignRow {
            name: t.name.clone(),
            baked,
            reference: hit,
            gain,
            after: baked * gain,
        });
    }
    rows
}

/// 口径统一的完整产物：**先对齐、再可见性下限整形**，两步顺序固定。
#[derive(Clone, Debug, Default)]
pub struct MorphCalibration {
    /// 逐通道对齐记录（含未对齐通道，`gain = 1.0`）。
    pub align: Vec<AlignRow>,
    /// 逐通道下限整形记录（已对齐通道恒为 `gain = 1.0`）。
    pub floor: Vec<ChannelGain>,
}

impl MorphCalibration {
    /// 实际被标定（倍率 ≠ 1）的通道数。
    pub fn aligned_count(&self) -> usize {
        self.align
            .iter()
            .filter(|r| (r.gain - 1.0).abs() > 1e-6)
            .count()
    }

    /// 无同名参照 target、保留骨投影原值的通道数。
    pub fn no_reference_count(&self) -> usize {
        self.align.iter().filter(|r| r.reference.is_none()).count()
    }

    /// 被下限整形抬升的通道数。
    pub fn floored_count(&self) -> usize {
        self.floor
            .iter()
            .filter(|g| (g.gain - 1.0).abs() > 1e-6)
            .count()
    }

    /// 对齐倍率区间 `(min, max)`，只统计真正有参照的通道；无参照时返回 `(1.0, 1.0)`。
    pub fn gain_range(&self) -> (f32, f32) {
        let mut it = self
            .align
            .iter()
            .filter(|r| r.reference.is_some())
            .map(|r| r.gain);
        let first = it.next();
        match first {
            None => (1.0, 1.0),
            Some(f) => it.fold((f, f), |(lo, hi), g| (lo.min(g), hi.max(g))),
        }
    }
}

/// bake 产物进入 `verify` 前的**必经**步骤（P3-0 ②）。
///
/// 顺序固定为「先按资产同名 target 对齐 → 再对仍未对齐的通道做可见性下限整形」：
/// 资产侧的参照值本身已经过 `normalize_amplitudes`（峰值恰 3.00mm 的通道即为痕迹），
/// 因此对齐后的通道已经站在资产口径上，**不能**再被 3mm 下限二次抬高——那会把美术
/// 刻意做低的细腻通道顶回去，等于又换了一套口径。只有「无同名 target、保留骨投影
/// 原值」的通道才走下限整形，与资产管线的整形规则保持一致。
///
/// 这样 `verify` 里的绝对毫米阈值（`MORPH_TOO_WEAK` / `MORPH_OVERDRIVE`）读到的就是
/// 与资产同量级的数，不必再按骨骼半径猜系数。
pub fn calibrate_baked_amplitudes(
    targets: &mut [MorphTarget],
    reference: &[MorphTarget],
    align: &AlignOptions,
    min_visible: f32,
    max_floor_gain: f32,
) -> MorphCalibration {
    let align_rows = align_amplitudes_to_reference(targets, reference, align);
    let mut floor = Vec::with_capacity(targets.len());
    for (t, row) in targets.iter_mut().zip(align_rows.iter()) {
        let before = max_displacement(t);
        let gain = if row.reference.is_some() {
            1.0
        } else if before > 1e-6 && before < min_visible {
            (min_visible / before).min(max_floor_gain.max(1.0))
        } else {
            1.0
        };
        if (gain - 1.0).abs() > 1e-6 {
            for d in t.deltas.iter_mut() {
                d.position *= gain;
                d.normal *= gain;
                d.tangent *= gain;
            }
        }
        floor.push(ChannelGain {
            name: t.name.clone(),
            before,
            after: before * gain,
            gain,
        });
    }
    MorphCalibration {
        align: align_rows,
        floor,
    }
}

pub fn summarize(targets: &[MorphTarget]) -> Vec<(String, f32, usize)> {
    targets
        .iter()
        .map(|t| {
            let touched = t
                .deltas
                .iter()
                .filter(|d| d.position.length_squared() > 1e-12)
                .count();
            (t.name.clone(), max_displacement(t) * 1000.0, touched)
        })
        .collect()
}

// ===========================================================================
// P3-1：分区面骨权重重建
//
// 与 [`auto_weight_face`]（P2 的"单核 + 最近邻半径"）的本质区别：
// 1. **骨段距离**而不是骨点距离：`d_i(v) = dist(v, segment(b_i, b_i + dir_i·len_i))`，
//    `len_i = 0.75 × 父子骨间距`，长骨（下颌、颊）两端才不漏刷。
// 2. **分区 mask**：8 个面区（眼睑/唇/鼻/颊/颌/眉/耳/舌），每顶点只受本区 + 相邻 1 区影响，
//    跨区权重在核函数之前就置 0（见 [`crate::partition`]）。这是"4 个嘴部通道顶点集完全重合"
//    的根因手段。
// 3. **半径自适应**：`r_i = clamp(0.7 × d_nn, 12mm, 35mm)`，不再用一个 85mm 的单核盖住整张脸。
// 4. **Laplacian 平滑**：3 轮 `w ← 0.5w + 0.5·mean(neighbors)`，把分区边界与种子区彻底铺成
//    连续过渡带。
// 5. **head 再分配**：头部权重按主骨强度动态让位，上限 `head_max`（默认 0.30），
//    与 `P2` 的"2 面骨 + 2 身体骨"硬切不同，这里用 `face_total` 精确记录面部真实占比。
// 6. **头部闸门**：`|p − head_origin| > gate_radius` 的顶点完全不参与计算，权重逐字节不变。
// ===========================================================================

use crate::partition::{
    patch_radius, segment_cap, zone_of_bone, AnatomyAnchors, FaceZone, PartitionMask,
};

/// UE 每顶点影响上限。
const UE_MAX_INFLUENCES: usize = 4;

/// 一根面骨的骨段核。
#[derive(Clone, Debug)]
pub struct SegmentKernel {
    pub bone: BoneIndex,
    pub name: String,
    pub zone: FaceZone,
    pub start: Vec3,
    pub end: Vec3,
    /// 影响半径（米）。
    pub radius: f32,
    /// 到最近邻面骨的距离（米），即 `r_i = clamp(0.7 × d_nn, …)` 里的 `d_nn`。
    pub nearest: f32,
    /// 骨段长度（米）。
    pub length: f32,
    /// 该骨到最近皮肤的实测深度（米）：闸门内最近 5 个顶点距离的均值。
    ///
    /// 首轮核按 `1 − d/r` 衰减，等于"离骨越近权越大"，长骨因此越区吃顶点；
    /// 现在核改成 `1 − |d − depth| / patch`，深度偏差才衰减，长骨铺不出半张脸。
    pub depth: f32,
    /// 深度补偿 patch 半径（米），按面区取 [`patch_radius`]。
    pub patch: f32,
}

/// P3-1 重建参数。默认值即 `docs/p3-expression-selfhosted-plan.md` §4 的算法参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RebuildOptions {
    /// 面部顶点 head 权重上限（head 再分配后 head 最多占这么多）。
    pub head_max: f32,
    /// 权重过渡带 `(low, high)`：`low` 是低权重截断线，`high` 是过渡带右端（仅用于体检）。
    pub band: (f32, f32),
    /// 半径系数：`r_i = clamp(scale × d_nn, radius_min, radius_max)`。
    pub radius_scale: f32,
    pub radius_min: f32,
    pub radius_max: f32,
    /// Laplacian 平滑轮数。
    pub smooth_rounds: usize,
    /// 单骨权重上限。
    pub single_cap: f32,
    /// 每根面骨最少顶点数。
    pub min_bone_verts: usize,
    /// 头部闸门半径（米）。
    pub gate_radius: f32,
    /// 面壳/闸门软边界宽度（米）：壳内 `width` 环带里面骨总和按 smoothstep 降到 0，
    /// 让出的份额归 `head`。[0.01,0.30] 的低权样本由这条环带产生（修正项②）。
    pub shell_fade: f32,
    /// 扩展种子：核覆盖不到的顶点，到最近可用骨段小于该距离时铺 1mm 种子。
    pub seed_cutoff: f32,
    /// 骨段长度占父子骨间距的比例。
    pub segment_ratio: f32,
    /// 骨段方向取样：闸门内最近的 N 个顶点均值。
    pub neighbor_samples: usize,
    /// 合并身体权重时保留的身体骨数（UE 4 影响预算内）。
    pub keep_body: usize,
    /// 平滑后的对比拉伸指数 γ：`w ← w^γ` 再归一（≤1 关闭）。
    ///
    /// 3 轮 Laplacian 会把核峰值按邻域中位摊平（实测 ROI 内单骨最大权重只有 0.80），
    /// 单靠 `smoothstep` 核达不到"单骨 ≥ 0.85 的顶点 ≥ 100"的验收线。γ 作用于已经平滑过
    /// 的权重场，只放大"确实被单根骨支配"的顶点，对称过渡带顶点（w 相等）不受影响，
    /// 因此不会破坏过渡带占比。
    pub contrast: f32,
    /// 眼球刚性核心半径（米，到 `face_eye_l/r` 骨段距离）。
    ///
    /// `eye_spacing` 是眼参数里唯一只有 `.bone()`、没有 morph 通道的一档（mote3 的 morph
    /// target 数为 0，其余眼参数的 morph 通道全死），因此"调眼距"完全靠 `face_eye_*` 平移
    /// 眼球。核半径只有 12mm、再经 8 轮 Laplacian，眼周皮肤对眼骨的权重被摊到中位 0.44，
    /// 骨平移 5.4mm 时皮肤只跟上 1.4~2.2mm——观感是"眼珠在眶里滑"，不是"两眼间距变大"。
    /// 该半径内的眼骨主顶点权重提到 1.0（刚性），与眼球同步平移。
    pub eye_core: f32,
    /// 眼球刚性过渡外缘（米）：`eye_core..eye_fade` 之间按 smoothstep 把眼骨主顶点提纯到 1.0。
    pub eye_fade: f32,
    /// 眼骨影响半径硬上限（米）：`eye_fade..eye_outer` 内眼骨权重按 smoothstep 衰减到 0，
    /// `≥ eye_outer` 直接清掉。收窄影响半径，让骨位移不外溢到眉弓 / 太阳穴 / 上颊
    /// （实测受影响皮肤带宽 55mm，正好覆盖这三个区域）。
    ///
    /// §6.5b 复用该半径作为眼睑（`face_lid_*` 主骨）的距离分界：`≥ eye_outer` 的 lid
    /// 权重视为平滑弥散污染，整段清掉；`< eye_outer` 按 `lid_core` 分刚性区 / 过渡带。
    pub eye_outer: f32,
    /// 眼睑刚性核心半径（米，到同侧 `face_eye_*` 骨段距离）。
    ///
    /// §6.5 只提纯"主骨是眼骨"的行，而眼睑环带 565 个顶点主骨是 `face_lid_*`（其父是
    /// `face_eye_*`），眼系权重和只有 p50=0.85、head 又占 0.11 —— 骨推 5.4mm 眼睑只跟
    /// 4.6mm，与眼球差 0.8mm。该半径内把眼睑顶点按"只留同侧眼系 + head 归零"刚性化，
    /// 位移与眼球同步；`lid_core..eye_outer` 按 smoothstep 放宽 head 上限做过渡。
    pub lid_core: f32,
    /// 眼睑过渡带（`lid_core..eye_outer`）允许残留的 head 权重上限。
    pub lid_head_cap: f32,
}

impl Default for RebuildOptions {
    fn default() -> Self {
        Self {
            head_max: 0.30,
            band: (0.01, 0.30),
            radius_scale: 0.7,
            radius_min: 0.012,
            radius_max: 0.035,
            smooth_rounds: 8,
            single_cap: 0.85,
            min_bone_verts: 8,
            gate_radius: 0.26,
            shell_fade: 0.028,
            seed_cutoff: 0.060,
            segment_ratio: 0.75,
            neighbor_samples: 12,
            keep_body: 2,
            contrast: 1.0,
            eye_core: 0.018,
            eye_fade: 0.028,
            eye_outer: 0.042,
            lid_core: 0.030,
            lid_head_cap: 0.12,
        }
    }
}

impl RebuildOptions {
    /// 解析 CLI 的 `--band low:high`，非法输入返回 `None`（由调用方报错退出）。
    pub fn parse_band(spec: &str) -> Option<(f32, f32)> {
        let (a, b) = spec.split_once(':')?;
        let low = a.trim().parse::<f32>().ok()?;
        let high = b.trim().parse::<f32>().ok()?;
        if !low.is_finite() || !high.is_finite() || low <= 0.0 || low >= high || high >= 1.0 {
            return None;
        }
        Some((low, high))
    }
}

/// 重建体检数字（ROI 口径的正式验收走 `tools/face_measure.py`，这里给同源摘要便于 CLI 直读）。
#[derive(Clone, Debug, Default)]
pub struct RebuildStats {
    pub vertices: usize,
    pub gate_inside: usize,
    pub gate_outside: usize,
    /// 落在面壳/闸门软边界带（降权系数 < 1）内的顶点数。
    pub fade_vertices: usize,
    /// 骨段核直接命中的顶点数（不含种子）。
    pub kernel_vertices: usize,
    /// 扩展种子顶点数。
    pub seed_vertices: usize,
    /// 至少受 1 根面骨影响的顶点数（闸门内）。
    pub covered: usize,
    /// 每根面骨影响的顶点数（闸门内，量化后 ≥ 1/255）。
    pub per_bone: Vec<(String, usize)>,
    pub head_median: f32,
    pub head_p90: f32,
    pub max_single: f32,
    /// 单骨权重 ≥ `single_cap` 的顶点占比。
    pub strong_share: f32,
    /// 主骨权重落在 (0.05, 0.95) 的顶点占比 —— 过渡带是否有真实样本。
    pub band_share: f32,
    /// 主骨权重落在 `band` 区间内的顶点占比。
    pub band_low_share: f32,
    pub zone_counts: Vec<(String, usize)>,
    pub allow_counts: Vec<(String, usize)>,
    pub smooth_rounds: usize,
    /// 没进分区词典的面骨名（空 = 23 根全覆盖）。
    pub unmapped_bones: Vec<String>,
    /// 每骨 ≥ `min_bone_verts` 的保底轮数（0 = 一次都没用到保底）。
    pub guarantee_rounds: usize,
    /// 平滑后靠"独占最近可用骨"救援回来的顶点数（0 = 平滑没把种子抹平）。
    pub rescued: usize,
    /// §6.5 眼球刚性化后眼骨独占 1.0（`face_total` = 1）的顶点数 —— `eye_spacing`
    /// 骨驱动时这批顶点与眼球同步位移，是"调得动眼距"的直接依据。
    pub eye_rigid_vertices: usize,
    /// §6.5 被眼骨刚性过渡 / 影响半径收窄改动过权重的顶点数。
    pub eye_taper_vertices: usize,
    /// §6.5b 眼睑刚性化（眼睑顶点 head 归零、按 `face_total` = 1 输出）的顶点数 ——
    /// 这批顶点与眼球同步位移，是"眼距拉动时眼皮不脱层"的直接依据。
    pub lid_rigid_vertices: usize,
    /// §6.5b 清掉跨侧（对侧 `face_eye_*` / `face_lid_*`）眼系权重的顶点数。
    pub lid_cross_cleared: usize,
    /// §6.5b 眼睑权重弥散到 `≥ eye_outer` 而被整段清掉的顶点数。
    pub lid_far_cleared: usize,
    /// ROI（`|x|<0.078`、`1.60≤y≤1.85`、`z≥+0.02`，同 `tools/face_measure.py`）内顶点数。
    pub roi_vertices: usize,
    /// ROI 内至少受 1 根面骨影响的顶点数（验收线：占 ROI ≥98%）。
    pub roi_covered: usize,
    /// ROI 内的净面部核心：受面骨影响且主骨不是耳 / 舌（验收线 ≥450）。
    pub roi_net_core: usize,
    /// ROI 内各面区顶点数。
    pub roi_zone_counts: Vec<(String, usize)>,
    /// ROI 内主骨权重落在 (0.05, 0.95) 的占比（验收线 ≥40%）。
    pub roi_band_share: f32,
    /// ROI 内主骨权重 ≥ `single_cap` 的占比。
    pub roi_strong_share: f32,
    /// ROI 内主骨权重 ≥ 0.85 的顶点数（验收线 ≥100）。
    pub roi_strong85: usize,
    /// ROI 内 head 权重中位（验收线 ≤0.30）。
    pub roi_head_median: f32,
}

/// 分区权重重建结果。
///
/// `face.weights` 是**面骨内归一**（Σ=1）的权重，直接喂 [`bake_arkit_morphs`]，
/// 因此 head 再分配不会改变 morph 幅度；`face_total` 是面部在最终蒙皮里的真实占比，
/// 合并身体权重必须用它（[`merge_weights_scaled`]），不能在合并阶段重新猜。
#[derive(Clone, Debug)]
pub struct PartitionedWeights {
    pub face: FaceWeights,
    pub face_total: Vec<f32>,
    pub stats: RebuildStats,
    pub kernels: Vec<SegmentKernel>,
    /// 头骨索引：单根面骨独占的顶点要用它兜底 `1 − cap`，否则合并归一化会把
    /// 0.85 顶回 1.0（u8 落盘即 255/255，破单骨上限）。
    pub head: BoneIndex,
}

impl PartitionedWeights {
    /// 合并出最终蒙皮权重（闸门外 / 未覆盖顶点逐字节保留原值）。
    pub fn merge(&self, original: &[SkinWeights], keep_body: usize) -> Vec<SkinWeights> {
        self.merge_capped(original, keep_body, 1.0)
    }

    /// 合并并回收单骨上限：`cap < 1` 时把超限的主骨权重让给本行最小骨（见
    /// [`enforce_single_cap`]）。调用方必须走 `RebuildOptions::single_cap` 才能拿到
    /// "单骨 ≤ 0.85"的落盘结果，`merge` 本身不做二次夹取。
    pub fn merge_capped(
        &self,
        original: &[SkinWeights],
        keep_body: usize,
        cap: f32,
    ) -> Vec<SkinWeights> {
        let face_bones: Vec<BoneIndex> = self.kernels.iter().map(|k| k.bone).collect();
        let mut merged = merge_weights_scaled(
            original,
            &self.face,
            &self.face_total,
            &face_bones,
            keep_body,
        );
        enforce_single_cap(&mut merged, &self.face_total, &face_bones, cap);
        let eye_bones: std::collections::HashSet<BoneIndex> = self
            .kernels
            .iter()
            .filter(|k| k.name.starts_with("face_eye") || k.name.starts_with("face_lid"))
            .map(|k| k.bone)
            .collect();
        backfill_head_for_single_face_row(
            &mut merged,
            &self.face_total,
            &face_bones,
            &eye_bones,
            cap,
            self.head,
        );
        merged
    }
}

/// 面骨权重落盘回执。
#[derive(Debug, Clone, Default)]
pub struct FaceWeightReport {
    /// 面骨命中的顶点数（合并后真正带面骨权重的顶点）。
    pub touched: usize,
    /// 参与重建的顶点总数。
    pub total: usize,
    /// 被至少 1 个顶点引用的面骨数。
    pub bones_used: usize,
    /// 面骨总数。
    pub bones: usize,
    /// 一根顶点都没绑上的面骨名（保底失败时非空，给调用方报错用）。
    pub dead_bones: Vec<String>,
}

impl FaceWeightReport {
    pub fn blocked(&self) -> bool {
        self.touched == 0
    }
    pub fn coverage(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            self.touched as f32 / self.total as f32
        }
    }
}

/// 从**现有**蒙皮统计面骨权重回执；一根顶点都没绑时返回 `None`（调用方需要现算）。
fn face_weight_report_from(mesh: &MeshLod, face_bones: &[BoneIndex]) -> Option<FaceWeightReport> {
    let mut used = vec![false; face_bones.len()];
    let mut touched = 0usize;
    for w in &mesh.weights {
        let mut hit = false;
        for inf in w.iter() {
            if inf.weight <= 1e-4 {
                continue;
            }
            if let Some(slot) = face_bones.iter().position(|b| *b == inf.bone) {
                used[slot] = true;
                hit = true;
            }
        }
        if hit {
            touched += 1;
        }
    }
    if touched == 0 {
        return None;
    }
    Some(FaceWeightReport {
        touched,
        total: mesh.vertex_count(),
        bones_used: used.iter().filter(|u| **u).count(),
        bones: face_bones.len(),
        // 这份资产是别人补好的，缺哪根不再归因到本次调用，留给 `nh export` 的统计去说。
        dead_bones: Vec::new(),
    })
}

/// 唇部权重刚性化参数（`install_lip_weights` 用）。
///
/// 为什么需要它：`rebuild_face_weights` 的核半径由「最近邻面骨距离 × 0.7」自动定，
/// 唇周三对骨（`face_lip_upper/lower/corner`）间距只有 10~15mm，核半径被压到 12mm 下限后
/// 再经 Laplacian 平滑，**下唇红唇外表面**的主骨变成了 `face_lip_corner_*`（嘴角）与
/// `face_jaw`，`face_lip_lower_*` 在这些顶点上的平均权重只有 0.12。于是「下唇厚度 / 唇线
/// 弧度 / 唇珠凸度」拖到极值，1.6mm 骨位移只落在下唇下方被遮住的软组织带上，屏幕上
/// 0 像素变化 —— 死滑杆。与 `eye_core / lid_core` 同一类问题、同一套解法：把该骨在解剖
/// 核心区提纯。
///
/// 与眼部的两点差别：
/// 1. 不按「主骨」筛，只按位置筛 —— 下唇表面顶点主骨是嘴角骨，按主骨筛会把要救的顶点全排除。
/// 2. 不能用球半径 —— 下唇骨点埋在口腔侧，到红唇表面有 20~35mm，球半径要么盖不到表面、
///    要么把下颌一起吞进来。改用「以左右下唇骨为原点、以嘴角连线为横向、以唇→脸根为前向」
///    的解剖盒：横向半幅 3.6cm（唇宽 + 嘴角过渡）、纵向半高 3cm（上下唇带）、
///    前向只取骨点前方 1~4.5cm（红唇外表面；口内壁在 0 附近，提纯它等于白改）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LipWeightOptions {
    /// 横向半幅（米，沿嘴角连线）：真人唇宽约 5cm，取半幅 3cm 留出嘴角过渡。
    pub half_width: f32,
    /// 纵向半幅（米，垂直于嘴角连线）：覆盖上下唇红 + 少量唇周皮肤。
    pub half_height: f32,
    /// 纵向满额核心半高（米）：核心内直提 `target`，`..half_height` 之间 smoothstep 衰减。
    pub core_height: f32,
    /// 前向起点（米）：只取骨点**前方**的皮肤。口内壁 / 唇缝内侧在这一轴上是 0 附近，
    /// 提纯它们等于白改 —— 闭着嘴时它们被上唇挡着，一个像素都画不出来。
    pub front_min: f32,
    /// 前向终点（米）：红唇表面在下唇骨前方 1~2cm，取 4.5cm 兜住厚唇。
    pub front_depth: f32,
    /// 核心区目标权重（与 `RebuildOptions::single_cap` 同口径 0.85：留 15% 给嘴角 / 下颌过渡，
    /// 提到 1.0 会让唇红与唇周皮肤之间出现硬边）。
    pub target: f32,
}

impl Default for LipWeightOptions {
    fn default() -> Self {
        Self {
            half_width: 0.036,
            half_height: 0.036,
            core_height: 0.020,
            front_min: 0.008,
            front_depth: 0.045,
            target: 0.92,
        }
    }
}

/// `install_lip_weights` 的回执：提纯了多少顶点、平均提到多高。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LipWeightReport {
    /// 落在唇部解剖盒内的顶点数（含没提升的）。
    pub candidates: usize,
    /// 权重真被提高的顶点数。
    pub raised: usize,
    /// 被提升顶点在下唇骨上的平均权重：提纯前 / 提纯后。
    pub mean_before: f32,
    pub mean_after: f32,
}

/// 把 `face_lip_lower_*` 在红唇区的权重提到 `target`。
///
/// 幂等：只做「提高到目标值」，从不降低，重复调用结果不变。改写后按 4 影响重新归一，
/// 其它骨（嘴角 / 下颌 / head）按比例让出份额，**不改变顶点权重总和**。
/// 只改权重值不动骨集合；`install_face_weights` 在同一处重建了 section 的 bone_map。
pub fn install_lip_weights(
    mesh: &mut MeshLod,
    skeleton: &Skeleton,
    rig: &FaceRig,
    opts: LipWeightOptions,
) -> LipWeightReport {
    let mut report = LipWeightReport::default();
    let (Some(left), Some(right)) = (
        rig.binding("face_lip_lower_l"),
        rig.binding("face_lip_lower_r"),
    ) else {
        return report;
    };
    let l_pos = skeleton.rest_global_of(left.bone).translation;
    let r_pos = skeleton.rest_global_of(right.bone).translation;
    let mid = (l_pos + r_pos) * 0.5;
    let face_root = skeleton.rest_global_of(rig.face_root).translation;
    // 横向 = 左骨 → 右骨；前向 = 唇中点 → 脸根的反向（唇在脸根前方）。
    let mut right_axis = (r_pos - l_pos).normalize_or_zero();
    if right_axis.length() < 1e-4 {
        right_axis = Vec3::X;
    }
    let mut front_axis = (mid - face_root).normalize_or_zero();
    if front_axis.length() < 1e-4 {
        front_axis = Vec3::Z;
    }
    let up_axis = right_axis.cross(front_axis).normalize_or_zero();
    if up_axis.length() < 1e-4 || mesh.weights.is_empty() || opts.target <= 0.0 {
        return report;
    }
    let half_h = opts.half_height.max(opts.core_height + 1e-4);
    let mut sum_before = 0.0f32;
    let mut sum_after = 0.0f32;
    for (vertex, weights) in mesh.vertices.iter().zip(mesh.weights.iter_mut()) {
        // 分侧：横向分量偏向哪半就用哪根骨（中线 ±5mm 内两侧都算，取更近的）
        let lat_total = (vertex.position - mid).dot(right_axis);
        let (bone, pos, side) = if lat_total >= 0.0 {
            (right.bone, r_pos, 1.0f32)
        } else {
            (left.bone, l_pos, -1.0f32)
        };
        let d = vertex.position - pos;
        let lat = d.dot(right_axis) * side; // 该侧内侧为正
        let fwd = d.dot(front_axis);
        let vert = d.dot(up_axis);
        if lat > opts.half_width || vert.abs() > half_h {
            continue;
        }
        if fwd < opts.front_min || fwd > opts.front_depth {
            continue;
        }
        report.candidates += 1;
        let t = if vert.abs() <= opts.core_height {
            1.0
        } else {
            let x = ((vert.abs() - opts.core_height) / (half_h - opts.core_height)).clamp(0.0, 1.0);
            1.0 - x * x * (3.0 - 2.0 * x)
        };
        let want = opts.target * t;
        let current = weights
            .iter()
            .find(|inf| inf.bone == bone)
            .map(|inf| inf.weight)
            .unwrap_or(0.0);
        if want <= current + 1e-3 {
            continue;
        }
        let rest_scale = if current >= 1.0 {
            0.0
        } else {
            (1.0 - want) / (1.0 - current)
        };
        let mut pairs: Vec<(BoneIndex, f32)> = Vec::with_capacity(4);
        let mut has_target = false;
        for inf in weights.iter() {
            if inf.weight <= 1e-4 {
                continue;
            }
            if inf.bone == bone {
                pairs.push((bone, want));
                has_target = true;
            } else {
                pairs.push((inf.bone, inf.weight * rest_scale));
            }
        }
        if !has_target {
            pairs.push((bone, want));
        }
        *weights = SkinWeights::from_pairs(&pairs);
        report.raised += 1;
        sum_before += current;
        sum_after += weights
            .iter()
            .find(|inf| inf.bone == bone)
            .map(|inf| inf.weight)
            .unwrap_or(0.0);
    }
    if report.raised > 0 {
        report.mean_before = sum_before / report.raised as f32;
        report.mean_after = sum_after / report.raised as f32;
    }
    report
}

/// 给网格**就地**补 `face_*` 顶点权重，并重建各 section 的 bone_map。
///
/// 这是"装了面骨不等于脸能动"的唯一收口：`FaceRig::install` 只往骨架里挂 23 根骨，
/// 一根顶点都不绑，任何骨驱动参数（下颌 / 眼睑 / 唇厚…）拖了都不会变。凡是要让面骨
/// 真正生效的地方（`nh export --create-face`、GUI 载入预览）都必须过这里。
///
/// 幂等：已带面骨权重的顶点会先被 [`rebuild_face_weights`] 重算、合并时剥离旧面骨影响，
/// 因此重复调用不会叠权重，也不会让身体蒙皮逐轮降质。
pub fn install_face_weights(
    mesh: &mut MeshLod,
    skeleton: &Skeleton,
    rig: &FaceRig,
) -> FaceWeightReport {
    let total = mesh.vertex_count();
    if rig.bindings.is_empty() || total == 0 {
        return FaceWeightReport {
            bones: rig.bindings.len(),
            total,
            ..Default::default()
        };
    }
    let face_bone_set: Vec<BoneIndex> = rig.bindings.iter().map(|b| b.bone).collect();
    // 已有面骨权重就别重算：`rebuild_face_weights` 是 66114 顶点 × 23 骨的距离场 + 多轮平滑，
    // 实测约 1 s。GUI 每次载入都跑一遍会把「打开面板」拖慢一倍，而已经补过权重的资产
    // （`_rigged.glb` / `_face.glb`）重算结果与现值等价。这里只统计，不改数据。
    if let Some(existing) = face_weight_report_from(mesh, &face_bone_set) {
        // 权重是别人（或旧版本）烘好的，不再重算；但唇红核心区的提纯必须补上 ——
        // 否则 `_facefix.glb` 这类增量资产永远停在「下唇骨平均权重 0.17」的死滑杆状态。
        let lip = install_lip_weights(mesh, skeleton, rig, LipWeightOptions::default());
        if lip.raised > 0 {
            for section in &mut mesh.sections {
                section.rebuild_bone_map(&mesh.weights);
            }
        }
        return existing;
    }
    let opts = RebuildOptions::default();
    let partitioned = rebuild_face_weights(mesh, skeleton, rig, &mesh.weights, &opts);
    let merged = partitioned.merge_capped(&mesh.weights, opts.keep_body, opts.single_cap);
    let face_bones: Vec<BoneIndex> = partitioned.kernels.iter().map(|k| k.bone).collect();

    let touched = merged
        .iter()
        .filter(|w| {
            w.iter()
                .any(|inf| face_bones.contains(&inf.bone) && inf.weight > 1e-4)
        })
        .count();
    let mut used = vec![false; face_bones.len()];
    for w in &merged {
        for inf in w.iter() {
            if inf.weight <= 1e-4 {
                continue;
            }
            if let Some(slot) = face_bones.iter().position(|b| *b == inf.bone) {
                used[slot] = true;
            }
        }
    }
    let dead_bones: Vec<String> = partitioned
        .kernels
        .iter()
        .enumerate()
        .filter(|(i, _)| !used[*i])
        .map(|(_, k)| k.name.clone())
        .collect();

    mesh.weights = merged;
    let _lip = install_lip_weights(mesh, skeleton, rig, LipWeightOptions::default());
    let weights = &mesh.weights;
    for section in &mut mesh.sections {
        section.rebuild_bone_map(weights);
    }
    FaceWeightReport {
        touched,
        total,
        bones_used: used.iter().filter(|u| **u).count(),
        bones: face_bones.len(),
        dead_bones,
    }
}

/// **强制**重建面部权重：不因「已经存在部分面骨权重」而跳过。
///
/// [`install_face_weights`] 见到已有面骨权重就只补唇部（66114 顶点 × 23 骨的重算是 1s 级
/// 开销，GUI 每次载入都跑会拖慢打开）。但 Tifa 这类资产只有**眼球**绑了 `face_eye_*`：
/// 旧逻辑会把它误判成「已经补过」，于是牙齿/口腔/脸皮永远不跟 `face_jaw` 等面骨走，
/// 头一动牙齿就从嘴唇里穿出来。需要按下颌/面骨重建时必须走本函数。
///
/// 除「必定重算」外，合并、单骨上限、唇部提纯、`bone_map` 重建都与
/// [`install_face_weights`] 完全同口径。
pub fn reweight_face(mesh: &mut MeshLod, skeleton: &Skeleton, rig: &FaceRig) -> FaceWeightReport {
    let total = mesh.vertex_count();
    if rig.bindings.is_empty() || total == 0 {
        return FaceWeightReport {
            bones: rig.bindings.len(),
            total,
            ..Default::default()
        };
    }
    let opts = RebuildOptions::default();
    let partitioned = rebuild_face_weights(mesh, skeleton, rig, &mesh.weights, &opts);
    let merged = partitioned.merge_capped(&mesh.weights, opts.keep_body, opts.single_cap);
    let face_bones: Vec<BoneIndex> = partitioned.kernels.iter().map(|k| k.bone).collect();

    let touched = merged
        .iter()
        .filter(|w| {
            w.iter()
                .any(|inf| face_bones.contains(&inf.bone) && inf.weight > 1e-4)
        })
        .count();
    let mut used = vec![false; face_bones.len()];
    for w in &merged {
        for inf in w.iter() {
            if inf.weight <= 1e-4 {
                continue;
            }
            if let Some(slot) = face_bones.iter().position(|b| *b == inf.bone) {
                used[slot] = true;
            }
        }
    }
    let dead_bones: Vec<String> = partitioned
        .kernels
        .iter()
        .enumerate()
        .filter(|(i, _)| !used[*i])
        .map(|(_, k)| k.name.clone())
        .collect();

    mesh.weights = merged;
    let _lip = install_lip_weights(mesh, skeleton, rig, LipWeightOptions::default());
    let weights = &mesh.weights;
    for section in &mut mesh.sections {
        section.rebuild_bone_map(weights);
    }
    FaceWeightReport {
        touched,
        total,
        bones_used: used.iter().filter(|u| **u).count(),
        bones: face_bones.len(),
        dead_bones,
    }
}

/// 剪除本资产上**零覆盖**的面骨（权重烘焙后一根顶点都没绑上的那些）。
///
/// 背景：`FACE_BONES` 是跨资产的标准表，其中 `face_tongue_01/02` 需要一个真有口腔几何的
/// 头部资产才可能绑上顶点。旧实现把它们老实列进 `dead_bones` 回执就结束，交付物里仍留着
/// 两根永远拖不动的骨：GLB 多两根空 joint、捏脸面板多两项死参数、"23 根面骨全命中"这个
/// 数字对这份资产从来就是假的。
///
/// 这里做的是**资产级**剪除：从骨架删骨 → 按「旧→新」映射重排全部蒙皮权重索引 →
/// 同步 `rig`（bindings / head / face_root / anchor）。**绝不退回"就近保底绑骨"**：
/// 保底会把舌头骨按空间距离绑到脸上，拖一下脸就抽，且是"假满命中"的来源。
///
/// 只剪"整棵子树都零覆盖"的骨：万一某根死骨有活着的子骨（例如只删舌头第一节却留着第二节），
/// 删父会让子骨挂空，这种情况保留该骨并继续如实报告。
pub fn prune_dead_face_bones(
    mesh: &mut MeshLod,
    skeleton: &mut Skeleton,
    rig: &mut FaceRig,
) -> nh_core::Result<Vec<String>> {
    if rig.bindings.is_empty() || mesh.weights.is_empty() {
        return Ok(Vec::new());
    }

    // ---- 1. 逐面骨统计覆盖顶点数
    let mut used = vec![false; rig.bindings.len()];
    for w in &mesh.weights {
        for inf in w.iter() {
            if inf.weight <= 1e-4 {
                continue;
            }
            if let Some(slot) = rig.bindings.iter().position(|b| b.bone == inf.bone) {
                used[slot] = true;
            }
        }
    }
    let mut dead: Vec<(usize, BoneIndex)> = rig
        .bindings
        .iter()
        .enumerate()
        .filter(|(i, _)| !used[*i])
        .map(|(i, b)| (i, b.bone))
        .collect();
    if dead.is_empty() {
        return Ok(Vec::new());
    }

    // ---- 2. 只留「整棵子树都在死亡集合里」的骨，避免删掉父骨让活着的子骨挂空
    let alive: std::collections::HashSet<BoneIndex> = rig
        .bindings
        .iter()
        .enumerate()
        .filter(|(i, _)| used[*i])
        .map(|(_, b)| b.bone)
        .collect();
    let children: std::collections::HashMap<BoneIndex, Vec<BoneIndex>> = {
        let mut m: std::collections::HashMap<BoneIndex, Vec<BoneIndex>> =
            std::collections::HashMap::new();
        for (i, b) in skeleton.bones().iter().enumerate() {
            if let Some(p) = b.parent {
                m.entry(p).or_default().push(i as BoneIndex);
            }
        }
        m
    };
    dead.retain(|(_, bone)| {
        let mut stack = vec![*bone];
        let mut ok = true;
        while let Some(b) = stack.pop() {
            if alive.contains(&b) {
                ok = false;
                break;
            }
            if let Some(cs) = children.get(&b) {
                stack.extend(cs.iter().copied());
            }
        }
        ok
    });
    if dead.is_empty() {
        return Ok(Vec::new());
    }

    let names: Vec<String> = dead
        .iter()
        .map(|(i, _)| rig.bindings[*i].name.clone())
        .collect();
    let targets: Vec<BoneIndex> = dead.iter().map(|(_, b)| *b).collect();

    // ---- 3. 删骨 + 重排权重索引
    let map = skeleton.remove_bones(&targets)?;
    let mut dropped_any = false;
    for w in mesh.weights.iter_mut() {
        dropped_any |= w.remap_bones(&map);
    }
    if dropped_any {
        let weights = &mesh.weights;
        for section in &mut mesh.sections {
            section.rebuild_bone_map(weights);
        }
    }

    // ---- 4. 同步 rig（索引全部按映射前移）
    let remap = |b: BoneIndex| -> BoneIndex { map.get(b as usize).copied().flatten().unwrap_or(0) };
    rig.bindings.retain(|b| !targets.contains(&b.bone));
    for b in rig.bindings.iter_mut() {
        b.bone = remap(b.bone);
    }
    rig.head = remap(rig.head);
    rig.face_root = remap(rig.face_root);
    if let Some(a) = rig.anchor.as_mut() {
        a.bone = remap(a.bone);
    }
    for n in &names {
        if !rig.pruned.iter().any(|p| p.eq_ignore_ascii_case(n)) {
            rig.pruned.push(n.clone());
        }
    }
    Ok(names)
}

/// 点 → 骨段的距离。
fn segment_distance(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 <= 1e-12 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

fn median(mut values: Vec<f32>) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    values[values.len() / 2]
}

fn percentile(mut values: Vec<f32>, p: f32) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((values.len() - 1) as f32 * p.clamp(0.0, 1.0)).round() as usize;
    values[idx.min(values.len() - 1)]
}

/// 单骨上限：主骨超过 `cap` 时把超出部分按比例还给其余面骨，保持 Σw 不变。
///
/// 正是这一步把"中位 0.667 的糊面权重"变成"0.85 的强绑定 + 真实过渡带"：
/// 主骨被夹到 0.85，剩下的 0.15 摊给邻近骨，顶点与顶点之间的差异因此保留下来。
fn cap_dominant(row: &mut [f32], cap: f32) {
    if !cap.is_finite() || cap <= 0.0 || cap >= 1.0 {
        return;
    }
    for _ in 0..8 {
        let mut max_i = 0usize;
        let mut max_w = f32::MIN;
        let mut total = 0.0f32;
        for (k, v) in row.iter().enumerate() {
            total += *v;
            if *v > max_w {
                max_w = *v;
                max_i = k;
            }
        }
        if max_w <= cap + 1e-6 {
            return;
        }
        let others = total - max_w;
        if others <= 1e-6 {
            // 孤立顶点（其余骨全被 mask 挡掉）：无法再分配，保留独占
            row[max_i] = total;
            return;
        }
        let scale = (total - cap) / others;
        for (k, v) in row.iter_mut().enumerate() {
            if k != max_i {
                *v *= scale;
            }
        }
        row[max_i] = cap;
    }
}

/// 构造骨段核：方向取"闸门内最近 N 个顶点"的均值方向，长度取父子骨间距的 0.75 倍。
pub fn build_segment_kernels(
    mesh: &MeshLod,
    skeleton: &Skeleton,
    rig: &FaceRig,
    opts: &RebuildOptions,
) -> Vec<SegmentKernel> {
    let head_origin = skeleton.rest_global_of(rig.head).translation;
    let raw: Vec<(BoneIndex, String, Vec3)> = rig
        .bindings
        .iter()
        .map(|b| {
            (
                b.bone,
                b.name.clone(),
                skeleton.rest_global_of(b.bone).translation,
            )
        })
        .collect();
    // 面骨就在皮肤下面：取它最近的一批顶点，方向就等于"骨头指向它负责的那块皮肤"。
    let pool: Vec<Vec3> = mesh
        .vertices
        .iter()
        .filter(|v| (v.position - head_origin).length() <= opts.gate_radius)
        .map(|v| v.position)
        .collect();

    let mut out = Vec::with_capacity(raw.len());
    for (i, (bone, name, pos)) in raw.iter().enumerate() {
        let nearest = raw
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, (_, _, p))| pos.distance(*p))
            .fold(f32::MAX, f32::min);
        let mut cand: Vec<(f32, usize)> = pool
            .iter()
            .enumerate()
            .map(|(k, p)| (pos.distance(*p), k))
            .collect();
        cand.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let take = opts.neighbor_samples.min(cand.len());
        let mut dir = Vec3::ZERO;
        for (_, k) in cand.iter().take(take) {
            dir += pool[*k] - *pos;
        }
        let dir = if dir.length() > 1e-6 {
            dir.normalize()
        } else {
            Vec3::ZERO
        };
        let parent_len = skeleton
            .bones()
            .get(*bone as usize)
            .and_then(|b| b.parent)
            .map(|p| pos.distance(skeleton.rest_global_of(p).translation))
            .unwrap_or(0.0);
        let zone = zone_of_bone(name).unwrap_or(FaceZone::Root);
        // 长骨（face_jaw / face_cheek）按 0.75 倍父子间距会拉到 50mm+，
        // 越区吃顶点的根因之一；这里按面区夹一次长度上限。
        let length = (opts.segment_ratio * parent_len).min(segment_cap(zone));
        // 深度：该骨到最近皮肤的实测距离（最近 5 个闸门内顶点的均值）。
        let depth = if cand.is_empty() {
            0.0
        } else {
            let take = 5.min(cand.len());
            cand.iter().take(take).map(|(d, _)| *d).sum::<f32>() / take as f32
        };
        let radius = (opts.radius_scale * nearest).clamp(opts.radius_min, opts.radius_max);
        out.push(SegmentKernel {
            bone: *bone,
            name: name.clone(),
            zone,
            start: *pos,
            end: *pos + dir * length,
            radius,
            nearest,
            length,
            depth,
            patch: patch_radius(zone),
        });
    }
    out
}

/// P3-1 分区面骨权重重建主入口。
///
/// `original` 用来取每个顶点的身体/头部基线权重（面部之外的部分按比例让位）。
/// 返回的 `face.weights` 与 `MeshLod::vertices` 一一对应，`face_total` 同步。
pub fn rebuild_face_weights(
    mesh: &MeshLod,
    skeleton: &Skeleton,
    rig: &FaceRig,
    original: &[SkinWeights],
    opts: &RebuildOptions,
) -> PartitionedWeights {
    let kernels = build_segment_kernels(mesh, skeleton, rig, opts);
    let nb = kernels.len();
    let nv = mesh.vertex_count();
    let head_origin = skeleton.rest_global_of(rig.head).translation;

    // ---- 1. 头部闸门：闸门外顶点完全不参与，输出权重点byte不变 ----
    let gate: Vec<bool> = mesh
        .vertices
        .iter()
        .map(|v| (v.position - head_origin).length() <= opts.gate_radius)
        .collect();
    let gate_inside = gate.iter().filter(|g| **g).count();

    // ---- 1.5 解剖锚点 + 面壳：脖子 / 后脑 / 侧颅不参与面骨权重 ----
    //
    // 闸门只按 `|p − head_origin| ≤ 0.26` 圈球，球内还混着后脑勺与颈侧。首轮这些顶点被
    // 耳骨（半径 35mm）与颌骨（骨段 50mm+）吃掉，面区分布才出"唇区 76%"。面壳用实测
    // 骨位推出（颞部外缘 / 颏下界 / 额上界 / 耳后界），把参与集合收敛到真正的脸上：
    let anchors = AnatomyAnchors::from_bones(kernels.iter().map(|k| (k.name.as_str(), k.start)));
    let face_shell: Vec<bool> = match &anchors {
        Some(a) => mesh
            .vertices
            .iter()
            .map(|v| a.in_shell(v.position))
            .collect(),
        None => vec![true; nv],
    };
    let use_v: Vec<bool> = (0..nv).map(|v| gate[v] && face_shell[v]).collect();

    // ---- 1.6 软边界：面壳 / 闸门边界的连续降权系数 ----
    //
    // 布尔面壳只保证"壳外不吃面骨"，壳内权重立刻跳到核值，边界仍是台阶。这里把面骨
    // 总和对四个壳面 + 闸门球各乘一条 `shell_fade` 宽的 smoothstep，边界处连续归 0。
    let fade: Vec<f32> = (0..nv)
        .map(|v| {
            if !use_v[v] {
                return 0.0;
            }
            let p = mesh.vertices[v].position;
            let shell = match &anchors {
                Some(a) => a.fade_at(p, opts.shell_fade),
                None => 1.0,
            };
            let margin = opts.gate_radius - (p - head_origin).length();
            let t = (margin / opts.shell_fade.max(1e-4)).clamp(0.0, 1.0);
            shell * (t * t * (3.0 - 2.0 * t))
        })
        .collect();
    let fade_vertices = fade.iter().filter(|f| **f < 0.999).count();

    // ---- 2. 骨段距离场 ----
    let mut dist = vec![vec![f32::MAX; nb]; nv];
    for v in 0..nv {
        if !use_v[v] {
            continue;
        }
        let p = mesh.vertices[v].position;
        for (k, kern) in kernels.iter().enumerate() {
            dist[v][k] = segment_distance(p, kern.start, kern.end);
        }
    }

    // ---- 3. 分区归属 + mask（每顶点只允许本区 + 相邻 1 区）----
    let mut vertex_zone = vec![FaceZone::Root; nv];
    for v in 0..nv {
        if !use_v[v] {
            continue;
        }
        let p = mesh.vertices[v].position;
        vertex_zone[v] = match &anchors {
            Some(a) => a.classify(p),
            None => {
                let mut best = f32::MAX;
                let mut zone = FaceZone::Root;
                for z in FaceZone::EXPRESSION {
                    let mut zone_best = f32::MAX;
                    for (k, kern) in kernels.iter().enumerate() {
                        if kern.zone != z {
                            continue;
                        }
                        // 用绝对距离而不是 d/r：`face_ear_*` 的半径是 35mm，按归一化距离比较会把
                        // 大半个后脑勺判成"耳区"，嘴/鼻区顶点被连带剥夺骨候选。
                        let q = dist[v][k];
                        if q < zone_best {
                            zone_best = q;
                        }
                    }
                    if zone_best < best {
                        best = zone_best;
                        zone = z;
                    }
                }
                zone
            }
        };
    }
    let names: Vec<String> = kernels.iter().map(|k| k.name.clone()).collect();
    let mask = PartitionMask::new(&names, vertex_zone.clone());
    // 骨候选判定：分区邻接 mask + 解剖守卫（耳只吃侧颅、舌只吃口腔盒）。
    let allowed = |v: usize, k: usize| -> bool {
        if !use_v[v] {
            return false;
        }
        match &anchors {
            Some(a) => a.allows_at(vertex_zone[v], kernels[k].zone, mesh.vertices[v].position),
            None => mask.allows(v, k),
        }
    };

    // ---- 4. 骨段核权重（跨区置 0）+ 扩展种子 ----
    let mut w = vec![vec![0.0f32; nb]; nv];
    let mut strength = vec![0.0f32; nv];
    let mut kernel_vertices = 0usize;
    let mut seed_vertices = 0usize;
    for v in 0..nv {
        if !use_v[v] {
            continue;
        }
        let mut sum = 0.0f32;
        for (k, kern) in kernels.iter().enumerate() {
            if !allowed(v, k) {
                continue;
            }
            let d = dist[v][k];
            if d >= kern.radius {
                continue;
            }
            // 深度补偿核：s = 1 − |d − depth| / patch，w = s²(3 − 2s)。
            //
            // 首轮核是 `1 − d/r`，等价于"离骨越近权越大"：长骨（骨段 50mm+）铺到哪儿
            // 权就高到哪儿，唇区因此吃掉 76% 头顶点。改成"离骨深度偏差"后，权重只认
            // 皮肤厚度，长骨无法靠长度越区。
            let s = 1.0 - (d - kern.depth).abs() / kern.patch.max(1e-4);
            if s <= 0.0 {
                continue;
            }
            let wt = s * s * (3.0 - 2.0 * s);
            if wt > 0.0 {
                w[v][k] = wt;
                sum += wt;
            }
        }
        if sum > 0.0 {
            kernel_vertices += 1;
        } else {
            // 核半径只有 12–35mm，盖不住低密度区（下巴底、耳后、口腔内）。
            // 对"允许范围内最近的骨段"尚在 seed_cutoff 内的顶点铺 1mm 种子，
            // 交给 Laplacian 长成真实权重 —— 否则这些顶点会被丢回 head，ROI 覆盖永远上不去。
            let mut best = (f32::MAX, usize::MAX);
            for (k, _) in kernels.iter().enumerate() {
                if !allowed(v, k) {
                    continue;
                }
                if dist[v][k] < best.0 {
                    best = (dist[v][k], k);
                }
            }
            if best.1 != usize::MAX && best.0 < opts.seed_cutoff {
                w[v][best.1] = 1e-3;
                sum = 1e-3;
                seed_vertices += 1;
            }
        }
        if sum > 0.0 {
            for x in w[v].iter_mut() {
                *x /= sum;
            }
            strength[v] = sum;
        }
    }

    // ---- 5. 3 轮 Laplacian：w ← 0.5w + 0.5·mean(neighbors)，每轮重归一化 ----
    let mut neighbors: Vec<Vec<u32>> = vec![Vec::new(); nv];
    for section in &mesh.sections {
        for tri in section.indices.as_chunks::<3>().0 {
            for e in 0..3 {
                let a = tri[e] as usize;
                let b = tri[(e + 1) % 3] as usize;
                if a >= nv || b >= nv || a == b {
                    continue;
                }
                if !neighbors[a].contains(&(b as u32)) {
                    neighbors[a].push(b as u32);
                }
                if !neighbors[b].contains(&(a as u32)) {
                    neighbors[b].push(a as u32);
                }
            }
        }
    }
    for _ in 0..opts.smooth_rounds {
        let prev = w.clone();
        for v in 0..nv {
            if !use_v[v] || neighbors[v].is_empty() {
                continue;
            }
            let inv = 1.0 / neighbors[v].len() as f32;
            for k in 0..nb {
                let mut acc = 0.0f32;
                for &u in &neighbors[v] {
                    acc += prev[u as usize][k];
                }
                w[v][k] = 0.5 * prev[v][k] + 0.5 * acc * inv;
            }
            let s: f32 = w[v].iter().sum();
            if s > 1e-6 {
                for x in w[v].iter_mut() {
                    *x /= s;
                }
            }
        }
    }

    // ---- 5.5 平滑后救援：核支撑被平滑稀释到 0 的顶点，独占最近可用骨 ----
    //
    // 种子顶点只有 1mm，8 轮 Laplacian 之后可能被邻域摊成 0（`band` 截断线以下全抹掉），
    // 这些顶点会退回 head、把 ROI 覆盖拉回 500 以下。这里对"平滑后仍无有效权重"的
    // 面壳顶点铺独占权重，交给下一步截断/归一化收敛。
    let mut rescued = 0usize;
    for v in 0..nv {
        if !use_v[v] {
            w[v].iter_mut().for_each(|x| *x = 0.0);
            strength[v] = 0.0;
            continue;
        }
        let sum: f32 = w[v].iter().sum();
        if sum > 1e-6 {
            for x in w[v].iter_mut() {
                *x /= sum;
            }
        }
        let maxv = w[v].iter().copied().fold(0.0f32, f32::max);
        if sum > 1e-6 && maxv >= opts.band.0 {
            strength[v] = maxv;
            continue;
        }
        let mut best = (f32::MAX, usize::MAX);
        for (k, _) in kernels.iter().enumerate() {
            if !allowed(v, k) {
                continue;
            }
            if dist[v][k] < best.0 {
                best = (dist[v][k], k);
            }
        }
        if best.1 == usize::MAX {
            strength[v] = 0.0;
            continue;
        }
        w[v].iter_mut().for_each(|x| *x = 0.0);
        w[v][best.1] = 1.0;
        strength[v] = 1.0;
        rescued += 1;
    }

    // ---- 6. 过渡带截断 + 对比拉伸 + 单骨上限 ----
    let contrast = if opts.contrast.is_finite() && opts.contrast > 0.0 {
        opts.contrast
    } else {
        1.0
    };
    for v in 0..nv {
        if !use_v[v] || strength[v] <= 0.0 {
            continue;
        }
        let mut sum = 0.0f32;
        for wk in w[v].iter_mut() {
            if *wk < opts.band.0 {
                *wk = 0.0;
            }
            sum += *wk;
        }
        if sum <= 1e-6 {
            strength[v] = 0.0;
            continue;
        }
        for x in w[v].iter_mut() {
            *x /= sum;
        }
        if (contrast - 1.0).abs() > 1e-6 {
            let mut acc = 0.0f32;
            for x in w[v].iter_mut() {
                *x = x.powf(contrast);
                acc += *x;
            }
            if acc > 1e-6 {
                for x in w[v].iter_mut() {
                    *x /= acc;
                }
            }
        }
        cap_dominant(&mut w[v], opts.single_cap);
    }

    // ---- 6.5 眼球刚性化 + 眼骨影响半径收窄（eye_spacing 骨驱动手感）----
    //
    // 眼周皮肤对 `face_eye_*` 的权重来自 12mm 核半径 + 8 轮 Laplacian，实测中位 0.44、
    // 峰值 0.85：`eye_spacing` 把眼球每侧推 5.4mm 时，眼周皮肤只走 1.4~2.2mm，皮肤被拉宽、
    // 观感是"眼珠在眶里滑"；同时平滑把眼骨权重铺到 55mm 带宽，位移外溢到眉弓 / 太阳穴 /
    // 上颊。这里在平滑与截断之后、head 再分配之前做两件事：
    //   ① 刚性化：`d ≤ eye_core` 的眼骨主顶点提纯到 1.0，`eye_core..eye_fade` 按 smoothstep；
    //   ② 收窄：`eye_fade..eye_outer` 按 smoothstep 衰减，`≥ eye_outer` 清掉。
    // 提纯只作用于"眼骨已是本顶点主骨"的行 —— 眼睑顶点主骨是 `face_lid_*`、眉弓是
    // `face_brow_*`，把它们的眼骨权重抬到独占会让闭眼与抬眉失效。
    let mut rigid_eye = vec![false; nv];
    let mut eye_rigid_vertices = 0usize;
    let mut eye_taper_vertices = 0usize;
    {
        let eye_kernels: Vec<usize> = (0..nb)
            .filter(|k| kernels[*k].name.starts_with("face_eye"))
            .collect();
        let r_core = opts.eye_core.max(1e-4);
        let r_fade = opts.eye_fade.max(r_core * 1.01 + 1e-4);
        let r_outer = opts.eye_outer.max(r_fade * 1.01 + 1e-4);
        let quantum = 1.0 / 255.0;
        for &k in &eye_kernels {
            for v in 0..nv {
                if !use_v[v] || strength[v] <= 0.0 {
                    continue;
                }
                let d = dist[v][k];
                let wk = w[v][k];
                if d >= r_outer {
                    // 影响半径硬上限：外面那圈眼骨权重清掉，份额还给同排其他面骨
                    // （行内和保持 1，不引入 head）。
                    if wk >= quantum {
                        let rest = 1.0 - wk;
                        if rest > 1e-6 {
                            let scale = 1.0 / rest;
                            for (j, x) in w[v].iter_mut().enumerate() {
                                if j != k {
                                    *x *= scale;
                                }
                            }
                            w[v][k] = 0.0;
                            strength[v] = w[v].iter().copied().fold(0.0f32, f32::max);
                            eye_taper_vertices += 1;
                        }
                    }
                    continue;
                }
                // 眼骨是否已是本顶点主骨（等值时算，避免左右眼交界取不到）。
                let mut dominant = true;
                for (j, val) in w[v].iter().enumerate() {
                    if j != k && *val > wk {
                        dominant = false;
                        break;
                    }
                }
                let lift = if !dominant || wk <= 0.0 {
                    0.0
                } else if d <= r_core {
                    1.0
                } else if d < r_fade {
                    let t = (d - r_core) / (r_fade - r_core);
                    1.0 - t * t * (3.0 - 2.0 * t)
                } else {
                    0.0
                };
                let shrink = if d <= r_fade {
                    1.0
                } else {
                    let u = (d - r_fade) / (r_outer - r_fade);
                    1.0 - u * u * (3.0 - 2.0 * u)
                };
                if lift <= 0.0 && shrink >= 1.0 {
                    continue;
                }
                let keep = wk * shrink;
                let new_eye = keep + (1.0 - keep) * lift;
                let others = 1.0 - wk;
                if others > 1e-6 {
                    let scale = (1.0 - new_eye) / others;
                    for (j, x) in w[v].iter_mut().enumerate() {
                        if j != k {
                            *x *= scale;
                        }
                    }
                } else {
                    for (j, x) in w[v].iter_mut().enumerate() {
                        if j != k {
                            *x = 0.0;
                        }
                    }
                }
                w[v][k] = new_eye;
                strength[v] = w[v].iter().copied().fold(0.0f32, f32::max);
                if new_eye >= 1.0 - 1e-6 {
                    rigid_eye[v] = true;
                    eye_rigid_vertices += 1;
                } else if new_eye > wk {
                    eye_taper_vertices += 1;
                }
            }
        }
    }

    // ---- 6.5b 眼睑刚性化 + 跨侧眼系清理（眼距拉动时眼皮与眼球同步）----
    //
    // §6.5 只处理"主骨是 `face_eye_*`"的行，而眼睑环带 565 个顶点主骨是 `face_lid_*`
    // （父骨才是 `face_eye_*`），被整体跳过：眼系权重和 p50=0.85、head 再占 0.11，
    // 实测眼骨推 5.4mm 时眼睑只走 4.6mm、比眼球慢 0.8mm —— 观感是眼球从眼皮下滑出去。
    // 另有一批顶点左右眼系各拿一半（43 个含 ≥0.02 对侧权重），左右位移互抵到 0.2mm，
    // 眼距一拉内眦就撕裂。这里补三刀：
    //   ① 跨侧清理：lid / eye 主骨顶点只留**同侧**眼系权重（对侧 `*_l` / `*_r` 清掉后
    //      行内归一到 1），把左右互抵的锚定拆开；
    //   ② 刚性化：到同侧眼骨 `≤ lid_core` 的 lid 主顶点 head 归零（`face_total` = 1）、
    //      眼系权重独占，与眼球同步平移；`lid_core..eye_outer` 按 smoothstep 把 head
    //      上限从 0 放到 `lid_head_cap`，给内眦 / 外眦留台阶，不过冲；
    //   ③ 弥散清理：`≥ eye_outer` 的 lid 权重是 8 轮 Laplacian 铺出来的远端污染
    //      （实测跨侧权重峰值 0.37，落在眉心 / 鼻根 43~58mm 外），整段清掉、份额还给
    //      同排面骨，否则拉眼距时眉心被拽出 1.3mm 的假位移。
    // 三刀都只动 lid / eye 主骨的顶点，眉弓（`face_brow_*`）与颊区权重一字不改。
    let mut lid_rigid = vec![false; nv];
    let mut lid_rigid_vertices = 0usize;
    let mut lid_cross_cleared = 0usize;
    let mut lid_far_cleared = 0usize;
    // 每顶点允许残留的 head 上限：默认 `head_max`，眼睑过渡带压到 `lid_head_cap`。
    let mut head_cap_v = vec![opts.head_max; nv];
    {
        let eye_kernels: Vec<usize> = (0..nb)
            .filter(|k| kernels[*k].name.starts_with("face_eye"))
            .collect();
        let lid_kernels: Vec<usize> = (0..nb)
            .filter(|k| kernels[*k].name.starts_with("face_lid"))
            .collect();
        // 骨名侧别：`face_eye_l` / `face_lid_upper_r` → 'l' / 'r'。
        let side_of = |k: usize| -> Option<u8> {
            match kernels[k].name.as_bytes().last() {
                Some(b'l') => Some(b'l'),
                Some(b'r') => Some(b'r'),
                _ => None,
            }
        };
        // 清掉 `targets` 上的权重，余量按比例还给同排其他骨（行内 Σ 保持 1）。
        // 整行被清空时返回 false 并保持原样，避免除零。
        let clear_and_normalize = |w: &mut [f32], targets: &[usize]| -> bool {
            let mut rest = 0.0f32;
            for (j, x) in w.iter().enumerate() {
                if !targets.contains(&j) {
                    rest += *x;
                }
            }
            if rest <= 1e-6 {
                return false;
            }
            let scale = 1.0 / rest;
            for (j, x) in w.iter_mut().enumerate() {
                if targets.contains(&j) {
                    *x = 0.0;
                } else {
                    *x *= scale;
                }
            }
            true
        };
        let r_core = opts.lid_core.max(1e-4);
        let r_outer = opts.eye_outer.max(r_core * 1.01 + 1e-4);
        let quantum = 1.0 / 255.0;
        for v in 0..nv {
            if !use_v[v] || strength[v] <= 0.0 {
                continue;
            }
            let mut dom = usize::MAX;
            let mut dom_w = 0.0f32;
            for (k, wk) in w[v].iter().enumerate() {
                if *wk > dom_w {
                    dom_w = *wk;
                    dom = k;
                }
            }
            if dom == usize::MAX {
                continue;
            }
            let is_lid = kernels[dom].name.starts_with("face_lid");
            let is_eye = kernels[dom].name.starts_with("face_eye");
            if !is_lid && !is_eye {
                continue;
            }
            let Some(side) = side_of(dom) else { continue };
            let opp = if side == b'l' { b'r' } else { b'l' };
            // ① 跨侧清理
            let mut targets: Vec<usize> = Vec::new();
            for &k in eye_kernels.iter().chain(lid_kernels.iter()) {
                if side_of(k) == Some(opp) && w[v][k] >= quantum {
                    targets.push(k);
                }
            }
            if !targets.is_empty() && clear_and_normalize(&mut w[v], &targets) {
                lid_cross_cleared += 1;
                strength[v] = w[v].iter().copied().fold(0.0f32, f32::max);
            }
            if !is_lid {
                continue;
            }
            // 到同侧眼骨的距离（§6.5 的半径口径一致：骨段距离）
            let mut d_same = f32::MAX;
            for &k in &eye_kernels {
                if side_of(k) == Some(side) && dist[v][k] < d_same {
                    d_same = dist[v][k];
                }
            }
            if d_same == f32::MAX {
                continue;
            }
            if d_same >= r_outer {
                // ③ 弥散清理：远端 lid 权重整段清掉
                let far: Vec<usize> = lid_kernels
                    .iter()
                    .copied()
                    .filter(|k| w[v][*k] >= quantum)
                    .collect();
                if !far.is_empty() && clear_and_normalize(&mut w[v], &far) {
                    lid_far_cleared += 1;
                    strength[v] = w[v].iter().copied().fold(0.0f32, f32::max);
                }
                continue;
            }
            // ② 过渡带 head 上限 / 刚性区
            let t = ((d_same - r_core) / (r_outer - r_core)).clamp(0.0, 1.0);
            let t = t * t * (3.0 - 2.0 * t);
            head_cap_v[v] = opts.lid_head_cap * t;
            if d_same <= r_core {
                lid_rigid[v] = true;
                lid_rigid_vertices += 1;
            }
        }
    }

    // ---- 7. head 再分配 + 与身体权重合并 ----
    let face_set: std::collections::HashSet<BoneIndex> = kernels.iter().map(|k| k.bone).collect();
    let face_bones: Vec<BoneIndex> = kernels.iter().map(|k| k.bone).collect();
    let mut body: Vec<Vec<(BoneIndex, f32)>> = Vec::with_capacity(nv);
    for v in 0..nv {
        let sw = original.get(v).copied().unwrap_or_default();
        let mut pairs: Vec<(BoneIndex, f32)> = sw
            .iter()
            .filter(|i| !face_set.contains(&i.bone) && i.weight > 1e-4)
            .map(|i| (i.bone, i.weight))
            .collect();
        pairs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        body.push(pairs);
    }
    // 面骨内归一（Σ = 1）：head 让位后的真实占比。
    //
    // 让位比例不能只看"核支撑度 strength"：种子顶点（1mm 铺点）拿不到核，strength ≈ 0，
    // 按 `1-head_max` 会让到 0.30，可这些顶点经 Laplacian 后往往已被单根骨支配，
    // 于是单骨权重被 head 稀释到 0.595，"单骨 ≥ 0.85 的顶点 ≥ 100"永远无法达成。
    // 这里改用平滑后的**支配度**（本顶点最大面骨权重 ÷ 单骨上限）作为支撑度：
    // 被单骨支配的核心顶点 head 让到 0，过渡带顶点按比例让到最多 `head_max`。
    let cap = opts.single_cap.clamp(1e-3, 1.0);
    let ft_of_row = move |row: &[f32], strength: f32, rigid: bool, hmax: f32| -> f32 {
        if strength <= 0.0 {
            return 0.0;
        }
        // 眼球 / 眼睑刚性顶点（§6.5 / §6.5b）：眼系骨独占 1.0 且必须整行落在面骨上，
        // 否则 head 兜住的那份份额会把位移稀释（0.85 刚性 = 骨推 5.4mm 皮肤只走 4.6mm），
        // "眼珠在眶里滑"的病根就还在。这里的行只有 1 根骨、
        // `enforce_single_cap` 也跳过单槽行，不破上限。
        if rigid {
            return 1.0;
        }
        let mut nz = 0usize;
        let mut row_max = 0.0f32;
        for &x in row {
            if x > 0.0 {
                nz += 1;
                if x > row_max {
                    row_max = x;
                }
            }
        }
        let support = (row_max / cap).clamp(0.0, 1.0);
        let mut ft = 1.0 - hmax * (1.0 - support);
        if nz <= 1 {
            // 单骨独占的行 `cap_dominant` 无法再分配（其余骨被 mask 挡掉）：
            // 由 head 兜住 1-cap，否则单骨会吃满 1.0、破"单骨 ≤ cap"上限。
            ft = ft.min(cap);
        }
        ft
    };
    let mut face_total = vec![0.0f32; nv];
    for v in 0..nv {
        face_total[v] = ft_of_row(
            &w[v],
            strength[v],
            rigid_eye[v] || lid_rigid[v],
            head_cap_v[v],
        ) * fade[v];
        if face_total[v] > 0.0 {
            strength[v] = strength[v]
                .max((w[v].iter().copied().fold(0.0f32, f32::max) / cap).clamp(0.0, 1.0));
        }
    }
    let build_face = |rows: &Vec<Vec<f32>>, ft: &Vec<f32>| -> FaceWeights {
        let mut weights = vec![SkinWeights::none(); nv];
        let mut covered = 0usize;
        for v in 0..nv {
            if ft[v] <= 0.0 {
                continue;
            }
            let mut idx: Vec<usize> = (0..nb).filter(|k| rows[v][*k] > 0.0).collect();
            idx.sort_by(|a, b| {
                rows[v][*b]
                    .partial_cmp(&rows[v][*a])
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            if idx.is_empty() {
                continue;
            }
            let pairs: Vec<(BoneIndex, f32)> = idx
                .iter()
                .take(UE_MAX_INFLUENCES)
                .map(|k| (face_bones[*k], rows[v][*k]))
                .collect();
            weights[v] = SkinWeights::from_pairs(&pairs);
            if weights[v].count() > 0 {
                covered += 1;
            }
        }
        let mut per_bone: Vec<(String, usize)> = Vec::with_capacity(nb);
        let mut bones_used = 0usize;
        for kern in &kernels {
            let c = (0..nv)
                .filter(|v| {
                    weights[*v]
                        .iter()
                        .any(|i| i.bone == kern.bone && i.weight >= 0.5 / 255.0)
                })
                .count();
            if c > 0 {
                bones_used += 1;
            }
            per_bone.push((kern.name.clone(), c));
        }
        FaceWeights {
            weights,
            covered,
            per_bone,
            bones_used,
        }
    };
    let mut face = build_face(&w, &face_total);
    let mut merged =
        merge_weights_scaled(original, &face, &face_total, &face_bones, opts.keep_body);

    // ---- 8. 每骨 ≥ min_bone_verts 保底 ----
    let mut guarantee_rounds = 0usize;
    let count_bone = |weights: &Vec<SkinWeights>, bone: BoneIndex| -> usize {
        weights
            .iter()
            .filter(|sw| sw.iter().any(|i| i.bone == bone && i.weight >= 0.5 / 255.0))
            .count()
    };
    for _ in 0..4 {
        let deficit: Vec<usize> = (0..nb)
            .filter(|k| count_bone(&merged, face_bones[*k]) < opts.min_bone_verts)
            .collect();
        if deficit.is_empty() {
            break;
        }
        guarantee_rounds += 1;
        for k in deficit {
            let have = count_bone(&merged, face_bones[k]);
            let need = opts.min_bone_verts.saturating_sub(have);
            let mut cand: Vec<(f32, usize)> = (0..nv)
                // 保底必须尊重分区邻接 + 解剖守卫：否则舌骨/耳骨会被塞进
                // 面中或下颌顶点（平滑前就存在跨区权重），分区隔离形同虚设。
                .filter(|v| allowed(*v, k) && w[*v][k] <= 0.0 && !(rigid_eye[*v] || lid_rigid[*v]))
                .map(|v| (dist[v][k], v))
                .collect();
            cand.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            for (_, v) in cand.into_iter().take(need) {
                let sum: f32 = w[v].iter().sum();
                if sum <= 1e-6 {
                    // 未覆盖顶点直接独占，避免"保底完仍然是 0 权重"
                    w[v][k] = 1.0;
                    strength[v] = 1.0;
                } else {
                    // 保底不让单骨破 0.85 上限：给 0.40，其余面骨等比压到 0.60
                    for x in w[v].iter_mut() {
                        *x *= 0.6 / sum;
                    }
                    w[v][k] = 0.4;
                    strength[v] = strength[v].max(0.9);
                }
                face_total[v] = ft_of_row(
                    &w[v],
                    strength[v],
                    rigid_eye[v] || lid_rigid[v],
                    head_cap_v[v],
                ) * fade[v];
            }
        }
        for v in 0..nv {
            face_total[v] = ft_of_row(
                &w[v],
                strength[v],
                rigid_eye[v] || lid_rigid[v],
                head_cap_v[v],
            ) * fade[v];
        }
        face = build_face(&w, &face_total);
        merged = merge_weights_scaled(original, &face, &face_total, &face_bones, opts.keep_body);
    }

    enforce_single_cap(&mut merged, &face_total, &face_bones, cap);

    // 合并阶段对「没有任何身体影响」的顶点做归一化时，会把单根面骨的 0.85 顶回 1.0
    // （`SkinWeights::from_pairs` 总是归一到 1）。这里用头骨兜底 1−cap，让单骨上限
    // 在最终权重上成立：GLB 的 u8 量化后就是 217/255，而不是 255/255。
    let eye_bones: std::collections::HashSet<BoneIndex> = kernels
        .iter()
        .filter(|k| k.name.starts_with("face_eye") || k.name.starts_with("face_lid"))
        .map(|k| k.bone)
        .collect();
    backfill_head_for_single_face_row(
        &mut merged,
        &face_total,
        &face_bones,
        &eye_bones,
        cap,
        rig.head,
    );

    // ---- 9. 体检数字 ----
    let covered = (0..nv).filter(|v| face_total[*v] > 0.0).count();
    let mut heads: Vec<f32> = Vec::with_capacity(covered);
    let mut max_single = 0.0f32;
    let mut strong = 0usize;
    let mut band = 0usize;
    let mut band_low = 0usize;
    for v in 0..nv {
        if face_total[v] <= 0.0 {
            continue;
        }
        let mut head_w = 0.0f32;
        let mut face_max = 0.0f32;
        for inf in merged[v].iter() {
            if inf.bone == rig.head {
                head_w = inf.weight;
            }
            if face_set.contains(&inf.bone) && inf.weight > face_max {
                face_max = inf.weight;
            }
        }
        heads.push(head_w);
        if face_max > max_single {
            max_single = face_max;
        }
        if face_max >= opts.single_cap {
            strong += 1;
        }
        if face_max > 0.05 && face_max < 0.95 {
            band += 1;
        }
        if face_max >= opts.band.0 && face_max <= opts.band.1 {
            band_low += 1;
        }
    }
    // ---- 9.5 验收口径：ROI 覆盖 / 净面部核心 / ROI 内权重分布 ----
    //
    // 方案阈值按 ROI 比率给（覆盖 ≥98%、净核心 ≥90%），首轮只报了闸门内 covered，对不上验收线。
    // ROI 定义与 `tools/face_measure.py` 保持一致（|x|<78mm、1.60≤y≤1.85、z≥+20mm，脸部朝 +Z）。
    let mut roi_vertices = 0usize;
    let mut roi_covered = 0usize;
    let mut roi_net_core = 0usize;
    let mut roi_band = 0usize;
    let mut roi_strong85 = 0usize;
    let mut roi_heads: Vec<f32> = Vec::new();
    let mut roi_zone: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for v in 0..nv {
        if !crate::partition::in_roi(mesh.vertices[v].position) {
            continue;
        }
        roi_vertices += 1;
        if face_total[v] <= 0.0 {
            continue;
        }
        roi_covered += 1;
        let mut dom = usize::MAX;
        let mut dom_w = 0.0f32;
        for (k, wk) in w[v].iter().enumerate() {
            if *wk > dom_w {
                dom_w = *wk;
                dom = k;
            }
        }
        if dom != usize::MAX
            && kernels[dom].zone != FaceZone::Ear
            && kernels[dom].zone != FaceZone::Tongue
        {
            roi_net_core += 1;
        }
        if use_v[v] {
            *roi_zone
                .entry(vertex_zone[v].name().to_string())
                .or_insert(0) += 1;
        }
        let mut head_w = 0.0f32;
        let mut face_max = 0.0f32;
        for inf in merged[v].iter() {
            if inf.bone == rig.head {
                head_w = inf.weight;
            }
            if face_set.contains(&inf.bone) && inf.weight > face_max {
                face_max = inf.weight;
            }
        }
        roi_heads.push(head_w);
        if face_max > 0.05 && face_max < 0.95 {
            roi_band += 1;
        }
        if face_max >= opts.single_cap {
            roi_strong85 += 1;
        }
    }
    let roi_denom = roi_covered.max(1) as f32;
    let denom = covered.max(1) as f32;
    let stats = RebuildStats {
        vertices: nv,
        gate_inside,
        gate_outside: nv - gate_inside,
        fade_vertices,
        kernel_vertices,
        seed_vertices,
        covered,
        per_bone: face.per_bone.clone(),
        head_median: median(heads.clone()),
        head_p90: percentile(heads, 0.9),
        max_single,
        strong_share: strong as f32 / denom,
        band_share: band as f32 / denom,
        band_low_share: band_low as f32 / denom,
        zone_counts: mask
            .zone_counts()
            .into_iter()
            .map(|(z, c)| (z.name().to_string(), c))
            .collect(),
        allow_counts: mask.allow_counts(),
        smooth_rounds: opts.smooth_rounds,
        unmapped_bones: crate::partition::unmapped_bones(names.iter().map(String::as_str))
            .into_iter()
            .map(str::to_string)
            .collect(),
        guarantee_rounds,
        rescued,
        eye_rigid_vertices,
        eye_taper_vertices,
        lid_rigid_vertices,
        lid_cross_cleared,
        lid_far_cleared,
        roi_vertices,
        roi_covered,
        roi_net_core,
        roi_band_share: roi_band as f32 / roi_denom,
        roi_strong_share: roi_strong85 as f32 / roi_denom,
        roi_strong85,
        roi_head_median: median(roi_heads),
        roi_zone_counts: roi_zone.into_iter().collect(),
    };

    PartitionedWeights {
        face,
        face_total,
        stats,
        kernels,
        head: rig.head,
    }
}

/// 按 `face_total` 精确合并面部与身体权重（面骨占比不再由"排序取前 N 个"间接决定）。
///
/// `face_total[i] ≥ 0.9` 的顶点只保留 1 个身体骨，把 3 个槽留给面骨——否则单骨 0.85
/// 根本吃不满（2 身体 + 2 面骨的旧口径上限就是 0.667）。`face_total == 0` 的顶点
/// 原样返回，保证身体 / 服装权重逐字节不变。
pub fn merge_weights_scaled(
    original: &[SkinWeights],
    face: &FaceWeights,
    face_total: &[f32],
    face_bones: &[BoneIndex],
    keep_body: usize,
) -> Vec<SkinWeights> {
    let mut out = Vec::with_capacity(original.len());
    for (i, orig) in original.iter().enumerate() {
        let ft = face_total.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        if ft <= 0.0 {
            out.push(*orig);
            continue;
        }
        let mut body: Vec<(BoneIndex, f32)> = orig
            .iter()
            .filter(|inf| !face_bones.contains(&inf.bone) && inf.weight > 1e-4)
            .map(|inf| (inf.bone, inf.weight))
            .collect();
        body.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let body_room = (if ft >= 0.9 {
            keep_body.min(1)
        } else {
            keep_body
        })
        .max(1);
        body.truncate(body_room);
        let body_sum: f32 = body.iter().map(|(_, w)| *w).sum();
        let mut pairs: Vec<(BoneIndex, f32)> = Vec::with_capacity(UE_MAX_INFLUENCES);
        if body_sum > 1e-6 {
            for (bone, w) in &body {
                pairs.push((*bone, w / body_sum * (1.0 - ft)));
            }
        }
        if let Some(fw) = face.weights.get(i) {
            for inf in fw.iter() {
                if inf.weight > 1e-4 {
                    pairs.push((inf.bone, inf.weight * ft));
                }
            }
        }
        out.push(SkinWeights::from_pairs(&pairs));
    }
    out
}

/// 合并后回收单骨权重上限（二次夹取）。
///
/// `merge_weights_scaled` 会按 4 影响预算截断身体骨、再整体归一，被截掉的小权重会回灌到
/// 主骨上，把已经夹过 `single_cap` 的顶点顶到 0.85 以上（实测 0.8543）。这里在最终权重上
/// 再夹一次：超出部分加给本行**最小**的那根骨，权重和仍为 1、槽位数不变，因此不会再触发
/// 归一化的回灌；单骨独占（槽位 <2）的行由 `face_total` 兜住（head ≥ 1-cap）。
pub fn enforce_single_cap(
    merged: &mut [SkinWeights],
    face_total: &[f32],
    face_bones: &[BoneIndex],
    cap: f32,
) {
    // GLB 的 WEIGHTS_0 是 u8：0.85 落在 216.75 个量化步上，既写不出 216（0.847）也写不
    // 出 217（0.851），内存里夹到 0.850 还会被残差补偿推到 218（0.854）。这里先把上限
    // 对齐到最近的量化格 217/255 = 0.85098，落盘即为 217/255，与 0.85 的偏差 < 0.001
    // （半个量化步长），"上限 0.85" 与 "强绑定 ≥ 0.85 顶点数" 两个口径才能同时成立。
    let cap = ((cap * 255.0).round() / 255.0).clamp(0.0, 1.0);
    let face_set: std::collections::HashSet<BoneIndex> = face_bones.iter().copied().collect();
    for (v, slot) in merged.iter_mut().enumerate() {
        if face_total.get(v).copied().unwrap_or(0.0) <= 0.0 {
            continue;
        }
        let mut pairs: Vec<(BoneIndex, f32)> = slot
            .iter()
            .filter(|i| i.weight > 0.0)
            .map(|i| (i.bone, i.weight))
            .collect();
        if pairs.len() < 2 {
            continue;
        }
        let mut hit: Option<usize> = None;
        let mut max_w = 0.0f32;
        for (i, (bone, w)) in pairs.iter().enumerate() {
            if face_set.contains(bone) && *w > max_w {
                max_w = *w;
                hit = Some(i);
            }
        }
        let Some(i) = hit else { continue };
        if max_w <= cap + 1e-6 {
            continue;
        }
        // 把主骨夹到上限，其余骨按比例吃满 1 − cap：这样整行权重和严格为 1，
        // 落盘时不会再被写盘器"归一化"回灌把主骨顶到 0.85 以上（实测 0.8543）。
        let rest_sum: f32 = pairs
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, (_, w))| *w)
            .sum();
        pairs[i].1 = cap;
        if rest_sum > 1e-6 {
            let scale = (1.0 - cap) / rest_sum;
            for (j, (_, w)) in pairs.iter_mut().enumerate() {
                if j != i {
                    *w *= scale;
                }
            }
        }
        *slot = SkinWeights::from_pairs(&pairs);
    }
}

/// 单根面骨独占的行：合并归一化会把它顶回 1.0，这里用头骨兜底 `1 − cap`。
///
/// 触发场景：某顶点只有一根面骨影响、且没有任何身体骨影响（`merge_weights_scaled`
/// 的 `body_sum == 0`），`from_pairs` 归一化把 0.85 写成 1.0，u8 落盘即 255/255。
fn backfill_head_for_single_face_row(
    merged: &mut [SkinWeights],
    face_total: &[f32],
    face_bones: &[BoneIndex],
    eye_bones: &std::collections::HashSet<BoneIndex>,
    cap: f32,
    head: BoneIndex,
) {
    for (v, row) in merged.iter_mut().enumerate() {
        let ft = face_total.get(v).copied().unwrap_or(0.0);
        if ft <= 0.0 {
            continue;
        }
        let influences: Vec<_> = row.iter().filter(|inf| inf.weight > 1e-4).collect();
        if influences.len() != 1 || influences[0].weight <= cap + 1e-4 {
            continue;
        }
        let bone = influences[0].bone;
        if !face_bones.contains(&bone) {
            continue;
        }
        // 眼球/眼睑刚性顶点是显式例外：它们必须独占 1.0 才能跟住眼球平移。
        if eye_bones.contains(&bone) {
            continue;
        }
        *row = SkinWeights::from_pairs(&[(bone, cap), (head, 1.0 - cap)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nh_mesh::Vertex;

    /// 造一个「头 + 一对面骨」的最小场景，验证权重与烘焙的数学关系。
    fn scene() -> (MeshLod, Skeleton, FaceRig) {
        let mut sk = Skeleton::new("test");
        let head = sk
            .add_bone(
                "head",
                None,
                nh_core::Transform::from_translation(Vec3::new(0.0, 1.6, 0.0)),
            )
            .unwrap();
        let lip = sk
            .add_bone(
                "face_lip_corner_l",
                Some(head),
                nh_core::Transform::from_translation(Vec3::new(-0.03, 0.02, 0.07)),
            )
            .unwrap();
        let jaw = sk
            .add_bone(
                "face_jaw",
                Some(head),
                nh_core::Transform::from_translation(Vec3::new(0.0, -0.04, 0.06)),
            )
            .unwrap();
        let rig = FaceRig {
            head,
            face_root: head,
            scale: 1.0,
            bindings: vec![
                crate::rig::FaceBoneBinding {
                    name: "face_lip_corner_l".into(),
                    bone: lip,
                    channel: FaceChannel::from_name("mouthSmileLeft"),
                    axis: Vec3::Y,
                    max_angle_rad: 20f32.to_radians(),
                    invert: false,
                    aux: vec![],
                    rest: nh_core::Transform::default(),
                },
                crate::rig::FaceBoneBinding {
                    name: "face_jaw".into(),
                    bone: jaw,
                    channel: FaceChannel::from_name("jawOpen"),
                    axis: Vec3::X,
                    max_angle_rad: 15f32.to_radians(),
                    invert: false,
                    aux: vec![],
                    rest: nh_core::Transform::default(),
                },
            ],
            anchor: None,
            pruned: Vec::new(),
            mirrored: false,
        };
        // 两个面部顶点 + 一个远处身体顶点
        let mk = |p: Vec3| Vertex {
            position: p,
            ..Default::default()
        };
        let mut mesh = MeshLod::new();
        mesh.vertices = vec![
            mk(Vec3::new(-0.031, 1.622, 0.085)),
            mk(Vec3::new(0.0, 1.55, 0.06)),
            mk(Vec3::new(0.0, 0.9, 0.0)),
        ];
        mesh.weights = vec![SkinWeights::from_pairs(&[(head, 1.0)]); 3];
        (mesh, sk, rig)
    }

    #[test]
    fn weights_cover_face_and_skip_body() {
        let (mesh, sk, rig) = scene();
        let fw = auto_weight_face(&mesh, &sk, &rig, &BakeOptions::default());
        assert_eq!(fw.total(), 3);
        assert_eq!(fw.covered, 2, "只有两个面部顶点该被刷到");
        assert!(fw.coverage() < 0.7);
        assert!(fw.weights[0].iter().count() >= 1);
        assert_eq!(fw.weights[2].iter().count(), 0, "身体顶点不该有面骨权重");
        assert_eq!(fw.bones_used, 2);
    }

    #[test]
    fn bake_creates_only_covered_channels() {
        let (mesh, sk, rig) = scene();
        let fw = auto_weight_face(&mesh, &sk, &rig, &BakeOptions::default());
        let targets = bake_arkit_morphs(&mesh, &sk, &rig, &fw, &BakeOptions::default());
        let names: Vec<&str> = targets.iter().map(|t| t.name.as_str()).collect();
        assert!(names.contains(&"mouthSmileLeft"));
        assert!(names.contains(&"jawOpen"));
        assert!(
            !names.contains(&"noseSneerLeft"),
            "未绑定的通道不该产出 morph"
        );
        for t in &targets {
            assert_eq!(t.len(), mesh.vertices.len(), "morph 必须与顶点一一对应");
        }
    }

    #[test]
    fn body_vertices_never_move() {
        let (mesh, sk, rig) = scene();
        let fw = auto_weight_face(&mesh, &sk, &rig, &BakeOptions::default());
        let targets = bake_arkit_morphs(&mesh, &sk, &rig, &fw, &BakeOptions::default());
        for t in &targets {
            let body = t.deltas[2].position.length();
            assert!(body < 1e-9, "{} 动了身体顶点 {body}", t.name);
        }
    }

    #[test]
    fn smile_pulls_corner_and_jaw_open_moves_chin() {
        let (mesh, sk, rig) = scene();
        let fw = auto_weight_face(&mesh, &sk, &rig, &BakeOptions::default());
        let targets = bake_arkit_morphs(&mesh, &sk, &rig, &fw, &BakeOptions::default());
        let smile = targets
            .iter()
            .find(|t| t.name == "mouthSmileLeft")
            .expect("缺少 mouthSmileLeft");
        let jaw_open = targets.iter().find(|t| t.name == "jawOpen").unwrap();

        // 嘴角顶点必须真的被拉动（位移量 > 0.3mm），方向由骨轴定义决定
        assert!(
            smile.deltas[0].position.length() > 3e-4,
            "嘴角位移 {:?} 太小",
            smile.deltas[0].position
        );

        // 两个通道都必须真的驱动到自己的目标顶点
        assert!(
            jaw_open.deltas[1].position.length() > 1e-5,
            "jawOpen 没动下巴"
        );
        // 位移量与「顶点到骨的杠杆臂长度」成正比：嘴角顶点远离 lip 骨，位移不为零
        assert!(smile.deltas[0].position.length() > 3e-4);
    }

    #[test]
    fn merge_keeps_total_influences_within_limit() {
        let (mesh, _, _) = scene();
        let fw = FaceWeights {
            weights: vec![
                SkinWeights::from_pairs(&[(10, 0.6), (11, 0.4)]),
                SkinWeights::none(),
                SkinWeights::none(),
            ],
            ..Default::default()
        };
        let face_bones = [10u16, 11u16];
        let merged = merge_weights(&mesh.weights, &fw, &face_bones, 2);
        for w in &merged {
            assert!(w.iter().count() <= 4, "超过 4 影响");
        }
        // 身体顶点只剩 head 一根
        assert_eq!(merged[2].iter().count(), 1);
        assert_eq!(merged[2].iter().next().unwrap().bone, 0);
    }

    #[test]
    fn summarize_reports_millimetres() {
        let (mesh, sk, rig) = scene();
        let fw = auto_weight_face(&mesh, &sk, &rig, &BakeOptions::default());
        let targets = bake_arkit_morphs(&mesh, &sk, &rig, &fw, &BakeOptions::default());
        let rows = summarize(&targets);
        assert!(!rows.is_empty());
        for (_, mm, count) in &rows {
            assert!(*mm > 0.0 && *mm < 200.0, "位移 {mm}mm 不合理");
            assert!(*count > 0);
        }
    }
    #[test]
    fn normalize_amplitudes_lifts_weak_channel_keeping_direction() {
        let mut t = MorphTarget::new("shape_weak", 2);
        t.deltas[0].position = Vec3::new(0.001, 0.0, 0.0);
        t.deltas[1].position = Vec3::new(0.0, 0.0005, 0.0);
        let mut targets = vec![t];
        let report = normalize_amplitudes(&mut targets, 0.003, 4.0);
        assert!(report[0].gain > 1.0, "弱通道必须被抬升");
        assert!(
            (report[0].after - 0.003).abs() < 1e-6,
            "应恰好抬到最小可见位移"
        );
        // 保形：两顶点位移比例仍是 2:1，仅整体放大
        let d = &targets[0].deltas;
        assert!((d[0].position.x / d[1].position.y - 2.0).abs() < 1e-3);
    }

    #[test]
    fn normalize_amplitudes_caps_gain() {
        let mut t = MorphTarget::new("shape_tiny", 1);
        t.deltas[0].position = Vec3::splat(0.0001);
        let mut targets = vec![t];
        let report = normalize_amplitudes(&mut targets, 0.003, 4.0);
        assert!((report[0].gain - 4.0).abs() < 1e-6, "倍率必须被上限截断");
        assert!(report[0].after < 0.003, "截断后不可能到达最小可见位移");
    }

    #[test]
    fn normalize_amplitudes_skips_dead_and_strong_channels() {
        let mut dead = MorphTarget::new("shape_dead", 1);
        dead.deltas[0].position = Vec3::ZERO;
        let mut strong = MorphTarget::new("shape_strong", 1);
        strong.deltas[0].position = Vec3::new(0.02, 0.0, 0.0);
        let mut targets = vec![dead, strong];
        let report = normalize_amplitudes(&mut targets, 0.003, 4.0);
        assert!(
            (report[0].gain - 1.0).abs() < 1e-6,
            "死通道不缩放，交由 verify 报错"
        );
        assert!((report[1].gain - 1.0).abs() < 1e-6, "已足够强的通道不缩放");
        assert_eq!(targets[1].deltas[0].position.x, 0.02);
    }

    fn one_delta(name: &str, x: f32) -> MorphTarget {
        let mut t = MorphTarget::new(name, 1);
        t.deltas[0].position = Vec3::new(x, 0.0, 0.0);
        t
    }

    /// P3-0 ②：重烘通道对齐后必须落到资产量级（15.68mm → 5.48mm 那一档）。
    #[test]
    fn calibrate_converges_baked_channel_to_asset_scale() {
        // 资产侧 mouthSmileRight 实测 5.48mm，骨投影烘出 15.68mm
        let reference = vec![one_delta("mouthSmileRight", 0.00548)];
        let mut targets = vec![one_delta("mouthSmileRight", 0.01568)];
        let cal = calibrate_baked_amplitudes(
            &mut targets,
            &reference,
            &AlignOptions::default(),
            DEFAULT_MIN_VISIBLE_DELTA,
            DEFAULT_MAX_CHANNEL_GAIN,
        );
        let after = max_displacement(&targets[0]);
        assert!(
            (after - 0.00548).abs() < 1e-5,
            "对齐后应等于资产实测，实际 {:.4}mm",
            after * 1000.0
        );
        assert!((cal.align[0].gain - 0.3495).abs() < 1e-3);
        assert_eq!(cal.aligned_count(), 1);
        let (lo, hi) = cal.gain_range();
        assert!((lo - hi).abs() < 1e-6, "单通道时倍率区间退化成一个点");
    }

    /// 已对齐通道不得再被 3mm 下限二次抬高：资产本身就走过 normalize_amplitudes，
    /// 参照值已经含着那一步，重复整形等于换掉口径。
    #[test]
    fn calibrate_does_not_refloor_aligned_channel() {
        let reference = vec![one_delta("mouthSmileRight", 0.0012)];
        let mut targets = vec![one_delta("mouthSmileRight", 0.0048)];
        let cal = calibrate_baked_amplitudes(
            &mut targets,
            &reference,
            &AlignOptions::default(),
            DEFAULT_MIN_VISIBLE_DELTA,
            DEFAULT_MAX_CHANNEL_GAIN,
        );
        let after = max_displacement(&targets[0]);
        assert!(
            (after - 0.0012).abs() < 1e-6,
            "对齐到 1.2mm 后应保持原样，实际 {:.4}mm",
            after * 1000.0
        );
        assert_eq!(cal.floored_count(), 0, "有参照通道不参与下限整形");
    }

    /// 无同名 target 的通道才走可见性下限，与资产管线的整形规则保持一致。
    #[test]
    fn calibrate_floors_channels_without_reference() {
        let reference = vec![one_delta("mouthSmileRight", 0.00548)];
        let mut targets = vec![
            one_delta("mouthSmileRight", 0.01568),
            one_delta("noseSneerLeft", 0.0004),
        ];
        let cal = calibrate_baked_amplitudes(
            &mut targets,
            &reference,
            &AlignOptions::default(),
            DEFAULT_MIN_VISIBLE_DELTA,
            DEFAULT_MAX_CHANNEL_GAIN,
        );
        let floored = max_displacement(&targets[1]);
        // 0.4mm 抬到 3mm 需要 ×7.5，超上限，只能吃满 ×4 → 1.6mm；这是资产的整形口径
        // （normalize_amplitudes 同样封顶 ×4），不是漏抬。
        let capped = 0.0004 * DEFAULT_MAX_CHANNEL_GAIN;
        assert!(
            (floored - capped).abs() < 1e-6,
            "无参照弱通道应抬到 min(下限, 原值×上限)，实际 {:.4}mm，期望 {:.4}mm",
            floored * 1000.0,
            capped * 1000.0
        );
        assert!(
            floored < DEFAULT_MIN_VISIBLE_DELTA,
            "本用例是想覆盖上限封顶的路径，若原值够大就测不到封顶"
        );
        assert_eq!(cal.floored_count(), 1);
        assert_eq!(cal.no_reference_count(), 1);
        // 参照缺失但本身够强的通道不整形
        let strong_name = cal
            .floor
            .iter()
            .find(|g| g.name == "noseSneerLeft")
            .unwrap();
        assert!(strong_name.gain > 1.0);
    }

    #[test]
    fn calibrate_leaves_strong_unreferenced_channel_alone() {
        let mut targets = vec![one_delta("noseSneerLeft", 0.008)];
        let cal = calibrate_baked_amplitudes(
            &mut targets,
            &[],
            &AlignOptions::default(),
            DEFAULT_MIN_VISIBLE_DELTA,
            DEFAULT_MAX_CHANNEL_GAIN,
        );
        assert_eq!(cal.floored_count(), 0);
        assert!((max_displacement(&targets[0]) - 0.008).abs() < 1e-6);
        assert_eq!(cal.gain_range(), (1.0, 1.0));
    }
}
