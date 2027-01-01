//! B13 3D Navier–Stokes 流体烟雾求解（L4 扩展，稳定流体法）。
//!
//! 场景 JSON 的 `volumetric_fog.fluid` 段；缺省关闭，旧场景零迁移。
//! 这里定义配置与本模型的**纯函数权威实现**（半拉格朗日对流、散度、
//! Jacobi 压力投影、梯度回减、旋度、浮力），WGSL 逐字搬运同一套公式。
//!
//! 与程序噪声雾 / froxel 粒子雾的关系：NS 解出的密度作为**额外一路密度场**
//! 叠加进 `fog_density_at`，不替换 B7a/B7f 的既有路径；关闭时不新增任何
//! GPU 命令，旧场景逐像素一致。
//!
//! 数值口径：线性化 3D 格，x 最快（idx = (z*d + y)*d + x），与 froxel 同源。

use serde::{Deserialize, Serialize};

/// 每轴格数下限：8³ 仍能看出翻涌，再低退化成整块。
pub const MIN_FLUID_RESOLUTION: u32 = 8;
/// 每轴格数上限：40³ × 8 场 × vec4 = 8.2 MiB，超出收益递减。
pub const MAX_FLUID_RESOLUTION: u32 = 40;
/// 缺省分辨率：24³ 在半分辨率 raymarch 下翻涌细节与开销平衡。
pub const DEFAULT_FLUID_RESOLUTION: u32 = 24;
/// Jacobi 压力迭代上限。
pub const MAX_FLUID_PRESSURE_ITERATIONS: u32 = 24;

/// 烟雾密度从哪注入。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FluidSourceMode {
    /// 程序化热源：compute 内在发射器圆盘注入密度 + 向上速度。
    #[default]
    Programmatic,
    /// 复用 GPU 粒子：以 froxel 3D 计数格作为初始密度，交给 NS 对流。
    Particles,
}

/// B13 3D 流体烟雾配置。缺省 `enabled=false`，旧场景零迁移。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FluidSmokeSettings {
    /// 是否启用 NS 求解。缺省 false。
    #[serde(default)]
    pub enabled: bool,
    /// 密度注入源。缺省 programmatic。
    #[serde(default)]
    pub source_mode: FluidSourceMode,
    /// 每轴格数，收敛到 `[8,40]`。
    #[serde(default = "default_fluid_resolution")]
    pub resolution: u32,
    /// 世界包围盒最小角。
    #[serde(default = "default_fluid_min")]
    pub bounds_min: [f32; 3],
    /// 世界包围盒最大角（非正体积回落缺省）。
    #[serde(default = "default_fluid_max")]
    pub bounds_max: [f32; 3],
    /// 模拟时间步（秒），收敛到 `[0.001,0.066]`。
    #[serde(default = "default_fluid_dt")]
    pub dt: f32,
    /// 浮力：密度→向上速度的倍率，收敛到 `[0,20]`。
    #[serde(default = "default_fluid_buoyancy")]
    pub buoyancy: f32,
    /// 涡旋约束强度：补回半拉格朗日耗掉的小尺度翻涌，收敛到 `[0,10]`。
    #[serde(default = "default_fluid_vorticity")]
    pub vorticity: f32,
    /// 速度/密度每步耗散，收敛到 `[0.8,1.0]`（1 = 不耗散）。
    #[serde(default = "default_fluid_dissipation")]
    pub dissipation: f32,
    /// Jacobi 压力迭代数，收敛到 `[1,24]`。
    #[serde(default = "default_fluid_pressure_iterations")]
    pub pressure_iterations: u32,
    /// 程序化热源中心（世界坐标）。
    #[serde(default = "default_fluid_emitter")]
    pub emitter_center: [f32; 3],
    /// 发射器圆盘半径（世界单位），收敛到 `[0.05,20]`。
    #[serde(default = "default_fluid_emitter_radius")]
    pub emitter_radius: f32,
    /// 每步注入密度强度，收敛到 `[0,32]`。0 = 只靠粒子源。
    #[serde(default = "default_fluid_emitter_strength")]
    pub emitter_strength: f32,
    /// 解出密度叠进 volfog 的倍率，收敛到 `[0,16]`。0 = 只模拟不显示。
    #[serde(default = "default_fluid_density_scale")]
    pub density_scale: f32,
    /// Phase 5：烟雾速度向外部介质速度场（风 / 网格水面流）松弛的速率（1/s），
    /// 收敛到 `[0,8]`。0 = 不耦合（旧场景零迁移）。
    #[serde(default)]
    pub wind_coupling: f32,
    /// Phase 5：流体示踪粒子密度注入烟雾的倍率，收敛到 `[0,8]`。0 = 不注入。
    #[serde(default)]
    pub particle_coupling: f32,
    /// Phase 5：流体示踪粒子发射速率（个/秒），收敛到 `[0,128]`。0 = 不发射。
    #[serde(default)]
    pub particle_emit_rate: f32,
    /// Phase 5：示踪粒子寿命（秒），收敛到 `[0.2,8]`。
    #[serde(default = "default_particle_life")]
    pub particle_life: f32,
    /// Phase 5：示踪粒子渲染尺寸（世界单位），收敛到 `[0.02,0.8]`。
    #[serde(default = "default_particle_size")]
    pub particle_size: f32,
}

fn default_fluid_resolution() -> u32 {
    DEFAULT_FLUID_RESOLUTION
}
fn default_fluid_min() -> [f32; 3] {
    [-4.0, -1.0, -4.0]
}
fn default_fluid_max() -> [f32; 3] {
    [4.0, 7.0, 4.0]
}
fn default_fluid_dt() -> f32 {
    0.016
}
fn default_fluid_buoyancy() -> f32 {
    4.0
}
fn default_fluid_vorticity() -> f32 {
    2.0
}
fn default_fluid_dissipation() -> f32 {
    0.995
}
fn default_fluid_pressure_iterations() -> u32 {
    12
}
fn default_fluid_emitter() -> [f32; 3] {
    [0.0, 0.1, 0.0]
}
fn default_fluid_emitter_radius() -> f32 {
    0.65
}
fn default_fluid_emitter_strength() -> f32 {
    6.0
}
fn default_fluid_density_scale() -> f32 {
    1.0
}
fn default_particle_life() -> f32 {
    2.4
}
fn default_particle_size() -> f32 {
    0.14
}

impl Default for FluidSmokeSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            source_mode: FluidSourceMode::default(),
            resolution: default_fluid_resolution(),
            bounds_min: default_fluid_min(),
            bounds_max: default_fluid_max(),
            dt: default_fluid_dt(),
            buoyancy: default_fluid_buoyancy(),
            vorticity: default_fluid_vorticity(),
            dissipation: default_fluid_dissipation(),
            pressure_iterations: default_fluid_pressure_iterations(),
            emitter_center: default_fluid_emitter(),
            emitter_radius: default_fluid_emitter_radius(),
            emitter_strength: default_fluid_emitter_strength(),
            density_scale: default_fluid_density_scale(),
            wind_coupling: 0.0,
            particle_coupling: 0.0,
            particle_emit_rate: 0.0,
            particle_life: default_particle_life(),
            particle_size: default_particle_size(),
        }
    }
}

impl FluidSmokeSettings {
    /// 收敛非法输入；包围盒退化（非有限 / 非正体积）时整盒回落缺省。
    pub fn sanitized(self) -> Self {
        let finite3 = |v: [f32; 3], d: [f32; 3]| -> [f32; 3] {
            [
                if v[0].is_finite() { v[0] } else { d[0] },
                if v[1].is_finite() { v[1] } else { d[1] },
                if v[2].is_finite() { v[2] } else { d[2] },
            ]
        };
        let unit = |v: f32, d: f32, lo: f32, hi: f32| -> f32 {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                d
            }
        };
        let lo = finite3(self.bounds_min, default_fluid_min());
        let hi = finite3(self.bounds_max, default_fluid_max());
        let volume_ok = (0..3).all(|k| hi[k] > lo[k] + 1e-3);
        Self {
            enabled: self.enabled,
            source_mode: self.source_mode,
            resolution: self
                .resolution
                .clamp(MIN_FLUID_RESOLUTION, MAX_FLUID_RESOLUTION),
            bounds_min: if volume_ok { lo } else { default_fluid_min() },
            bounds_max: if volume_ok { hi } else { default_fluid_max() },
            dt: unit(self.dt, default_fluid_dt(), 0.001, 0.066),
            buoyancy: unit(self.buoyancy, default_fluid_buoyancy(), 0.0, 20.0),
            vorticity: unit(self.vorticity, default_fluid_vorticity(), 0.0, 10.0),
            dissipation: unit(self.dissipation, default_fluid_dissipation(), 0.8, 1.0),
            pressure_iterations: if self.pressure_iterations >= 1 {
                self.pressure_iterations.min(MAX_FLUID_PRESSURE_ITERATIONS)
            } else {
                default_fluid_pressure_iterations()
            },
            emitter_center: finite3(self.emitter_center, default_fluid_emitter()),
            emitter_radius: unit(
                self.emitter_radius,
                default_fluid_emitter_radius(),
                0.05,
                20.0,
            ),
            emitter_strength: unit(
                self.emitter_strength,
                default_fluid_emitter_strength(),
                0.0,
                32.0,
            ),
            density_scale: unit(self.density_scale, default_fluid_density_scale(), 0.0, 16.0),
            wind_coupling: unit(self.wind_coupling, 0.0, 0.0, 8.0),
            particle_coupling: unit(self.particle_coupling, 0.0, 0.0, 8.0),
            particle_emit_rate: unit(self.particle_emit_rate, 0.0, 0.0, 128.0),
            particle_life: unit(self.particle_life, default_particle_life(), 0.2, 8.0),
            particle_size: unit(self.particle_size, default_particle_size(), 0.02, 0.8),
        }
    }

    /// 关闭态：不提交任何 compute，密度场不参与 volfog。
    pub fn is_neutral(&self) -> bool {
        !self.enabled || self.density_scale <= 0.0
    }

    /// Phase 5：是否有任一耦合通道开启（风场 / 粒子密度）。
    pub fn has_coupling(&self) -> bool {
        self.wind_coupling > 0.0 || self.particle_coupling > 0.0
    }
}

/// Phase 5：单步耦合公式（纯函数权威实现，WGSL `inject` 逐字搬运）。
///
/// - 风耦合：烟雾速度向外部介质速度松弛，`k = clamp(wind_coupling · dt, 0, 1)`，
///   `v' = v + (v_ext - v) · k`；
/// - 粒子耦合：外部粒子密度按 `particle_coupling · dt` 累加进烟雾密度，
///   `d' = d + max(d_ext, 0) · particle_coupling · dt`。
///
/// 两个耦合强度均为 0 时恒等（旧场景逐位一致）。
pub fn fluid_couple_step(
    vel: [f32; 3],
    dens: f32,
    external_vel: [f32; 3],
    external_density: f32,
    wind_coupling: f32,
    particle_coupling: f32,
    dt: f32,
) -> ([f32; 3], f32) {
    let k = (wind_coupling * dt).clamp(0.0, 1.0);
    let out_vel = [
        vel[0] + (external_vel[0] - vel[0]) * k,
        vel[1] + (external_vel[1] - vel[1]) * k,
        vel[2] + (external_vel[2] - vel[2]) * k,
    ];
    let out_dens = dens + external_density.max(0.0) * particle_coupling.max(0.0) * dt.max(0.0);
    (out_vel, out_dens)
}

/// 线性化 3D 格索引：x 最快，随后 y、z。与 WGSL `fluid_cell_index` 同源。
pub fn fluid_cell_index(cell: [u32; 3], dim: u32) -> u32 {
    (cell[2] * dim + cell[1]) * dim + cell[0]
}

/// 世界点 → 连续格坐标 `uvw*dim - 0.5`（格心在整数处，与采样函数同源）。
/// 落在盒外返回 `None`。
pub fn fluid_grid_coord(s: &FluidSmokeSettings, wp: [f32; 3]) -> Option<[f32; 3]> {
    let d = s.resolution as f32;
    let mut c = [0.0f32; 3];
    for k in 0..3 {
        let extent = s.bounds_max[k] - s.bounds_min[k];
        if extent <= 0.0 {
            return None;
        }
        let t = (wp[k] - s.bounds_min[k]) / extent;
        if t < 0.0 || t > 1.0 {
            return None;
        }
        c[k] = t * d - 0.5;
    }
    Some(c)
}

/// 对标量场做三线性采样；`coord` 是 `fluid_grid_coord` 返回的连续格坐标。
/// 盒外返回 0。与 WGSL `sample_scalar` 逐字对应。
pub fn fluid_sample_scalar(grid: &[f32], dim: u32, coord: [f32; 3]) -> f32 {
    let d = dim as i32;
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
    let mut sum = 0.0f32;
    for dz in 0..2 {
        for dy in 0..2 {
            for dx in 0..2 {
                let cell = [base[0] + dx, base[1] + dy, base[2] + dz];
                if cell[0] < 0
                    || cell[0] >= d
                    || cell[1] < 0
                    || cell[1] >= d
                    || cell[2] < 0
                    || cell[2] >= d
                {
                    continue;
                }
                let w = [
                    if dx == 1 { frac[0] } else { 1.0 - frac[0] },
                    if dy == 1 { frac[1] } else { 1.0 - frac[1] },
                    if dz == 1 { frac[2] } else { 1.0 - frac[2] },
                ];
                let weight = w[0] * w[1] * w[2];
                let idx = fluid_cell_index([cell[0] as u32, cell[1] as u32, cell[2] as u32], dim)
                    as usize;
                sum += grid[idx] * weight;
            }
        }
    }
    sum
}

/// 半拉格朗日回溯：从格 `cell` 按速度场回溯一步，返回源连续格坐标。
/// `vel` 以 `[f32;3]` 存每格速度（世界单位/秒），`dt_cells` =
/// `dt · dim / extent`（各轴 extent 不同则逐轴给出）。与 WGSL `advect_*` 同源。
///
/// 格心在**整数坐标**（与 [`fluid_grid_coord`] / [`fluid_sample_scalar`] 同源），
/// 因此回溯起点是 `cell` 而不是 `cell + 0.5`；旧实现多加了半格，会把密度/速度
/// 每步系统性抹向 -X，风耦合速度不足以抵消时烟永远吹不动。
pub fn fluid_backtrace(vel: &[[f32; 3]], dim: u32, cell: [u32; 3], dt_cells: [f32; 3]) -> [f32; 3] {
    let idx = fluid_cell_index(cell, dim) as usize;
    let v = vel[idx];
    [
        cell[0] as f32 - v[0] * dt_cells[0],
        cell[1] as f32 - v[1] * dt_cells[1],
        cell[2] as f32 - v[2] * dt_cells[2],
    ]
}

/// 散度（中心差分，边界按 clamp 处理）。与 WGSL `divergence` 同源。
pub fn fluid_divergence(vel: &[[f32; 3]], dim: u32, cell: [u32; 3]) -> f32 {
    let d = dim as i32;
    let at = |c: [i32; 3], k: usize| -> f32 {
        let cc = [
            c[0].clamp(0, d - 1),
            c[1].clamp(0, d - 1),
            c[2].clamp(0, d - 1),
        ];
        vel[fluid_cell_index([cc[0] as u32, cc[1] as u32, cc[2] as u32], dim) as usize][k]
    };
    let c = [cell[0] as i32, cell[1] as i32, cell[2] as i32];
    let half = 0.5;
    half * (at([c[0] + 1, c[1], c[2]], 0) - at([c[0] - 1, c[1], c[2]], 0))
        + half * (at([c[0], c[1] + 1, c[2]], 1) - at([c[0], c[1] - 1, c[2]], 1))
        + half * (at([c[0], c[1], c[2] + 1], 2) - at([c[0], c[1], c[2] - 1], 2))
}

/// Jacobi 压力迭代：邻居压力均值减散度。与 WGSL `pressure_jacobi` 同源。
pub fn fluid_pressure_jacobi(p: &[f32], div: &[f32], dim: u32, cell: [u32; 3]) -> f32 {
    let d = dim as i32;
    let at = |c: [i32; 3]| -> f32 {
        let cc = [
            c[0].clamp(0, d - 1),
            c[1].clamp(0, d - 1),
            c[2].clamp(0, d - 1),
        ];
        p[fluid_cell_index([cc[0] as u32, cc[1] as u32, cc[2] as u32], dim) as usize]
    };
    let c = [cell[0] as i32, cell[1] as i32, cell[2] as i32];
    let sum = at([c[0] + 1, c[1], c[2]])
        + at([c[0] - 1, c[1], c[2]])
        + at([c[0], c[1] + 1, c[2]])
        + at([c[0], c[1] - 1, c[2]])
        + at([c[0], c[1], c[2] + 1])
        + at([c[0], c[1], c[2] - 1]);
    (sum - div[fluid_cell_index(cell, dim) as usize]) / 6.0
}

/// 梯度回减：`u -= ∇p`。与 WGSL `subtract_gradient` 同源。
pub fn fluid_subtract_gradient(vel: &[[f32; 3]], p: &[f32], dim: u32, cell: [u32; 3]) -> [f32; 3] {
    let d = dim as i32;
    let at = |c: [i32; 3]| -> f32 {
        let cc = [
            c[0].clamp(0, d - 1),
            c[1].clamp(0, d - 1),
            c[2].clamp(0, d - 1),
        ];
        p[fluid_cell_index([cc[0] as u32, cc[1] as u32, cc[2] as u32], dim) as usize]
    };
    let c = [cell[0] as i32, cell[1] as i32, cell[2] as i32];
    let grad = [
        0.5 * (at([c[0] + 1, c[1], c[2]]) - at([c[0] - 1, c[1], c[2]])),
        0.5 * (at([c[0], c[1] + 1, c[2]]) - at([c[0], c[1] - 1, c[2]])),
        0.5 * (at([c[0], c[1], c[2] + 1]) - at([c[0], c[1], c[2] - 1])),
    ];
    let idx = fluid_cell_index(cell, dim) as usize;
    [
        vel[idx][0] - grad[0],
        vel[idx][1] - grad[1],
        vel[idx][2] - grad[2],
    ]
}

/// 旋度 `∇×u`。与 WGSL `curl` 同源。
pub fn fluid_curl(vel: &[[f32; 3]], dim: u32, cell: [u32; 3]) -> [f32; 3] {
    let d = dim as i32;
    let at = |c: [i32; 3], k: usize| -> f32 {
        let cc = [
            c[0].clamp(0, d - 1),
            c[1].clamp(0, d - 1),
            c[2].clamp(0, d - 1),
        ];
        vel[fluid_cell_index([cc[0] as u32, cc[1] as u32, cc[2] as u32], dim) as usize][k]
    };
    let c = [cell[0] as i32, cell[1] as i32, cell[2] as i32];
    [
        0.5 * (at([c[0], c[1] + 1, c[2]], 2) - at([c[0], c[1] - 1, c[2]], 2))
            - 0.5 * (at([c[0], c[1], c[2] + 1], 1) - at([c[0], c[1], c[2] - 1], 1)),
        0.5 * (at([c[0], c[1], c[2] + 1], 0) - at([c[0], c[1], c[2] - 1], 0))
            - 0.5 * (at([c[0] + 1, c[1], c[2]], 2) - at([c[0] - 1, c[1], c[2]], 2)),
        0.5 * (at([c[0] + 1, c[1], c[2]], 1) - at([c[0] - 1, c[1], c[2]], 1))
            - 0.5 * (at([c[0], c[1] + 1, c[2]], 0) - at([c[0], c[1] - 1, c[2]], 0)),
    ]
}

/// 涡旋约束力度：`ε · (N × ω)`，`N = ∇|ω| / |∇|ω||`。与 WGSL `vorticity_force` 同源。
pub fn fluid_vorticity_force(curl: &[[f32; 3]], dim: u32, cell: [u32; 3], eps: f32) -> [f32; 3] {
    let d = dim as i32;
    let mag = |c: [i32; 3]| -> f32 {
        let cc = [
            c[0].clamp(0, d - 1),
            c[1].clamp(0, d - 1),
            c[2].clamp(0, d - 1),
        ];
        let w = curl[fluid_cell_index([cc[0] as u32, cc[1] as u32, cc[2] as u32], dim) as usize];
        (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt()
    };
    let c = [cell[0] as i32, cell[1] as i32, cell[2] as i32];
    let grad = [
        (mag([c[0] + 1, c[1], c[2]]) - mag([c[0] - 1, c[1], c[2]])) * 0.5,
        (mag([c[0], c[1] + 1, c[2]]) - mag([c[0], c[1] - 1, c[2]])) * 0.5,
        (mag([c[0], c[1], c[2] + 1]) - mag([c[0], c[1], c[2] - 1])) * 0.5,
    ];
    let len = (grad[0] * grad[0] + grad[1] * grad[1] + grad[2] * grad[2]).sqrt();
    let n = if len > 1e-6 {
        [grad[0] / len, grad[1] / len, grad[2] / len]
    } else {
        [0.0; 3]
    };
    let w = curl[fluid_cell_index(cell, dim) as usize];
    [
        eps * (n[1] * w[2] - n[2] * w[1]),
        eps * (n[2] * w[0] - n[0] * w[2]),
        eps * (n[0] * w[1] - n[1] * w[0]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b13_default_is_off_and_zero_migration() {
        let s = FluidSmokeSettings::default();
        assert!(!s.enabled);
        assert!(s.is_neutral());
        assert_eq!(s.source_mode, FluidSourceMode::Programmatic);
        assert_eq!(s.resolution, DEFAULT_FLUID_RESOLUTION);
        assert_eq!(s.sanitized(), s);
    }

    #[test]
    fn b13_sanitize_clamps_bad_values_and_bounds() {
        let s = FluidSmokeSettings {
            enabled: true,
            resolution: 999,
            dt: f32::NAN,
            buoyancy: -3.0,
            vorticity: 50.0,
            dissipation: 2.0,
            pressure_iterations: 0,
            bounds_min: [f32::NAN, 0.0, 0.0],
            bounds_max: [0.0, 0.0, 0.0], // 非正体积 → 整盒回落
            ..Default::default()
        };
        let g = s.sanitized();
        assert_eq!(g.resolution, MAX_FLUID_RESOLUTION);
        assert_eq!(g.dt, default_fluid_dt());
        assert_eq!(g.buoyancy, 0.0);
        assert_eq!(g.vorticity, 10.0);
        assert_eq!(g.dissipation, 1.0);
        assert_eq!(g.pressure_iterations, default_fluid_pressure_iterations());
        assert_eq!(g.bounds_max, default_fluid_max());
        assert_eq!(g.bounds_min[0], default_fluid_min()[0]);
    }

    #[test]
    fn b13_cell_index_and_grid_coord_match_wgsu_convention() {
        let s = FluidSmokeSettings::default();
        assert_eq!(fluid_cell_index([1, 2, 3], 8), (3 * 8 + 2) * 8 + 1);
        let c = fluid_grid_coord(&s, [0.0, 3.0, 0.0]).unwrap();
        // bounds y = -1..7，中心 3.0 → t=0.5 → coord = 0.5*24-0.5 = 11.5
        assert!((c[1] - 11.5).abs() < 1e-4);
        assert!(fluid_grid_coord(&s, [99.0, 0.0, 0.0]).is_none());
    }

    #[test]
    fn b13_trilinear_samples_linear_field_exactly() {
        let dim = 4u32;
        // 标量 = x 轴线性递增 0..3，三线性采样应还原精确值。
        let mut grid = vec![0.0f32; (dim * dim * dim) as usize];
        for z in 0..dim {
            for y in 0..dim {
                for x in 0..dim {
                    grid[fluid_cell_index([x, y, z], dim) as usize] = x as f32;
                }
            }
        }
        assert!((fluid_sample_scalar(&grid, dim, [1.5, 1.0, 2.0]) - 1.5).abs() < 1e-5);
        assert!((fluid_sample_scalar(&grid, dim, [0.25, 3.0, 0.0]) - 0.25).abs() < 1e-5);
        // 盒外返回 0（这里指索引越界的采样点权重和为 0）。
        assert_eq!(fluid_sample_scalar(&grid, dim, [4.5, 1.0, 1.0]), 0.0);
    }

    #[test]
    #[allow(clippy::approx_constant)] // 见函数内 2π 字面量说明：保留既有测试场数值
    fn b13_jacobi_projection_reduces_divergence() {
        let dim = 8u32;
        let cells = (dim * dim * dim) as usize;
        // 构造散度均值≈0 的场：x 方向速度随 x 正弦变化。
        // （纯径向场的净散度在 Neumann 边界下不可投影，物理上应保留。）
        let mut vel = vec![[0.0f32; 3]; cells];
        for z in 0..dim {
            for y in 0..dim {
                for x in 0..dim {
                    let i = fluid_cell_index([x, y, z], dim) as usize;
                    // 6.2831853 是构造散度≈0 测试场的既有值；换 std::f32::consts::TAU 会有
                    // 末位差异并扰动散度断言的浮点容差，故在此函数上 allow approx_constant。
                    vel[i] = [(x as f32 / dim as f32 * 6.2831853).sin() * 0.5, 0.0, 0.0];
                }
            }
        }
        // 只统计内部格（1..dim-1）：边界格用 clamp 差分，散度天然不可投影。
        let mean_div = |v: &[[f32; 3]]| -> f32 {
            let mut sum = 0.0f32;
            let mut n = 0u32;
            for z in 1..dim - 1 {
                for y in 1..dim - 1 {
                    for x in 1..dim - 1 {
                        sum += fluid_divergence(v, dim, [x, y, z]).abs();
                        n += 1;
                    }
                }
            }
            sum / n as f32
        };
        let before = mean_div(&vel);

        let mut div = vec![0.0f32; cells];
        for z in 0..dim {
            for y in 0..dim {
                for x in 0..dim {
                    div[fluid_cell_index([x, y, z], dim) as usize] =
                        fluid_divergence(&vel, dim, [x, y, z]);
                }
            }
        }
        let mut p = vec![0.0f32; cells];
        for _ in 0..40 {
            let mut next = vec![0.0f32; cells];
            for z in 0..dim {
                for y in 0..dim {
                    for x in 0..dim {
                        next[fluid_cell_index([x, y, z], dim) as usize] =
                            fluid_pressure_jacobi(&p, &div, dim, [x, y, z]);
                    }
                }
            }
            p = next;
        }
        let mut projected = vec![[0.0f32; 3]; cells];
        for z in 0..dim {
            for y in 0..dim {
                for x in 0..dim {
                    let i = fluid_cell_index([x, y, z], dim) as usize;
                    projected[i] = fluid_subtract_gradient(&vel, &p, dim, [x, y, z]);
                }
            }
        }
        let after = mean_div(&projected);
        assert!(
            after < before * 0.7,
            "投影应显著降低内部散度: before={before:.4} after={after:.4}"
        );
    }

    #[test]
    fn b13_curl_and_vorticity_are_finite_on_rotational_field() {
        let dim = 5u32;
        let cells = (dim * dim * dim) as usize;
        let mut vel = vec![[0.0f32; 3]; cells];
        for z in 0..dim {
            for y in 0..dim {
                for x in 0..dim {
                    let i = fluid_cell_index([x, y, z], dim) as usize;
                    // 绕 y 轴旋转 + 少量径向衰减
                    vel[i] = [z as f32 - 2.0, 0.0, -(x as f32 - 2.0)];
                }
            }
        }
        let mut curl = vec![[0.0f32; 3]; cells];
        for z in 0..dim {
            for y in 0..dim {
                for x in 0..dim {
                    let i = fluid_cell_index([x, y, z], dim) as usize;
                    curl[i] = fluid_curl(&vel, dim, [x, y, z]);
                }
            }
        }
        assert!(
            curl.iter().any(|w| w[1].abs() > 0.1),
            "旋转场应产生 y 向旋度"
        );
        let f = fluid_vorticity_force(&curl, dim, [2, 2, 2], 2.0);
        assert!(f.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn backtrace_starts_at_integer_cell_center() {
        // 静止速度场：回溯点应正好是本格心（整数坐标），不能多出半格偏移。
        let vel = vec![[0.0, 0.0, 0.0]; 8];
        let p = fluid_backtrace(&vel, 2, [1, 0, 1], [0.5, 0.5, 0.5]);
        assert_eq!(p, [1.0, 0.0, 1.0]);
        // 有速度时按 -v·dt_cells 回溯。
        let vel = vec![[2.0, -1.0, 0.0]; 8];
        let p = fluid_backtrace(&vel, 2, [1, 1, 0], [0.5, 0.25, 0.5]);
        assert!((p[0] - 0.0).abs() < 1e-6);
        assert!((p[1] - 1.25).abs() < 1e-6);
        assert!((p[2] - 0.0).abs() < 1e-6);
    }

    #[test]
    fn phase5_coupling_defaults_off_and_sanitize() {
        let d = FluidSmokeSettings::default();
        assert_eq!(d.wind_coupling, 0.0);
        assert_eq!(d.particle_coupling, 0.0);
        assert_eq!(d.particle_emit_rate, 0.0);
        assert!(!d.has_coupling());
        assert_eq!(d.sanitized(), d);
        let bad = FluidSmokeSettings {
            wind_coupling: f32::NAN,
            particle_coupling: 99.0,
            particle_emit_rate: -4.0,
            particle_life: 0.0,
            particle_size: 9.0,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(bad.wind_coupling, 0.0);
        assert_eq!(bad.particle_coupling, 8.0);
        assert_eq!(bad.particle_emit_rate, 0.0);
        assert_eq!(bad.particle_life, 0.2);
        assert_eq!(bad.particle_size, 0.8);
        assert!(bad.has_coupling());
    }

    #[test]
    fn phase5_couple_step_relaxes_velocity_and_injects_density() {
        // 两个强度为 0：恒等。
        let (v0, d0) =
            fluid_couple_step([1.0, 2.0, 3.0], 0.4, [9.0, 0.0, 0.0], 2.0, 0.0, 0.0, 0.016);
        assert_eq!(v0, [1.0, 2.0, 3.0]);
        assert_eq!(d0, 0.4);
        // 风耦合：k = clamp(2.0 * 0.1, 0, 1) = 0.2 → v = v + (ext - v) * 0.2。
        let (v1, _) = fluid_couple_step([0.0, 0.0, 0.0], 0.0, [5.0, 0.0, -2.0], 0.0, 2.0, 0.0, 0.1);
        assert!((v1[0] - 1.0).abs() < 1e-5);
        assert!((v1[2] + 0.4).abs() < 1e-5);
        // k 夹到 1：一步完全贴到外部速度。
        let (v2, _) = fluid_couple_step([0.0, 0.0, 0.0], 0.0, [5.0, 0.0, 0.0], 0.0, 8.0, 0.0, 1.0);
        assert_eq!(v2, [5.0, 0.0, 0.0]);
        // 粒子耦合：d += max(ext,0) * coupling * dt；负外部密度不注入。
        let (_, d1) = fluid_couple_step([0.0; 3], 0.1, [0.0; 3], 3.0, 0.0, 2.0, 0.05);
        assert!((d1 - 0.4).abs() < 1e-5);
        let (_, d2) = fluid_couple_step([0.0; 3], 0.1, [0.0; 3], -3.0, 0.0, 2.0, 0.05);
        assert!((d2 - 0.1).abs() < 1e-5);
    }
}
