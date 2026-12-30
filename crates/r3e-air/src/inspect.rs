//! 诊断用宽容检查：只解容器与元数据，不跑几何/引用校验，保留头与 span 信息。

use crate::*;

/// AIR 文件容器信息（供阅读器展示 / 诊断）。
#[derive(Debug, Clone)]
pub enum AirContainerInfo {
    Json {
        file_bytes: u64,
    },
    Airb {
        file_bytes: u64,
        header_version: u32,
        declared_blob: u64,
        actual_blob: u64,
        meta_blob_bytes: Option<u64>,
        meta_airb_version: Option<u32>,
        /// 与 `doc.meshes` 一一对应的几何 span（AIRB meta 中的 `meshes[]`）。
        spans: Vec<MeshSpans>,
    },
}

impl AirContainerInfo {
    pub fn format(&self) -> &'static str {
        match self {
            Self::Json { .. } => "AIR JSON",
            Self::Airb { .. } => "AIRB",
        }
    }

    pub fn file_bytes(&self) -> u64 {
        match self {
            Self::Json { file_bytes } | Self::Airb { file_bytes, .. } => *file_bytes,
        }
    }
}

/// 宽容检查结果：文档（未做几何校验）+ 容器信息。
#[derive(Debug, Clone)]
pub struct InspectedAir {
    pub doc: AirDoc,
    pub container: AirContainerInfo,
}

/// 宽容检查 AIR / AIRB：只校验头部、meta JSON 与文档字段能否读出。
pub fn inspect_bytes(bytes: &[u8]) -> Result<InspectedAir, AirLoadError> {
    if bytes.is_empty() {
        return Err(AirLoadError::Empty);
    }
    if bytes.starts_with(&AIRB_MAGIC) {
        return inspect_airb(bytes);
    }
    let trimmed = std::str::from_utf8(bytes)
        .map(|text| text.trim_start_matches('\u{feff}').trim_start())
        .unwrap_or("");
    if !trimmed.starts_with('{') {
        return Err(AirLoadError::UnknownFormat);
    }
    let doc = decode_json_doc(bytes)?;
    Ok(InspectedAir {
        doc,
        container: AirContainerInfo::Json {
            file_bytes: bytes.len() as u64,
        },
    })
}

fn inspect_airb(bytes: &[u8]) -> Result<InspectedAir, AirLoadError> {
    if bytes.len() < AIRB_HEADER_LEN {
        return Err(AirLoadError::Truncated {
            needed: AIRB_HEADER_LEN,
            available: bytes.len(),
        });
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != AIRB_VERSION {
        return Err(AirLoadError::UnsupportedVersion {
            kind: "AIRB",
            found: version,
            supported: AIRB_VERSION,
        });
    }
    let meta_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let declared_blob = u64::from_le_bytes([
        bytes[12], bytes[13], bytes[14], bytes[15], bytes[16], bytes[17], bytes[18], bytes[19],
    ]);
    let end = AIRB_HEADER_LEN.saturating_add(meta_len);
    if bytes.len() < end {
        return Err(AirLoadError::Truncated {
            needed: end,
            available: bytes.len(),
        });
    }
    let root: serde_json::Value = serde_json::from_slice(&bytes[AIRB_HEADER_LEN..end])
        .map_err(|err| AirLoadError::MetaJson(format!("AIRB 元数据 JSON 解析失败：{err}")))?;
    let Some(air) = root.get("air") else {
        return Err(AirLoadError::MetaJson(
            "AIRB 元数据缺少 `air` 字段".to_string(),
        ));
    };
    let doc: AirDoc = serde_json::from_value(air.clone())
        .map_err(|err| AirLoadError::MetaJson(format!("AIRB 元数据 AIR 文档解析失败：{err}")))?;
    let meta_blob_bytes = root.get("blob_bytes").and_then(serde_json::Value::as_u64);
    let meta_airb_version = root
        .get("airb_version")
        .and_then(serde_json::Value::as_u64)
        .map(|value| value as u32);
    let spans: Vec<MeshSpans> = root
        .get("meshes")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();
    let actual_blob = (bytes.len() - end) as u64;
    Ok(InspectedAir {
        doc,
        container: AirContainerInfo::Airb {
            file_bytes: bytes.len() as u64,
            header_version: version,
            declared_blob,
            actual_blob,
            meta_blob_bytes,
            meta_airb_version,
            spans,
        },
    })
}
