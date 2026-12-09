//! 动画事件的**运行期触发**与**帧内只读快照**（M2 F02）。
//!
//! F01 的 [`crate::anim_event`] 只回答「落盘长什么样」与「时间窗怎么算」，本模块接
//! 「每一帧谁来触发、触发结果放在哪、谁能看见」。口径来自 `docs/已完成/M2_DECISIONS.md`
//! 的 D21 **FP3 = A**：
//!
//! - **core 侧事件队列**：事件不往脚本层 / 应用层抛回调，而是在 [`Scene`] 上排一份
//!   队列。`Scene::update_animations` 每帧开头清空、帧内逐实例判定填充。
//! - **帧内只读快照**：本帧任何时刻读 [`Scene::anim_events`] 拿到的都是同一份 `&[FiredEvent]`。
//!   读取**不消费、不清空**，所以脚本 / 音效 / 调试面板同帧各读一次不会互相抢事件——
//!   这正是本卡不选 drain 拉取的理由（drain = 谁先读谁拿到，第二个读者永远空手）。
//! - **单帧上限 256 条**：超出按上限截断，丢弃条目计入 [`AnimEventQueue::overflow`]，
//!   **不 panic**（判据⑤）。上限是「一帧 60 个实例 × 4 条事件」量级的余量，
//!   真撞上说明场景在每帧喷事件，应当被计数看见而不是把帧拖死。
//! - **快照不进 `state_hash`**：它是每帧求值产物，与 `animations` 的播放进度同性质
//!   （见 `r3e-doc/src/state_hash.rs` 的表：`animations` 不进哈希）。进哈希等于把
//!   「这一帧跑没跑」写成文档状态，回放 / undo 都会因此漂。
//!
//! ## 触发判定：为什么用「上一帧时刻 → 本帧时刻」而不是「本帧恰好落在哪个窗」
//!
//! 帧长不固定（`dt` 由渲染层决定），「本帧采样时刻落在窗内」会漏事件：窗宽 1/30 秒，
//! 帧长 1/20 秒时有一半的窗被整帧跨过、从不被采样到。本模块沿用 F01 的
//! [`events_in_span`]：取推进区间 `(from, to]`，命中「窗起点落在区间内」的声明。
//! 窗起点是 `frame / fps`（整数帧号折算），因此**同一事件在一次连续推进里最多命中一次**，
//! 且与帧长无关（判据②）。
//!
//! ## 回绕（判据③）
//!
//! 循环片段播到末尾回到 0 时，`sample_time` 从接近 `duration` 掉回 `[0, dt)`，
//! 视觉上「时间倒折」。若只判 `(from, to]` 这一段，回绕跨过的事件全丢（`to < from`
//! 时 F01 直接返回空）。故拆成两段推进：
//!
//! 1. `(from, duration]`：本圈尾段；
//! 2. `(-1.0, to]`：从片段起点重新开始。起点故意用 `-1.0` 而不是 `0.0`——
//!    `frame = 0` 的窗起点是 `0.0`，用 `0.0` 当 `from` 会被 F01 的 `start > from`
//!    挡掉，回绕那一帧就永远收不到第 0 帧事件。
//!
//! 两段各判一次，因此**每次回绕只触发一次**：第 0 帧事件在每次回绕时命中一次，
//! 而不会在同一帧里被两段同时命中（尾段的窗起点都 ≥ 尾部时刻，与 `(-1, to]` 不重叠）。

use crate::anim::AnimInstance;
use crate::anim_event::events_in_span;
use crate::scene::Scene;

/// 单帧事件上限（D21 FP3=A）。
///
/// 超出的条目**丢弃**而不是攒到下一帧：攒下来会让「这一帧该响的音」延后一帧，
/// 听起来比漏一声更糟。丢弃量记进 [`AnimEventQueue::overflow`]，由上层决定怎么报。
pub const ANIM_EVENT_FRAME_CAP: usize = 256;

/// 一帧内触发的一条事件（快照项）。
///
/// 只带「谁、哪个片段、第几帧、什么事件」四要素 + 可选载荷，不带轨道 / 节点：
/// 消费方（音效 F06、脚本、调试面板）要的是语义事件，不是姿态数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FiredEvent {
    /// 触发它的实例名。[`AnimInstance::name`] 原样带出，多实例互不串扰靠它区分（判据④）。
    pub instance: String,
    /// 触发时该实例正在播的片段名（大小写按声明原样）。同一实例换片段后事件不会串到旧片段。
    pub clip: String,
    /// 声明里的整数帧号，**原样透传**：不折算成秒，消费者拿到的是可逐位比较的离散值。
    pub frame: u32,
    /// 事件名（消费方按它区分事件类型）。
    pub name: String,
    /// 可选字符串载荷（音效名 / 参数等）。
    pub payload: Option<String>,
    /// 可选运动模式通知（M4 · P2=A）：非 `None` 时本事件同时是一次模式切换指令。
    ///
    /// 原样带出声明里的文本，不在 core 里解析成枚举：解析归属角色库，
    /// 消费方（runtime）拿到后交给 `MovementMode::parse`。
    pub mode: Option<String>,
}

/// 帧内事件快照 + 溢出计数。
///
/// 生命周期与「一帧」对齐：`Scene::update_animations` 开头 [`Self::clear`]，
/// 帧内只追加。`overflow` **不随帧清空**——它是故障计数，跨帧累计才看得出
/// 「这个场景每帧都在喷事件」。
#[derive(Debug, Clone, Default)]
pub struct AnimEventQueue {
    events: Vec<FiredEvent>,
    overflow: u64,
}

impl AnimEventQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// 本帧生效的事件（实例序 + 声明序）。只读：读取不消费、不清空。
    pub fn events(&self) -> &[FiredEvent] {
        &self.events
    }

    /// 本帧因超上限被丢弃的条数，**累计值**（跨帧累加，不清空）。
    pub fn overflow(&self) -> u64 {
        self.overflow
    }

    /// 本帧事件条数（≤ [`ANIM_EVENT_FRAME_CAP`]）。
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// 本帧是否没有事件。
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// 帧首清空。`overflow` 保留（见类型文档）。
    pub(crate) fn clear(&mut self) {
        self.events.clear();
    }

    /// 压入一条；已满则丢弃并计数。
    ///
    /// 返回是否真正入队（`false` = 被上限丢弃）。单帧上限是硬约束，这里不发日志：
    /// 每帧都可能触发，日志会把 hit 循环刷爆，消费方读 [`Self::overflow`] 即可。
    pub(crate) fn push(&mut self, event: FiredEvent) -> bool {
        if self.events.len() >= ANIM_EVENT_FRAME_CAP {
            self.overflow = self.overflow.saturating_add(1);
            return false;
        }
        self.events.push(event);
        true
    }
}

impl Scene {
    /// 本帧触发的动画事件快照（只读）。
    ///
    /// 时序：`update_animations` 之后读才是本帧的结果；同一帧内多次读取完全相等
    /// （判据⑦）；下一帧开头被清空重填，所以**不能跨帧缓存这个切片**。
    pub fn anim_events(&self) -> &[FiredEvent] {
        self.anim_event_queue.events()
    }

    /// 累计被单帧上限丢弃的事件条数（判据⑤）。
    pub fn anim_event_overflow(&self) -> u64 {
        self.anim_event_queue.overflow()
    }
}

/// 把一个实例本帧推进 `(from, to]` 期间触发的事件排进队列。
///
/// 由 [`Scene::update_animations`] 在 `advance` 之后逐实例调用；`from` 必须是
/// **推进前**的 `sample_time()`，`to` 是推进后的。
pub(crate) fn collect_fired(inst: &AnimInstance, from: f32, to: f32, queue: &mut AnimEventQueue) {
    if inst.events.is_empty() || from == to {
        return;
    }
    // 倒放（`speed < 0`）的事件语义 D21 未定案、本卡判据也不含：显式跳过，
    // 免得把正放口径套到倒放上「倒着跨窗」误报。定案后在这里补镜像判定即可。
    if inst.speed < 0.0 {
        return;
    }
    let clip = inst.clip.name.as_str();
    if to >= from {
        // 正放（含非循环播到末尾停在 duration）：单段推进。
        fire_window(inst, clip, from, to, queue);
    } else {
        // 回绕：尾段 + 从起点重来的一段（起点用 -1.0，理由见模块文档）。
        let tail = inst.clip.duration.max(from);
        fire_window(inst, clip, from, tail, queue);
        fire_window(inst, clip, -1.0, to, queue);
    }
}

/// 在 `(from, to]` 这段推进里挑出本实例该收的事件并入队。
///
/// 片段过滤在这里做：声明带 `clip` 时按名字（大小写不敏感）与实例当前片段比，
/// 不带则「跟随所在声明」（F01 口径）。事件属于场景级声明，同一实例换片段后
/// 旧片段的事件不应再响——这条过滤就是判据④的另一半。
fn fire_window(inst: &AnimInstance, clip: &str, from: f32, to: f32, queue: &mut AnimEventQueue) {
    for (_, decl) in events_in_span(&inst.events, inst.event_fps, from, to) {
        if let Some(want) = decl.clip.as_deref() {
            if !want.eq_ignore_ascii_case(clip) {
                continue;
            }
        }
        queue.push(FiredEvent {
            instance: inst.name.clone(),
            clip: clip.to_string(),
            frame: decl.frame,
            name: decl.name.clone(),
            payload: decl.payload.clone(),
            mode: decl.mode.clone(),
        });
    }
}
