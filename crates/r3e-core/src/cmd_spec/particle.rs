//! 粒子实例控制（阶段 3 T2b）。
//!
//! 本域对应 `crates/r3e-script/src/api/particle.rs`。此前这七条只有脚本入口
//! （`register_fn`），命令表里一条都没登记——脚本调得到、把能力清单拿给 AI 看却
//! 什么也没有。本域补上登记，并给六条挂 RPC（`particle.*`），编辑器 / CLI 与脚本
//! 才共用**同一套**控制面。
//!
//! 同一个脚本文件里还注册了 `pause_simulation` / `resume_simulation` /
//! `step_frame`（逐帧观察用），语义是时间轴而不是粒子，登记在 `sim.rs` 的
//! `Domain::Input` 下；那三条刻意不进 RPC。
//!
//! # 为什么不挂 `Domain::Render`
//!
//! 粒子的寻址口径是「实例按创建顺序 0 基编号」，由 `r3e-runtime` 的
//! `ParticleSystem` 决定，跟渲染器无关；单独成域才能让命令表的域划分继续与
//! `r3e-script/src/api/` 的域文件一一对应（`particle.rs` ↔ [`Domain::Particle`]）。
//!
//! # 为什么第六条溶解是「仅脚本」
//!
//! `set_particle_dissolve_with_edge` 是两参数版 `set_particle_dissolve` 的**别名**
//! （连过渡带一起改）。RPC 侧由 `particle.setdissolve` 的可选 `edge` 参数覆盖同一
//! 件事，再开一条方法只会让两处漂移；脚本侧保留别名是因为脚本调用点已经用它。
//!
//! 序号越界、intensity 超 0..=3、溶解超 0..=1 一律由宿主拒绝并回参数错误——这里
//! 只登记，不重复写一遍校验规则。

use super::{CommandSpec, Cost, Domain};

/// 进入本表的里程碑标记（粒子 RPC 补齐）。
const SINCE: &str = "FX-RPC";

/// 本域全部命令。
pub(super) static ALL: &[CommandSpec] = &[
    CommandSpec {
        name: "spawn_particle_effect",
        rpc: Some("particle.spawn"),
        domain: Domain::Particle,
        // 两处重载：`(effect, node, backend)` 与 `(effect)`（引擎缺省 backend、不绑节点）。
        params: &["&str", "&str", "&str", "|", "&str"],
        returns: "bool/bool",
        reversible: true,
        cost: Cost::Linear,
        since: SINCE,
    },
    CommandSpec {
        name: "stop_particle",
        rpc: Some("particle.stop"),
        domain: Domain::Particle,
        params: &["i64"],
        returns: "bool",
        reversible: true,
        cost: Cost::Cheap,
        since: SINCE,
    },
    CommandSpec {
        name: "destroy_particle",
        rpc: Some("particle.destroy"),
        domain: Domain::Particle,
        params: &["i64"],
        returns: "bool",
        // 销毁会丢实例（连同它的强度 / 溶解改动），没有回到之前的路径。
        reversible: false,
        cost: Cost::Cheap,
        since: SINCE,
    },
    CommandSpec {
        name: "set_particle_intensity",
        rpc: Some("particle.setintensity"),
        domain: Domain::Particle,
        params: &["i64", "f64"],
        returns: "bool",
        reversible: true,
        cost: Cost::Cheap,
        since: SINCE,
    },
    CommandSpec {
        name: "set_particle_dissolve",
        rpc: Some("particle.setdissolve"),
        domain: Domain::Particle,
        params: &["i64", "f64"],
        returns: "bool",
        reversible: true,
        cost: Cost::Cheap,
        since: SINCE,
    },
    CommandSpec {
        name: "set_particle_dissolve_with_edge",
        rpc: None,
        domain: Domain::Particle,
        params: &["i64", "f64", "f64"],
        returns: "bool",
        reversible: true,
        cost: Cost::Cheap,
        since: SINCE,
    },
    CommandSpec {
        name: "set_particle_paused",
        rpc: Some("particle.setpaused"),
        domain: Domain::Particle,
        params: &["i64", "bool"],
        returns: "bool",
        reversible: true,
        cost: Cost::Cheap,
        since: SINCE,
    },
];
