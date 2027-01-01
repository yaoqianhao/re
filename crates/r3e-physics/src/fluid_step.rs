//! 浅水方程推进（Phase 3）：通量式离散 + CFL 子步 + 风应力松弛。

use r3e_core::{FluidField, FluidVolume};

use crate::fluid_solver::SOLVER_SUBSTEPS_MAX;
use crate::fluid_wind::apply_wind_stress;

const MIN_DEPTH: f32 = 0.02;
const NUMERIC_VISCOSITY: f32 = 0.04;

/// 邻格拉普拉斯（边界按零梯度外推）。
fn laplacian(grid: &[f32], ix: i32, iz: i32, cols: i32, rows: i32) -> f32 {
    let at = |x: i32, z: i32| grid[(z.clamp(0, rows - 1) * cols + x.clamp(0, cols - 1)) as usize];
    let c = at(ix, iz);
    at(ix - 1, iz) + at(ix + 1, iz) + at(ix, iz - 1) + at(ix, iz + 1) - 4.0 * c
}

/// 浅水方程推进（通量式离散 + CFL 子步）。
/// `wind_forcing` 为逐格 `[wind_vx, wind_vz, weight]`（`None` = 无风应力）。
pub(crate) fn advance(
    field: &mut FluidField,
    volume: &FluidVolume,
    dt: f32,
    wind_forcing: Option<&[[f32; 3]]>,
) {
    let sim = volume.simulation.sanitized();
    let cols = field.cols as i32;
    let rows = field.rows as i32;
    if cols < 2 || rows < 2 {
        return;
    }
    let dx = field.cell_size[0];
    let dz = field.cell_size[1];
    let depth_base = (field.base_surface_y - field.bottom_y).max(0.05);
    let g = sim.gravity.max(0.01);
    let wave_speed = (g * depth_base).sqrt().max(1.0e-3);
    // CFL 速度 = 重力波速 + 风应力目标流速：强风下必须切更多子步，否则壁面通量发散。
    let mut flow_speed = 0.0_f32;
    if let Some(wf) = wind_forcing {
        for c in wf {
            flow_speed = flow_speed.max(c[0].abs().max(c[1].abs()) * c[2]);
        }
    }
    let min_cell = dx.min(dz);
    let dt_max = (0.4 * min_cell / (wave_speed + flow_speed).max(1.0e-3)).max(1.0e-5);
    let sub = ((dt / dt_max).ceil() as usize).clamp(1, SOLVER_SUBSTEPS_MAX);
    let h = dt / sub as f32;
    let n = (cols * rows) as usize;
    let mut eta_next = vec![0.0_f32; n];
    let mut vx_next = vec![0.0_f32; n];
    let mut vz_next = vec![0.0_f32; n];
    let damp = (1.0 - sim.damping * h).clamp(0.0, 1.0);
    let diff_k = (NUMERIC_VISCOSITY * h / (min_cell * min_cell)).clamp(0.0, 0.25);
    for _ in 0..sub {
        // 1) 速度：压力梯度 -g∇η，阻尼，数值粘性；壁面法向速度置零。
        for iz in 0..rows {
            for ix in 0..cols {
                let i = (iz * cols + ix) as usize;
                let eta_at = |x: i32, z: i32| {
                    field.eta[(z.clamp(0, rows - 1) * cols + x.clamp(0, cols - 1)) as usize]
                };
                let d_eta_dx = if ix == 0 {
                    (eta_at(1, iz) - eta_at(0, iz)) / dx
                } else if ix == cols - 1 {
                    (eta_at(cols - 1, iz) - eta_at(cols - 2, iz)) / dx
                } else {
                    (eta_at(ix + 1, iz) - eta_at(ix - 1, iz)) / (2.0 * dx)
                };
                let d_eta_dz = if iz == 0 {
                    (eta_at(ix, 1) - eta_at(ix, 0)) / dz
                } else if iz == rows - 1 {
                    (eta_at(ix, rows - 1) - eta_at(ix, rows - 2)) / dz
                } else {
                    (eta_at(ix, iz + 1) - eta_at(ix, iz - 1)) / (2.0 * dz)
                };
                let base_u = (field.vx[i] - h * g * d_eta_dx) * damp;
                let base_w = (field.vz[i] - h * g * d_eta_dz) * damp;
                // 风应力：水面流速向风洞速度松弛（见 fluid_wind::apply_wind_stress）。
                let (mut u, mut w) =
                    apply_wind_stress(base_u, base_w, wind_forcing, i, sim.wind_stress, h);
                if ix == 0 || ix == cols - 1 {
                    u = 0.0;
                }
                if iz == 0 || iz == rows - 1 {
                    w = 0.0;
                }
                vx_next[i] = u;
                vz_next[i] = w;
            }
        }
        for iz in 0..rows {
            for ix in 0..cols {
                let i = (iz * cols + ix) as usize;
                let mut u = vx_next[i] + diff_k * laplacian(&vx_next, ix, iz, cols, rows);
                let mut w = vz_next[i] + diff_k * laplacian(&vz_next, ix, iz, cols, rows);
                if ix == 0 || ix == cols - 1 {
                    u = 0.0;
                }
                if iz == 0 || iz == rows - 1 {
                    w = 0.0;
                }
                field.vx[i] = u;
                field.vz[i] = w;
            }
        }
        // 2) 连续性：∂η/∂t = -∇·(h v)，面通量在壁面为 0（体积守恒）。
        for iz in 0..rows {
            for ix in 0..cols {
                let i = (iz * cols + ix) as usize;
                let depth = |j: usize| (depth_base + field.eta[j]).max(MIN_DEPTH);
                let flux_left = if ix == 0 {
                    0.0
                } else {
                    let j = i - 1;
                    0.5 * (depth(j) * field.vx[j] + depth(i) * field.vx[i])
                };
                let flux_right = if ix == cols - 1 {
                    0.0
                } else {
                    let j = i + 1;
                    0.5 * (depth(i) * field.vx[i] + depth(j) * field.vx[j])
                };
                let flux_back = if iz == 0 {
                    0.0
                } else {
                    let j = i - cols as usize;
                    0.5 * (depth(j) * field.vz[j] + depth(i) * field.vz[i])
                };
                let flux_front = if iz == rows - 1 {
                    0.0
                } else {
                    let j = i + cols as usize;
                    0.5 * (depth(i) * field.vz[i] + depth(j) * field.vz[j])
                };
                let div = (flux_right - flux_left) / dx + (flux_front - flux_back) / dz;
                eta_next[i] = field.eta[i] - h * div;
            }
        }
        // 3) 提交 η 与表面垂直速度 vy = dη/dt。
        let mut bad = false;
        for i in 0..n {
            let e = eta_next[i];
            if !e.is_finite() {
                bad = true;
                break;
            }
            field.vy[i] = ((e - field.eta[i]) / h).clamp(-20.0, 20.0);
            field.eta[i] = e;
        }
        if bad {
            field.eta.fill(0.0);
            field.vx.fill(0.0);
            field.vz.fill(0.0);
            field.vy.fill(0.0);
            return;
        }
    }
}
