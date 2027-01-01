//! CPU 网格水体求解器（Phase 3）：确定性浅水方程 + 刚体双向耦合。
//!
//! 只处理 `kind = water`、`shape = box` 且 `simulation.mode = grid` 的体积：
//! 1. **入水扰动**：动态刚体相对水面的下降速度按足迹面积排开水，以环形高斯注入 η；
//!    水平速度在足迹附近向刚体速度松弛（刚体拖曳水体）。
//! 2. **浅水推进**：`∂v/∂t = -g∇η - damping·v + ν∇²v`，`∂η/∂t = -∇·(h v)`，
//!    通量式离散保证壁面零通量、体积守恒；按 CFL 自动切子步。
//! 3. **双向受力**：刚体足迹四角采样局部水面高度与流速，按浸没比例计算浮力 /
//!    阻力 / 粘性，四点合力差产生浮心力矩（通过后端 `apply_torque_impulse`）。
//!
//! 不引入随机数 / 线程，同一输入序列逐位可复现；`NullBackend` 无动态刚体，
//! 求解器仍会推进水面（脚本 / 渲染可用）。

use glam::Vec3;
use r3e_core::{FluidField, FluidVolume, Scene};

use crate::fluid::body_volume;
use crate::{BodyDesc, BodyHandle, BodyKind, PhysicsBackend};

/// 每帧最多切分的 CFL 子步数。
pub const SOLVER_SUBSTEPS_MAX: usize = 16;
/// 浅水最小有效水深（米），避免干床除零 / 负深度。
const MIN_DEPTH: f32 = 0.02;
/// 入水扰动增益（0..1 的折算系数，控制水花幅度）。
const SPLASH_GAIN: f32 = 0.9;
/// 刚体足迹附近流体速度向刚体速度松弛的速率（1/s）。
const BODY_FLOW_COUPLING: f32 = 8.0;
/// 数值粘性（m²/s），抑制同位网格棋盘振荡。
const NUMERIC_VISCOSITY: f32 = 0.04;

/// 单次入水扰动事件（Phase 4：供水花粒子系统消费）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FluidSplash {
    /// 所属网格水体在 `Scene::fluids` 中的下标。
    pub volume_index: u32,
    /// 入水点世界坐标（水面高度处）。
    pub position: [f32; 3],
    /// 刚体入水瞬时速度（米/秒）。
    pub velocity: [f32; 3],
    /// 本步排开的水体积（立方米），决定水花规模。
    pub strength: f32,
    /// 刚体足迹半径（米），决定水花散布范围。
    pub radius: f32,
}

/// 求解器逐帧统计（调试 / 测试）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FluidStepReport {
    /// 本帧推进的网格水体数。
    pub grid_volumes: usize,
    /// 发生入水扰动的刚体次数。
    pub splats: usize,
    /// 本帧受到网格流体作用力的刚体数。
    pub bodies_affected: usize,
    /// 本帧所有网格场的最大 `|η|`（米）。
    pub max_abs_eta: f32,
    /// 本帧入水扰动事件（最多 [`MAX_SPLASH_EVENTS`] 条，供水花粒子系统消费）。
    pub splashes: Vec<FluidSplash>,
}

/// 单帧最多上报的入水扰动事件数。
pub const MAX_SPLASH_EVENTS: usize = 32;

/// 体积配置签名：变化即重建网格（脚本改模式 / 分辨率 / 位置）。
#[derive(Debug, Clone, Copy, PartialEq)]
struct FieldSignature {
    center: [u32; 3],
    extents: [u32; 3],
    resolution: u32,
    damping: u32,
    gravity: u32,
}

impl FieldSignature {
    fn of(v: &FluidVolume) -> Self {
        let sim = v.simulation.sanitized();
        Self {
            center: v.center.map(f32::to_bits),
            extents: v.extents.map(f32::to_bits),
            resolution: sim.resolution,
            damping: sim.damping.to_bits(),
            gravity: sim.gravity.to_bits(),
        }
    }
}

#[derive(Debug)]
struct SolvedFluid {
    sig: FieldSignature,
    field: FluidField,
}

/// 场景内全部网格水体的求解状态（按 `Scene::fluids` 下标对齐）。
#[derive(Debug, Default)]
pub struct FluidSolver {
    slots: Vec<Option<SolvedFluid>>,
}

struct BodySample {
    handle: BodyHandle,
    pos: Vec3,
    vel: Vec3,
    half_extents: Vec3,
    volume: f32,
}

impl FluidSolver {
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前所有活动网格场的只读快照（克隆，供渲染 / 脚本消费）。
    pub fn fields(&self) -> Vec<FluidField> {
        self.slots
            .iter()
            .filter_map(|s| s.as_ref().map(|x| x.field.clone()))
            .collect()
    }

    /// 按下标取网格场；非网格水体 / 未初始化返回 `None`。
    pub fn field(&self, index: usize) -> Option<&FluidField> {
        self.slots
            .get(index)
            .and_then(|s| s.as_ref())
            .map(|x| &x.field)
    }

    /// 清空全部网格状态（切场景 / 物理重置时调用）。
    pub fn reset(&mut self) {
        self.slots.clear();
    }

    /// 推进一帧：同步网格、入水扰动、浅水求解、双向受力。
    pub fn step(
        &mut self,
        backend: &mut dyn PhysicsBackend,
        gravity: Vec3,
        scene: &Scene,
        dt: f32,
    ) -> FluidStepReport {
        let mut report = FluidStepReport::default();
        if !dt.is_finite() || dt <= 0.0 {
            return report;
        }
        let fluid_count = scene.fluids.len();
        if self.slots.len() != fluid_count {
            self.slots.resize_with(fluid_count, || None);
        }
        if !scene.fluids.iter().any(|v| v.uses_grid_solver()) {
            for slot in &mut self.slots {
                *slot = None;
            }
            return report;
        }
        let bodies = collect_bodies(backend, scene);
        let mut pending: Vec<(BodyHandle, Vec3, Vec3)> = Vec::new();
        for (index, volume) in scene.fluids.iter().enumerate() {
            if !volume.uses_grid_solver() {
                self.slots[index] = None;
                continue;
            }
            let sig = FieldSignature::of(volume);
            let rebuild = match &self.slots[index] {
                Some(s) => s.sig != sig,
                None => true,
            };
            if rebuild {
                self.slots[index] = Some(SolvedFluid {
                    sig,
                    field: build_field(index as u32, volume),
                });
            }
            let Some(solved) = self.slots[index].as_mut() else {
                continue;
            };
            report.grid_volumes += 1;
            for body in &bodies {
                if let Some(mut splash) = splat_body(&mut solved.field, body, dt) {
                    report.splats += 1;
                    splash.volume_index = index as u32;
                    if report.splashes.len() < MAX_SPLASH_EVENTS {
                        report.splashes.push(splash);
                    }
                }
            }
            advance(&mut solved.field, volume, dt);
            report.max_abs_eta = report.max_abs_eta.max(solved.field.stats().max_abs_eta);
            for body in &bodies {
                if let Some((force, torque)) = grid_body_force(&solved.field, volume, body, gravity)
                {
                    pending.push((body.handle, force * dt, torque * dt));
                }
            }
        }
        let mut touched: Vec<BodyHandle> = Vec::new();
        for (handle, impulse, torque) in pending {
            if impulse.length_squared() > 1.0e-12 {
                backend.apply_impulse(handle, impulse);
            }
            if torque.length_squared() > 1.0e-12 {
                backend.apply_torque_impulse(handle, torque);
            }
            if !touched.contains(&handle) {
                touched.push(handle);
            }
        }
        report.bodies_affected = touched.len();
        report
    }
}

/// 按体积参数构造零初值网格场。
fn build_field(index: u32, v: &FluidVolume) -> FluidField {
    let sim = v.simulation.sanitized();
    let res = sim.resolution;
    let ex = v.extents[0].abs().max(1.0e-3);
    let ey = v.extents[1].abs().max(1.0e-3);
    let ez = v.extents[2].abs().max(1.0e-3);
    let dx = 2.0 * ex / res as f32;
    let dz = 2.0 * ez / res as f32;
    let origin = [v.center[0] - ex + dx * 0.5, v.center[2] - ez + dz * 0.5];
    FluidField::new(
        index,
        res,
        res,
        origin,
        [dx, dz],
        v.center[1] + ey,
        v.center[1] - ey,
    )
}

fn collect_bodies(backend: &dyn PhysicsBackend, scene: &Scene) -> Vec<BodySample> {
    let mut out = Vec::new();
    for node in scene.iter() {
        let Some(raw) = node.body else { continue };
        let handle = BodyHandle(raw);
        if !matches!(backend.body_kind(handle), Some(BodyKind::Dynamic)) {
            continue;
        }
        let desc = BodyDesc::from_node(node).unwrap_or_else(|| BodyDesc::infer(node));
        let half = desc.half_extents.abs();
        out.push(BodySample {
            handle,
            pos: backend.body_position(handle),
            vel: backend.body_linear_velocity(handle),
            half_extents: half,
            volume: body_volume(desc.shape, half),
        });
    }
    out
}

/// 刚体入水扰动：向下排开水体（环形高斯注入 η）+ 足迹附近速度耦合。
///
/// 返回入水事件（仅当确实排开水体时）供水花粒子系统消费。
fn splat_body(field: &mut FluidField, body: &BodySample, dt: f32) -> Option<FluidSplash> {
    let pos = body.pos;
    if !field.contains_xz(pos.x, pos.z) {
        return None;
    }
    let hx = body.half_extents.x.abs().max(1.0e-3);
    let hy = body.half_extents.y.abs().max(1.0e-3);
    let hz = body.half_extents.z.abs().max(1.0e-3);
    let surface = field.surface_y_clamped(pos.x, pos.z);
    let bottom = pos.y - hy;
    let top = pos.y + hy;
    let frac = ((surface - bottom) / (top - bottom).max(1.0e-4)).clamp(0.0, 1.0);
    if frac <= 0.0 {
        return None;
    }
    let mut touched = false;
    let mut splash_strength = 0.0_f32;
    let flow_y = field.velocity_at(pos.x, pos.z).map(|v| v[1]).unwrap_or(0.0);
    let rel_vy = body.vel.y - flow_y;
    let footprint = (2.0 * hx) * (2.0 * hz);
    let pushed = (footprint * (-rel_vy).max(0.0) * dt * frac * SPLASH_GAIN).min(4.0);
    let cell_x = field.cell_size[0];
    let cell_z = field.cell_size[1];
    let cell_area = cell_x * cell_z;
    let cols = field.cols as i32;
    let rows = field.rows as i32;
    if pushed > 1.0e-7 && cols > 1 && rows > 1 {
        let r0 = 0.5 * hx.max(hz);
        let sigma = (0.35 * hx.max(hz)).max(0.75 * cell_x.max(cell_z));
        let radius = r0 + 3.0 * sigma;
        let x_lo =
            (((pos.x - radius - field.origin[0]) / cell_x).floor() as i32).clamp(0, cols - 1);
        let x_hi = (((pos.x + radius - field.origin[0]) / cell_x).ceil() as i32).clamp(0, cols - 1);
        let z_lo =
            (((pos.z - radius - field.origin[1]) / cell_z).floor() as i32).clamp(0, rows - 1);
        let z_hi = (((pos.z + radius - field.origin[1]) / cell_z).ceil() as i32).clamp(0, rows - 1);
        let mut weights: Vec<(usize, f32)> = Vec::new();
        let mut sum = 0.0_f32;
        for iz in z_lo..=z_hi {
            for ix in x_lo..=x_hi {
                let cx = field.origin[0] + ix as f32 * cell_x;
                let cz = field.origin[1] + iz as f32 * cell_z;
                let dx = cx - pos.x;
                let dz = cz - pos.z;
                let d = (dx * dx + dz * dz).sqrt();
                let mut w = (-(d - r0).powi(2) / (2.0 * sigma * sigma)).exp();
                if dx.abs() <= hx && dz.abs() <= hz {
                    w *= 0.15;
                }
                if w > 1.0e-4 {
                    weights.push(((iz * cols + ix) as usize, w));
                    sum += w;
                }
            }
        }
        if sum > 0.0 {
            for (idx, w) in weights {
                field.eta[idx] += pushed * (w / sum) / cell_area;
            }
            touched = true;
            splash_strength = pushed;
        }
    }
    let blend = (BODY_FLOW_COUPLING * dt * frac).clamp(0.0, 1.0);
    if blend > 0.0 {
        let radius = hx.max(hz) * 1.2 + cell_x.max(cell_z);
        let x_lo =
            (((pos.x - radius - field.origin[0]) / cell_x).floor() as i32).clamp(0, cols - 1);
        let x_hi = (((pos.x + radius - field.origin[0]) / cell_x).ceil() as i32).clamp(0, cols - 1);
        let z_lo =
            (((pos.z - radius - field.origin[1]) / cell_z).floor() as i32).clamp(0, rows - 1);
        let z_hi = (((pos.z + radius - field.origin[1]) / cell_z).ceil() as i32).clamp(0, rows - 1);
        for iz in z_lo..=z_hi {
            for ix in x_lo..=x_hi {
                let idx = (iz * cols + ix) as usize;
                let cx = field.origin[0] + ix as f32 * cell_x;
                let cz = field.origin[1] + iz as f32 * cell_z;
                let d = ((cx - pos.x).powi(2) + (cz - pos.z).powi(2)).sqrt();
                let w = (1.0 - d / radius).clamp(0.0, 1.0);
                if w <= 0.0 {
                    continue;
                }
                let k = blend * w;
                field.vx[idx] += (body.vel.x - field.vx[idx]) * k;
                field.vz[idx] += (body.vel.z - field.vz[idx]) * k;
            }
        }
    }
    touched.then_some(FluidSplash {
        volume_index: 0,
        position: [pos.x, surface, pos.z],
        velocity: [body.vel.x, body.vel.y, body.vel.z],
        strength: splash_strength,
        radius: hx.max(hz),
    })
}

/// 邻格拉普拉斯（边界按零梯度外推）。
fn laplacian(grid: &[f32], ix: i32, iz: i32, cols: i32, rows: i32) -> f32 {
    let at = |x: i32, z: i32| grid[(z.clamp(0, rows - 1) * cols + x.clamp(0, cols - 1)) as usize];
    let c = at(ix, iz);
    at(ix - 1, iz) + at(ix + 1, iz) + at(ix, iz - 1) + at(ix, iz + 1) - 4.0 * c
}

/// 浅水方程推进（通量式离散 + CFL 子步）。
fn advance(field: &mut FluidField, volume: &FluidVolume, dt: f32) {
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
    let min_cell = dx.min(dz);
    let dt_max = (0.4 * min_cell / wave_speed).max(1.0e-5);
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
                let mut u = (field.vx[i] - h * g * d_eta_dx) * damp;
                let mut w = (field.vz[i] - h * g * d_eta_dz) * damp;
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

/// 网格流体对刚体的合力与浮心力矩（足迹四角采样）。
fn grid_body_force(
    field: &FluidField,
    fluid: &FluidVolume,
    body: &BodySample,
    gravity: Vec3,
) -> Option<(Vec3, Vec3)> {
    if !field.contains_xz(body.pos.x, body.pos.z) {
        return None;
    }
    let hx = body.half_extents.x.abs().max(1.0e-3);
    let hy = body.half_extents.y.abs().max(1.0e-3);
    let hz = body.half_extents.z.abs().max(1.0e-3);
    let area_total = body.volume.max(1.0e-4).powf(2.0 / 3.0);
    let center_flow = Vec3::from_array(
        field
            .velocity_at(body.pos.x, body.pos.z)
            .unwrap_or([0.0; 3]),
    );
    let corners = [(hx, hz), (-hx, hz), (hx, -hz), (-hx, -hz)];
    let weight = 0.25_f32;
    let mut force = Vec3::ZERO;
    let mut torque = Vec3::ZERO;
    for (ox, oz) in corners {
        let cx = body.pos.x + ox;
        let cz = body.pos.z + oz;
        let surface = field.surface_y_clamped(cx, cz);
        let bottom = body.pos.y - hy;
        let top = body.pos.y + hy;
        let frac = ((surface - bottom) / (top - bottom).max(1.0e-4)).clamp(0.0, 1.0);
        if frac <= 0.0 {
            continue;
        }
        let displaced = body.volume * frac * weight;
        let f_buoy = -gravity * (fluid.density * fluid.buoyancy * displaced);
        let flow = field
            .velocity_at(cx, cz)
            .map(Vec3::from_array)
            .unwrap_or(center_flow);
        let rel = flow - body.vel;
        let area = area_total * weight;
        let f_drag = rel * rel.length() * (fluid.drag * area) * frac;
        let f_visc = -body.vel * (fluid.viscosity * area) * frac;
        let f = f_buoy + f_drag + f_visc;
        force += f;
        let arm = Vec3::new(ox, -hy * 0.5, oz);
        torque += arm.cross(f);
    }
    if force.length_squared() <= 1.0e-12 && torque.length_squared() <= 1.0e-12 {
        return None;
    }
    Some((force, torque))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NullBackend;
    use r3e_core::{FluidKind, FluidSimMode, FluidSimulation, FogVolumeShape};

    fn pool(mode: FluidSimMode) -> FluidVolume {
        FluidVolume {
            name: "pool".into(),
            kind: FluidKind::Water,
            shape: FogVolumeShape::Box,
            center: [0.0, 1.0, 0.0],
            extents: [4.0, 1.0, 4.0],
            feather: 0.0,
            density: 1.0,
            drag: 0.8,
            buoyancy: 1.6,
            viscosity: 0.1,
            simulation: FluidSimulation {
                mode,
                resolution: 24,
                damping: 0.05,
                gravity: 9.81,
            },
            ..FluidVolume::default()
        }
    }

    fn body(pos: Vec3, vel: Vec3, half: f32, volume: f32) -> BodySample {
        BodySample {
            handle: BodyHandle(1),
            pos,
            vel,
            half_extents: Vec3::splat(half),
            volume,
        }
    }

    #[test]
    fn analytic_pool_is_ignored_by_solver() {
        let mut scene = Scene::new();
        scene.fluids.push(pool(FluidSimMode::Analytic));
        let mut solver = FluidSolver::new();
        let mut backend = NullBackend::new();
        let report = solver.step(&mut backend, Vec3::new(0.0, -9.81, 0.0), &scene, 1.0 / 60.0);
        assert_eq!(report.grid_volumes, 0);
        assert!(solver.fields().is_empty());
        assert!(solver.field(0).is_none());
    }

    #[test]
    fn grid_pool_builds_field_and_conserves_volume() {
        let mut scene = Scene::new();
        scene.fluids.push(pool(FluidSimMode::Grid));
        let mut solver = FluidSolver::new();
        let mut backend = NullBackend::new();
        let report = solver.step(&mut backend, Vec3::new(0.0, -9.81, 0.0), &scene, 1.0 / 60.0);
        assert_eq!(report.grid_volumes, 1);
        let field = solver.field(0).expect("field");
        assert_eq!(field.cols, 24);
        assert_eq!(field.rows, 24);
        assert_eq!(field.base_surface_y, 2.0);
        assert_eq!(field.bottom_y, 0.0);
        // 静水：零初值推进后仍为 0
        assert!(field.stats().max_abs_eta < 1.0e-6);

        // 手动注入一个高斯隆起，推进若干步：体积守恒（壁面零通量）+ 波向外传播
        {
            let slot = solver.slots[0].as_mut().unwrap();
            let f = &mut slot.field;
            let cx = f.origin[0] + 11.0 * f.cell_size[0];
            let cz = f.origin[1] + 11.0 * f.cell_size[1];
            for iz in 0..f.rows as i32 {
                for ix in 0..f.cols as i32 {
                    let x = f.origin[0] + ix as f32 * f.cell_size[0];
                    let z = f.origin[1] + iz as f32 * f.cell_size[1];
                    let d2 = (x - cx).powi(2) + (z - cz).powi(2);
                    f.eta[(iz * f.cols as i32 + ix) as usize] = 0.12 * (-d2 / 0.25).exp();
                }
            }
        }
        let volume_before = solver.field(0).unwrap().volume_offset();
        let initial_center = solver.field(0).unwrap().eta_at(
            solver.field(0).unwrap().origin[0] + 11.0 * solver.field(0).unwrap().cell_size[0],
            solver.field(0).unwrap().origin[1] + 11.0 * solver.field(0).unwrap().cell_size[1],
        );
        for _ in 0..40 {
            solver.step(&mut backend, Vec3::new(0.0, -9.81, 0.0), &scene, 1.0 / 60.0);
        }
        let field = solver.field(0).unwrap();
        assert!(field.eta.iter().all(|v| v.is_finite()));
        let volume_after = field.volume_offset();
        assert!(
            (volume_after - volume_before).abs() < 1.0e-4,
            "volume drift {} -> {}",
            volume_before,
            volume_after
        );
        let stats = field.stats();
        assert!(stats.max_abs_eta > 1.0e-4, "wave should persist: {stats:?}");
        assert!(stats.max_speed > 1.0e-4, "wave should flow: {stats:?}");
        // 波峰应向外传播：中心高度下降，远处出现扰动
        let center = field.eta_at(
            field.origin[0] + 11.0 * field.cell_size[0],
            field.origin[1] + 11.0 * field.cell_size[1],
        );
        assert!(
            center < initial_center,
            "center {center} should fall from {initial_center}"
        );
        let ring = field.eta_at(
            field.origin[0] + 16.0 * field.cell_size[0],
            field.origin[1] + 11.0 * field.cell_size[1],
        );
        assert!(ring.abs() > 1.0e-5, "wave should reach ring: {ring}");
    }

    #[test]
    fn deterministic_across_runs() {
        let mut scene = Scene::new();
        scene.fluids.push(pool(FluidSimMode::Grid));
        let run = |steps: usize| -> FluidField {
            let mut solver = FluidSolver::new();
            let mut backend = NullBackend::new();
            let mut fields = Vec::new();
            for step in 0..steps {
                if step == 0 {
                    solver.step(&mut backend, Vec3::new(0.0, -9.81, 0.0), &scene, 1.0 / 60.0);
                    let slot = solver.slots[0].as_mut().unwrap();
                    slot.field.eta[5 * 24 + 5] = 0.2;
                } else {
                    solver.step(&mut backend, Vec3::new(0.0, -9.81, 0.0), &scene, 1.0 / 60.0);
                }
                fields = solver.fields();
            }
            fields.remove(0)
        };
        let a = run(20);
        let b = run(20);
        assert_eq!(a.eta, b.eta);
        assert_eq!(a.vx, b.vx);
        assert_eq!(a.vz, b.vz);
    }

    #[test]
    fn splat_injects_wave_and_coupling_force_is_upward() {
        let volume = pool(FluidSimMode::Grid);
        let mut field = build_field(0, &volume);
        // 刚体从水面上方落入（表面 y=2.0，箱底 1.7）
        let falling = body(
            Vec3::new(0.0, 2.2, 0.0),
            Vec3::new(0.0, -4.0, 0.0),
            0.5,
            1.0,
        );
        let splash = splat_body(&mut field, &falling, 1.0 / 60.0).expect("splash event");
        assert!(splash.strength > 0.0);
        assert!((splash.position[1] - 2.0).abs() < 0.2);
        assert!(splash.velocity[1] < 0.0);
        assert!((splash.radius - 0.5).abs() < 1e-5);
        let stats = field.stats();
        assert!(
            stats.max_abs_eta > 1.0e-5,
            "splat should raise eta: {stats:?}"
        );
        // 体积注入应为正（把水排开）
        assert!(field.volume_offset() > 0.0);

        // 浮力：水中静止刚体应受向上合力，密度/浮力越大越强
        let submerged = body(Vec3::new(0.0, 1.5, 0.0), Vec3::ZERO, 0.5, 1.0);
        let gravity = Vec3::new(0.0, -9.81, 0.0);
        let (force, torque) = grid_body_force(&field, &volume, &submerged, gravity).unwrap();
        assert!(force.y > 0.0, "buoyancy should lift: {force:?}");
        assert!(
            torque.length() < 1.0e-4,
            "flat water => no torque: {torque:?}"
        );
        // 一侧水面抬高 + 半浸没刚体 → 浮心力矩非零
        let mut tilted = field.clone();
        for iz in 0..24 {
            for ix in 0..24 {
                tilted.eta[iz * 24 + ix] += 0.1 * (ix as f32 / 23.0);
            }
        }
        let half_submerged = body(Vec3::new(0.0, 1.7, 0.0), Vec3::ZERO, 0.5, 1.0);
        let (_, torque) = grid_body_force(&tilted, &volume, &half_submerged, gravity).unwrap();
        assert!(
            torque.length() > 1.0e-4,
            "sloped surface should torque: {torque:?}"
        );
        // 完全露出水面 → 无力
        let dry = body(Vec3::new(0.0, 8.0, 0.0), Vec3::ZERO, 0.5, 1.0);
        assert!(grid_body_force(&field, &volume, &dry, gravity).is_none());
        // 水平流推动静止刚体
        let mut flowing = field.clone();
        flowing.vx.fill(3.0);
        let (force, _) = grid_body_force(&flowing, &volume, &submerged, gravity).unwrap();
        assert!(force.x > 0.0, "flow drag should push +x: {force:?}");
    }

    #[cfg(feature = "rapier")]
    #[test]
    fn rapier_grid_solver_lifts_and_ripples() {
        use crate::{Physics, PhysicsKind};
        use r3e_core::{ObjectDesc, PhysicsDesc};

        let mut scene = Scene::new();
        let mut p = pool(FluidSimMode::Grid);
        p.density = 1.0;
        p.buoyancy = 1.8;
        p.drag = 1.2;
        scene.fluids.push(p);
        let id = scene
            .spawn(ObjectDesc {
                name: "float_box".into(),
                mesh: Some("cube".into()),
                position: Some([0.0, 1.7, 0.0]),
                scale: Some([0.8, 0.8, 0.8]),
                physics: Some(PhysicsDesc {
                    body: "dynamic".into(),
                    mass: 0.5,
                    collider: Some("box".into()),
                    half_extents: Some([0.4, 0.4, 0.4]),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .expect("spawn");
        scene.update_world_transforms();
        let mut physics = Physics::with_kind(PhysicsKind::Rapier, Vec3::new(0.0, -9.81, 0.0), 0.0)
            .expect("rapier backend");
        let desc = BodyDesc::from_node(scene.get(id).unwrap()).unwrap();
        let handle = physics.create_body(id, desc);
        scene.get_mut(id).unwrap().body = Some(handle.0);
        let y0 = scene.get(id).unwrap().transform.position.y;
        let mut saw_splash = false;
        let mut saw_affected = false;
        for _ in 0..60 {
            physics.step(1.0 / 60.0, &mut scene);
            let report = physics.fluid_step_report();
            if report.splashes.iter().any(|s| s.strength > 0.0) {
                saw_splash = true;
            }
            if report.bodies_affected > 0 {
                saw_affected = true;
            }
        }
        assert!(saw_splash, "dropping a box should emit splash events");
        assert!(saw_affected, "grid water should apply two-way forces");
        let y1 = scene.get(id).unwrap().transform.position.y;
        assert!(y1 > y0, "grid water should lift box: y0={y0} y1={y1}");
        let fields = physics.fluid_fields();
        assert_eq!(fields.len(), 1);
        assert!(
            fields[0].stats().max_abs_eta > 1.0e-4,
            "body should disturb surface: {:?}",
            fields[0].stats()
        );
    }
}
