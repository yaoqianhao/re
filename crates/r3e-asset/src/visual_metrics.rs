//! 跨渲染器视觉对齐的宽松指标（L2）。
//!
//! 与 `visual_regression` 的逐像素严格对比不同，这里比的是「像不像」：
//! 官方 Sample Assets 截图与引擎截图的相机、环境贴图、tone mapping 都不同，
//! 逐像素必然全红。本模块提供尺度/色彩/结构三类**宽松指标**，先记录 golden
//! metrics，再断言后续渲染不偏离基线（容差远大于逐像素口径）。
//!
//! 指标口径（全部在 64×36 下采样图上算，消解分辨率与高频噪声差异）：
//! - `downsampled_mae`：下采样后 RGB 平均绝对误差（0..255）
//! - `mean_color_dist`：两图平均色的欧氏距离（0..441）
//! - `mean_luma`：两图平均亮度差（0..255）
//! - `edge_density`：Sobel 简化版边缘像素占比差的绝对值（结构复杂度）

use std::path::Path;

use crate::visual_regression::{RgbaFrame, VisualDiffError};

/// 下采样目标尺寸（宽高固定，消解不同分辨率）。
const DW: u32 = 64;
const DH: u32 = 36;

/// 一张图的宽松特征向量。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisualFeatures {
    /// 下采样后的 RGB（DW*DH*3），供算 MAE。
    pub downsampled: [u8; (DW as usize) * (DH as usize) * 3],
    /// 平均色 RGB。
    pub mean_color: [f32; 3],
    /// 平均亮度（Rec.709）。
    pub mean_luma: f32,
    /// 边缘像素占比（0..1）。
    pub edge_density: f32,
}

/// 两张图的宽松指标差。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LooseMetrics {
    pub downsampled_mae: f32,
    pub mean_color_dist: f32,
    pub mean_luma_delta: f32,
    pub edge_density_delta: f32,
}

/// 自动嗅探格式加载一张图（jpg / png 等 image crate 支持的格式）。
///
/// 官方截图 jpg/png 混用，这里不做格式限制（与 `RgbaFrame::load_png` 的严格口径互补）。
pub fn load_any(path: impl AsRef<Path>) -> Result<RgbaFrame, VisualDiffError> {
    let path = path.as_ref();
    let fail = |message: String| VisualDiffError::Load {
        path: path.display().to_string(),
        message,
    };
    let bytes = std::fs::read(path).map_err(|err| fail(format!("读文件失败: {err}")))?;
    let decoded =
        image::load_from_memory(&bytes).map_err(|err| fail(format!("图像解码失败: {err}")))?;
    let rgba = decoded.to_rgba8();
    RgbaFrame::new(rgba.width(), rgba.height(), rgba.into_raw())
}

/// 提取宽松特征（下采样 + 平均色 + 亮度 + 边缘密度）。
pub fn features(frame: &RgbaFrame) -> VisualFeatures {
    let mut downsampled = [0u8; (DW as usize) * (DH as usize) * 3];
    // box filter：把源图均匀分成 DW×DH 块，每块取平均。
    for dy in 0..DH {
        for dx in 0..DW {
            let x0 = dx * frame.width / DW;
            let x1 = ((dx + 1) * frame.width / DW).max(x0 + 1);
            let y0 = dy * frame.height / DH;
            let y1 = ((dy + 1) * frame.height / DH).max(y0 + 1);
            let mut sum = [0u32; 3];
            let mut n = 0u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    if let Some([r, g, b, _]) = frame.pixel(x, y) {
                        sum[0] += r as u32;
                        sum[1] += g as u32;
                        sum[2] += b as u32;
                        n += 1;
                    }
                }
            }
            let i = ((dy * DW + dx) * 3) as usize;
            if let (Some(r), Some(g), Some(b)) = (
                sum[0].checked_div(n),
                sum[1].checked_div(n),
                sum[2].checked_div(n),
            ) {
                downsampled[i] = r as u8;
                downsampled[i + 1] = g as u8;
                downsampled[i + 2] = b as u8;
            }
        }
    }

    // 平均色与亮度（在下采样图上算，避免高频偏置）。
    let mut mean = [0f32; 3];
    let mut luma_sum = 0f32;
    let n = (DW * DH) as f32;
    for i in 0..(DW * DH) as usize {
        let r = downsampled[i * 3] as f32;
        let g = downsampled[i * 3 + 1] as f32;
        let b = downsampled[i * 3 + 2] as f32;
        mean[0] += r;
        mean[1] += g;
        mean[2] += b;
        luma_sum += 0.2126 * r + 0.7152 * g + 0.0722 * b;
    }
    for m in &mut mean {
        *m /= n;
    }

    // 边缘密度：相邻像素 RGB 差超过阈值记一个边缘点。
    let mut edges = 0u32;
    for y in 0..DH - 1 {
        for x in 0..DW - 1 {
            let i = ((y * DW + x) * 3) as usize;
            let j = ((y * DW + x + 1) * 3) as usize;
            let d = || -> i32 {
                let r = downsampled[i] as i32 - downsampled[j] as i32;
                let g = downsampled[i + 1] as i32 - downsampled[j + 1] as i32;
                let b = downsampled[i + 2] as i32 - downsampled[j + 2] as i32;
                r.abs().max(g.abs()).max(b.abs())
            };
            if d() > 12 || {
                let k = (((y + 1) * DW + x) * 3) as usize;
                let r = downsampled[i] as i32 - downsampled[k] as i32;
                let g = downsampled[i + 1] as i32 - downsampled[k + 1] as i32;
                let b = downsampled[i + 2] as i32 - downsampled[k + 2] as i32;
                r.abs().max(g.abs()).max(b.abs()) > 12
            } {
                edges += 1;
            }
        }
    }

    VisualFeatures {
        downsampled,
        mean_color: mean,
        mean_luma: luma_sum / n,
        edge_density: edges as f32 / ((DW - 1) * (DH - 1)) as f32,
    }
}

/// 计算两图的宽松指标差。
pub fn compare(a: &VisualFeatures, b: &VisualFeatures) -> LooseMetrics {
    let mut mae_sum = 0f32;
    for i in 0..a.downsampled.len() {
        let d = a.downsampled[i] as i32 - b.downsampled[i] as i32;
        mae_sum += d.unsigned_abs() as f32;
    }
    let mean_color_dist = {
        let dr = a.mean_color[0] - b.mean_color[0];
        let dg = a.mean_color[1] - b.mean_color[1];
        let db = a.mean_color[2] - b.mean_color[2];
        (dr * dr + dg * dg + db * db).sqrt()
    };
    LooseMetrics {
        downsampled_mae: mae_sum / a.downsampled.len() as f32,
        mean_color_dist,
        mean_luma_delta: (a.mean_luma - b.mean_luma).abs(),
        edge_density_delta: (a.edge_density - b.edge_density).abs(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(color: [u8; 4]) -> RgbaFrame {
        RgbaFrame::new(64, 36, color.repeat((64 * 36) as usize)).unwrap()
    }

    #[test]
    fn identical_frames_have_zero_metrics() {
        let a = features(&solid([100, 120, 140, 255]));
        let b = features(&solid([100, 120, 140, 255]));
        let m = compare(&a, &b);
        assert_eq!(m.downsampled_mae, 0.0);
        assert_eq!(m.mean_color_dist, 0.0);
        assert_eq!(m.mean_luma_delta, 0.0);
        assert_eq!(m.edge_density_delta, 0.0);
    }

    #[test]
    fn different_solid_colors_have_large_color_dist() {
        let a = features(&solid([255, 0, 0, 255]));
        let b = features(&solid([0, 0, 255, 255]));
        let m = compare(&a, &b);
        assert!(m.downsampled_mae > 100.0, "红蓝差异应很大: {m:?}");
        assert!(m.mean_color_dist > 200.0, "主色距离应很大: {m:?}");
        assert_eq!(m.edge_density_delta, 0.0, "纯色都无边缘");
    }

    #[test]
    fn edge_density_detects_structure() {
        // 左半黑右半白：应有边缘；纯灰：无边缘。
        let mut pixels = Vec::new();
        for _y in 0..36u32 {
            for x in 0..64u32 {
                let c = if x < 32 { 0u8 } else { 255u8 };
                pixels.extend_from_slice(&[c, c, c, 255]);
            }
        }
        let split = features(&RgbaFrame::new(64, 36, pixels).unwrap());
        let flat = features(&solid([128, 128, 128, 255]));
        assert!(split.edge_density > 0.0, "分区图应有边缘");
        assert_eq!(flat.edge_density, 0.0, "纯色应无边缘");
    }

    #[test]
    fn downsample_ignores_resolution() {
        // 同色不同分辨率，特征应一致。
        let small = solid([80, 90, 100, 255]);
        let mut big = Vec::new();
        for _ in 0..(128 * 72) {
            big.extend_from_slice(&[80, 90, 100, 255]);
        }
        let big = RgbaFrame::new(128, 72, big).unwrap();
        let a = features(&small);
        let b = features(&big);
        assert_eq!(a.mean_color, b.mean_color);
        assert_eq!(a.downsampled, b.downsampled);
    }
}
