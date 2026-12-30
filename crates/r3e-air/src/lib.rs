//! `r3e-air`：AIR / AIRB 的唯一解析、校验、写出实现（全引擎与工具共用）。
//!
//! * 数据模型：[`AirDoc`] 及全部子结构（含 AIR v2 morph / 表情 / 指针动画 / 材质扩展）。
//! * 解析：[`parse_bytes`]、[`parse_json_doc`]、[`parse_airb`]；
//!   另有 [`decode_container`] 供诊断工具做「不校验几何」的宽容解码。
//! * 写出：[`encode_bin`]、[`encode_json`]、[`write_air_doc`]（编码后立即回读自检）。
//! * 错误：[`AirLoadError`]。
//!
//! 约定：AIR 由 asset3d 插件定义（`.air.json` / `.air.bin`），字段口径与引擎
//! `AssetEntry` 对齐（右手系 +Y up +Z front、米、CCW、UV 左上原点）。

mod codec;
mod encode;
mod error;
mod impls;
mod inspect;
mod model;
mod model_ext;
mod model_extra;
mod model_v2;
pub mod vrm;

mod util;

#[cfg(test)]
mod air_tests;

pub use codec::*;
pub use encode::*;
pub use error::*;
pub use impls::*;
pub use inspect::*;
pub use model::*;
pub use model_ext::*;
pub use model_extra::*;
pub use model_v2::*;
