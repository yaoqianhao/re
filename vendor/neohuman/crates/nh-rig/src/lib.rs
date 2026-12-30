//! # nh-rig —「把外部人形模型绑到 91 骨预设骨架」的独立工具链
//!
//! 这个 crate 只做一件事：**输入一个 GLB，输出一个换了 91 骨预设骨架、并且权重重新设计过的 GLB**。
//!
//! 它把原先散在 CLI 里的编排（读文件 → 补根骨 → 换骨 → 面骨重排 → 权重设计 → rest 写回
//! → 权重写回 → 落盘 → 回读校验）收口成两个函数：
//!
//! | 入口 | 粒度 | 谁用 |
//! |------|------|------|
//! | [`rig_asset`] | 内存级：`SkeletalMesh` + `Skeleton` 进，换骨与权重出 | 已有自己的 IO 的宿主（编辑器、批处理、单元测试） |
//! | [`rig_glb`] | 文件级：读 GLB、写 GLB、回读验收一条龙 | CLI / GUI / CI |
//!
//! 算法本身在 `nh-skin`（[`nh_skin::rebone_to_preset`] / [`nh_skin::rebind`]），本 crate 不重写算法，
//! 只负责「输入输出的正确性」和「把结论量化成可判定的报告」。
//!
//! ## 两条必须守住的口径
//!
//! 1. **补根骨**：预设骨架以 `root` 为唯一根骨。外部资产常常缺它，或者有一个同名节点却没登记进
//!    `skin.joints`。两种情况都先由 [`nh_io::graft_root`] 抹平，否则骨数对不上、根运动找不到承载点。
//! 2. **量化验收**：`nh-skin` 的检查项（朝向来源、骨-表贴合、权重合法性、面骨覆盖）任意一项不过
//!    就是 FAIL。历史教训是「校验静默通过 ≠ 对齐正确」，所以这里把每项都留在 [`RigReport`] 里，
//!    不吞掉。
//!
//! ## 用法
//!
//! ```no_run
//! use std::path::Path;
//! let report = nh_rig::rig_glb(
//!     Path::new("in.glb"),
//!     Path::new("out.glb"),
//!     &nh_rig::RigOptions::default(),
//! )?;
//! println!("{}", report.summary());
//! assert!(report.pass());
//! # Ok::<(), nh_core::Error>(())
//! ```
pub mod bind;
pub mod gltf_io;
pub mod pipeline;

pub use bind::{bind_glb, bind_mesh, BindOptions, BindOutcome};
pub use gltf_io::{export_rigged, export_rigged_textured, load_static_mesh, Builder, StaticStats};
pub use pipeline::{
    rig_asset, rig_glb, InputStat, PatchStat, RigOptions, RigReport, VerifyOutcome,
};
