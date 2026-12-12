//! meshopt 顶点流的解码（版本 0 与 1）—— 纯 Rust，逐句对照上游 `vertexcodec.cpp`。
//!
//! **为什么不直接用现成的 crate**：`meshopt-rs`（0.1.2）只实现版本 0 的顶点流，
//! 而 glTF-Sample-Assets 里 5 个 meshopt 变体的顶点流**全是版本 1**（头字节 0xA1）；
//! `meshopt-pure`（1.3.0）支持 v1 但声明 `rust-version = 1.88`，越过本仓 MSRV 硬门禁。
//! 索引流仍走 `meshopt-rs`（v1 索引它能解，见 `gltf_meshopt::decode_view`）。
//!
//! 版本差异只有两处，但都在数据布局上：
//! 1. 每个块前多 `vertex_size / 4` 字节的**控制字**（每个 4 字节通道 2 位），
//!    3 = 原样拷贝、2 = 全零、其余走位编码；
//! 2. 位编码表从 `{0,2,4,8}` 变成 `{0,1,2,4,8}`，按控制字选窗口 —— 即
//!    「相邻字节差异小」时用 1 位、差异大时用 4 位，压缩率更高。
//!
//! 之外还有**通道类型**（流尾部 `vertex_size / 4` 字节）：0 = 8 位差值、
//! 1 = 16 位差值、2 = 32 位异或 + 旋转。版本 0 恒为「8 位差值」。

/// 一次解码。`dest` 长度必须是 `vertex_count * vertex_size`。
pub(crate) fn decode(dest: &mut [u8], vertex_size: usize, src: &[u8]) -> Result<(), String> {
    if vertex_size == 0 || vertex_size > 256 || vertex_size % 4 != 0 {
        return Err(format!(
            "顶点步长 {vertex_size} 不合法（须为 4..=256 的 4 的倍数）"
        ));
    }
    if dest.len() % vertex_size != 0 {
        return Err("目的地长度不是步长的整数倍".to_string());
    }
    let vertex_count = dest.len() / vertex_size;
    if vertex_count == 0 {
        return Ok(());
    }
    let header = *src.first().ok_or("流为空")?;
    if header & 0xf0 != 0xa0 {
        return Err(format!("顶点流头字节 0x{header:02x} 不认识"));
    }
    let version = (header & 0x0f) as usize;
    if version > 1 {
        return Err(format!("顶点流版本 {version} 不支持"));
    }

    // 尾部：`last_vertex`（顶点步长）+（v1 才有）通道表（每 4 字节 1 个）。
    let tail_size = vertex_size + if version == 0 { 0 } else { vertex_size / 4 };
    let tail_min = if version == 0 { 32 } else { 24 };
    let tail_len = tail_size.max(tail_min);
    if src.len() < 1 + tail_len {
        return Err("流太短，装不下尾部".to_string());
    }
    let tail = &src[src.len() - tail_size..];
    let mut last_vertex = tail[..vertex_size].to_vec();
    let channels = if version == 0 {
        &[][..]
    } else {
        &tail[vertex_size..]
    };

    // 块大小：8192 字节摊到每个顶点，向下取 16 的倍数，最多 256 个顶点。
    let block_limit = (8192 / vertex_size) & !15;
    let block_size = block_limit.clamp(1, 256);

    let mut cursor = 1usize;
    let mut offset = 0usize;
    while offset < vertex_count {
        let count = block_size.min(vertex_count - offset);
        let end = offset + count;
        decode_block(
            &mut dest[offset * vertex_size..end * vertex_size],
            vertex_size,
            count,
            src,
            &mut cursor,
            &mut last_vertex,
            channels,
            version,
        )?;
        offset = end;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn decode_block(
    out: &mut [u8],
    vertex_size: usize,
    count: usize,
    src: &[u8],
    cursor: &mut usize,
    last_vertex: &mut [u8],
    channels: &[u8],
    version: usize,
) -> Result<(), String> {
    let aligned = (count + 15) & !15;
    let control_size = if version == 0 { 0 } else { vertex_size / 4 };
    if src.len() < *cursor + control_size {
        return Err("控制字越界".to_string());
    }
    let control = src[*cursor..*cursor + control_size].to_vec();
    *cursor += control_size;

    // 分段缓冲：4 条通道各 `aligned` 字节，反量化后按 `vertex_size` 跨步写回。
    let mut lanes = vec![0u8; 4 * aligned];
    for k in (0..vertex_size).step_by(4) {
        let ctrl_byte = if version == 0 { 0 } else { control[k / 4] };
        for j in 0..4 {
            let ctrl = (ctrl_byte >> (2 * j)) & 3;
            let lane = &mut lanes[j * aligned..j * aligned + aligned];
            match ctrl {
                3 => {
                    if src.len() < *cursor + count {
                        return Err("原样通道越界".to_string());
                    }
                    lane[..count].copy_from_slice(&src[*cursor..*cursor + count]);
                    *cursor += count;
                }
                2 => lane[..aligned].fill(0),
                _ => {
                    let table = if version == 0 {
                        [0i32, 2, 4, 8]
                    } else if ctrl == 1 {
                        [1i32, 2, 4, 8]
                    } else {
                        [0i32, 1, 2, 4]
                    };
                    // 版本 1 的 `ctrl == 2` 是「全零」分支，不会走到这里。
                    decode_bytes(lane, src, cursor, &table)?;
                }
            }
        }
        let channel = if version == 0 { 0 } else { channels[k / 4] };
        match channel & 3 {
            0 => deltas::<1, false>(&lanes, aligned, out, k, vertex_size, count, last_vertex, 0),
            1 => deltas::<2, false>(&lanes, aligned, out, k, vertex_size, count, last_vertex, 0),
            _ => {
                let rot = (32 - ((channel >> 4) & 31) as u32) & 31;
                deltas::<4, true>(
                    &lanes,
                    aligned,
                    out,
                    k,
                    vertex_size,
                    count,
                    last_vertex,
                    rot,
                )
            }
        }
    }
    let last = &out[(count - 1) * vertex_size..count * vertex_size];
    last_vertex.copy_from_slice(last);
    Ok(())
}

/// 差分 / 异或还原：`SIZE` = 1 / 2 / 4 字节，对应 u8 / u16 / u32。
#[allow(clippy::too_many_arguments)]
fn deltas<const SIZE: usize, const XOR: bool>(
    lanes: &[u8],
    aligned: usize,
    out: &mut [u8],
    base: usize,
    vertex_size: usize,
    count: usize,
    last_vertex: &mut [u8],
    rot: u32,
) {
    for k in (0..4).step_by(SIZE) {
        let mut prev = read_int::<SIZE>(&last_vertex[base + k..]);
        for i in 0..count {
            let mut raw = [0u8; SIZE];
            for (j, byte) in raw.iter_mut().enumerate() {
                // 第 `k` 个子通道占的是 lane `k + j`（上游 `buffer += vertex_count * sizeof(T)`
                // 在 k 循环里递进，等价于「本组第 j 个字节取 lane k+j」）。
                *byte = lanes[(k + j) * aligned + i];
            }
            let value = read_int::<SIZE>(&raw);
            let value = if XOR {
                rotate(value, rot) ^ prev
            } else {
                unzigzag(value).wrapping_add(prev)
            };
            let start = i * vertex_size + base + k;
            out[start..start + SIZE].copy_from_slice(&value.to_le_bytes()[..SIZE]);
            // 下一步的 `prev` 取**写回后**的值：窄类型（u8 / u16）的进位被截断，
            // 与上游 `T` 上的 `wrapping_add` 等价。
            prev = read_int::<SIZE>(&out[start..start + SIZE]);
        }
    }
}

fn read_int<const SIZE: usize>(src: &[u8]) -> u32 {
    let mut value = 0u32;
    for (i, byte) in src.iter().take(SIZE).enumerate() {
        value |= (*byte as u32) << (8 * i);
    }
    value
}

fn unzigzag(value: u32) -> u32 {
    (value >> 1) ^ (0u32.wrapping_sub(value & 1))
}

fn rotate(value: u32, rot: u32) -> u32 {
    if rot == 0 {
        value
    } else {
        value.rotate_left(rot)
    }
}

/// 一条子通道的位解码：头部每 4 组 1 字节（每组 2 位选位宽），随后是各组的数据。
fn decode_bytes(
    dst: &mut [u8],
    src: &[u8],
    cursor: &mut usize,
    table: &[i32; 4],
) -> Result<(), String> {
    let groups = dst.len() / 16;
    let header_size = groups.div_ceil(4);
    if src.len() < *cursor + header_size {
        return Err("位编码头越界".to_string());
    }
    let header = &src[*cursor..*cursor + header_size];
    *cursor += header_size;
    for group in 0..groups {
        let bits = table[((header[group / 4] >> ((group % 4) * 2)) & 3) as usize];
        let at = group * 16;
        let slot = &mut dst[at..at + 16];
        *cursor = decode_group(slot, src, *cursor, bits)?;
    }
    Ok(())
}

/// 一组 16 个字节的位解码。
///
/// **头部位与转义位是两个独立游标**（上游 `byte = *data++` 与 `data_var`）：头部位固定占
/// `1 << bits` 个字节（`bits == 0` 不占、`bits == 8` 直接拷贝），转义字节紧接着头部**依次**
/// 取，只有「值等于该位宽的全 1」才消耗一个。把两者合成一个游标会让第一组多吃掉若干字节，
/// 后面的组全部错位 —— 这正是最初那版 `60 60 60 1f` 的来源。
fn decode_group(slot: &mut [u8], src: &[u8], cursor: usize, bits: i32) -> Result<usize, String> {
    if bits == 0 {
        slot.fill(0);
        return Ok(cursor);
    }
    if bits == 8 {
        if src.len() < cursor + 16 {
            return Err("位编码组越界".to_string());
        }
        slot.copy_from_slice(&src[cursor..cursor + 16]);
        return Ok(cursor + 16);
    }
    // 剩下的三档：`bits == 1` 是版本 1 独有的窗口，每字节 8 个值。
    let (head, per_byte, width) = match bits {
        1 => (2usize, 8usize, 1u8),
        2 => (4, 4, 2),
        _ => (8, 2, 4),
    };
    if src.len() < cursor + head {
        return Err("位编码组越界".to_string());
    }
    let full = (1u8 << width) - 1;
    let mut var = cursor + head;
    for i in 0..head {
        // `bits == 1` 的两字节各自位反转后再从高位起取 —— 与上游那两行乘加魔法等价，
        // 效果是「第一个值取原始字节的最低位」，这就是文档里说的「与其他组相反的顺序」。
        let byte = if width == 1 {
            src[cursor + i].reverse_bits()
        } else {
            src[cursor + i]
        };
        for j in 0..per_byte {
            let enc = (byte >> (8 - width * (j as u8 + 1))) & full;
            slot[i * per_byte + j] = if enc == full {
                let value = *src.get(var).ok_or("位编码转义越界")?;
                var += 1;
                value
            } else {
                enc
            };
        }
    }
    Ok(var)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 版本 0 的「全零通道 + 8 位差分」最小样例：4 字节步长、2 个顶点。
    #[test]
    fn rejects_bad_header() {
        let mut out = [0u8; 8];
        assert!(decode(&mut out, 4, &[0x00]).is_err());
    }

    /// 尾部缺失要报错而不是 panic（坏资产不能把导入器带崩）。
    #[test]
    fn rejects_short_stream() {
        let mut out = [0u8; 8];
        let stream = [0xa1, 0, 0, 0, 0, 0];
        assert!(decode(&mut out, 4, &stream).is_err());
    }
}
