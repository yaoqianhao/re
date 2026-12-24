//! [`AnimApi`]：`anim.*` 的协议面。
//!
//! 两批：M2-F05 的两条**只读诊断**（`anim.events` / `anim.ik`），以及播放控制的七条
//! （`anim.info` / `anim.play` / `anim.stop` / `anim.setclip` / `anim.settime` /
//! `anim.setspeed` / `anim.setlooping`）。后者是「引擎内动画能不能被 CLI 驱动」的答案：
//! 此前播放控制只有脚本侧 `register_fn`，进程外只能改场景节点，改不动播放头。
//!
//! # 为什么诊断只有两条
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

    // ---------------- 播放控制七条 ----------------
    //
    // 与脚本面 `play_anim` / `stop_anim` / `set_anim_clip` / `set_anim_time` /
    // `set_anim_speed` / `set_anim_looping` / `anim_info` **逐条同义**，不是另造一套
    // 语义：CLI 与脚本驱动的是同一份 `Scene.animations`，面板上看到的姿态不会因为
    // 「从哪条路改的」而不同。
    //
    // 回包统一是**调用之后**的状态（`instance` / `clip` / `playing` / `speed` /
    // `looping` / `time` / `duration` / `kind`）：控制类命令最重要的信息是「到底生效
    // 没有」，把结果回显比回一个裸 `true` 更省一次往返。实例（或片段）解析不到一律
    // `INVALID_PARAMS` 并带上名字——静默回 `false` 会让调用方以为命令发了、只是没效果。

    /// 实例状态（`anim.info`）：在上面那组字段之外多一个 `clips`（该资产可切换的片段名，
    /// 按名字排序）。`kind` 是 `"node"` 或 `"morph"`：同一个名字可能命中节点动画实例或
    /// 权重实例，`clips` 的两份表也不通用，不标出来调用方无法解释为什么切换失败。
    fn anim_info(&mut self, _instance: &str) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("anim.info"))
    }

    /// 开始 / 继续播放（`anim.play`）：从当前时间继续，不重置播放头。
    ///
    /// 同前缀的 morph 实例一起播放（与脚本面一致）：姿态与权重是同一资产的两半，
    /// 只放一半会让表情停在某一帧。
    fn anim_play(&mut self, _instance: &str) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("anim.play"))
    }

    /// 暂停并保留当前时间（`anim.stop`）。这是「冻结」而不是「归零」——要归零请紧接着
    /// 调 `anim.settime`，两条分开才说得清「停在哪一帧」。
    fn anim_stop(&mut self, _instance: &str) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("anim.stop"))
    }

    /// 切换到同一资产的另一条片段（`anim.setclip`）。片段名大小写不敏感，解析范围是
    /// `anim.info` 的 `clips`。只对节点动画实例生效（weights-only 资产用脚本面
    /// `set_morph_clip`）。
    fn anim_set_clip(&mut self, _instance: &str, _clip: &str) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("anim.setclip"))
    }

    /// 跳转到指定时间（秒，`anim.settime`）。超出片段范围时按循环 / 钳制规则处理，
    /// 与脚本面 `set_anim_time` 一致。
    fn anim_set_time(&mut self, _instance: &str, _time: f32) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("anim.settime"))
    }

    /// 设置播放速率（`anim.setspeed`），负值为倒放。
    fn anim_set_speed(&mut self, _instance: &str, _speed: f32) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("anim.setspeed"))
    }

    /// 设置是否循环（`anim.setlooping`）：单次播完停在末帧还是不回绕。
    fn anim_set_looping(&mut self, _instance: &str, _looping: bool) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("anim.setlooping"))
    }
}
