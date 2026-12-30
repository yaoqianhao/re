//! 源资产适配层：把 asset3d 的 AIR/GLB 解析结果变成编辑器要的
//! `AssetSnapshot` + `AnimDocument`，并负责把文档编译回 AIR 落盘。
//!
//! 映射规则见 `docs/11-air-mapping.md`。

#![forbid(unsafe_code)]

pub mod compile;
pub mod export_air;
pub mod gltf_write;
pub mod import;
pub mod project;
pub mod snapshot;
pub mod verify;

pub use asset3d_core::air::AirDoc;
pub use compile::{compile, compile_blended};
pub use export_air::{export_air, export_blended_air, BlendExportOptions, ExportedAir};
pub use gltf_write::{write_glb, GlbWriteReport};
pub use import::{import_air, import_asset, ImportedAsset};
pub use project::{open_project, OpenedProject, SourceStatus};
pub use snapshot::{AssetSnapshot, MaterialMeta, MeshMeta, NodeMeta, SkinMeta};
pub use verify::{compare, VerifyReport};

/// 资产层的错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AssetError {
    #[error("导入失败: {0}")]
    Import(String),
    #[error("编译失败: {0}")]
    Compile(String),
    #[error("导出失败: {0}")]
    Export(String),
    #[error("工程错误: {0}")]
    Project(String),
    #[error("源资产不支持的容器: {0}")]
    UnsupportedContainer(String),
    #[error("尚未实现: {0}")]
    NotImplemented(&'static str),
}
