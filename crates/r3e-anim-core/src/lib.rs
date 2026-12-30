//! 编辑器核心：工程文档、曲线、求值、命令栈、编译与读写。
//!
//! 这一层不依赖 UI 与 GPU，可以被 `anim-cli` 直接跑；字段语义见
//! `docs/03-data-model.md`，与 AIR 的映射见 `docs/11-air-mapping.md`。

#![forbid(unsafe_code)]

pub mod blend;
pub mod command;
pub mod compile;
pub mod curve;
pub mod doc;
pub mod edit;
pub mod eval;
pub mod hash;
pub mod io;
pub mod notify;
pub mod pose;

pub use command::{EditCommand, EditError, UndoStack};
pub use compile::CompileOptions;
pub use doc::{
    AnimClip, AnimDocument, AnimKey, AnimTrack, Channel, ClipId, EditorSettings, Extrapolation,
    Interp, KeyId, KeyValue, LoopMode, MaterialId, MeshId, NodeId, NotifyId, RootMotion, SourceRef,
    Tangent, TangentMode, TargetRef, TrackId,
};
pub use eval::{NodePose, PoseState};
pub use notify::{Notify, NotifyCategory, NotifyHit};
