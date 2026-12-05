//! [`AnimApi`]：`anim.*` 两条的协议面（M2-F05）。
//!
//! # 为什么只有两条
//!
//! 六条动画诊断命令里**只有两条跨进程**，额度按「事件队列一读、IK 一读」分配：
//!
//! * `anim.events`：事件队列快照——编辑器时间轴要在帧上画事件标记，不拉一次就只能
//!   等脚本把事件名打到日志里；
//! * `anim.ik`：脚部 IK 的声明链与逐帧计数——「脚踩不到地」是最难靠肉眼定位的动画
//!   bug，把 `clamped` / `skipped_*` 摆出来才知道是地面没命中还是膝盖到不了。
//!
//! 其余四条（`anim_event_overflow` / `anim_ik_set_chain` / `anim_ik_clear` /
//! `anim_ik_stats`）**故意无 rpc**：它们是逐帧诊断流与脚本内的调味口，在
//! `r3e-script/src/api/anim_events.rs` 有真实的 `register_fn` 注册点，属「脚本可用、
//! 无 RPC」的真实能力面——不是漏做。
//!
//! # 为什么单独成文件
//!
//! 两条的回包契约（事件字段 / 溢出计数 / 链字段 / 十个计数）加起来几十行，挤进
//! [`crate::api::EngineApi`] 会把协议层单文件推向 `lint-size` 的 800 行上限。拆成
//! 子 trait 之后 `EngineApi: AnimApi` 继承，调用方零改动。

use serde_json::Value;

use crate::msg::RpcFailure;

/// `anim.*` 两条的协议面（M2-F05）。
///
/// 全部方法都在主线程调用；缺省实现回 `METHOD_NOT_FOUND`，宿主可以只点亮当期
/// 需要的那几条。
pub trait AnimApi {
    /// 事件队列快照（M2-F05，只读）：`{ "count": usize, "overflow": u64,
    /// "events": [ { "instance", "clip", "frame", "name", "payload" } ] }`。
    ///
    /// 语义三条，都要么在回包里、要么在契约里说清：
    ///
    /// * **读不消费**：本方法只拷快照，队列的帧内清空仍只由 `update_animations`
    ///   负责。编辑器面板每帧拉一次不会让脚本侧漏事件——这是「多消费者」的前提。
    /// * `instance` 省略（或显式 `null`）= 全部实例，按「实例序 + 声明序」给；显式
    ///   点名但实例不存在 → `INVALID_PARAMS`（拼错实例名时回空数组比回错误更难排查）。
    /// * `overflow` 是**跨帧累计**的丢弃条数，不是本帧：本帧丢弃数由队列自行吞掉，
    ///   回给调用方的是「这个场景配错了事件密度」的故障计数，非零就该减事件。
    ///
    /// `limit` 省略 = 不截断；给了就按序取前 `limit` 条，`count` 仍是截断前的总数
    /// （否则调用方无法判断「是真没事件还是被我截掉了」）。
    fn anim_events(
        &mut self,
        _instance: Option<&str>,
        _limit: Option<usize>,
    ) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("anim.events"))
    }

    /// 脚部 IK 声明与计数（M2-F05，只读）：`{ "instance": String, "chains": [ {
    /// "hip", "knee", "foot", "groundOffset", "weight" } ], "stats": { ... } }`。
    ///
    /// `stats` 十个字段与脚本面 `anim_ik_stats` **同名字段、同口径**（`frames` /
    /// `solved` / `clamped` / `skipped_no_terrain` / `skipped_nonuniform_scale` /
    /// `skipped_missing_node` / `skipped_degenerate` / `rejected_nonfinite` /
    /// `last_error` / `last_reach`）：两条入口一旦分叉，面板上的数就和脚本抓到的不
    /// 是一回事，对账会先怀疑引擎而不是怀疑自己。
    ///
    /// 计数是**累计**的（不随帧清零），面板想看「本帧」应自己差分。实例不存在 →
    /// `INVALID_PARAMS`，与 `anim.events` 同口径。
    fn anim_ik(&mut self, _instance: &str) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("anim.ik"))
    }
}
