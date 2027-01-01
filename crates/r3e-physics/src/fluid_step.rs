//! 浅水方程推进（Phase 3）：通量式离散 + CFL 子步 + 风应力松弛。
//!
//! Phase 7 性能版：
//! - 逐帧复用 [`FluidScratch`]（`eta_next` / `vx_next` / `vz_next` / `depth` / 风强迫），
//!   稳态下每帧零 `Vec` 分配；
//! - 速度梯度 / 粘性 / 连续性三个热循环拆成「内部无边界分支 + 边界闭包」，
//!   深度场每子步预计算一次，内层只做乘加与直接下标。

use r3e_core::{FluidField, FluidVolume};

use crate::fluid_solver::SOLVER_SUBSTEPS_MAX;

const MIN_DEPTH: f32 = 0.02;
const NUMERIC_VISCOSITY: f32 = 0.04;

/// 求解器逐帧复用缓冲（Phase 7）：按场尺寸扩容后跨帧保留。
#[derive(Debug, Default)]
pub(crate) struct FluidScratch {
    pub(crate) wind_forcing: Vec<[f32; 3]>,
    eta_next: Vec<f32>,
    vx_next: Vec<f32>,
    vz_next: Vec<f32>,
    depth: Vec<f32>,
}

impl FluidScratch {
    fn ensure(&mut self, n: usize) {
        if self.eta_next.len() != n {
            self.eta_next.resize(n, 0.0);
            self.vx_next.resize(n, 0.0);
            self.vz_next.resize(n, 0.0);
            self.depth.resize(n, 0.0);
        }
    }
}

/// 浅水方程推进（通量式离散 + CFL 子步）。
/// `has_wind` 为真时读取 `scratch.wind_forcing` 的逐格 `[wind_vx, wind_vz, weight]`。
pub(crate) fn advance(
    field: &mut FluidField,
    volume: &FluidVolume,
    dt: f32,
    has_wind: bool,
    scratch: &mut FluidScratch,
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
    let n = (cols * rows) as usize;
    scratch.ensure(n);
    let FluidScratch {
        wind_forcing,
        eta_next,
        vx_next,
        vz_next,
        depth,
    } = scratch;
    // CFL 速度 = 重力波速 + 风应力目标流速：强风下必须切更多子步，否则壁面通量发散。
    let mut flow_speed = 0.0_f32;
    if has_wind {
        for c in wind_forcing.iter() {
            flow_speed = flow_speed.max(c[0].abs().max(c[1].abs()) * c[2]);
        }
    }
    let min_cell = dx.min(dz);
    let dt_max = (0.4 * min_cell / (wave_speed + flow_speed).max(1.0e-3)).max(1.0e-5);
    let sub = ((dt / dt_max).ceil() as usize).clamp(1, SOLVER_SUBSTEPS_MAX);
    let h = dt / sub as f32;
    let damp = (1.0 - sim.damping * h).clamp(0.0, 1.0);
    let diff_k = (NUMERIC_VISCOSITY * h / (min_cell * min_cell)).clamp(0.0, 0.25);
    let inv_dx = 1.0 / dx;
    let inv_dz = 1.0 / dz;
    let inv_2dx = 0.5 * inv_dx;
    let inv_2dz = 0.5 * inv_dz;
    let hg = h * g;
    let wind_stress = sim.wind_stress;
    let cols_usize = cols as usize;
    let wf: &[[f32; 3]] = if has_wind { wind_forcing } else { &[] };
    let has_wind = has_wind && !wf.is_empty() && wind_stress > 0.0;

    for _ in 0..sub {
        // 深度场每子步只算一次（通量式连续性四处共享）。
        for i in 0..n {
            depth[i] = (depth_base + field.eta[i]).max(MIN_DEPTH);
        }
        // 1) 速度：压力梯度 -g∇η，阻尼，数值粘性；壁面法向速度置零。
        {
            let eta = &field.eta;
            let vx_old = &field.vx;
            let vz_old = &field.vz;
            let wind_at = |i: usize, u: f32, w: f32| -> (f32, f32) {
                if !has_wind {
                    return (u, w);
                }
                let f = wf[i];
                let weight = f[2];
                if weight > 1.0e-6 {
                    let k = (wind_stress * h * weight).clamp(0.0, 1.0);
                    (u + (f[0] - u) * k, w + (f[1] - w) * k)
                } else {
                    (u, w)
                }
            };
            // 内部格：无边界分支、无 clamp。
            for iz in 1..rows - 1 {
                let row = (iz * cols) as usize;
                let up = row - cols_usize;
                let down = row + cols_usize;
                for ix in 1..cols - 1 {
                    let i = row + ix as usize;
                    let d_eta_dx = (eta[i + 1] - eta[i - 1]) * inv_2dx;
                    let d_eta_dz = (eta[down + ix as usize] - eta[up + ix as usize]) * inv_2dz;
                    let u = (vx_old[i] - hg * d_eta_dx) * damp;
                    let w = (vz_old[i] - hg * d_eta_dz) * damp;
                    let (u, w) = wind_at(i, u, w);
                    vx_next[i] = u;
                    vz_next[i] = w;
                }
            }
            // 边界格：上 / 下行 + 左 / 右列（角点只在行循环里出现一次）。
            let mut edge = |ix: i32, iz: i32| {
                let i = (iz * cols + ix) as usize;
                let row = (iz * cols) as usize;
                let xl = (ix - 1).max(0) as usize;
                let xr = (ix + 1).min(cols - 1) as usize;
                let zb = ((iz - 1).max(0) * cols) as usize;
                let zf = ((iz + 1).min(rows - 1) * cols) as usize;
                let xi = ix as usize;
                let e_c = eta[i];
                let d_eta_dx = if ix == 0 {
                    (eta[row + xr] - e_c) * inv_dx
                } else if ix == cols - 1 {
                    (e_c - eta[row + xl]) * inv_dx
                } else {
                    (eta[row + xr] - eta[row + xl]) * inv_2dx
                };
                let d_eta_dz = if iz == 0 {
                    (eta[zf + xi] - e_c) * inv_dz
                } else if iz == rows - 1 {
                    (e_c - eta[zb + xi]) * inv_dz
                } else {
                    (eta[zf + xi] - eta[zb + xi]) * inv_2dz
                };
                let mut u = (vx_old[i] - hg * d_eta_dx) * damp;
                let mut w = (vz_old[i] - hg * d_eta_dz) * damp;
                if has_wind {
                    let f = wf[i];
                    let weight = f[2];
                    if weight > 1.0e-6 {
                        let k = (wind_stress * h * weight).clamp(0.0, 1.0);
                        u += (f[0] - u) * k;
                        w += (f[1] - w) * k;
                    }
                }
                if ix == 0 || ix == cols - 1 {
                    u = 0.0;
                }
                if iz == 0 || iz == rows - 1 {
                    w = 0.0;
                }
                vx_next[i] = u;
                vz_next[i] = w;
            };
            for ix in 0..cols {
                edge(ix, 0);
                edge(ix, rows - 1);
            }
            for iz in 1..rows - 1 {
                edge(0, iz);
                edge(cols - 1, iz);
            }
        }
        // 2) 数值粘性（边界按零梯度外推），壁面法向速度保持 0。
        {
            let vx_out = &mut field.vx;
            let vz_out = &mut field.vz;
            let n_u = &*vx_next;
            let n_w = &*vz_next;
            for iz in 1..rows - 1 {
                let row = (iz * cols) as usize;
                let up = row - cols_usize;
                let down = row + cols_usize;
                for ix in 1..cols - 1 {
                    let i = row + ix as usize;
                    let lap_u =
                        n_u[i - 1] + n_u[i + 1] + n_u[up + ix as usize] + n_u[down + ix as usize]
                            - 4.0 * n_u[i];
                    let lap_w =
                        n_w[i - 1] + n_w[i + 1] + n_w[up + ix as usize] + n_w[down + ix as usize]
                            - 4.0 * n_w[i];
                    vx_out[i] = n_u[i] + diff_k * lap_u;
                    vz_out[i] = n_w[i] + diff_k * lap_w;
                }
            }
            let mut edge = |ix: i32, iz: i32| {
                let i = (iz * cols + ix) as usize;
                let row = (iz * cols) as usize;
                let xl = (ix - 1).max(0) as usize;
                let xr = (ix + 1).min(cols - 1) as usize;
                let zb = ((iz - 1).max(0) * cols) as usize;
                let zf = ((iz + 1).min(rows - 1) * cols) as usize;
                let xi = ix as usize;
                let lap_u =
                    n_u[row + xl] + n_u[row + xr] + n_u[zb + xi] + n_u[zf + xi] - 4.0 * n_u[i];
                let lap_w =
                    n_w[row + xl] + n_w[row + xr] + n_w[zb + xi] + n_w[zf + xi] - 4.0 * n_w[i];
                let mut u = n_u[i] + diff_k * lap_u;
                let mut w = n_w[i] + diff_k * lap_w;
                if ix == 0 || ix == cols - 1 {
                    u = 0.0;
                }
                if iz == 0 || iz == rows - 1 {
                    w = 0.0;
                }
                vx_out[i] = u;
                vz_out[i] = w;
            };
            for ix in 0..cols {
                edge(ix, 0);
                edge(ix, rows - 1);
            }
            for iz in 1..rows - 1 {
                edge(0, iz);
                edge(cols - 1, iz);
            }
        }
        // 3) 连续性：∂η/∂t = -∇·(h v)，面通量在壁面为 0（体积守恒）。
        {
            let vx = &field.vx;
            let vz = &field.vz;
            let eta = &field.eta;
            for iz in 1..rows - 1 {
                let row = (iz * cols) as usize;
                let up = row - cols_usize;
                let down = row + cols_usize;
                for ix in 1..cols - 1 {
                    let i = row + ix as usize;
                    let d_i = depth[i];
                    let d_l = depth[i - 1];
                    let d_r = depth[i + 1];
                    let d_b = depth[up + ix as usize];
                    let d_f = depth[down + ix as usize];
                    let flux_left = 0.5 * (d_l * vx[i - 1] + d_i * vx[i]);
                    let flux_right = 0.5 * (d_i * vx[i] + d_r * vx[i + 1]);
                    let flux_back = 0.5 * (d_b * vz[up + ix as usize] + d_i * vz[i]);
                    let flux_front = 0.5 * (d_i * vz[i] + d_f * vz[down + ix as usize]);
                    let div = (flux_right - flux_left) * inv_dx + (flux_front - flux_back) * inv_dz;
                    eta_next[i] = eta[i] - h * div;
                }
            }
            let mut edge = |ix: i32, iz: i32| {
                let i = (iz * cols + ix) as usize;
                let d_i = depth[i];
                let flux_left = if ix == 0 {
                    0.0
                } else {
                    0.5 * (depth[i - 1] * vx[i - 1] + d_i * vx[i])
                };
                let flux_right = if ix == cols - 1 {
                    0.0
                } else {
                    0.5 * (d_i * vx[i] + depth[i + 1] * vx[i + 1])
                };
                let flux_back = if iz == 0 {
                    0.0
                } else {
                    0.5 * (depth[i - cols_usize] * vz[i - cols_usize] + d_i * vz[i])
                };
                let flux_front = if iz == rows - 1 {
                    0.0
                } else {
                    0.5 * (d_i * vz[i] + depth[i + cols_usize] * vz[i + cols_usize])
                };
                let div = (flux_right - flux_left) * inv_dx + (flux_front - flux_back) * inv_dz;
                eta_next[i] = eta[i] - h * div;
            };
            for ix in 0..cols {
                edge(ix, 0);
                edge(ix, rows - 1);
            }
            for iz in 1..rows - 1 {
                edge(0, iz);
                edge(cols - 1, iz);
            }
        }
        // 4) 提交 η 与表面垂直速度 vy = dη/dt。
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
