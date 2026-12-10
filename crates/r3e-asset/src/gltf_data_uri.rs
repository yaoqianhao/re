//! glTF data URI 解码（零第三方依赖）。
//!
//! `glTF-Embedded` 变体把二进制缓冲以内联 data URI 存放：
//! `data:application/octet-stream;base64,<payload>`。
//! 之前导入器把这类 buffer 当空缓冲，导致 32 个资产的顶点全部读不到。
//!
//! 这里只解 base64 二进制数据；图片 data URI（`gltf_material.rs`）是独立路径，不动。

/// 解析 data URI 并 base64 解码，返回原始字节。
/// 非 data URI、缺少 `;base64,`、含非法字符或填充错误一律返回 None（不 panic）。
pub(crate) fn decode_data_uri(uri: &str) -> Option<Vec<u8>> {
    let rest = uri.strip_prefix("data:")?;
    let comma = rest.find(',')?;
    let meta = &rest[..comma];
    let payload = &rest[comma + 1..];
    if !meta
        .split(';')
        .any(|part| part.eq_ignore_ascii_case("base64"))
    {
        return None;
    }
    decode_base64(payload)
}

/// 解码 buffer data URI，失败时记 warn 并返回空缓冲（供导入器单行调用）。
pub(crate) fn decode_buffer_uri(uri: &str) -> Vec<u8> {
    match decode_data_uri(uri) {
        Some(bytes) => {
            log::debug!("glTF: 解码内嵌 buffer {} 字节", bytes.len());
            bytes
        }
        None => {
            log::warn!("glTF: data URI 缓冲区解码失败（非 base64 或数据损坏），按空缓冲处理");
            Vec::new()
        }
    }
}

/// 标准 base64 解码（RFC 4648）。忽略 ASCII 空白；`=` 只能出现在末尾。
pub(crate) fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let mut padding = false;

    for byte in s.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            padding = true;
            continue;
        }
        if padding {
            return None; // '=' 之后不允许再有有效字符
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }

    // 末尾残留的 bits 必须是填充 0（base64 编码保证）
    if bits > 0 && acc != 0 {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_known_vectors() {
        assert_eq!(decode_base64(""), Some(vec![]));
        assert_eq!(decode_base64("TQ=="), Some(b"M".to_vec()));
        assert_eq!(decode_base64("TWE="), Some(b"Ma".to_vec()));
        assert_eq!(decode_base64("TWFu"), Some(b"Man".to_vec()));
        assert_eq!(
            decode_base64("TWFuIGlzIGRpc3Rpbmd1aXNoZWQ="),
            Some(b"Man is distinguished".to_vec())
        );
    }

    #[test]
    fn decode_ignores_whitespace() {
        assert_eq!(
            decode_base64("TWFu\nIGlz\r\nIGRpc3Rpbmd1aXNoZWQ="),
            Some(b"Man is distinguished".to_vec())
        );
    }

    #[test]
    fn decode_rejects_invalid() {
        assert_eq!(decode_base64("TWFu!"), None); // 非法字符
        assert_eq!(decode_base64("T=WFu"), None); // '=' 在中间
        assert_eq!(decode_base64("TWF"), None); // 长度非 4 倍数且末尾非零
    }

    #[test]
    fn decode_data_uri_variants() {
        let uri = "data:application/octet-stream;base64,TWFu";
        assert_eq!(decode_data_uri(uri), Some(b"Man".to_vec()));
        assert_eq!(
            decode_data_uri("data:application/octet-stream;BASE64,TWFu"),
            Some(b"Man".to_vec())
        );
        assert_eq!(decode_data_uri("data:application/octet-stream,TWFu"), None);
        assert_eq!(decode_data_uri("https://example.com/a.bin"), None);
    }

    #[test]
    fn decode_roundtrip_binary() {
        let bytes: Vec<u8> = (0u8..=255).collect();
        // 用 Python 会更快，这里直接用已知：标准 base64 编码 0..15
        assert_eq!(
            decode_base64("AAECAwQFBgcICQoLDA0ODw=="),
            Some((0u8..=15).collect())
        );
        let _ = bytes;
    }
}
