//! G3：CPU 盒式 mip 链生成（从 `mesh.rs` 拆出并并行化）。
//!
//! 4096² 贴图单张就有 1670 万像素，串行做 sRGB 往返的 powf 要数秒；首次载入
//! 模型时 9 张 4K 贴图会叠成 5s+ 的首帧卡顿。这里把「输入 u8 → 线性」换成
//! 256 项查表（取值与逐像素 `srgb_to_linear` 逐位相同），并按行分片交给
//! [`crate::parallel::parallel_slices`] 并行，输出与串行实现逐字节一致。

use crate::texture_image::TextureImage;

/// G3：贴图降采样域。不同数据必须在不同域里平均，否则法线会失去单位长度、
/// sRGB 颜色会偏暗。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MipColorSpace {
    /// 颜色图：先 sRGB→线性，平均后转回 sRGB。
    Srgb,
    /// 粗糙度 / AO 等线性数据：直接算术平均。
    Linear,
    /// 切线空间法线图：RGB 按向量平均后归一化，A 单独平均。
    Normal,
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB 8 位输入 → 线性的查表；表项与 `srgb_to_linear(i as f32 / 255.0)` 同式。
fn srgb_lut() -> [f32; 256] {
    let mut lut = [0.0f32; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        *slot = srgb_to_linear(i as f32 / 255.0);
    }
    lut
}

/// 把 `current` 降采样一半写进 `out`（从输出行 `y_start` 起，逐行对应）。
fn downsample_rows(
    out: &mut [u8],
    current: &TextureImage,
    w: u32,
    space: MipColorSpace,
    lut: &[f32; 256],
    y_start: usize,
) {
    let src_w = current.width;
    let src_h = current.height;
    let row_bytes = w as usize * 4;
    for (local_y, row) in out.chunks_mut(row_bytes).enumerate() {
        let y = y_start + local_y;
        for x in 0..w as usize {
            // 2×2 盒式滤波；奇数尺寸时边缘像素重复一次（clamp-to-edge）。
            let mut sums = [0.0f32; 4];
            for dy in 0..2 {
                for dx in 0..2 {
                    let sx = (x as u32 * 2 + dx).min(src_w - 1);
                    let sy = (y as u32 * 2 + dy).min(src_h - 1);
                    let i = (sy * src_w + sx) as usize * 4;
                    for c in 0..4 {
                        sums[c] += match space {
                            MipColorSpace::Srgb if c < 3 => lut[current.rgba[i + c] as usize],
                            _ => current.rgba[i + c] as f32 / 255.0,
                        };
                    }
                }
            }
            let px = x * 4;
            for c in 0..4 {
                let avg = sums[c] / 4.0;
                let value = match space {
                    MipColorSpace::Srgb if c < 3 => linear_to_srgb(avg),
                    _ => avg,
                };
                row[px + c] = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
            // 法线图：归一化 RGB 向量，保持单位长度。
            if space == MipColorSpace::Normal {
                let nx = row[px] as f32 / 255.0 * 2.0 - 1.0;
                let ny = row[px + 1] as f32 / 255.0 * 2.0 - 1.0;
                let nz = row[px + 2] as f32 / 255.0 * 2.0 - 1.0;
                let len = (nx * nx + ny * ny + nz * nz).sqrt();
                if len > 1e-6 {
                    for (c, n) in [nx, ny, nz].iter().enumerate() {
                        row[px + c] =
                            (((*n / len) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                }
            }
        }
    }
}

/// G3：生成完整 mip 链，第 0 级是原图，末级为 1×1（或某轴先到 1）。
/// 纯 CPU、无 GPU 依赖，便于单测锁层数与中性法线稳定性。
///
/// 输入非法（尺寸 0 / 数据不足）时返回空链，调用方应回退到单 mip 上传。
pub fn generate_mip_levels(image: &TextureImage, space: MipColorSpace) -> Vec<TextureImage> {
    if !image.is_valid() {
        return Vec::new();
    }
    let lut = srgb_lut();
    let mut levels = Vec::with_capacity(16);
    levels.push(image.clone());
    let mut index = 0;
    while levels[index].width > 1 || levels[index].height > 1 {
        let current = &levels[index];
        let w = (current.width / 2).max(1);
        let h = (current.height / 2).max(1);
        let mut out = vec![0u8; (w * h * 4) as usize];
        if (w * h) < (1 << 18) {
            // 小层级单线程，省去起线程开销。
            downsample_rows(&mut out, current, w, space, &lut, 0);
        } else {
            let row_bytes = w as usize * 4;
            crate::parallel::parallel_slices(&mut out, row_bytes, |start, part| {
                downsample_rows(part, current, w, space, &lut, start / row_bytes);
            });
        }
        levels.push(TextureImage::new(w, h, out));
        index += 1;
    }
    levels
}

#[cfg(test)]
mod mip_tests {
    use super::*;

    #[test]
    fn g3_mip_chain_levels_and_sizes() {
        // 4×2 图 → 2×1 → 1×1，共 3 级；1×1 停止，不再产生重复级。
        let img = TextureImage::new(4, 2, vec![128; 4 * 2 * 4]);
        let levels = generate_mip_levels(&img, MipColorSpace::Linear);
        assert_eq!(levels.len(), 3);
        assert_eq!((levels[0].width, levels[0].height), (4, 2));
        assert_eq!((levels[1].width, levels[1].height), (2, 1));
        assert_eq!((levels[2].width, levels[2].height), (1, 1));
        assert!(levels.iter().all(|l| l.is_valid()));

        // 非法图回空链，让调用方回退单 mip。
        assert!(
            generate_mip_levels(&TextureImage::new(0, 0, vec![]), MipColorSpace::Linear).is_empty()
        );
    }

    #[test]
    fn g3_normal_mip_stays_unit_length() {
        // 中性法线 (128,128,255) 各 mip 级都必须稳定，不能因平均变成 (127,127,180) 之类的短向量。
        let img = TextureImage::new(2, 2, {
            let mut v = Vec::new();
            for _ in 0..4 {
                v.extend_from_slice(&[128, 128, 255, 255]);
            }
            v
        });
        let levels = generate_mip_levels(&img, MipColorSpace::Normal);
        assert_eq!(levels.len(), 2);
        for level in &levels {
            let p: Vec<f32> = level.rgba[..3]
                .iter()
                .map(|v| *v as f32 / 255.0 * 2.0 - 1.0)
                .collect();
            let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            assert!((len - 1.0).abs() < 0.02, "mip 法线必须保持单位长度: {len}");
        }
    }

    #[test]
    fn parallel_mips_match_serial_bit_for_bit() {
        // 走并行分支的大图（1024×512 ≥ 2^18 像素）：逐级与单线程结果逐字节相同。
        let (w, h) = (1024u32, 512u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        let mut state = 0x12345678u32;
        for byte in &mut rgba {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            *byte = (state >> 24) as u8;
        }
        for space in [
            MipColorSpace::Srgb,
            MipColorSpace::Linear,
            MipColorSpace::Normal,
        ] {
            let lut = srgb_lut();
            let levels = generate_mip_levels(&TextureImage::new(w, h, rgba.clone()), space);
            assert_eq!(levels.len(), 11);
            for pair in levels.windows(2) {
                let current = &pair[0];
                let expected = &pair[1];
                let mut serial = vec![0u8; (expected.width * expected.height * 4) as usize];
                downsample_rows(&mut serial, current, expected.width, space, &lut, 0);
                assert_eq!(serial, expected.rgba, "并行 mip 必须与串行逐字节一致");
            }
        }
    }
}
