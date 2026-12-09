//! 动画事件轨道（M2 F01）：以**整数帧号**落盘的片段事件声明与时间窗判定。
//!
//! 口径来自 `docs/已完成/M2_DECISIONS.md` 的 D21：
//!
//! - **FP1 = B（场景级事件数组）**：事件挂在场景 `assets[].anim.events` 上，与
//!   `clip` / `speed` / `looping` 同段，跟着「这条资产实例的播放声明」走，不进
//!   `.r3e-anim` 资产文件（资产可以跨场景复用，事件语义却是场景级的）。
//! - **FP2 = A（整数帧号 + fps 缺省 30）**：落盘写 `"frame": 12`，不写浮点秒数；
//!   `fps` 省略即 [`DEFAULT_EVENT_FPS`]（30）。帧号 `n` 覆盖半开区间
//!   `[n/fps, (n+1)/fps)`，判定时只用这个区间，不做四舍五入。
//!
//! 为什么是整数帧号：秒数是浮点，跨机器 / 跨帧率重放时 `0.1 + 0.2` 那种累积误差
//! 会让「同一帧触发」变成「差一帧触发」；整数帧号把「触发点」冻成可逐位比较的
//! 离散真值，时间窗只在对齐采样时刻时才参与计算。
//!
//! 本模块只负责**数据结构与区间判定**：事件何时被触发、如何入队由 `scene::anim`
//! 的 `update_animations` 在 F02 接（本卡不碰运行期状态机）。

use serde::{Deserialize, Serialize};

/// 事件帧号的缺省帧率（D21 FP2=A）。省略 `fps` 即按 30 帧/秒折算时间窗。
pub const DEFAULT_EVENT_FPS: u32 = 30;

/// 一条场景级动画事件声明（落盘结构）。
///
/// 字段顺序即落盘顺序，**保持声明序**：数组不按帧号排序（判据⑥），这样 undo /
/// 重存不会因为「顺序被引擎改过」而对不上字节。排序是采样侧的事，不是落盘侧的事。
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct AnimEventDecl {
    /// 事件所属片段名（大小写不敏感）；省略表示取所在 `AnimDecl` 的 `clip`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    /// 触发帧号（整数、非负）。`12` 合法；`12.0` 与 `-1` 一律反序列化失败。
    pub frame: u32,
    /// 事件名（消费方按它区分事件类型，F06 接音效）。
    pub name: String,
    /// 可选字符串载荷（音效名 / 参数等），不参与状态哈希。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<String>,
    /// 可选运动模式通知：本事件触发时把角色的运动模式切到该值（M4 · P2=A）。
    ///
    /// 为什么挂在事件上而不是单独开一条「模式轨」：起降时机的权威来源是**动画本身**
    /// ——「起飞动作播到第 12 帧离地」这件事只有动画知道，脚本再猜一遍必然和美术
    /// 对不上。挂在事件上还能白拿已有的触发语义（(from, to] 判定、循环回绕拆段、
    /// 倒放跳过），不必为模式切换重写一套时间窗逻辑。
    ///
    /// 取值交给消费方解析（`walking` / `flying` 及若干同义词），此处只存文本：
    /// core 不认识角色 crate 的枚举，反向依赖会把分层打破。
    ///
    /// 省略即「本事件不是模式通知」，既有场景重存后字节不变。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

/// 事件帧号折算出的时间窗（秒），半开区间 `[start, end)`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EventSpan {
    /// 原始帧号。
    pub frame: u32,
    /// 区间起点 `frame / fps`（含）。
    pub start: f32,
    /// 区间终点 `(frame + 1) / fps`（不含）。
    pub end: f32,
}

impl EventSpan {
    /// 按帧号与帧率算时间窗。`fps = 0` 在反序列化处已被拦下，这里按 1 兜底防除零。
    pub fn new(frame: u32, fps: u32) -> Self {
        let fps = fps.max(1) as f32;
        Self {
            frame,
            // 用除法而不是 `frame * (1/fps)`：`1/30` 在 f32 下不精确，乘法会让
            // `12/30` 算成 0.40000002，于是「正好压在窗起点」的事件被判成没到。
            start: frame as f32 / fps,
            end: (frame + 1) as f32 / fps,
        }
    }

    /// 时刻 `t` 是否落在本帧窗内（左闭右开，边界归属下一帧）。
    pub fn contains(&self, t: f32) -> bool {
        t >= self.start && t < self.end
    }
}

/// 取生效帧率：省略或非法一律回落 [`DEFAULT_EVENT_FPS`]。
pub fn event_fps(fps: Option<u32>) -> u32 {
    match fps {
        Some(f) if f > 0 => f,
        _ => DEFAULT_EVENT_FPS,
    }
}

/// 判定播放推进 `(from, to]` 期间触发的事件，返回 `(声明下标, 声明)`。
///
/// 区间取**左开右闭**：`from` 是上一帧已经处理过的时刻（不能重复触发），`to` 是
/// 本帧推进到的时刻。判定落在事件窗的**起点**（`[n/fps, (n+1)/fps)` 的左端），
/// 所以「跨过起点」才算触发，一条事件在一次连续推进里最多命中一次。
///
/// 返回值**保声明序**（判据⑥）：同一帧内命中多条时不会按帧号重排。
pub fn events_in_span(
    events: &[AnimEventDecl],
    fps: Option<u32>,
    from: f32,
    to: f32,
) -> Vec<(usize, &AnimEventDecl)> {
    if to <= from {
        return Vec::new();
    }
    let fps = event_fps(fps);
    events
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            let start = EventSpan::new(e.frame, fps).start;
            start > from && start <= to
        })
        .collect()
}

/// `fps` 字段的反序列化：显式写 `0` 直接报错（判据⑤），省略则保持 `None`。
///
/// `0` 会让 `frame / fps` 变成除零，落盘时不拦就只能运行期炸，故在最外层拦死。
pub fn deserialize_fps<'de, D>(deserializer: D) -> Result<Option<u32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error as _;
    let raw = Option::<u32>::deserialize(deserializer)?;
    match raw {
        Some(0) => Err(D::Error::custom("fps 必须 ≥ 1：0 无法把帧号折算成时间窗")),
        other => Ok(other),
    }
}
