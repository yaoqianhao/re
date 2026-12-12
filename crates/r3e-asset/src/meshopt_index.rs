//! meshopt **索引序列**解码（`mode: "INDICES"`）。
//!
//! glTF 的 `EXT_meshopt_compression` 里，`mode` 的三种取值对应三个不同的上游解码器：
//!
//! | mode | 上游函数 | 头部 | 用处 |
//! |---|---|---|---|
//! | `ATTRIBUTES` | `meshopt_decodeVertexBuffer` | `0xA0` | 顶点属性流 |
//! | `TRIANGLES` | `meshopt_decodeIndexBuffer` | `0xE0` | 三角形索引（三连组编码） |
//! | `INDICES` | `meshopt_decodeIndexSequence` | `0xD0` | 任意索引序列（RLE 式差分） |
//!
//! **`INDICES` 不能用索引缓冲解码器**：两者的头部字节就不同（`0xD0` vs `0xE0`），
//! 硬走三角形路径会以 `InvalidHeader` 失败 —— 这正是 `MeshoptCubeTest` 里 4 个
//! `INDICES` 视图最初全部解不开的原因。
//!
//! 序列编码的语义（上游 `indexcodec.cpp`）：每个索引先读变长整数 `v`，
//! `v & 1` 选「两个基线里的哪一个」，`v >> 1` 再 zigzag 还原成相对该基线的差值。
//! 两个基线轮换使用，是为了一串索引大致单调时差值都很小。

/// 解一个 `INDICES` 视图，返回 `count` 个索引。
pub(crate) fn decode_sequence(src: &[u8], count: usize) -> Result<Vec<u32>, String> {
    // 头部 1 字节 + 至多 1 字节/索引 + 4 字节尾部（上游的最小长度判据）。
    if src.len() < 1 + count + 4 {
        return Err(format!(
            "序列流太短（{} 字节，需要至少 {}）",
            src.len(),
            1 + count + 4
        ));
    }
    if src[0] & 0xf0 != 0xd0 {
        return Err(format!("序列流头字节 0x{:02x} 不是 0xd0", src[0]));
    }
    if src[0] & 0x0f > 1 {
        return Err(format!("序列流版本 {} 不支持", src[0] & 0x0f));
    }

    let data_end = src.len() - 4;
    let mut cursor = 1usize;
    let mut last = [0u32; 2];
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        if cursor >= data_end {
            return Err(format!("序列流在第 {i} 个索引处提前结束"));
        }
        let v = read_vbyte(src, &mut cursor, data_end)?;
        let slot = (v & 1) as usize;
        let z = v >> 1;
        // zigzag：偶数 → 正、奇数 → 负。
        let delta = ((z >> 1) ^ (0u32.wrapping_sub(z & 1))) as i32;
        let index = last[slot].wrapping_add(delta as u32);
        last[slot] = index;
        out.push(index);
    }
    if cursor != data_end {
        return Err(format!("序列流尾部 {} 字节未消费", data_end - cursor));
    }
    Ok(out)
}

/// 上游的变长整数：低位在前，最高位作续位（最多 5 字节）。
fn read_vbyte(src: &[u8], cursor: &mut usize, end: usize) -> Result<u32, String> {
    let lead = src[*cursor] as u32;
    *cursor += 1;
    if lead < 128 {
        return Ok(lead);
    }
    let mut result = lead & 127;
    let mut shift = 7;
    for _ in 0..4 {
        if *cursor >= end {
            return Err("变长整数越界".to_string());
        }
        let group = src[*cursor] as u32;
        *cursor += 1;
        result |= (group & 127) << shift;
        shift += 7;
        if group < 128 {
            break;
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_header() {
        let stream = [0xe0, 0, 0, 0, 0, 0, 0, 0];
        assert!(decode_sequence(&stream, 3).is_err());
    }

    /// 最小合法样例：4 个索引、全 0 差值（每条只占 1 字节），尾部 4 字节。
    #[test]
    fn decodes_constant_sequence() {
        let stream = [0xd0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(decode_sequence(&stream, 4).unwrap(), vec![0, 0, 0, 0]);
    }
}
