//! [`ParticleApi`]：`particle.*` 六条的协议面（阶段 3 T2b）。
//!
//! # 为什么单独成文件
//!
//! 六条命令的回包契约、「序号寻址」口径与拒绝方式加起来几十行注释，挤进
//! [`crate::api::EngineApi`] 会把它推向 `lint-size` 的 800 行上限。拆法与
//! [`crate::api::NavApi`] / [`crate::api::AnimApi`] 同源：`api.rs` 只管「有哪些
//! 命令」，本文件只管「粒子这六句话怎么说」，`EngineApi` 用 `: ParticleApi` 继承，
//! 调用方一个字都不用改。
//!
//! # 寻址口径（六条共用，先读这条再看各方法）
//!
//! 粒子实例**按创建顺序 0 基编号**，序号是唯一的对外句柄：
//!
//! * CLI `--particle-effect` 启动注入的实例占 `0..n`，之后脚本 / RPC spawn 的实例
//!   排在其后；
//! * `destroy` 会让后面的实例**整体前移**——序号是「当前表里的位置」，不是身份证；
//! * 序号越界一律回 `INVALID_PARAMS` 并带上收到的序号，**绝不静默 no-op**：
//!   「命令发了、只是没效果」会让调用方先去怀疑渲染。
//!
//! 与脚本面的分工：脚本走 `SceneCommand` 命令槽，在宿主
//! 帧首统一执行（脚本永远不在仿真中途直接改世界）；RPC 走的是**同一条执行路径**，
//! 因此两边看到的实例表、序号与执行时机完全一致。

use serde_json::Value;

use crate::msg::RpcFailure;

/// `particle.*` 六条的协议面：spawn / stop / destroy /
/// setintensity / setdissolve / setpaused。
///
/// 全部方法都在主线程调用；缺省实现回 `METHOD_NOT_FOUND`，宿主可以只点亮当期
/// 需要的那几条（headless 宿主没有粒子系统时应回 `ENGINE_ERROR` 说明「没接」，
/// 而不是假装 spawn 成功）。
pub trait ParticleApi {
    /// 加载一个 RON 粒子效果并生成实例（`particle.spawn`）。
    ///
    /// 参数：`effect`（效果文件路径，相对路径按**进程工作目录**解析，与 CLI
    /// `--particle-effect`、脚本 `spawn_particle_effect` 同口径）、`node`（可选，
    /// 绑定的场景节点名；名字不存在即参数错误）、`backend`（可选，`cpu` / `wgpu` /
    /// `mixed`，缺省 `cpu`）。
    ///
    /// 回包契约：`{ "index": u32, "effect": String, "node": String|null,
    /// "backend": String, "instances": usize }`。`index` 是**新实例的序号**，
    /// 后续五条命令都拿它寻址；`instances` 是 spawn 之后的实例总数。
    ///
    /// 失败口径：效果文件不存在 / RON 解析失败 / 资产校验不过 / 节点不存在，都显式
    /// 报错——**不留半个实例**（校验在插入实例表之前完成）。
    fn particle_spawn(
        &mut self,
        _effect: &str,
        _node: Option<&str>,
        _backend: Option<&str>,
    ) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("particle.spawn"))
    }

    /// 停止指定序号的发射（`particle.stop`）：存量粒子自然消亡，实例仍占序号。
    ///
    /// 回包契约：`{ "index": u32, "stopped": true, "instances": usize }`。
    /// 与 `particle.destroy` 的区别是**表不缩水**：停止后还能再 `setpaused` 恢复，
    /// 而销毁之后同一个序号已经指向别的实例。
    fn particle_stop(&mut self, _index: u32) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("particle.stop"))
    }

    /// 立即销毁指定序号的实例（`particle.destroy`）。
    ///
    /// 回包契约：`{ "index": u32, "destroyed": true, "instances": usize }`。
    /// `instances` 是销毁之后的剩余数——调用方拿它判「最后一个也清了」。
    fn particle_destroy(&mut self, _index: u32) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("particle.destroy"))
    }

    /// 改写整体强度（`particle.setintensity`，SYS-09 外部参数）。
    ///
    /// 回包契约：`{ "index": u32, "intensity": f32 }`。
    /// `value` 必须是 `0..=3` 的有限数：超出范围由宿主拒绝并回 `INVALID_PARAMS`
    /// 带上收到值，**不夹取**——静默夹取会让「我明明是 5」变成「怎么只有 3」。
    fn particle_set_intensity(&mut self, _index: u32, _value: f32) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("particle.setintensity"))
    }

    /// 改写溶解阈值（`particle.setdissolve`，FX-21B runtime 通道）。
    ///
    /// 参数：`amount`（`0..=1` 的有限数）、`edge`（可选，过渡带宽度；省略 = 保留
    /// RON 里的 `dissolve_edge`）。
    ///
    /// 回包契约：`{ "index": u32, "amount": f32, "edge": f32|null }`。
    /// `edge` 回的是**本次真正下发的值**（省略时为 `null`），调用方据此区分
    /// 「改了两项」与「只改了阈值」。下一帧 draw 生效，不重 spawn。
    fn particle_set_dissolve(
        &mut self,
        _index: u32,
        _amount: f32,
        _edge: Option<f32>,
    ) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("particle.setdissolve"))
    }

    /// 暂停 / 恢复指定序号的推进（`particle.setpaused`）。
    ///
    /// 回包契约：`{ "index": u32, "paused": bool }`。
    /// 与 `particle.stop` 不同：暂停只是冻结，恢复后从原进度继续；GPU 实例仿真
    /// 失败过的不许直接恢复（宿主报错并提示先 `stop`）。
    fn particle_set_paused(&mut self, _index: u32, _paused: bool) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("particle.setpaused"))
    }
}
