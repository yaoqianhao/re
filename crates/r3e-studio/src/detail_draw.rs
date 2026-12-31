//! 细节贴图绘制的基础画布（RGBA8，sRGB 混色）。

use glam::Vec2;

/// 可直接按归一化 UV 混色的 RGBA 画布；只改 RGB，alpha 保持 255。
pub(super) struct Canvas<'a> {
    pub w: usize,
    pub h: usize,
    pub rgba: &'a mut [u8],
}

impl<'a> Canvas<'a> {
    pub fn new(width: usize, height: usize, rgba: &'a mut [u8]) -> Self {
        Self {
            w: width,
            h: height,
            rgba,
        }
    }

    pub fn width_f(&self) -> f32 {
        self.w as f32
    }

    pub fn height_f(&self) -> f32 {
        self.h as f32
    }

    pub fn index(&self, x: usize, y: usize) -> usize {
        (y * self.w + x) * 4
    }

    /// 取 UV 处像素的 RGB（越界夹取）。
    pub fn sample(&self, uv: [f32; 2]) -> [f32; 3] {
        let x = ((uv[0] * self.w as f32) as isize).clamp(0, self.w as isize - 1) as usize;
        let y = ((uv[1] * self.h as f32) as isize).clamp(0, self.h as isize - 1) as usize;
        let i = self.index(x, y);
        [
            self.rgba[i] as f32,
            self.rgba[i + 1] as f32,
            self.rgba[i + 2] as f32,
        ]
    }

    /// 向某像素混入颜色；`alpha` 会被夹到 0..1。
    #[inline]
    pub fn blend_at(&mut self, x: usize, y: usize, color: [f32; 3], alpha: f32) {
        if alpha <= 1.0 / 512.0 {
            return;
        }
        let a = alpha.clamp(0.0, 1.0);
        let i = self.index(x, y);
        for c in 0..3 {
            let old = self.rgba[i + c] as f32;
            let new = old + (color[c] - old) * a;
            self.rgba[i + c] = new.round().clamp(0.0, 255.0) as u8;
        }
    }

    /// 软边椭圆（半径按 UV 归一化；`soft` 0 = 硬边，越大越羽化）。
    pub fn ellipse(
        &mut self,
        center: [f32; 2],
        rx: f32,
        ry: f32,
        color: [f32; 3],
        alpha: f32,
        soft: f32,
    ) {
        if rx <= 0.0 || ry <= 0.0 || alpha <= 1.0 / 512.0 {
            return;
        }
        let (x0, x1, y0, y1) = self.bbox(center, rx, ry);
        let soft = soft.max(0.02);
        for y in y0..=y1 {
            let py = (y as f32 + 0.5) / self.height_f();
            let dy = (py - center[1]) / ry;
            for x in x0..=x1 {
                let px = (x as f32 + 0.5) / self.width_f();
                let dx = (px - center[0]) / rx;
                let d = (dx * dx + dy * dy).sqrt();
                if d >= 1.0 {
                    continue;
                }
                let t = ((1.0 - d) / soft).clamp(0.0, 1.0);
                let falloff = t * t * (3.0 - 2.0 * t);
                self.blend_at(x, y, color, alpha * falloff);
            }
        }
    }

    /// 抗锯齿胶囊线段（两端圆头），`radius` 为 UV 半径。
    pub fn capsule(&mut self, a: [f32; 2], b: [f32; 2], radius: f32, color: [f32; 3], alpha: f32) {
        if radius <= 0.0 || alpha <= 1.0 / 512.0 {
            return;
        }
        let min = [a[0].min(b[0]) - radius, a[1].min(b[1]) - radius];
        let max = [a[0].max(b[0]) + radius, a[1].max(b[1]) + radius];
        let x0 = ((min[0] * self.width_f()).floor().max(0.0)) as usize;
        let x1 = ((max[0] * self.width_f()).ceil().min(self.w as f32)) as usize;
        let y0 = ((min[1] * self.height_f()).floor().max(0.0)) as usize;
        let y1 = ((max[1] * self.height_f()).ceil().min(self.h as f32)) as usize;
        let ab = Vec2::new(b[0] - a[0], b[1] - a[1]);
        let denom = ab.length_squared().max(1e-12);
        for y in y0..y1.min(self.h) {
            let py = (y as f32 + 0.5) / self.height_f();
            for x in x0..x1.min(self.w) {
                let px = (x as f32 + 0.5) / self.width_f();
                let ap = Vec2::new(px - a[0], py - a[1]);
                let t = ((ap.x * ab.x + ap.y * ab.y) / denom).clamp(0.0, 1.0);
                let cx = a[0] + ab.x * t;
                let cy = a[1] + ab.y * t;
                let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                if d >= radius {
                    continue;
                }
                let edge =
                    ((radius - d) / (radius * 0.45).max(1.0 / self.width_f())).clamp(0.0, 1.0);
                self.blend_at(x, y, color, alpha * edge);
            }
        }
    }

    pub fn polyline(&mut self, points: &[[f32; 2]], radius: f32, color: [f32; 3], alpha: f32) {
        for pair in points.windows(2) {
            self.capsule(pair[0], pair[1], radius, color, alpha);
        }
    }

    fn bbox(&self, center: [f32; 2], rx: f32, ry: f32) -> (usize, usize, usize, usize) {
        let x0 = (((center[0] - rx) * self.width_f()).floor().max(0.0)) as usize;
        let x1 = (((center[0] + rx) * self.width_f())
            .ceil()
            .min(self.w as f32) as usize)
            .saturating_sub(1)
            .max(x0);
        let y0 = (((center[1] - ry) * self.height_f()).floor().max(0.0)) as usize;
        let y1 = (((center[1] + ry) * self.height_f())
            .ceil()
            .min(self.h as f32) as usize)
            .saturating_sub(1)
            .max(y0);
        (
            x0.min(self.w.saturating_sub(1)),
            x1.min(self.w.saturating_sub(1)),
            y0.min(self.h.saturating_sub(1)),
            y1.min(self.h.saturating_sub(1)),
        )
    }
}

/// 确定性哈希噪声：[0,1)。
pub(super) fn hash01(x: f32, y: f32, seed: u32) -> f32 {
    let mut h = (x.to_bits() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y.to_bits() as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ (u64::from(seed)).wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h = h.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    h ^= h >> 33;
    (h as f64 / u64::MAX as f64) as f32
}

/// 平滑值噪声：[0,1]。
pub(super) fn value_noise(x: f32, y: f32, seed: u32) -> f32 {
    let ix = x.floor();
    let iy = y.floor();
    let fx = x - ix;
    let fy = y - iy;
    let u = fx * fx * (3.0 - 2.0 * fx);
    let v = fy * fy * (3.0 - 2.0 * fy);
    let a = hash01(ix, iy, seed);
    let b = hash01(ix + 1.0, iy, seed);
    let c = hash01(ix, iy + 1.0, seed);
    let d = hash01(ix + 1.0, iy + 1.0, seed);
    (a + (b - a) * u) + ((c + (d - c) * u) - (a + (b - a) * u)) * v
}
