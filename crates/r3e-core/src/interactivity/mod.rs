//! `KHR_interactivity` 行为图：静态结构、值模型与执行器。
//!
//! 规范：`KhronosGroup/glTF` 的 `extensions/2.0/Khronos/KHR_interactivity/Specification.adoc`
//! （153 个操作表，本模块按 §Operations 逐条对照实现，未覆盖的按 §Unsupported
//! Operations 降级为 no-op 并告警）。
//!
//! 分四层，依赖方向单一，每层都能单独测：
//!
//! | 层 | 文件 | 职责 |
//! |---|---|---|
//! | 值 | [`value`] | 十种签名、type-default、JSON ↔ 运行时值 |
//! | 结构 | [`graph`] | `types`/`declarations`/`nodes`/`variables`/`events` 解析与校验 |
//! | 宿主 | [`host`] | 对象模型指针、动画、日志、事件的外部端口 |
//! | 执行 | [`vm`] + `vm_flow` + `vm_ease` | 执行器状态、`flow/*` 流控、缓动与伪随机 |
//! | 算法 | [`ops_math`] + [`ops_geom`] | 逐分量运算与分派、矩阵求逆与四元数 |
//!
//! 执行与算法各拆两三个文件，唯一动机是单文件行数门禁（`xtask/size_debt.json`：
//! 不许新增超过 800 行的文件）；拆的是文件不是概念 —— `vm_flow` 与 `ops_geom` 里的
//! 每个函数都是同一份实现的一部分，靠 `pub(super)` 共享状态。
//!
//! 为什么放在 `r3e-core` 而不是 `r3e-asset`：图是**纯数据 + 纯算法**，
//! 既不认识文件格式，也不认识 GPU；放内核可以让导入层、运行时、编辑器共用一份语义，
//! 而不用把行为图绑在「谁先加载它」上。宿主能力通过 [`host::GraphHost`] 注入。
//!
//! 一个刻意不做的事：**图不直接改场景**。所有写都走 `pointer/set` → 宿主；
//! 这样 `r3e-doc` 的写入口、撤销栈、回放金标仍然只有一条路。

pub mod graph;
pub mod host;
pub mod ops_geom;
pub mod ops_math;
pub mod value;
pub mod vm;
mod vm_ease;
mod vm_flow;

pub use graph::{Declaration, EventDef, FlowRef, Graph, GraphError, GraphNode, Source, Variable};
pub use host::{ref_index, GraphHost, NullHost, RecordingHost};
pub use value::{RefValue, TypeSig, Value};
pub use vm::{GraphVm, Sockets};
