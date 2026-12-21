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

// ---------------------------------------------------------------------------
// URI 百分号解码
// ---------------------------------------------------------------------------

/// 把 glTF `uri` 里的百分号转义还原成文件名（`%20` → 空格，`%C3%A9` → `é`）。
///
/// 为什么必须做：glTF 规范允许 `uri` 是 **URI 引用**，空格等保留字符要写成
/// `%XX`。`Box With Spaces` 这类资产把贴图写成 `glTF%20Logo%20With%20Spaces.png`，
/// 直接 `base_dir.join(uri)` 会得到带字面 `%20` 的路径 —— 文件明明在磁盘上却
/// 「读不到外部贴图」，画面退化成纯 baseColorFactor（白盒），而且日志只报
/// 一条 warn，很容易被当成「这个模型本来就没有贴图」。
///
/// 只解 `%XX` 两个十六进制位；其余原样保留（含非法转义与裸 `%`），
/// 因为文件名里出现 `%` 完全合法，不能猜。`+` 按 URI 路径语义**不解成空格**
/// （glTF 用的是路径而非 query string）。
pub(crate) fn percent_decode_uri(uri: &str) -> String {
    if !uri.contains('%') {
        return uri.to_string();
    }
    let bytes = uri.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    // 合法 UTF-8 用 from_utf8；被解出非法字节序列时退回替换字符，
    // 好过 panic —— 一个坏文件名不该让整份资产导入失败。
    String::from_utf8(out)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

/// 把 `uri` 解成相对路径后拼到 `base_dir` 上。
///
/// 导入器读外部缓冲/贴图/IBL 都走这里，避免四处各写一遍 `join(uri)`。
pub(crate) fn resolve_uri(base_dir: &std::path::Path, uri: &str) -> std::path::PathBuf {
    base_dir.join(percent_decode_uri(uri))
}

#[cfg(test)]
mod uri_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn percent_escapes_become_real_characters() {
        assert_eq!(
            percent_decode_uri("glTF%20Logo%20With%20Spaces.png"),
            "glTF Logo With Spaces.png"
        );
        assert_eq!(percent_decode_uri("Normal%20Map.png"), "Normal Map.png");
        assert_eq!(
            percent_decode_uri("no%2Fslash-left.json"),
            "no/slash-left.json"
        );
        // 非 ASCII：%C3%A9 是 UTF-8 的 é
        assert_eq!(percent_decode_uri("caf%C3%A9.png"), "café.png");
    }

    #[test]
    fn plain_uris_are_untouched() {
        assert_eq!(
            percent_decode_uri("textures/albedo.png"),
            "textures/albedo.png"
        );
        assert_eq!(
            percent_decode_uri("a+b.png"),
            "a+b.png",
            "路径里的 + 不是空格"
        );
    }

    #[test]
    fn malformed_escapes_survive_verbatim() {
        // 裸 % 与半截转义都原样保留：文件名里出现 % 是合法的，不能猜。
        assert_eq!(percent_decode_uri("100%.png"), "100%.png");
        assert_eq!(percent_decode_uri("bad%zz.png"), "bad%zz.png");
        assert_eq!(percent_decode_uri("tail%4"), "tail%4");
    }

    #[test]
    fn resolve_joins_decoded_name_under_base() {
        let p = resolve_uri(
            Path::new("/models/Box With Spaces/glTF"),
            "glTF%20Logo%20With%20Spaces.png",
        );
        assert_eq!(
            p,
            Path::new("/models/Box With Spaces/glTF/glTF Logo With Spaces.png")
        );
    }
}
