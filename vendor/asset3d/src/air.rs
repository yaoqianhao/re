//! AIR 数据模型与编解码统一由引擎 `r3e-air` 提供。

pub use r3e_air::*;

/// 兼容旧路径 `crate::air::air_v2::*`。
pub mod air_v2 {
    pub use r3e_air::*;
}
