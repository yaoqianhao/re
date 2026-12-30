//! P3-3 曲线语义层：把「语义旋钮」编译成 52 个 ARKit 通道的权重。
//!
//! 为什么需要它：捏脸参数（`FaceShapeParam` 的 39 项）眼下一对一直驱一个骨骼或一个
//! `shape_*` 形态键，于是出现三种病——① 同一个旋钮拉满时单通道过冲，脸被拉变形；
//! ② 多个旋钮作用在同一块肌肉上时互相叠加，位移和超预算；③ 烘焙把「一块肌肉」拆成
//! 好几个 ARKit 通道（`mouthLeft` / `mouthRight` / `mouthPucker` / `mouthFunnel` 顶点集
//! 完全相同），UI 上却是四个独立旋钮，用户无论怎么拖都在同一堆顶点上重复用力。
//!
//! 本模块只做三件事，全部是纯函数或纯数据，不碰资产、不碰 IO：
//!
//! 1. **曲线**：`CurveKind` 把线性滑杆映射成线性 / 阶跃 / 平滑 / 幂曲线，让「拖到 30%
//!    时该有多少表情」可配。生效值按方案稿 §6.1：
//!    `out(channel) = Σ_knob gain · curve(t) · env(t)`，
//!    其中 `env(t) = clamp(Σ|w|, 0, 1)`（`w` 为该通道上全部旋钮的输入值）。
//! 2. **合成通道**：顶点集 Jaccard ≥ [`JACCARD_MERGE_THRESHOLD`] 的 morph 通道合并成
//!    一个合成通道，语义旋钮只驱动合成通道，一次出力摊到全部成员通道上——**只改驱动
//!    关系，不删通道**，[`ARKIT_52`] 的名字、顺序、索引语义逐字保留，面捕兼容性不变。
//! 3. **幅度包络**：单顶点跨通道位移和 ≤ [`DEFAULT_MAX_STACKED`]（沿用
//!    `ShapeFieldOptions::max_stacked`），超出按比例压缩并把压缩顶点数记进
//!    [`EnvelopeReport::clamped`]，不静默裁切（压缩前的实际极值留在 `before`）。

use std::collections::HashSet;

use nh_mesh::MorphTarget;

use crate::channel::{FaceChannel, ARKIT_52, FACE_CHANNEL_COUNT};
use crate::shape_field::{enforce_stacked_budget, StackBudget};

/// 顶点集 Jaccard ≥ 该值的 morph 通道视为「同一块肌肉」并合并。
///
/// 依据方案稿 §6.2：实测 `mouthLeft/mouthRight/mouthPucker/mouthFunnel` = 1.0，
/// `mouthSmileLeft/mouthSmileRight` ≈ 0.996。0.9 的余量留给重烘后的顶点集抖动。
pub const JACCARD_MERGE_THRESHOLD: f32 = 0.9;

/// 单顶点跨通道位移和的默认上限（米），与 `ShapeFieldOptions::max_stacked` 同口径。
pub const DEFAULT_MAX_STACKED: f32 = 0.020;

/// 顶点位移视为「未受影响」的阈值（米），与 bake 侧口径一致。
const VERTEX_EPS: f32 = 1e-6;

// ---------------------------------------------------------------------------
// 曲线
// ---------------------------------------------------------------------------

/// 旋钮值 → 曲线值的映射。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CurveKind {
    /// 线性：`t`。
    Linear,
    /// 阶跃：`t ≥ 0.5` 给满，否则 0（开关型表情，如咬唇、吐舌）。
    Step,
    /// 平滑阶跃：`3t² − 2t³`，两端一阶导为 0，拖动手感无硬拐点。
    SmoothStep,
    /// 幂曲线：`t^k`，`k > 1` 前段更缓（细调区大），`k < 1` 前段更快。
    Pow(f32),
}

impl CurveKind {
    /// 求值。输入先夹到 `[0, 1]`（NaN 视为 0），输出单调不回退。
    pub fn eval(self, t: f32) -> f32 {
        let t = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) };
        match self {
            CurveKind::Linear => t,
            CurveKind::Step => {
                if t >= 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            CurveKind::SmoothStep => t * t * (3.0 - 2.0 * t),
            CurveKind::Pow(exp) => {
                let exp = if exp.is_finite() { exp.max(0.0) } else { 1.0 };
                t.powf(exp)
            }
        }
    }

    /// 稳定的短名（写配置 / 打印用）。
    pub fn tag(self) -> &'static str {
        match self {
            CurveKind::Linear => "linear",
            CurveKind::Step => "step",
            CurveKind::SmoothStep => "smoothstep",
            CurveKind::Pow(_) => "pow",
        }
    }

    /// 带参数字面量，如 `pow(1.35)`。
    pub fn describe(self) -> String {
        match self {
            CurveKind::Pow(exp) => format!("pow({exp:.2})"),
            other => other.tag().to_string(),
        }
    }

    /// 反解析：`linear` / `step` / `smoothstep` / `smooth` / `pow(1.35)`（大小写不敏感）。
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim().to_ascii_lowercase();
        match s.as_str() {
            "linear" => Some(CurveKind::Linear),
            "step" => Some(CurveKind::Step),
            "smoothstep" | "smooth_step" | "smooth" => Some(CurveKind::SmoothStep),
            other => {
                let inner = other.strip_prefix("pow(")?.strip_suffix(')')?;
                inner.trim().parse::<f32>().ok().map(CurveKind::Pow)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 语义旋钮
// ---------------------------------------------------------------------------

/// 语义旋钮：一个 UI 旋钮到一条通道（或一个合成通道）的驱动项。
#[derive(Clone, Debug, PartialEq)]
pub struct SemanticKnob {
    /// 旋钮 id（如 `smile`），`CurveLayer::evaluate` 按同名取值。
    pub name: String,
    /// 驱动目标：ARKit 通道名（`mouthSmileLeft`）。若该通道属于合成通道，
    /// 实际写入的是合成通道（全部成员同步）。
    pub channel: String,
    /// 旋钮值 → 曲线值的映射。
    pub curve: CurveKind,
    /// 该项份额。单旋钮独占一个通道时通常为 1.0。
    pub gain: f32,
    /// 单项硬夹取 `[lo, hi]`，防单通道过冲（脏数据反序时自动纠正）。
    pub clamp: [f32; 2],
}

impl SemanticKnob {
    /// 默认 `gain = 1.0`、`clamp = [0, 1]`（即不做额外夹取）。
    pub fn new(name: impl Into<String>, channel: impl Into<String>, curve: CurveKind) -> Self {
        Self {
            name: name.into(),
            channel: channel.into(),
            curve,
            gain: 1.0,
            clamp: [0.0, 1.0],
        }
    }

    pub fn with_gain(mut self, gain: f32) -> Self {
        self.gain = gain;
        self
    }

    pub fn with_clamp(mut self, lo: f32, hi: f32) -> Self {
        self.clamp = [lo, hi];
        self
    }

    /// 单项贡献：`clamp(gain · curve(t) · env)`。
    pub fn term(&self, t: f32, env: f32) -> f32 {
        let raw = self.gain * self.curve.eval(t) * env.clamp(0.0, 1.0);
        let lo = self.clamp[0].min(self.clamp[1]);
        let hi = self.clamp[0].max(self.clamp[1]);
        raw.clamp(lo, hi)
    }
}

// ---------------------------------------------------------------------------
// 合成通道
// ---------------------------------------------------------------------------

/// 合成通道：顶点集重叠度 ≥ 阈值的若干 ARKit 通道，由同一次出力统一驱动。
///
/// **不删通道**——成员名、顺序、索引仍是 [`ARKIT_52`] 里的原样，只是权重同源。
#[derive(Clone, Debug, PartialEq)]
pub struct CompositeChannel {
    /// 合成通道 id，形如 `mouthLeft+mouthRight+mouthPucker+mouthFunnel`。
    pub id: String,
    /// 成员通道名（保序）。
    pub members: Vec<String>,
    /// 合并依据：成员间最小 Jaccard（`1.0` 表示顶点集完全相同）。
    pub min_jaccard: f32,
}

impl CompositeChannel {
    pub fn new(members: Vec<String>, min_jaccard: f32) -> Self {
        Self {
            id: members.join("+"),
            members,
            min_jaccard,
        }
    }

    /// 该合成通道是否覆盖指定通道（名称经 ARKit 规范化，大小写 / 下划线不敏感）。
    pub fn drives(&self, channel: &str) -> bool {
        let needle = canonical(channel);
        self.members.iter().any(|m| canonical(m) == needle)
    }

    /// 打印用摘要：`mouthLeft+... (4 通道, J=1.000)`。
    pub fn describe(&self) -> String {
        format!(
            "{} ({} 通道, J={:.3})",
            self.id,
            self.members.len(),
            self.min_jaccard
        )
    }
}

/// 规范化通道名：命中 [`ARKIT_52`] 就用表里的规范写法，否则原样返回。
pub fn canonical(channel: &str) -> String {
    FaceChannel::from_name(channel)
        .map(|c| c.name().to_string())
        .unwrap_or_else(|| channel.trim().to_string())
}

// ---------------------------------------------------------------------------
// 曲线语义层
// ---------------------------------------------------------------------------

/// 曲线语义层：旋钮表 + 合成通道表，`evaluate` 是纯函数。
#[derive(Clone, Debug, Default)]
pub struct CurveLayer {
    knobs: Vec<SemanticKnob>,
    composites: Vec<CompositeChannel>,
}

impl CurveLayer {
    pub fn new(knobs: Vec<SemanticKnob>, composites: Vec<CompositeChannel>) -> Self {
        Self { knobs, composites }
    }

    /// 只有旋钮、没有合成关系的朴素层（一条通道一个旋钮）。
    pub fn from_knobs(knobs: Vec<SemanticKnob>) -> Self {
        Self::new(knobs, Vec::new())
    }

    pub fn knobs(&self) -> &[SemanticKnob] {
        &self.knobs
    }

    pub fn composites(&self) -> &[CompositeChannel] {
        &self.composites
    }

    /// 追加/替换合成通道表（合成表通常来自资产实测，见 [`merge_channels_by_jaccard`]）。
    pub fn with_composites(mut self, composites: Vec<CompositeChannel>) -> Self {
        self.composites = composites;
        self
    }

    /// 指定通道所属的合成通道（不属于任何合成通道时返回 `None`）。
    pub fn composite_of(&self, channel: &str) -> Option<&CompositeChannel> {
        self.composites.iter().find(|c| c.drives(channel))
    }

    /// 驱动单元：合成通道 id，或通道自身（规范化后）。
    pub fn driver(&self, channel: &str) -> String {
        match self.composite_of(channel) {
            Some(c) => c.id.clone(),
            None => canonical(channel),
        }
    }

    /// 某个驱动单元实际写权重的那批 ARKit 通道（合成通道展开，保 [`ARKIT_52`] 顺序）。
    pub fn driven_channels(&self, channel: &str) -> Vec<String> {
        let driver = self.driver(channel);
        ARKIT_52
            .iter()
            .filter(|name| self.driver(name) == driver)
            .map(|name| (*name).to_string())
            .collect()
    }

    /// 单通道权重：`out(channel) = Σ_knob gain · curve(t) · env(t)`。
    ///
    /// `values` 与 `self.knobs()` 等长按序取值，缺位按 0 处理。返回值长度恒为
    /// [`FACE_CHANNEL_COUNT`]，未连线通道为 0——长度恒定是面捕侧的硬要求。
    pub fn evaluate(&self, values: &[f32]) -> [f32; FACE_CHANNEL_COUNT] {
        let self_values: Vec<f32> = self
            .knobs
            .iter()
            .enumerate()
            .map(|(i, _)| values.get(i).copied().unwrap_or(0.0))
            .collect();

        // ① 每个驱动单元的 env = clamp(Σ|w|, 0, 1)
        let mut drivers: Vec<(String, f32, f32)> = Vec::new(); // (id, Σ|w|, out)
        for (knob, t) in self.knobs.iter().zip(self_values.iter()) {
            let id = self.driver(&knob.channel);
            match drivers.iter_mut().find(|(d, _, _)| *d == id) {
                Some((_, sum, _)) => *sum += t.abs(),
                None => drivers.push((id, t.abs(), 0.0)),
            }
        }

        // ② 逐项累加（env 用本通道的合计值，与项顺序无关）
        for (knob, t) in self.knobs.iter().zip(self_values.iter()) {
            let id = self.driver(&knob.channel);
            let env = drivers
                .iter()
                .find(|(d, _, _)| *d == id)
                .map(|(_, sum, _)| sum.clamp(0.0, 1.0))
                .unwrap_or(0.0);
            let term = knob.term(*t, env);
            if let Some((_, _, out)) = drivers.iter_mut().find(|(d, _, _)| *d == id) {
                *out += term;
            }
        }

        // ③ 展开到 52 通道：合成通道的成员共享同一份权重
        let mut weights = [0.0f32; FACE_CHANNEL_COUNT];
        for (index, name) in ARKIT_52.iter().enumerate() {
            let id = self.driver(name);
            if let Some((_, _, out)) = drivers.iter().find(|(d, _, _)| *d == id) {
                weights[index] = *out;
            }
        }
        weights
    }

    /// 按旋钮名取值（UI 侧传 `[("smile", 0.6), ("jaw_open", 0.3)]` 更直观）。
    ///
    /// 同名旋钮出现多次时取第一次；未出现的旋钮按 0 处理。
    pub fn evaluate_named(&self, values: &[(&str, f32)]) -> [f32; FACE_CHANNEL_COUNT] {
        let flat: Vec<f32> = self
            .knobs
            .iter()
            .map(|k| {
                values
                    .iter()
                    .find(|(name, _)| *name == k.name)
                    .map(|(_, v)| *v)
                    .unwrap_or(0.0)
            })
            .collect();
        self.evaluate(&flat)
    }

    /// 取某通道的权重（按 [`ARKIT_52`] 索引，未知通道返回 0）。
    pub fn weight_of(weights: &[f32; FACE_CHANNEL_COUNT], channel: &str) -> f32 {
        FaceChannel::from_name(channel).map_or(0.0, |c| weights[c.index()])
    }
}

// ---------------------------------------------------------------------------
// 合成通道合并（顶点集 Jaccard）
// ---------------------------------------------------------------------------

/// 单条 morph 的受影响顶点集（位移 > [`VERTEX_EPS`] 的顶点下标）。
pub fn channel_vertex_set(target: &MorphTarget) -> HashSet<usize> {
    target
        .deltas
        .iter()
        .enumerate()
        .filter(|(_, d)| d.position.length() > VERTEX_EPS)
        .map(|(i, _)| i)
        .collect()
}

/// 顶点集 Jaccard 相似度；两者皆空时记 0（空通道不该被当成「完全一样」）。
pub fn jaccard(a: &HashSet<usize>, b: &HashSet<usize>) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f32;
    let union = a.union(b).count() as f32;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

/// 按顶点集 Jaccard 把 morph 通道合并成合成通道（并查集，阈值传递）。
///
/// 只返回成员 ≥ 2 的组；单通道不生成合成关系。合并只影响驱动关系：调用方拿着这些组
/// 去构造 [`CurveLayer`]，[`ARKIT_52`] 的 52 个通道名一个都不会少。
pub fn merge_channels_by_jaccard(targets: &[MorphTarget], threshold: f32) -> Vec<CompositeChannel> {
    let threshold = threshold.clamp(0.0, 1.0);
    let sets: Vec<HashSet<usize>> = targets.iter().map(channel_vertex_set).collect();
    let n = targets.len();
    let mut parent: Vec<usize> = (0..n).collect();

    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }

    // 每条被合并的边记下来，用于回填组内最小 Jaccard
    let mut edges: Vec<(usize, usize, f32)> = Vec::new();
    for i in 0..n {
        for j in (i + 1)..n {
            if sets[i].is_empty() || sets[j].is_empty() {
                continue;
            }
            let sim = jaccard(&sets[i], &sets[j]);
            if sim >= threshold {
                edges.push((i, j, sim));
                let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                if ri != rj {
                    parent[rj] = ri;
                }
            }
        }
    }

    // 按首次出现顺序聚组（根的取值在全部 union 结束后再取，避免中间态）
    let roots: Vec<usize> = (0..n).map(|i| find(&mut parent, i)).collect();
    let mut group_of_root: Vec<Vec<usize>> = Vec::new();
    for i in 0..n {
        match group_of_root
            .iter()
            .position(|members| roots[members[0]] == roots[i])
        {
            Some(gi) => group_of_root[gi].push(i),
            None => group_of_root.push(vec![i]),
        }
    }

    group_of_root
        .into_iter()
        .filter(|members| members.len() >= 2)
        .map(|members| {
            // 组内最小 Jaccard 只取组内边
            let min_j = edges
                .iter()
                .filter(|(a, b, _)| members.contains(a) && members.contains(b))
                .map(|(_, _, s)| *s)
                .fold(1.0f32, f32::min);
            CompositeChannel::new(
                members.iter().map(|i| targets[*i].name.clone()).collect(),
                min_j,
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 幅度包络
// ---------------------------------------------------------------------------

/// 幅度包络的体检结果。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EnvelopeReport {
    /// 生效上限（米）。
    pub cap: f32,
    /// 压缩前单顶点最大跨通道位移和（米）。
    pub before: f32,
    /// 压缩后同项（米），恒 ≤ `cap`。
    pub after: f32,
    /// 被压缩的顶点数（> 0 表示包络真实生效，不是「没超所以没动」）。
    pub clamped: usize,
}

impl EnvelopeReport {
    /// 是否发生过压缩。
    pub fn saturated(&self) -> bool {
        self.clamped > 0
    }

    /// 压缩量（米）。
    pub fn reduced(&self) -> f32 {
        (self.before - self.after).max(0.0)
    }
}

/// 幅度包络（默认上限 [`DEFAULT_MAX_STACKED`]）：单顶点跨通道位移和超限时按比例压缩。
pub fn envelope_stacked(targets: &mut [MorphTarget]) -> EnvelopeReport {
    envelope_stacked_with_cap(targets, DEFAULT_MAX_STACKED)
}

/// 指定上限的幅度包络。压缩是**等比**的（各通道方向比例不变，保形），
/// 压缩计数与压缩前极值一并回报，便于上层记账而不是静默裁切。
pub fn envelope_stacked_with_cap(targets: &mut [MorphTarget], cap: f32) -> EnvelopeReport {
    let StackBudget {
        before,
        after,
        clamped,
    } = enforce_stacked_budget(targets, cap);
    EnvelopeReport {
        cap,
        before,
        after,
        clamped,
    }
}

// ---------------------------------------------------------------------------
// 内置配置
// ---------------------------------------------------------------------------

/// 方案稿 §6.2 定下的合成通道契约（组内 `min_jaccard` 见下）。
///
/// 这是**语义契约**，不是某份资产的实测快照：
/// - 口部四通道组：`default_male_mote3_facefix.glb` / `Bow_Attack_Seq_face_morph_shape.glb`
///   实测 J = 1.0，确认成立；
/// - 笑肌左右组：方案稿按峰值同 5.48mm、顶点数 520/518 推算 J ≈ 0.996。真实资产上左右
///   落**不同顶点块**，顶点集不相交（实测 J = 0），0.996 实为顶点数比。左右配对只能靠
///   语义成对合并（`nh curve-semantic <asset>` 的对账段会逐对打出 J 与顶点比）。
///
/// 有资产在手时用 [`merge_channels_by_jaccard`] 复算，结论以对账结果为准。
pub fn measured_composites() -> Vec<CompositeChannel> {
    vec![
        CompositeChannel::new(
            vec![
                "mouthLeft".to_string(),
                "mouthRight".to_string(),
                "mouthPucker".to_string(),
                "mouthFunnel".to_string(),
            ],
            1.0,
        ),
        CompositeChannel::new(
            vec!["mouthSmileLeft".to_string(), "mouthSmileRight".to_string()],
            0.996,
        ),
    ]
}

/// 默认语义旋钮表（14 项，覆盖眼部 / 眉 / 下颌 / 口部 / 颊 / 鼻 / 舌）。
///
/// 左中右成对的通道只写一侧：合成通道会把它摊到全部成员，写两侧反而会重复出力
/// （`env` 会把重复的份量压回去，但那不是配置该犯的错）。
pub fn builtin_knobs() -> Vec<SemanticKnob> {
    vec![
        SemanticKnob::new("eye_close", "eyeBlinkLeft", CurveKind::Linear),
        SemanticKnob::new("eye_squint", "eyeSquintLeft", CurveKind::SmoothStep).with_gain(0.7),
        SemanticKnob::new("eye_wide", "eyeWideLeft", CurveKind::SmoothStep).with_gain(0.7),
        SemanticKnob::new("brow_up", "browInnerUp", CurveKind::SmoothStep).with_gain(0.9),
        SemanticKnob::new("brow_down", "browDownLeft", CurveKind::Linear).with_gain(0.8),
        SemanticKnob::new("jaw_open", "jawOpen", CurveKind::Pow(1.35)),
        SemanticKnob::new("jaw_side", "jawLeft", CurveKind::Linear).with_gain(0.6),
        SemanticKnob::new("smile", "mouthSmileLeft", CurveKind::SmoothStep).with_gain(0.85),
        SemanticKnob::new("mouth_wide", "mouthLeft", CurveKind::Linear).with_gain(0.6),
        SemanticKnob::new("mouth_round", "mouthPucker", CurveKind::SmoothStep).with_gain(0.6),
        SemanticKnob::new("mouth_roll", "mouthRollLower", CurveKind::Step)
            .with_gain(0.5)
            .with_clamp(0.0, 0.5),
        SemanticKnob::new("nose_sneer", "noseSneerLeft", CurveKind::Linear).with_gain(0.7),
        SemanticKnob::new("cheek_puff", "cheekPuff", CurveKind::SmoothStep).with_gain(0.9),
        SemanticKnob::new("tongue_out", "tongueOut", CurveKind::Step).with_gain(0.8),
    ]
}

/// 默认可用的曲线语义层：内置旋钮 + §6.2 实测合成通道。
pub fn builtin_curve_layer() -> CurveLayer {
    CurveLayer::new(builtin_knobs(), measured_composites())
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;
    use nh_mesh::MorphDelta;

    fn target(name: &str, moved: &[(usize, f32)]) -> MorphTarget {
        let count = moved.iter().map(|(i, _)| i + 1).max().unwrap_or(0);
        let mut t = MorphTarget::new(name, count);
        for (i, mm) in moved {
            t.deltas[*i] = MorphDelta {
                position: Vec3::new(0.0, 0.0, mm * 0.001),
                ..Default::default()
            };
        }
        t
    }

    // ---- 曲线 ----

    #[test]
    fn curves_hit_their_endpoints() {
        for curve in [
            CurveKind::Linear,
            CurveKind::Step,
            CurveKind::SmoothStep,
            CurveKind::Pow(2.0),
            CurveKind::Pow(0.5),
        ] {
            assert!(curve.eval(0.0).abs() < 1e-6, "{curve:?} f(0)");
            assert!((curve.eval(1.0) - 1.0).abs() < 1e-6, "{curve:?} f(1)");
            // 越界输入夹回 [0,1]，NaN 当 0
            assert!((curve.eval(3.7) - 1.0).abs() < 1e-6);
            assert!(curve.eval(-2.0).abs() < 1e-6);
            assert!(curve.eval(f32::NAN).abs() < 1e-6);
        }
    }

    #[test]
    fn curves_are_monotonic() {
        let curves = [
            CurveKind::Linear,
            CurveKind::Step,
            CurveKind::SmoothStep,
            CurveKind::Pow(1.35),
            CurveKind::Pow(0.6),
        ];
        for curve in curves {
            let mut prev = curve.eval(0.0);
            for step in 1..=100 {
                let v = curve.eval(step as f32 / 100.0);
                assert!(v >= prev - 1e-6, "{curve:?} 在 {step}% 处回退");
                prev = v;
            }
        }
    }

    #[test]
    fn curve_shape_matches_definition() {
        // 线性中点 0.5；平滑阶跃中点 0.5 但两端更缓；幂 > 1 前段更缓
        assert!((CurveKind::Linear.eval(0.5) - 0.5).abs() < 1e-6);
        assert!((CurveKind::SmoothStep.eval(0.5) - 0.5).abs() < 1e-6);
        assert!(CurveKind::SmoothStep.eval(0.25) < CurveKind::Linear.eval(0.25));
        assert!(CurveKind::SmoothStep.eval(0.75) > CurveKind::Linear.eval(0.75));
        assert!(CurveKind::Pow(2.0).eval(0.5) < CurveKind::Linear.eval(0.5));
        // 阶跃只有两档
        assert_eq!(CurveKind::Step.eval(0.49), 0.0);
        assert_eq!(CurveKind::Step.eval(0.5), 1.0);
    }

    #[test]
    fn curve_tags_round_trip() {
        for curve in [
            CurveKind::Linear,
            CurveKind::Step,
            CurveKind::SmoothStep,
            CurveKind::Pow(1.35),
        ] {
            let text = curve.describe();
            assert_eq!(CurveKind::parse(&text), Some(curve), "解析 {text} 失败");
        }
        assert_eq!(CurveKind::parse("Smooth_Step"), Some(CurveKind::SmoothStep));
        assert_eq!(CurveKind::parse("bogus"), None);
    }

    // ---- 求值 / env 抑制 ----

    #[test]
    fn single_knob_scales_with_env() {
        let layer = CurveLayer::from_knobs(vec![SemanticKnob::new(
            "jaw_open",
            "jawOpen",
            CurveKind::Linear,
        )]);
        // env = clamp(|t|) = t，故 t=0.5 时 out = 0.5 × 0.5 = 0.25
        let w = layer.evaluate(&[0.5]);
        assert!((CurveLayer::weight_of(&w, "jawOpen") - 0.25).abs() < 1e-6);
        // 满量程仍给满（env 不会把满推压成半推）
        let full = layer.evaluate(&[1.0]);
        assert!((CurveLayer::weight_of(&full, "jawOpen") - 1.0).abs() < 1e-6);
    }

    #[test]
    fn env_suppresses_multi_knob_stacking() {
        // 两个旋钮同驱一条通道，各自 0.8
        let layer = CurveLayer::from_knobs(vec![
            SemanticKnob::new("a", "jawOpen", CurveKind::Linear).with_gain(0.5),
            SemanticKnob::new("b", "jawOpen", CurveKind::Linear).with_gain(0.5),
        ]);
        let w = layer.evaluate(&[0.8, 0.8]);
        let out = CurveLayer::weight_of(&w, "jawOpen");
        // Σ|w| = 1.6 → env 夹到 1；若没有 env，两项线性相加应为 0.5×0.8+0.5×0.8 = 0.8
        assert!((out - 0.8).abs() < 1e-6, "env 未生效：{out}");
        // 低值区 env 起衰减作用：两项各 0.3，Σ|w| = 0.6 < 1
        let low = CurveLayer::weight_of(&layer.evaluate(&[0.3, 0.3]), "jawOpen");
        assert!(low < 0.3, "env 未抑制：{low}");
        assert!((low - (0.5 * 0.3 * 0.6 + 0.5 * 0.3 * 0.6)).abs() < 1e-6);
    }

    #[test]
    fn term_clamp_stops_overshoot() {
        let knob = SemanticKnob::new("smile", "mouthSmileLeft", CurveKind::Linear)
            .with_gain(2.0)
            .with_clamp(0.0, 0.9);
        // gain 2.0 × 1.0 × env 1.0 = 2.0 → 夹到 0.9
        assert!((knob.term(1.0, 1.0) - 0.9).abs() < 1e-6);
        // 反序 clamp 自动纠正
        let flipped = knob.clone().with_clamp(0.9, 0.0);
        assert!((flipped.term(1.0, 1.0) - 0.9).abs() < 1e-6);
    }

    #[test]
    fn evaluate_always_returns_52_slots() {
        let layer = builtin_curve_layer();
        let w = layer.evaluate(&[]);
        assert_eq!(w.len(), FACE_CHANNEL_COUNT);
        assert!(w.iter().all(|v| *v == 0.0), "空输入应全 0");
        // 未知通道名不产生权重，也不会 panic
        assert_eq!(CurveLayer::weight_of(&w, "shape_nose_tip"), 0.0);
    }

    // ---- 合成通道 ----

    #[test]
    fn jaccard_merge_finds_measured_groups() {
        // 四通道顶点集完全相同（J=1.0）
        let quad = [(0usize, 1.0f32), (5, 1.0), (9, 1.0), (17, 1.0)];
        // 左笑 520 顶点、右笑 518 顶点，差 2 个 → J ≈ 0.9962
        let mut smile_l: Vec<(usize, f32)> = (0..518).map(|i| (i + 100, 5.48)).collect();
        smile_l.push((700, 0.5));
        smile_l.push((701, 0.5));
        let smile_r: Vec<(usize, f32)> = (0..518).map(|i| (i + 100, 5.48)).collect();
        // 干扰项：眼睛通道，顶点集不重叠
        let blink: Vec<(usize, f32)> = (0..40).map(|i| (i + 2000, 3.0)).collect();

        let targets = vec![
            target("mouthLeft", &quad),
            target("mouthRight", &quad),
            target("mouthPucker", &quad),
            target("mouthFunnel", &quad),
            target("mouthSmileLeft", &smile_l),
            target("mouthSmileRight", &smile_r),
            target("eyeBlinkLeft", &blink),
        ];
        let groups = merge_channels_by_jaccard(&targets, JACCARD_MERGE_THRESHOLD);
        assert_eq!(groups.len(), 2, "应只出现两组：{groups:?}");

        let quad_group = groups
            .iter()
            .find(|g| g.members.contains(&"mouthLeft".to_string()))
            .expect("四通道组缺失");
        assert_eq!(
            quad_group.members,
            vec![
                "mouthLeft".to_string(),
                "mouthRight".to_string(),
                "mouthPucker".to_string(),
                "mouthFunnel".to_string()
            ]
        );
        assert!((quad_group.min_jaccard - 1.0).abs() < 1e-6);

        let smile_group = groups
            .iter()
            .find(|g| g.members.contains(&"mouthSmileLeft".to_string()))
            .expect("笑肌组缺失");
        assert_eq!(
            smile_group.members,
            vec!["mouthSmileLeft".to_string(), "mouthSmileRight".to_string()]
        );
        assert!(
            (smile_group.min_jaccard - 518.0 / 520.0).abs() < 1e-3,
            "J 实测 {}",
            smile_group.min_jaccard
        );
        // 眼睛通道不该被并进任何组
        assert!(groups
            .iter()
            .all(|g| !g.members.contains(&"eyeBlinkLeft".to_string())));
    }

    #[test]
    fn merged_members_keep_all_52_names() {
        let layer = builtin_curve_layer();
        // 合成通道只改驱动关系：52 名一个不少
        assert_eq!(ARKIT_52.len(), 52);
        let w = layer.evaluate_named(&[("smile", 1.0)]);
        for name in ARKIT_52 {
            let _ = CurveLayer::weight_of(&w, name); // 每个名字都能索引到
        }
        // 笑肌合成：驱动左笑即等于驱动右笑
        let left = CurveLayer::weight_of(&w, "mouthSmileLeft");
        let right = CurveLayer::weight_of(&w, "mouthSmileRight");
        assert!((left - right).abs() < 1e-6);
        assert!(left > 0.0);
        // 口部四通道组：驱动 mouth_wide 即四通道同步
        let w2 = layer.evaluate_named(&[("mouth_wide", 1.0)]);
        let vals: Vec<f32> = ["mouthLeft", "mouthRight", "mouthPucker", "mouthFunnel"]
            .iter()
            .map(|n| CurveLayer::weight_of(&w2, n))
            .collect();
        assert!(vals.iter().all(|v| (*v - vals[0]).abs() < 1e-6), "{vals:?}");
        assert!(vals[0] > 0.0);
        // 与另一组互不串味
        assert_eq!(CurveLayer::weight_of(&w2, "mouthSmileLeft"), 0.0);
    }

    #[test]
    fn driver_and_driven_channels_are_consistent() {
        let layer = builtin_curve_layer();
        let driver = layer.driver("mouthSmileLeft");
        assert_eq!(driver, layer.driver("mouthSmileRight"));
        assert_eq!(layer.driven_channels("mouthSmileLeft").len(), 2);
        // 非合成通道：驱动单元是它自己
        assert_eq!(layer.driver("jawOpen"), "jawOpen");
        assert_eq!(
            layer.driven_channels("jawOpen"),
            vec!["jawOpen".to_string()]
        );
        // 大小写 / 下划线不敏感
        assert_eq!(layer.driver("Jaw_Open"), "jawOpen");
    }

    #[test]
    fn mirrored_sides_are_disjoint_so_contract_not_jaccard() {
        // 真实资产口径：左笑 520 顶点，右笑 518 顶点，但落在左右两块不同顶点上
        let left: Vec<(usize, f32)> = (0..520).map(|i| (i + 100, 5.48)).collect();
        let right: Vec<(usize, f32)> = (0..518).map(|i| (i + 9000, 5.48)).collect();
        let targets = vec![
            target("mouthSmileLeft", &left),
            target("mouthSmileRight", &right),
        ];
        let j = jaccard(
            &channel_vertex_set(&targets[0]),
            &channel_vertex_set(&targets[1]),
        );
        assert!(j.abs() < 1e-6, "左右顶点集本就不相交，J 应为 0：{j}");
        let groups = merge_channels_by_jaccard(&targets, JACCARD_MERGE_THRESHOLD);
        assert!(
            groups.is_empty(),
            "左右不相交时 Jaccard 不该合并：{groups:?}"
        );
        // 契约层仍然把左右并成一个合成通道，一次出力双侧同驱（方案稿 §6.2 的意图）
        let layer = builtin_curve_layer();
        assert_eq!(
            layer.driver("mouthSmileLeft"),
            layer.driver("mouthSmileRight")
        );
        assert_eq!(layer.driven_channels("mouthSmileLeft").len(), 2);
    }

    // ---- 幅度包络 ----

    #[test]
    fn envelope_clamps_to_20mm_and_counts() {
        // 三条通道同时在同一顶点上堆 10mm → 30mm，超 20mm 上限
        let heavy = [(3usize, 10.0f32), (8, 10.0)];
        let mut targets = vec![
            target("a", &heavy),
            target("b", &heavy),
            target("c", &heavy),
        ];
        let report = envelope_stacked(&mut targets);
        assert_eq!(report.cap, DEFAULT_MAX_STACKED);
        assert!(report.saturated(), "应发生压缩");
        assert_eq!(report.clamped, 2, "两个顶点超限");
        assert!(
            (report.before - 0.030).abs() < 1e-5,
            "压缩前 {}",
            report.before
        );
        assert!(report.after <= DEFAULT_MAX_STACKED + 1e-6);

        // 压缩后逐顶点位移和 ≤ 20mm，且不是「只砍一条通道」（三条等量）
        for vi in [3usize, 8] {
            let sum: f32 = targets.iter().map(|t| t.deltas[vi].position.length()).sum();
            assert!(sum <= DEFAULT_MAX_STACKED + 1e-6, "顶点 {vi} 位移和 {sum}");
            let each: Vec<f32> = targets
                .iter()
                .map(|t| t.deltas[vi].position.length())
                .collect();
            assert!((each[0] - each[1]).abs() < 1e-6 && (each[1] - each[2]).abs() < 1e-6);
        }
        // 未超限的顶点原样保留（包络不静默裁切全表）
        assert_eq!(targets[0].deltas[0].position, Vec3::ZERO);
    }

    #[test]
    fn envelope_is_noop_when_under_budget() {
        let light = [(1usize, 4.0f32), (2, 4.0)];
        let mut targets = vec![target("a", &light), target("b", &light)];
        let report = envelope_stacked(&mut targets);
        assert!(!report.saturated());
        assert_eq!(report.clamped, 0);
        assert!(report.after <= DEFAULT_MAX_STACKED);
        assert_eq!(report.reduced(), 0.0);
        // 未超限时一个字节都不动
        assert!((targets[0].deltas[1].position.length() - 0.004).abs() < 1e-6);
    }

    #[test]
    fn envelope_honours_custom_cap() {
        let heavy = [(0usize, 6.0f32)];
        let mut targets = vec![target("a", &heavy), target("b", &heavy)];
        let report = envelope_stacked_with_cap(&mut targets, 0.008);
        assert_eq!(report.clamped, 1);
        let sum: f32 = targets.iter().map(|t| t.deltas[0].position.length()).sum();
        assert!(sum <= 0.008 + 1e-6, "自定义上限失效：{sum}");
    }
}
