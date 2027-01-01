//! 风吹水面（Phase 5+）：风洞体积 → 网格水体风应力的纯函数辅助。
//!
//! 网格求解器每帧在自由水面上方逐格采样 `kind = wind` 体积，把表层流速向风洞速度松弛。
//! 风应力系数为 0 / 无风体积时返回 `None`，旧场景零开销、逐位一致。

use r3e_core::{sample_fluid, FluidField, FluidVolume};

/// 逐格在瞬时自由水面上方采样风洞体积，返回 `[wind_vx, wind_vz, weight]`。
/// 风应力系数为 0 或无风体积时返回 `None`。
pub(crate) fn wind_forcing_field(
    field: &FluidField,
    volume: &FluidVolume,
    wind_volumes: &[FluidVolume],
) -> Option<Vec<[f32; 3]>> {
    let sim = volume.simulation.sanitized();
    if sim.wind_stress <= 0.0 || wind_volumes.is_empty() {
        return None;
    }
    let cols = field.cols as i32;
    let rows = field.rows as i32;
    let mut out = vec![[0.0_f32; 3]; (cols * rows) as usize];
    let mut any = false;
    for iz in 0..rows {
        for ix in 0..cols {
            let cx = field.origin[0] + ix as f32 * field.cell_size[0];
            let cz = field.origin[1] + iz as f32 * field.cell_size[1];
            // 采样点贴着瞬时自由水面（略抬 0.05m 避免落在水面以下），只取风体积。
            let surface = field.surface_y_clamped(cx, cz) + 0.05;
            if let Some(s) = sample_fluid(wind_volumes, [cx, surface, cz]) {
                if s.weight > 1.0e-6 {
                    let i = (iz * cols + ix) as usize;
                    out[i] = [s.velocity[0], s.velocity[2], s.weight];
                    any = true;
                }
            }
        }
    }
    any.then_some(out)
}

/// 单格表层速度施加风应力松弛：`k = clamp(wind_stress · h · weight, 0, 1)`，
/// 返回更新后的 `(u, w)`；无风 / 权重为 0 时原样返回。
pub(crate) fn apply_wind_stress(
    u: f32,
    w: f32,
    forcing: Option<&[[f32; 3]]>,
    cell: usize,
    wind_stress: f32,
    h: f32,
) -> (f32, f32) {
    if let Some(wf) = forcing {
        let weight = wf[cell][2];
        if wind_stress > 0.0 && weight > 1.0e-6 {
            let k = (wind_stress * h * weight).clamp(0.0, 1.0);
            return (u + (wf[cell][0] - u) * k, w + (wf[cell][1] - w) * k);
        }
    }
    (u, w)
}
