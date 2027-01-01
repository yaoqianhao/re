//! Phase 5：流体粒子 ↔ 烟雾耦合场（纯数据 + 纯函数）。
//!
//! 烟雾求解器（B13，`volumetric_fog.fluid`）在 GPU 上跑；耦合输入由这里在 CPU 侧
//! 确定性构建：
//! - `xyz` = 该格心处合并采样的介质流速（解析 `fluids[]` 风 / 水 + 网格求解场水面流）；
//! - `w` = 落入该格的流体示踪粒子密度（三线性 splat 累加）。
//!
//! 与 WGSL `fluid_smoke.wgsl::inject` 的口径对应：格心 `lo + (hi-lo)*(cell+0.5)/dim`
//! 与 `fluid_smoke.rs::world_of` 同源，线性化索引 x 最快与 `fluid_cell_index` 同源。
//! 耦合强度为 0 / 关闭时 runtime 不构建该场，旧场景零开销。

use crate::fluid_field::FluidField;
use crate::fluid_smoke::{fluid_cell_index, FluidSmokeSettings};
use crate::fluid_volume::{sample_fluid, FluidVolume};
use crate::fog_volume::FogVolumeShape;

/// 耦合场统计（HUD / 脚本 / 测试用）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FluidCouplingStats {
    /// 每轴格数。
    pub dim: u32,
    /// 总格数。
    pub cells: u32,
    /// 介质流速非零的格数。
    pub active_wind_cells: u32,
    /// 格心最大介质流速（m/s）。
    pub max_wind_speed: f32,
    /// 非零格的平均流速（m/s）。
    pub mean_wind_speed: f32,
    /// 粒子密度总和（格权重累加值）。
    pub particle_density: f32,
}

/// 烟雾网格上的耦合场快照：每格 `[vx, vy, vz, particle_density]`。
#[derive(Debug, Clone, PartialEq)]
pub struct FluidCouplingField {
    /// 每轴格数（与烟雾分辨率一致才可绑定）。
    pub dim: u32,
    /// 世界包围盒最小角。
    pub bounds_min: [f32; 3],
    /// 世界包围盒最大角。
    pub bounds_max: [f32; 3],
    /// 线性化格数据（x 最快），长度 `dim³`。
    pub cells: Vec<[f32; 4]>,
}

impl FluidCouplingField {
    /// 构造全零耦合场。
    pub fn new(dim: u32, bounds_min: [f32; 3], bounds_max: [f32; 3]) -> Self {
        let cells = (dim as usize)
            .saturating_mul(dim as usize)
            .saturating_mul(dim as usize);
        Self {
            dim,
            bounds_min,
            bounds_max,
            cells: vec![[0.0; 4]; cells],
        }
    }

    /// 格心世界坐标：`lo + (hi - lo) * (cell + 0.5) / dim`（与 WGSL `world_of` 同源）。
    pub fn cell_center(&self, cell: [u32; 3]) -> [f32; 3] {
        let d = self.dim.max(1) as f32;
        let mut out = [0.0f32; 3];
        for k in 0..3 {
            let extent = self.bounds_max[k] - self.bounds_min[k];
            let t = (cell[k] as f32 + 0.5) / d;
            out[k] = self.bounds_min[k] + extent * t;
        }
        out
    }

    /// 是否与给定烟雾配置的网格几何完全一致（分辨率 + 包围盒）。
    pub fn matches_settings(&self, s: &FluidSmokeSettings) -> bool {
        self.dim == s.resolution
            && self.cells.len() == (s.resolution as usize).pow(3)
            && (0..3).all(|k| {
                (self.bounds_min[k] - s.bounds_min[k]).abs() < 1.0e-5
                    && (self.bounds_max[k] - s.bounds_max[k]).abs() < 1.0e-5
            })
    }

    /// 三线性把粒子密度 splat 进格（世界坐标 → 连续格坐标，格心在整数处）。
    /// 落在包围盒外直接忽略；权重累加到 `cells[idx][3]`。
    pub fn splat_particle(&mut self, position: [f32; 3], weight: f32) {
        if self.dim == 0 || weight <= 0.0 || !weight.is_finite() {
            return;
        }
        if !position.iter().all(|v| v.is_finite()) {
            return;
        }
        let d = self.dim as i32;
        let mut coord = [0.0f32; 3];
        for k in 0..3 {
            let extent = self.bounds_max[k] - self.bounds_min[k];
            if extent <= 0.0 {
                return;
            }
            let t = (position[k] - self.bounds_min[k]) / extent;
            if !(0.0..=1.0).contains(&t) {
                return;
            }
            coord[k] = t * self.dim as f32 - 0.5;
        }
        let base = [
            coord[0].floor() as i32,
            coord[1].floor() as i32,
            coord[2].floor() as i32,
        ];
        let frac = [
            coord[0] - base[0] as f32,
            coord[1] - base[1] as f32,
            coord[2] - base[2] as f32,
        ];
        for dz in 0..2 {
            for dy in 0..2 {
                for dx in 0..2 {
                    let c = [base[0] + dx, base[1] + dy, base[2] + dz];
                    if c.iter().any(|v| *v < 0 || *v >= d) {
                        continue;
                    }
                    let wx = if dx == 1 { frac[0] } else { 1.0 - frac[0] };
                    let wy = if dy == 1 { frac[1] } else { 1.0 - frac[1] };
                    let wz = if dz == 1 { frac[2] } else { 1.0 - frac[2] };
                    let idx = fluid_cell_index([c[0] as u32, c[1] as u32, c[2] as u32], self.dim)
                        as usize;
                    self.cells[idx][3] += weight * wx * wy * wz;
                }
            }
        }
    }

    /// 场统计。
    pub fn stats(&self) -> FluidCouplingStats {
        let mut st = FluidCouplingStats {
            dim: self.dim,
            cells: self.cells.len() as u32,
            ..Default::default()
        };
        let mut speed_sum = 0.0_f32;
        for c in &self.cells {
            let speed = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
            if speed > 1.0e-4 {
                st.active_wind_cells += 1;
                speed_sum += speed;
                if speed > st.max_wind_speed {
                    st.max_wind_speed = speed;
                }
            }
            st.particle_density += c[3].max(0.0);
        }
        if st.active_wind_cells > 0 {
            st.mean_wind_speed = speed_sum / st.active_wind_cells as f32;
        }
        st
    }
}

/// 合并采样介质流速：解析体积（`sample_fluid` 按权重衰减）+ 网格水体求解场（表层流）。
///
/// 采用加权累加而非归一：体积边缘羽化处流速平滑衰减到 0，重叠的风 / 水流场叠加。
/// 网格水体仅在水面以下到池底之间生效，权重随浸没深度从 0.25 升到 1.0。
pub fn sample_combined_velocity(
    fluids: &[FluidVolume],
    fields: &[FluidField],
    world_position: [f32; 3],
) -> [f32; 3] {
    if !world_position.iter().all(|v| v.is_finite()) {
        return [0.0; 3];
    }
    let mut out = [0.0f32; 3];
    if let Some(s) = sample_fluid(fluids, world_position) {
        let w = s.weight.max(0.0);
        if w > 1.0e-6 {
            for (k, slot) in out.iter_mut().enumerate() {
                *slot += s.velocity[k] * w;
            }
        }
    }
    for f in fields {
        if !f.contains_xz(world_position[0], world_position[2]) {
            continue;
        }
        let surface = f.surface_y_clamped(world_position[0], world_position[2]);
        if world_position[1] > surface + 0.05 || world_position[1] < f.bottom_y {
            continue;
        }
        let Some(v) = f.velocity_at(world_position[0], world_position[2]) else {
            continue;
        };
        let depth = (f.base_surface_y - f.bottom_y).max(1.0e-3);
        let sub = ((surface - world_position[1]) / depth).clamp(0.0, 1.0);
        let w = 0.25 + 0.75 * sub;
        for (k, slot) in out.iter_mut().enumerate() {
            *slot += v[k] * w;
        }
    }
    out
}

/// 解析体积的逐格采样预计算（Phase 7）：把 `fluid_volume_factor` 里的分支 / clamp /
/// abs 提到循环外，内层只做同一公式的乘加，数值与 [`sample_fluid`] 逐位同源。
struct VolumePrep {
    shape: FogVolumeShape,
    center: [f32; 3],
    /// Box：三轴 `|extents|.max(1e-4)`；Sphere：`[radius, 0, 0]`。
    half: [f32; 3],
    inner: f32,
    velocity: [f32; 3],
}

impl VolumePrep {
    fn of(v: &FluidVolume) -> Option<Self> {
        if v.is_neutral() {
            return None;
        }
        let feather = v.feather.clamp(0.0, 1.0);
        let radius = v.extents[0].abs().max(1.0e-4);
        let half = match v.shape {
            FogVolumeShape::Sphere => [radius, 0.0, 0.0],
            _ => [
                v.extents[0].abs().max(1.0e-4),
                v.extents[1].abs().max(1.0e-4),
                v.extents[2].abs().max(1.0e-4),
            ],
        };
        Some(Self {
            shape: v.shape,
            center: v.center,
            half,
            inner: (1.0 - feather).max(0.0),
            velocity: v.velocity,
        })
    }

    #[inline]
    fn weight(&self, wp: [f32; 3]) -> f32 {
        let edge = match self.shape {
            FogVolumeShape::Box => {
                let mut m = 0.0_f32;
                for axis in 0..3 {
                    m = m.max((wp[axis] - self.center[axis]).abs() / self.half[axis]);
                }
                m
            }
            FogVolumeShape::Sphere => {
                let dx = wp[0] - self.center[0];
                let dy = wp[1] - self.center[1];
                let dz = wp[2] - self.center[2];
                dx.hypot(dy).hypot(dz) / self.half[0]
            }
            FogVolumeShape::None => return 0.0,
        };
        let t = ((edge - self.inner) / (1.0 - self.inner).max(1.0e-5)).clamp(0.0, 1.0);
        let smooth = t * t * (3.0 - 2.0 * t);
        (1.0 - smooth).clamp(0.0, 1.0)
    }
}

/// 网格求解场采样预计算：包围盒 / 深度只算一次，每格共享一次双线性坐标与权重。
struct FieldPrep<'a> {
    f: &'a FluidField,
    min: [f32; 2],
    max: [f32; 2],
    depth: f32,
    valid: bool,
}

impl<'a> FieldPrep<'a> {
    fn of(f: &'a FluidField) -> Self {
        let (min, max) = f.bounds_xz();
        let cells = f.cols as usize * f.rows as usize;
        let valid = f.cols >= 1
            && f.rows >= 1
            && f.eta.len() >= cells
            && f.vx.len() >= cells
            && f.vy.len() >= cells
            && f.vz.len() >= cells;
        Self {
            f,
            min,
            max,
            depth: (f.base_surface_y - f.bottom_y).max(1.0e-3),
            valid,
        }
    }

    /// 与 `sample_combined_velocity` 的网格场分支同式（共享一次 u/v 与双线性权重）。
    #[inline]
    fn accumulate(&self, wp: [f32; 3], out: &mut [f32; 3]) {
        if !self.valid {
            return;
        }
        let f = self.f;
        let (x, y, z) = (wp[0], wp[1], wp[2]);
        if x < self.min[0] || x > self.max[0] || z < self.min[1] || z > self.max[1] {
            return;
        }
        let cols = f.cols as i32;
        let rows = f.rows as i32;
        let max_x = (cols - 1) as f32;
        let max_z = (rows - 1) as f32;
        let u = ((x - f.origin[0]) / f.cell_size[0]).clamp(0.0, max_x);
        let v = ((z - f.origin[1]) / f.cell_size[1]).clamp(0.0, max_z);
        let x0 = u.floor() as i32;
        let z0 = v.floor() as i32;
        let x1 = (x0 + 1).min(cols - 1);
        let z1 = (z0 + 1).min(rows - 1);
        let tx = u - x0 as f32;
        let tz = v - z0 as f32;
        let i00 = (z0 * cols + x0) as usize;
        let i10 = (z0 * cols + x1) as usize;
        let i01 = (z1 * cols + x0) as usize;
        let i11 = (z1 * cols + x1) as usize;
        let sample = |g: &[f32]| {
            let a = g[i00] * (1.0 - tx) + g[i10] * tx;
            let b = g[i01] * (1.0 - tx) + g[i11] * tx;
            a * (1.0 - tz) + b * tz
        };
        let eta = sample(&f.eta);
        let surface = f.base_surface_y + eta;
        if y > surface + 0.05 || y < f.bottom_y {
            return;
        }
        let vel = [sample(&f.vx), sample(&f.vy), sample(&f.vz)];
        let sub = ((surface - y) / self.depth).clamp(0.0, 1.0);
        let w = 0.25 + 0.75 * sub;
        for (k, slot) in out.iter_mut().enumerate() {
            *slot += vel[k] * w;
        }
    }
}

/// 按烟雾配置构建耦合场：逐格心合并采样介质流速，再把示踪粒子密度 splat 进格。
/// `particles` 每条为 `[x, y, z, density_weight]`。
///
/// Phase 7 性能版：体积权重参数与网格场包围盒在循环外预计算，逐格共享一次双线性坐标；
/// 结果与 [`sample_combined_velocity`] 逐格同源（单测 `optimized_coupling_field_matches_reference_sampler`）。
pub fn build_fluid_coupling_field(
    smoke: &FluidSmokeSettings,
    fluids: &[FluidVolume],
    fields: &[FluidField],
    particles: &[[f32; 4]],
) -> FluidCouplingField {
    let s = smoke.sanitized();
    let dim = s.resolution;
    let mut out = FluidCouplingField::new(dim, s.bounds_min, s.bounds_max);
    let d = dim as usize;
    let preps: Vec<VolumePrep> = fluids.iter().filter_map(VolumePrep::of).collect();
    let fpreps: Vec<FieldPrep<'_>> = fields.iter().map(FieldPrep::of).collect();
    let extents = [
        s.bounds_max[0] - s.bounds_min[0],
        s.bounds_max[1] - s.bounds_min[1],
        s.bounds_max[2] - s.bounds_min[2],
    ];
    let df = dim.max(1) as f32;
    for z in 0..d {
        let wz = s.bounds_min[2] + extents[2] * ((z as f32 + 0.5) / df);
        for y in 0..d {
            let wy = s.bounds_min[1] + extents[1] * ((y as f32 + 0.5) / df);
            let row = (z * d + y) * d;
            for x in 0..d {
                let wx = s.bounds_min[0] + extents[0] * ((x as f32 + 0.5) / df);
                let wp = [wx, wy, wz];
                let mut v = [0.0_f32; 3];
                if !preps.is_empty() {
                    let mut total = 0.0_f32;
                    let mut vsum = [0.0_f32; 3];
                    for p in &preps {
                        let w = p.weight(wp);
                        if w <= 1.0e-6 {
                            continue;
                        }
                        total += w;
                        for k in 0..3 {
                            vsum[k] += p.velocity[k] * w;
                        }
                    }
                    if total > 1.0e-6 {
                        let weight = total.clamp(0.0, 1.0);
                        if weight > 1.0e-6 {
                            for k in 0..3 {
                                v[k] += (vsum[k] / total) * weight;
                            }
                        }
                    }
                }
                for fp in &fpreps {
                    fp.accumulate(wp, &mut v);
                }
                out.cells[row + x][0] = v[0];
                out.cells[row + x][1] = v[1];
                out.cells[row + x][2] = v[2];
            }
        }
    }
    for p in particles {
        if p[3] <= 0.0 {
            continue;
        }
        out.splat_particle([p[0], p[1], p[2]], p[3]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fluid_sim::FluidSimulation;
    use crate::fluid_volume::{FluidAcoustic, FluidKind, FluidOptical};
    use crate::fog_volume::FogVolumeShape;

    fn wind_volume() -> FluidVolume {
        FluidVolume {
            name: "wind".into(),
            kind: FluidKind::Wind,
            shape: FogVolumeShape::Box,
            center: [0.0, 3.0, 0.0],
            extents: [4.0, 3.0, 4.0],
            feather: 0.25,
            velocity: [5.0, 0.0, 0.0],
            density: 0.0,
            drag: 0.0,
            buoyancy: 0.0,
            viscosity: 0.0,
            optical: FluidOptical::default(),
            acoustic: FluidAcoustic::default(),
            simulation: FluidSimulation::default(),
            channels: vec!["default".into()],
        }
    }

    fn smoke_settings() -> FluidSmokeSettings {
        FluidSmokeSettings {
            enabled: true,
            resolution: 8,
            bounds_min: [-4.0, 0.0, -4.0],
            bounds_max: [4.0, 8.0, 4.0],
            wind_coupling: 2.0,
            particle_coupling: 1.5,
            particle_emit_rate: 30.0,
            ..Default::default()
        }
    }

    #[test]
    fn combined_velocity_sums_analytic_and_grid_fields() {
        let wind = wind_volume();
        // 风洞中心：解析风 5 m/s；羽化边界外为 0。
        let center = sample_combined_velocity(std::slice::from_ref(&wind), &[], [0.0, 3.0, 0.0]);
        assert!((center[0] - 5.0).abs() < 1e-4, "center={center:?}");
        let outside = sample_combined_velocity(std::slice::from_ref(&wind), &[], [20.0, 3.0, 0.0]);
        assert_eq!(outside, [0.0; 3]);
        // 网格场：4×4，静水面 2.0，池底 0.0；流速 +X 2 m/s。
        let mut field = FluidField::new(0, 4, 4, [0.0, 0.0], [1.0, 1.0], 2.0, 0.0);
        field.vx.fill(2.0);
        // 水面下 1.0m（sub=0.5 → w=0.625）：2 * 0.625 = 1.25。
        let grid = sample_combined_velocity(&[], &[field.clone()], [0.0, 1.0, 0.0]);
        assert!((grid[0] - 1.25).abs() < 1e-4, "grid={grid:?}");
        // 水面上方不贡献。
        let above = sample_combined_velocity(&[], &[field.clone()], [0.0, 3.0, 0.0]);
        assert_eq!(above, [0.0; 3]);
        // 风 + 网格场叠加。
        let both = sample_combined_velocity(&[wind], &[field], [0.0, 1.0, 0.0]);
        // 该点落在风洞内（y=1，风洞 y 0..6，未到羽化区）→ 5 + 1.25。
        assert!((both[0] - 6.25).abs() < 1e-3, "both={both:?}");
    }

    #[test]
    fn coupling_field_samples_wind_per_cell_and_matches_settings() {
        let s = smoke_settings();
        let field = build_fluid_coupling_field(&s, &[wind_volume()], &[], &[]);
        assert_eq!(field.dim, 8);
        assert_eq!(field.cells.len(), 512);
        assert!(field.matches_settings(&s));
        let st = field.stats();
        assert_eq!(st.dim, 8);
        assert_eq!(st.cells, 512);
        assert!(st.active_wind_cells > 0);
        assert!((st.max_wind_speed - 5.0).abs() < 1e-3, "stats={st:?}");
        // 烟雾盒底部（y<0）之外的风洞格也有值？风洞 y 0..6，盒 y 0..8 → 上半盒（y>6）应无风。
        let top = field.cell_center([4, 7, 4]);
        assert!(top[1] > 6.0);
        let idx = fluid_cell_index([4, 7, 4], 8) as usize;
        assert!(field.cells[idx][0].abs() < 1e-5);
        // 不同分辨率不匹配。
        let mut other = s;
        other.resolution = 16;
        assert!(!field.matches_settings(&other));
    }

    #[test]
    fn optimized_coupling_field_matches_reference_sampler() {
        let mut s = smoke_settings();
        s.resolution = 8;
        let wind = wind_volume();
        let water = FluidVolume {
            name: "pool".into(),
            kind: FluidKind::Water,
            shape: FogVolumeShape::Box,
            center: [0.0, 0.5, 0.0],
            extents: [3.0, 1.0, 3.0],
            feather: 0.1,
            velocity: [0.0; 3],
            density: 1.0,
            ..wind_volume()
        };
        let mut field = FluidField::new(1, 6, 6, [-2.5, -2.5], [1.0, 1.0], 1.5, 0.0);
        for i in 0..field.eta.len() {
            field.eta[i] = 0.05 * ((i % 5) as f32 - 2.0);
            field.vx[i] = 0.8 + 0.1 * (i % 3) as f32;
            field.vy[i] = 0.02 * (i % 4) as f32;
            field.vz[i] = -0.3 + 0.05 * (i % 5) as f32;
        }
        let fluids = [wind, water];
        let fields = [field];
        let built = build_fluid_coupling_field(&s, &fluids, &fields, &[]);
        for z in 0..8u32 {
            for y in 0..8u32 {
                for x in 0..8u32 {
                    let cell = [x, y, z];
                    let wp = built.cell_center(cell);
                    let reference = sample_combined_velocity(&fluids, &fields, wp);
                    let idx = fluid_cell_index(cell, 8) as usize;
                    for k in 0..3 {
                        assert!(
                            (built.cells[idx][k] - reference[k]).abs() < 1.0e-5,
                            "cell={cell:?} k={k} got={:?} want={reference:?}",
                            &built.cells[idx][..3]
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn particle_splat_is_trilinear_and_bounded() {
        let s = smoke_settings();
        let particles = [
            [0.0, 4.0, 0.0, 2.0],  // 盒中心（格坐标 3.5,3.5,3.5）→ 8 格各 0.25
            [99.0, 4.0, 0.0, 2.0], // 盒外忽略
            [0.0, 4.0, 0.0, -1.0], // 负权重忽略
        ];
        let field = build_fluid_coupling_field(&s, &[], &[], &particles);
        let st = field.stats();
        assert!((st.particle_density - 2.0).abs() < 1e-4, "stats={st:?}");
        for corner in [[3, 3, 3], [4, 3, 3], [3, 4, 4], [4, 4, 4]] {
            let idx = fluid_cell_index(corner, 8) as usize;
            assert!((field.cells[idx][3] - 0.25).abs() < 1e-4);
        }
        // 无粒子时密度为 0。
        let empty = build_fluid_coupling_field(&s, &[], &[], &[]);
        assert_eq!(empty.stats().particle_density, 0.0);
    }
}
