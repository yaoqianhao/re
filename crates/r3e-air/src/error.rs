//! AIR 读取错误类型（全引擎统一口径）。

use thiserror::Error;

/// AIR 读取失败的原因。每一个分支都对应一种「宁可报错也不猜」的场景。
#[derive(Debug, Error)]
pub enum AirLoadError {
    #[error("AIR 数据为空（0 字节）")]
    Empty,
    #[error("既不是 AIRB（magic 不符）也不是 AIR JSON（首个非空字符不是 `{{`）")]
    UnknownFormat,
    #[error("AIRB magic 不匹配：期望 \"AIRB\"，实际 {found:?}")]
    BadMagic { found: [u8; 4] },
    #[error("AIRB 被截断：需要 {needed} 字节，实际只有 {available} 字节")]
    Truncated { needed: usize, available: usize },
    #[error("{kind} 版本不支持：文件声明 v{found}，本加载器只支持 v{supported}")]
    UnsupportedVersion {
        kind: &'static str,
        found: u32,
        supported: u32,
    },
    #[error("AIR 头 JSON 无法解析（含字段缺失）：{0}")]
    MetaJson(String),
    #[error("AIRB meta 声明的 blob 长度 {meta} 与头部 {header} 不一致")]
    BlobLengthMismatch { header: u64, meta: u64 },
    #[error("AIRB span 数量与网格数量不一致：meta.meshes={spans}，air.meshes={meshes}")]
    SpanCountMismatch { spans: usize, meshes: usize },
    #[error("AIRB 几何 span 越界：mesh #{mesh} 的 {section} 需要读到 blob 第 {needed} 字节，blob 只有 {blob_len} 字节")]
    SpanOutOfBounds {
        mesh: usize,
        section: &'static str,
        needed: usize,
        blob_len: usize,
    },
    #[error("AIR 内容不合法：{0}")]
    Invalid(String),
}
