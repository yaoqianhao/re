//! CPU 网格水体求解结果快照（Phase 3）：物理写入，渲染 / 脚本只读采样。
//!
//! 只含纯数据与双线性采样，不含求解逻辑；求解器在 `r3e-physics::fluid_solver`。
//! 网格按 `eta[z * cols + x]` 行主序存放（x 沿世界 X、z 沿世界 Z），`origin` 是
//! 格心 `(0, 0)` 的世界 XZ，`cell_size` 是 XZ 两轴格距（米）。

/// 单个网格水体的表面高度偏移与流速场快照。
#[derive(Debug, Clone, PartialEq)]
pub struct FluidField {
    /// 对应 `Scene::fluids` 的下标（脚本 / 渲染按此匹配体积）。
    pub volume_index: u32,
    /// X 方向格数。
    pub cols: u32,
    /// Z 方向格数。
    pub rows: u32,
    /// 格心 `(0, 0)` 的世界 XZ 坐标。
    pub origin: [f32; 2],
    /// 格距 `[dx, dz]`（米）。
    pub cell_size: [f32; 2],
    /// 静水面世界 Y（`center.y + extents.y`）。
    pub base_surface_y: f32,
    /// 水体底面世界 Y（`center.y - extents.y`）。
    pub bottom_y: f32,
    /// 表面高度偏移 η（米，相对 `base_surface_y`），长度 `cols * rows`。
    pub eta: Vec<f32>,
    /// 水平流速 X（米/秒）。
    pub vx: Vec<f32>,
    /// 表面垂直速度（米/秒，`dη/dt`）。
    pub vy: Vec<f32>,
    /// 水平流速 Z（米/秒）。
    pub vz: Vec<f32>,
}

/// 场统计（HUD / 测试用）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FluidFieldStats {
    pub min_eta: f32,
    pub max_eta: f32,
    pub mean_eta: f32,
    pub max_abs_eta: f32,
    pub max_speed: f32,
}

impl FluidField {
    /// 构造一块零初值的场（静水面，无流速）。
    pub fn new(
        volume_index: u32,
        cols: u32,
        rows: u32,
        origin: [f32; 2],
        cell_size: [f32; 2],
        base_surface_y: f32,
        bottom_y: f32,
    ) -> Self {
        let cols = cols.clamp(1, 256);
        let rows = rows.clamp(1, 256);
        let cells = cols as usize * rows as usize;
        Self {
            volume_index,
            cols,
            rows,
            origin,
            cell_size: [cell_size[0].max(1.0e-4), cell_size[1].max(1.0e-4)],
            base_surface_y,
            bottom_y,
            eta: vec![0.0; cells],
            vx: vec![0.0; cells],
            vy: vec![0.0; cells],
            vz: vec![0.0; cells],
        }
    }

    /// 格数（`cols * rows`）。
    pub fn cell_count(&self) -> usize {
        self.eta.len()
    }

    /// 水体在 XZ 平面的覆盖范围 `[min, max]`（按格心 ± 半格）。
    pub fn bounds_xz(&self) -> ([f32; 2], [f32; 2]) {
        let half_x = self.cell_size[0] * 0.5;
        let half_z = self.cell_size[1] * 0.5;
        let min = [self.origin[0] - half_x, self.origin[1] - half_z];
        let max = [
            self.origin[0] + (self.cols as f32 - 1.0) * self.cell_size[0] + half_x,
            self.origin[1] + (self.rows as f32 - 1.0) * self.cell_size[1] + half_z,
        ];
        (min, max)
    }

    /// 点是否落在网格覆盖范围内（含边界）。
    pub fn contains_xz(&self, x: f32, z: f32) -> bool {
        if !x.is_finite() || !z.is_finite() {
            return false;
        }
        let (min, max) = self.bounds_xz();
        x >= min[0] && x <= max[0] && z >= min[1] && z <= max[1]
    }

    /// 双线性采样任意标量场；坐标夹到网格范围内。
    fn bilinear(&self, grid: &[f32], x: f32, z: f32) -> f32 {
        let cols = self.cols as i32;
        let rows = self.rows as i32;
        if cols <= 0 || rows <= 0 || grid.len() < (cols * rows) as usize {
            return 0.0;
        }
        let max_x = (cols - 1) as f32;
        let max_z = (rows - 1) as f32;
        let u = ((x - self.origin[0]) / self.cell_size[0]).clamp(0.0, max_x);
        let v = ((z - self.origin[1]) / self.cell_size[1]).clamp(0.0, max_z);
        let x0 = u.floor() as i32;
        let z0 = v.floor() as i32;
        let x1 = (x0 + 1).min(cols - 1);
        let z1 = (z0 + 1).min(rows - 1);
        let tx = u - x0 as f32;
        let tz = v - z0 as f32;
        let at = |ix: i32, iz: i32| grid[(iz * cols + ix) as usize];
        let a = at(x0, z0) * (1.0 - tx) + at(x1, z0) * tx;
        let b = at(x0, z1) * (1.0 - tx) + at(x1, z1) * tx;
        a * (1.0 - tz) + b * tz
    }

    /// 采样世界 `(x, z)` 处的水面世界高度；不在范围内返回 `None`。
    pub fn surface_y(&self, x: f32, z: f32) -> Option<f32> {
        self.contains_xz(x, z)
            .then(|| self.base_surface_y + self.bilinear(&self.eta, x, z))
    }

    /// 采样世界 `(x, z)` 处的水面高度，坐标夹到网格边界（边界外按最近格）。
    pub fn surface_y_clamped(&self, x: f32, z: f32) -> f32 {
        self.base_surface_y + self.bilinear(&self.eta, x, z)
    }

    /// 采样世界 `(x, z)` 处的水面偏移 η（夹到边界）。
    pub fn eta_at(&self, x: f32, z: f32) -> f32 {
        self.bilinear(&self.eta, x, z)
    }

    /// 采样世界 `(x, z)` 处的流速 `[vx, vy, vz]`；不在范围内返回 `None`。
    pub fn velocity_at(&self, x: f32, z: f32) -> Option<[f32; 3]> {
        if !self.contains_xz(x, z) {
            return None;
        }
        Some([
            self.bilinear(&self.vx, x, z),
            self.bilinear(&self.vy, x, z),
            self.bilinear(&self.vz, x, z),
        ])
    }

    /// 水面高度偏移总和 × 格面积（体积守恒检查用）。
    pub fn volume_offset(&self) -> f32 {
        let sum: f32 = self.eta.iter().sum();
        sum * self.cell_size[0] * self.cell_size[1]
    }

    /// 最大水面高度偏移绝对值（Phase 7：求解器逐帧只用它，避免 `stats()` 的逐格 sqrt）。
    pub fn max_abs_eta(&self) -> f32 {
        self.eta.iter().fold(0.0_f32, |m, e| m.max(e.abs()))
    }

    /// 场统计。
    pub fn stats(&self) -> FluidFieldStats {
        let mut stats = FluidFieldStats::default();
        if self.eta.is_empty() {
            return stats;
        }
        let mut min_eta = f32::INFINITY;
        let mut max_eta = f32::NEG_INFINITY;
        let mut sum = 0.0_f32;
        let mut max_speed = 0.0_f32;
        for i in 0..self.eta.len() {
            let e = self.eta[i];
            min_eta = min_eta.min(e);
            max_eta = max_eta.max(e);
            sum += e;
            let speed = (self.vx[i] * self.vx[i] + self.vz[i] * self.vz[i]).sqrt();
            if speed > max_speed {
                max_speed = speed;
            }
        }
        stats.min_eta = min_eta;
        stats.max_eta = max_eta;
        stats.mean_eta = sum / self.eta.len() as f32;
        stats.max_abs_eta = min_eta.abs().max(max_eta.abs());
        stats.max_speed = max_speed;
        stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field() -> FluidField {
        FluidField::new(0, 4, 4, [0.0, 0.0], [1.0, 1.0], 5.0, 1.0)
    }

    #[test]
    fn bounds_and_contains_match_cell_centers() {
        let f = field();
        let (min, max) = f.bounds_xz();
        assert_eq!(min, [-0.5, -0.5]);
        assert_eq!(max, [3.5, 3.5]);
        assert!(f.contains_xz(0.0, 0.0));
        assert!(f.contains_xz(3.5, 3.5));
        assert!(!f.contains_xz(-0.6, 0.0));
        assert!(!f.contains_xz(f32::NAN, 0.0));
    }

    #[test]
    fn bilinear_samples_and_clamps() {
        let mut f = field();
        // eta = x + z（格心坐标）
        for iz in 0..4 {
            for ix in 0..4 {
                f.eta[iz * 4 + ix] = ix as f32 + iz as f32;
            }
        }
        assert!((f.eta_at(0.0, 0.0) - 0.0).abs() < 1e-5);
        assert!((f.eta_at(1.0, 2.0) - 3.0).abs() < 1e-5);
        assert!((f.eta_at(0.5, 0.5) - 1.0).abs() < 1e-5);
        // 夹到边界
        assert!((f.eta_at(-10.0, -10.0) - 0.0).abs() < 1e-5);
        assert!((f.eta_at(10.0, 10.0) - 6.0).abs() < 1e-5);
        assert!((f.surface_y(1.0, 2.0).unwrap() - 8.0).abs() < 1e-5);
        assert!(f.surface_y(10.0, 0.0).is_none());
        assert!((f.surface_y_clamped(10.0, 0.0) - (5.0 + 3.0)).abs() < 1e-5);
    }

    #[test]
    fn velocity_and_stats_are_readable() {
        let mut f = field();
        f.eta[0] = 0.2;
        f.eta[1] = -0.1;
        f.vx[0] = 1.5;
        f.vz[0] = -2.0;
        f.vy[0] = 0.4;
        let v = f.velocity_at(0.0, 0.0).unwrap();
        assert!((v[0] - 1.5).abs() < 1e-5);
        assert!((v[2] + 2.0).abs() < 1e-5);
        assert!((v[1] - 0.4).abs() < 1e-5);
        assert!(f.velocity_at(9.0, 0.0).is_none());
        let s = f.stats();
        assert!((s.max_eta - 0.2).abs() < 1e-5);
        assert!((s.min_eta + 0.1).abs() < 1e-5);
        assert!((s.max_speed - 2.5).abs() < 1e-5);
        assert!((f.volume_offset() - 0.1).abs() < 1e-5);
    }

    #[test]
    fn rectangular_grid_keeps_per_axis_cell_size() {
        let f = FluidField::new(0, 8, 4, [1.0, 2.0], [0.5, 1.0], 3.0, 0.0);
        let (min, max) = f.bounds_xz();
        assert!((min[0] - 0.75).abs() < 1e-5);
        assert!((max[0] - 4.75).abs() < 1e-5);
        assert!((min[1] - 1.5).abs() < 1e-5);
        assert!((max[1] - 5.5).abs() < 1e-5);
        assert_eq!(f.cell_count(), 32);
    }

    #[test]
    fn max_abs_eta_matches_stats() {
        let mut f = field();
        assert_eq!(f.max_abs_eta(), 0.0);
        f.eta[5] = -0.7;
        f.eta[9] = 0.4;
        assert!((f.max_abs_eta() - 0.7).abs() < 1e-6);
        assert!((f.max_abs_eta() - f.stats().max_abs_eta).abs() < 1e-6);
    }
}
