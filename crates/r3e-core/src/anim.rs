//! 节点级动画（P3）：烘焙后的 TRS 关键帧、采样与场景内动画实例。
//!
//! 数据来源是资产层（`r3e-asset`）从 FBX 动画栈烘焙出来的关键帧表，本模块只做
//! 纯数据承载与求值，不认识 ufbx、也不认识渲染。
//!
//! 时间轴约定：
//!
//! * 所有关键帧时间都已重基到 0（`time_begin` 被减掉），因此 `clip.duration`
//!   就是可直接循环的长度；
//! * `AnimInstance::time` 是播放器自己的本地时间，取模/截断只发生在采样前。

use std::sync::Arc;

use glam::{Quat, Vec3};

use crate::{NodeId, Transform};

/// 一条烘焙后的 TRS 关键帧。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimKey {
    /// 相对片段起点的时间（秒）。
    pub time: f32,
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl AnimKey {
    pub fn transform(&self) -> Transform {
        Transform::new(self.position, self.rotation, self.scale)
    }
}

/// 单个节点的动画轨道：按时间升序的关键帧序列。
#[derive(Debug, Clone, Default)]
pub struct AnimTrack {
    /// 资产内节点路径（如 `RootNode/Arm/Hand`），用于日志与脚本定位。
    pub node_path: String,
    /// 资产内节点下标（`NodeAsset::index`）。
    pub node_index: u32,
    pub keys: Vec<AnimKey>,
    /// 采样语义：`true` = STEP —— 保持左侧关键帧的值直到下一个关键帧，
    /// 对应 glTF `sampler.interpolation = "STEP"`。
    ///
    /// 不能靠「把关键帧加密成台阶」来模拟：加密后运行时仍在台阶内部做 lerp，
    /// 只是把跳变提前了一个 ε，等于把一个确定语义换成一个数值近似。
    /// 加这一个 bool 的代价是所有构造点都要显式声明，收益是
    /// `InterpolationTest` 的 3 条 STEP 轨道与参考实现**逐帧相同**。
    pub step: bool,
}

impl AnimTrack {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// 轨道自身的首末时间。
    pub fn time_range(&self) -> (f32, f32) {
        match (self.keys.first(), self.keys.last()) {
            (Some(a), Some(b)) => (a.time, b.time),
            _ => (0.0, 0.0),
        }
    }

    /// 在 `time` 秒处采样：位置 / 缩放线性插值，旋转球面插值。
    ///
    /// 超出首末关键帧时钳到端点（循环由调用方按 `clip.duration` 取模完成）。
    pub fn sample(&self, time: f32) -> Option<Transform> {
        let first = self.keys.first()?;
        if self.keys.len() == 1 {
            return Some(first.transform());
        }
        if time <= first.time {
            return Some(first.transform());
        }
        let last = self.keys.last()?;
        if time >= last.time {
            return Some(last.transform());
        }

        // 二分找到最后一个 `key.time <= time` 的下标
        let mut lo = 0usize;
        let mut hi = self.keys.len() - 1;
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if self.keys[mid].time <= time {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let a = &self.keys[lo];
        let b = &self.keys[hi];
        // STEP 轨道：`lo` 之前已经保证 `keys[lo].time <= time < keys[hi].time`，
        // 所以「保持左侧值」就是直接返回 `a`，不做任何插值。
        if self.step {
            return Some(a.transform());
        }
        let span = b.time - a.time;
        let t = if span > 1e-6 {
            ((time - a.time) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };

        Some(Transform::new(
            a.position.lerp(b.position, t),
            // slerp 处理符号翻转，避免 180° 附近绕远路；归一化失败时退回前一个关键帧
            a.rotation.slerp(b.rotation, t),
            a.scale.lerp(b.scale, t),
        ))
    }
}

/// 一个动画片段：名称 + 时长 + 各节点轨道。
#[derive(Debug, Clone, Default)]
pub struct AnimClip {
    pub name: String,
    /// 片段时长（秒），由最早/最晚关键帧推导。
    pub duration: f32,
    pub tracks: Vec<AnimTrack>,
}

impl AnimClip {
    /// 采样整段片段，返回 `(轨道下标, 变换)`。未到时间的轨道按端点钳制。
    pub fn sample_all(&self, time: f32) -> Vec<(u32, Transform)> {
        let mut out = Vec::with_capacity(self.tracks.len());
        for (i, track) in self.tracks.iter().enumerate() {
            if let Some(t) = track.sample(time) {
                out.push((i as u32, t));
            }
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    /// 按名字查找轨道（大小写不敏感，兼容 `Idle` / `idle` 两种写法）。
    pub fn track_index(&self, node_path: &str) -> Option<u32> {
        self.tracks
            .iter()
            .position(|t| t.node_path.eq_ignore_ascii_case(node_path))
            .map(|i| i as u32)
    }

    /// 按「资产内节点下标优先、路径兜底」定位轨道，用于切片段时重绑。
    pub fn track_of(&self, node_index: u32, node_path: &str) -> Option<u32> {
        self.tracks
            .iter()
            .position(|t| t.node_index == node_index)
            .or_else(|| {
                self.tracks
                    .iter()
                    .position(|t| t.node_path.eq_ignore_ascii_case(node_path))
            })
            .map(|i| i as u32)
    }
}

/// 一条 morph 权重轨的关键帧插值方式（glTF §3.11 的 sampler.interpolation）。
///
/// 与节点 TRS 的区别：TRS 的 CUBICSPLINE 只能「加密成更多关键帧」（`AnimKey` 装不下
/// 切线），权重是标量，可以按段做精确 Hermite —— 更便宜也更准，且不会把关键帧表
/// 放大 3~4 倍。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MorphInterp {
    #[default]
    Linear,
    /// 区间内保持前一帧（左闭右开），末键钳制。
    Step,
    /// 逐段三次 Hermite：`m0` = 前键出切线、`m1` = 后键入切线（值/秒）。
    Cubic,
}

/// 一条 morph 权重轨：某个网格的某个形状随时间变化。
#[derive(Debug, Clone, Default)]
pub struct MorphTrack {
    pub mesh: u32,
    pub target: u32,
    pub times: Vec<f32>,
    pub weights: Vec<f32>,
    /// 入切线（仅 [`MorphInterp::Cubic`]，与 `weights` 等长：每个关键帧一个值）。
    ///
    /// glTF 的 CUBICSPLINE 每个关键帧给 `[in, value, out]`，in / out 的单位是
    /// 「值 / 秒」，求值时乘区间长度。
    pub in_tangents: Vec<f32>,
    /// 出切线（仅 Cubic，口径同 [`Self::in_tangents`]）。
    pub out_tangents: Vec<f32>,
    /// 插值方式。缺切线却标成 Cubic 属于非法轨道（导入期就拒绝），运行期退回线性。
    pub interp: MorphInterp,
}

impl MorphTrack {
    /// 按时间采样权重；空轨返回 `None`。端点按首/末关键帧钳制。
    pub fn sample(&self, time: f32) -> Option<f32> {
        if self.times.is_empty() || self.weights.len() != self.times.len() {
            return None;
        }
        if time <= self.times[0] {
            return Some(self.weights[0]);
        }
        let last = self.times.len() - 1;
        if time >= self.times[last] {
            return Some(self.weights[last]);
        }
        let mut i = 0usize;
        while i + 1 < self.times.len() && self.times[i + 1] <= time {
            i += 1;
        }
        match self.interp {
            MorphInterp::Step => Some(self.weights[i]),
            MorphInterp::Linear => {
                let span = (self.times[i + 1] - self.times[i]).max(1e-6);
                let s = ((time - self.times[i]) / span).clamp(0.0, 1.0);
                Some(self.weights[i] + (self.weights[i + 1] - self.weights[i]) * s)
            }
            MorphInterp::Cubic => {
                // 切线缺失（轨道被手改成 Cubic 但没填）时退回线性，绝不产出 NaN。
                let (Some(m0), Some(m1)) = (
                    self.out_tangents.get(i).copied(),
                    self.in_tangents.get(i + 1).copied(),
                ) else {
                    let span = (self.times[i + 1] - self.times[i]).max(1e-6);
                    let s = ((time - self.times[i]) / span).clamp(0.0, 1.0);
                    return Some(self.weights[i] + (self.weights[i + 1] - self.weights[i]) * s);
                };
                let span = self.times[i + 1] - self.times[i];
                let s = if span.abs() < 1e-9 {
                    0.0
                } else {
                    (time - self.times[i]) / span
                };
                Some(hermite_scalar(
                    self.weights[i],
                    self.weights[i + 1],
                    m0,
                    m1,
                    span,
                    s,
                ))
            }
        }
    }
}

/// glTF 附录 C 的标量三次 Hermite：`h00·p0 + h10·Δt·m0 + h01·p1 + h11·Δt·m1`。
///
/// 与 TRS 侧的 `hermite_arr` 同一公式（`Δt` 乘在切线上，因为 glTF 的切线单位是
/// 「值 / 秒」而不是「值 / 区间」）。关键帧非均匀时 `Δt` 必须逐段取真实跨度 ——
/// 用均匀假设会把第二段的值算错（方案 §7.4 C-1 的判别力就是这么来的）。
fn hermite_scalar(p0: f32, p1: f32, m0: f32, m1: f32, td: f32, s: f32) -> f32 {
    let s2 = s * s;
    let s3 = s2 * s;
    let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
    let h10 = s3 - 2.0 * s2 + s;
    let h01 = -2.0 * s3 + 3.0 * s2;
    let h11 = s3 - s2;
    h00 * p0 + h10 * td * m0 + h01 * p1 + h11 * td * m1
}

/// 一段 morph 权重动画（与节点 TRS 动画分开）。
#[derive(Debug, Clone, Default)]
pub struct MorphClip {
    pub name: String,
    pub duration: f32,
    pub tracks: Vec<MorphTrack>,
}

impl MorphClip {
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    /// 采样整段：返回 `(mesh, target, weight)`。
    pub fn sample_all(&self, time: f32) -> Vec<(u32, u32, f32)> {
        self.tracks
            .iter()
            .filter_map(|track| {
                track
                    .sample(time)
                    .map(|weight| (track.mesh, track.target, weight))
            })
            .collect()
    }
}

/// 一条「片段轨道 → 场景节点」的绑定。
///
/// 同时记录资产内节点下标与节点路径：切片段时优先按下标找轨道（最稳），
/// 下标缺失（例如另一份 FBX 的同一骨架）再退回路径匹配。
#[derive(Debug, Clone)]
pub struct AnimBinding {
    /// 被驱动的场景节点。
    pub node: NodeId,
    /// 资产内节点下标（`AnimTrack::node_index`）。
    pub node_index: u32,
    /// 资产内节点路径（`AnimTrack::node_path`）。
    pub path: String,
    /// 当前片段内的轨道下标。
    pub track: u32,
}

/// 「该片段没有这条轨道」的哨兵下标（用于交叉淡入期间保留旧片段独有轨道）。
pub const NO_TRACK: u32 = u32::MAX;

/// 把播放时间折算成片段内时间：循环取模，非循环钳到 `[0, duration]`。
pub fn wrap_time(time: f32, looping: bool, duration: f32) -> f32 {
    let duration = duration.max(1e-4);
    if looping {
        // rem_euclid 保证负速度（倒放）也落在 [0, duration)
        time.rem_euclid(duration)
    } else {
        time.clamp(0.0, duration)
    }
}

/// 两个位姿之间按权重混合（`w = 0` 全取 `from`，`w = 1` 全取 `to`）。
///
/// 位置 / 缩放线性插值，旋转球面插值——与关键帧插值口径一致，避免四元数直接线性
/// 插值在 180° 附近出现体积塌缩。
pub fn blend_transform(from: &Transform, to: &Transform, w: f32) -> Transform {
    let w = w.clamp(0.0, 1.0);
    Transform::new(
        from.position.lerp(to.position, w),
        from.rotation.slerp(to.rotation, w),
        from.scale.lerp(to.scale, w),
    )
}

/// 交叉淡入（cross-fade）状态：切片段之前那一片段的快照。
///
/// 过渡期间两套片段各自按自己的时间推进，逐轨道混合后写回节点，因此不需要复制
/// 骨架节点、也不需要在渲染层做双份蒙皮权重。
#[derive(Debug, Clone)]
pub struct AnimFade {
    /// 过渡的「旧片段」。
    pub clip: Arc<AnimClip>,
    /// 旧片段的本地时间（秒，未取模）。
    pub time: f32,
    /// 旧片段的播放速度（切片段那一刻冻结，不跟随 `set_anim_speed` 改动）。
    pub speed: f32,
    pub looping: bool,
    /// 与 `AnimInstance::bindings` 同序：旧片段里对应的轨道下标，`NO_TRACK` 表示没有。
    pub tracks: Vec<u32>,
    /// 已过渡时长（秒）。
    pub elapsed: f32,
    /// 过渡总时长（秒）。
    pub duration: f32,
}

impl AnimFade {
    /// 新片段当前应占的权重（0 → 1，smoothstep 缓入缓出）。
    pub fn weight(&self) -> f32 {
        let t = (self.elapsed / self.duration.max(1e-6)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// 旧片段当前应采样的片段内时间。
    pub fn sample_time(&self) -> f32 {
        wrap_time(self.time, self.looping, self.clip.duration)
    }
}

/// 场景里的一个动画实例：绑定一个片段 + 一组场景节点 + 播放状态。
///
/// 一个资产实例（一次 `assets[]` 声明）对应一个实例；轨道按「资产内节点路径 →
/// 场景节点」的映射绑定，因此同一片段可以被多个实例复用（`Arc` 共享）。
#[derive(Debug, Clone)]
pub struct AnimInstance {
    /// 实例名，用于脚本 `play_anim` 定位与日志。
    pub name: String,
    pub clip: Arc<AnimClip>,
    /// 绑定表；节点被销毁时该绑定自动失效（跳过写回）。
    pub bindings: Vec<AnimBinding>,
    /// 播放本地时间（秒，未取模）。
    pub time: f32,
    /// 播放速度（1.0 = 原始速度，可为负用于倒放）。
    pub speed: f32,
    pub looping: bool,
    pub playing: bool,
    /// 正在进行的交叉淡入（`None` = 单片段直出）。
    pub fade: Option<AnimFade>,
    /// 混合树层（扩展十八 A）：主片段姿态之上按挂载顺序叠加，语义见 [`crate::anim_blend`]。
    ///
    /// 层不受 [`Self::set_clip`] / [`Self::cross_fade`] 影响——切主片段是「换动作」，
    /// 而层是同时进行的分层动作（上半身攻击、呼吸叠加），合成由
    /// [`crate::Scene::update_animations`] 统一完成。
    pub layers: Vec<crate::anim_blend::AnimLayer>,
    /// 事件轨道（M2 F02）：从场景 `assets[].anim.events` 拷来的运行期缓存。
    ///
    /// 存在**实例**上而不是「按片段查」：同一片段可被多个实例复用，而事件是场景级的
    /// （D21 FP1=B），不同实例的事件表本来就可以不一样；实例换成另一段片段后，
    /// 声明里带 `clip` 的事件按名字过滤（见 [`crate::anim_event_fire`]）。
    pub events: Vec<crate::anim_event::AnimEventDecl>,
    /// 事件帧率（同 `AnimDecl.fps`）：`None` 按 [`crate::anim_event::DEFAULT_EVENT_FPS`] 折算。
    pub event_fps: Option<u32>,
    /// M1：骨架根绑定（`bindings` 里 `node` 落在这些节点上的，平移在采样阶段恒置零）。
    ///
    /// 存的是**节点 id** 而不是 `node_index`：`node_index` 是骨架内序号，
    /// 手工搭骨架 / 测试夹具里常常整列填 0（多个不同节点同号），拿它做身份判定
    /// 会把根绑定的清零误伤到兄弟节点上。节点 id 在场景内唯一，才是可靠口径。
    ///
    /// 为空时 [`crate::Scene::update_animations`] 会按场景层级自动推断一次并回填
    /// （见 `Scene::resolve_anim_root_nodes`）：层级上再没有其它绑定节点做祖先的那些
    /// 就是根。显式写死优先，用于脚本手工造的骨架。
    pub root_nodes: Vec<crate::NodeId>,
    /// 两骨骼 IK 运行期状态（M2 F04）：声明 + 每帧计数。
    ///
    /// 未声明 `ik` 时 `update_animations` 尾部那次 `apply_foot_ik` 在首次扫描后就返回，
    /// 逐帧姿态与 F02 / F03 一致（判据④）。
    pub ik: crate::anim_ik::IkState,
}

impl AnimInstance {
    pub fn new(name: impl Into<String>, clip: Arc<AnimClip>) -> Self {
        Self {
            name: name.into(),
            clip,
            bindings: Vec::new(),
            time: 0.0,
            speed: 1.0,
            looping: true,
            playing: true,
            fade: None,
            layers: Vec::new(),
            events: Vec::new(),
            event_fps: None,
            root_nodes: Vec::new(),
            ik: Default::default(),
        }
    }

    /// 当前应采样的片段内时间。
    pub fn sample_time(&self) -> f32 {
        wrap_time(self.time, self.looping, self.clip.duration)
    }

    /// 新片段当前权重：无过渡时为 1.0，过渡中按 smoothstep 从 0 涨到 1。
    pub fn fade_weight(&self) -> f32 {
        self.fade.as_ref().map(AnimFade::weight).unwrap_or(1.0)
    }

    /// 旧片段当前应采样的片段内时间；无过渡时为 `None`。
    pub fn fade_sample_time(&self) -> Option<f32> {
        self.fade.as_ref().map(AnimFade::sample_time)
    }

    /// 推进时间；非循环播放到末尾后自动停止。过渡随访同步推进，走完自动丢弃。
    pub fn advance(&mut self, dt: f32) {
        // 层先推进：主片段暂停时层仍要能淡出 / 自行播放，因此不受下面的提前返回影响
        for layer in &mut self.layers {
            layer.advance(dt);
        }
        if !self.playing {
            return;
        }
        self.time += dt * self.speed;
        if !self.looping {
            let duration = self.clip.duration.max(1e-4);
            if self.time >= duration {
                self.time = duration;
                self.playing = false;
            } else if self.time <= 0.0 && self.speed < 0.0 {
                self.time = 0.0;
                self.playing = false;
            }
        }

        let mut finished = false;
        if let Some(fade) = self.fade.as_mut() {
            fade.elapsed += dt;
            // 旧片段按自己冻结的速度继续走，避免切片段瞬间姿态跳变
            fade.time += dt * fade.speed;
            finished = fade.elapsed >= fade.duration;
        }
        if finished {
            self.fade = None;
        }
    }

    /// 轨道数（日志用）。
    pub fn track_count(&self) -> usize {
        self.bindings.len()
    }

    /// 换一个片段继续播放（同一骨架的不同动作，如走→跑→攻击）。
    ///
    /// 绑定表按节点下标/路径重新对齐到新片段的轨道，因此不需要重新 spawn 节点树；
    /// 时间归零并恢复播放，符合「换动作从头播」的直觉。找不到轨道的绑定会被丢弃，
    /// 避免每帧做无效查找。
    pub fn set_clip(&mut self, clip: Arc<AnimClip>) {
        self.fade = None;
        self.bindings
            .retain_mut(|b| match clip.track_of(b.node_index, &b.path) {
                Some(track) => {
                    b.track = track;
                    true
                }
                None => false,
            });
        self.clip = clip;
        self.time = 0.0;
        self.playing = true;
    }

    /// 带交叉淡入地换片段：过渡期间旧片段继续推进并逐轨道与新片段加权混合。
    ///
    /// `duration <= 0`（或片段相同）等价于硬切，直接走 [`Self::set_clip`]。
    /// 与硬切的另一处差别是绑定表不裁剪：新片段缺的轨道保留为 [`NO_TRACK`]，
    /// 过渡期间由旧片段继续驱动，过渡结束后该节点停在旧片段的末姿态。
    pub fn cross_fade(&mut self, clip: Arc<AnimClip>, duration: f32) {
        if duration <= 0.0 || clip.name == self.clip.name {
            self.set_clip(clip);
            return;
        }
        let fade = AnimFade {
            clip: self.clip.clone(),
            time: self.time,
            speed: self.speed,
            looping: self.looping,
            tracks: self.bindings.iter().map(|b| b.track).collect(),
            elapsed: 0.0,
            duration,
        };
        for b in self.bindings.iter_mut() {
            b.track = clip.track_of(b.node_index, &b.path).unwrap_or(NO_TRACK);
        }
        self.clip = clip;
        self.fade = Some(fade);
        self.time = 0.0;
        self.playing = true;
    }
}

/// 把轨道的关键帧时间整体平移，使最早一帧落到 0。
///
/// FBX 动画栈常带 `time_begin != 0`（例如 1..25 帧），不重基会让片段开头出现
/// 一段「静止」或直接跳到中段，因此导入时统一归一。
pub fn rebase_track(track: &mut AnimTrack) {
    let Some(min) = track
        .keys
        .iter()
        .map(|k| k.time)
        .fold(None, |acc: Option<f32>, t| {
            Some(acc.map_or(t, |a| a.min(t)))
        })
    else {
        return;
    };
    if min.abs() < 1e-6 {
        return;
    }
    for key in &mut track.keys {
        key.time -= min;
    }
}

/// 片段时长：所有轨道末帧时间的最大值。
pub fn clip_duration(tracks: &[AnimTrack]) -> f32 {
    tracks
        .iter()
        .filter_map(|t| t.keys.last().map(|k| k.time))
        .fold(0.0_f32, f32::max)
}

/// 一条 morph 权重动画实例（glTF path="weights" 的运行期播放状态）。
///
/// 与 `AnimInstance`（节点 TRS）分开：morph 写回的是 `Scene::morphs` 的权重，
/// 不参与骨架姿态混合，也不需要根平移治理。运行期产物，**不进序列化 / state_hash**。
#[derive(Debug, Clone)]
pub struct MorphAnimInstance {
    pub name: String,
    pub clip: std::sync::Arc<MorphClip>,
    /// mesh 下标 → 场景节点（与 `Scene::morphs` 的 mesh_node 对齐）。
    pub mesh_nodes: Vec<Option<crate::NodeId>>,
    pub time: f32,
    pub speed: f32,
    pub looping: bool,
    pub playing: bool,
}

impl MorphAnimInstance {
    pub fn advance(&mut self, dt: f32) {
        if !self.playing {
            return;
        }
        self.time += dt * self.speed;
        let duration = self.clip.duration.max(1e-4);
        if self.looping {
            self.time = self.time.rem_euclid(duration);
        } else if self.time >= duration {
            self.time = duration;
            self.playing = false;
        }
    }
}

/// KHR_animation_pointer 材质颜色动画实例（运行期播放状态）。
/// 与 MorphAnimInstance 同构：按材质下标绑定网格节点，逐帧采样写回 node.color。
#[derive(Debug, Clone)]
pub struct ColorAnimInstance {
    pub name: String,
    pub track: std::sync::Arc<crate::color_anim::ColorTrack>,
    /// 使用该材质的网格节点（材质下标 → 场景节点 id）。
    pub mesh_nodes: Vec<Option<crate::NodeId>>,
    /// 材质静态 base color；写回节点颜色时除掉它，使最终 = 动画绝对值。
    pub base_color: [f32; 4],
    pub time: f32,
    pub speed: f32,
    pub looping: bool,
    pub playing: bool,
}

impl ColorAnimInstance {
    pub fn advance(&mut self, dt: f32) {
        if !self.playing {
            return;
        }
        self.time += dt * self.speed;
        let duration = self.track.duration().max(1e-4);
        if self.looping {
            self.time = self.time.rem_euclid(duration);
        } else if self.time >= duration {
            self.time = duration;
            self.playing = false;
        }
    }
}

/// 逐贴图 UV 变换动画实例（运行期播放状态）。
#[derive(Debug, Clone)]
pub struct UvAnimInstance {
    pub name: String,
    pub track: std::sync::Arc<crate::uv_anim::UvTrack>,
    /// 使用该材质的网格所属资产 + 材质下标（用于渲染侧定位 uniform）。
    pub asset: crate::AssetId,
    pub material_index: u32,
    pub time: f32,
    pub speed: f32,
    pub looping: bool,
    pub playing: bool,
}

impl UvAnimInstance {
    pub fn advance(&mut self, dt: f32) {
        if !self.playing {
            return;
        }
        self.time += dt * self.speed;
        let duration = self.track.duration().max(1e-4);
        if self.looping {
            self.time = self.time.rem_euclid(duration);
        } else if self.time >= duration {
            self.time = duration;
            self.playing = false;
        }
    }
}

/// `KHR_node_visibility` 的动画驱动（`KHR_animation_pointer` → `visible`）。
///
/// 一个节点可能同时挂着**网格**与**灯**（`LightVisibility` 的 `AnimatedVisibility`
/// 就是灯；`CubeVisibility` 的是网格），所以这里留两个出口而不是一个：
///
/// - `node`：命中场景物件 → 直接翻 `Node::visible`，渲染 / 拾取 / 统计都跟着走；
/// - `light_key`：命中场景灯 → 用强度表达「不亮」。`LocalLight` 没有独立可见性
///   字段（加一个要牵动二十多处构造点，渲染侧还得再过滤一次），而强度 0 在
///   uniform 里本来就是「不贡献」，且灯表的按辐亮度排序会把它排到最后 —— 语义等价。
#[derive(Debug, Clone)]
pub struct VisibilityAnimInstance {
    pub name: String,
    pub track: std::sync::Arc<crate::visibility_anim::VisibilityTrack>,
    /// 被驱动的场景物件（按资产节点路径解析；该节点没有网格时为 `None`）。
    pub node: Option<crate::NodeId>,
    /// 被驱动的场景灯 key（该节点挂了 `KHR_lights_punctual` 时才填）。
    pub light_key: Option<String>,
    /// 灯「亮着」时的强度基线：不可见写 0，恢复时写回它。
    pub light_base: f32,
    pub time: f32,
    pub speed: f32,
    pub looping: bool,
    pub playing: bool,
}

/// 一条被装配到场景里的灯强度动画（`KHR_animation_pointer` → `lights/*/intensity`）。
///
/// 与 [`VisibilityAnimInstance`] 的差别：这里驱动的是**强度值本身**，而不是
/// 「亮 / 灭」这个二值；并且一条轨道对**多个**灯 key 生效 —— 一个灯定义可以被多个
/// 节点引用，场景里因此有多盏灯共享同一份关键帧。
#[derive(Debug, Clone)]
pub struct IntensityAnimInstance {
    pub name: String,
    pub track: std::sync::Arc<crate::intensity_anim::IntensityTrack>,
    /// 被驱动的场景灯 key 列表（引用同一灯定义的每个节点一个）。
    pub light_keys: Vec<String>,
    pub time: f32,
    pub speed: f32,
    pub looping: bool,
    pub playing: bool,
}

impl IntensityAnimInstance {
    pub fn advance(&mut self, dt: f32) {
        if !self.playing {
            return;
        }
        self.time += dt * self.speed;
        let duration = self.track.duration().max(1e-4);
        if self.looping {
            self.time = self.time.rem_euclid(duration);
        } else if self.time >= duration {
            self.time = duration;
            self.playing = false;
        }
    }
}

/// 一条被装配到场景里的相机投影动画（`KHR_animation_pointer` → `cameras/*/…`，C-8）。
///
/// 与 [`IntensityAnimInstance`] 同构：轨道挂在**相机定义下标**上，一条轨道可以驱动
/// 多台同源相机（同一相机定义被多节点引用时导入层已按节点展开成多台）。推进循环
/// 采样后写 `asset_cameras` 清单条目；若该清单相机正被
/// [`crate::Scene::applied_asset_camera`] 指向，渲染相机同步跟进。
#[derive(Debug, Clone)]
pub struct CameraAnimInstance {
    pub name: String,
    pub track: std::sync::Arc<crate::camera_anim::CameraTrack>,
    /// 被驱动的资产相机清单名（`asset_cameras.name`；重名实例含 `#N` 后缀）。
    pub camera_names: Vec<String>,
    pub time: f32,
    pub speed: f32,
    pub looping: bool,
    pub playing: bool,
}

impl CameraAnimInstance {
    pub fn advance(&mut self, dt: f32) {
        if !self.playing {
            return;
        }
        self.time += dt * self.speed;
        let duration = self.track.duration().max(1e-4);
        if self.looping {
            self.time = self.time.rem_euclid(duration);
        } else if self.time >= duration {
            self.time = duration;
            self.playing = false;
        }
    }
}

impl VisibilityAnimInstance {
    pub fn advance(&mut self, dt: f32) {
        if !self.playing {
            return;
        }
        self.time += dt * self.speed;
        let duration = self.track.duration().max(1e-4);
        if self.looping {
            self.time = self.time.rem_euclid(duration);
        } else if self.time >= duration {
            self.time = duration;
            self.playing = false;
        }
    }
}
