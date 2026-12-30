//! AIRB 容器编解码统一委托引擎 `r3e-air`。

pub use r3e_air::{looks_like_airb, Encoded};

use crate::air::AirDoc;

pub const MAGIC: [u8; 4] = r3e_air::AIRB_MAGIC;
pub const VERSION: u32 = r3e_air::AIRB_VERSION;
pub const HEADER_LEN: usize = r3e_air::AIRB_HEADER_LEN;

/// 把 AIR 文档编码成 AIRB。
pub fn encode(doc: &AirDoc) -> Encoded {
    r3e_air::encode(doc)
}

/// 解码 AIRB（容器级宽容解码；校验由调用方 `finish_air` 做）。
pub fn decode(bytes: &[u8]) -> Result<AirDoc, String> {
    r3e_air::decode_airb(bytes).map_err(|err| err.to_string())
}
