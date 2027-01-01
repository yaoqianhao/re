//! 风吹水面（Phase 5+）：风洞体积 → 网格水体风应力的纯函数辅助。
//!
//! 网格求解器每帧在自由水面上方逐格采样 `kind = wind` 体积，把表层流速向风洞速度松弛。
//! Phase 7：只遍历风洞体积并只累计风速 xz + 权重（不再克隆体积、不再走 `sample_fluid`
//! 的密度 / 阻力 / 浮力 / 粘性分支），结果写入调用方复用缓冲。

use r3e_core::{fluid_volume_factor, FluidField, FluidKind, FluidVolume};

/// 逐格在瞬时自由水面上方采样风洞体积，写入复用缓冲 `out`（`[wind_vx, wind_vz, weight]`）。
/// 返回 `false` 表示风应力系数为 0 / 无风体积 / 无格点命中（调用方视为无风，逐位一致）。
pub(crate) fn wind_forcing_field(
    field: &FluidField,
    volume: &FluidVolume,
    fluids: &[FluidVolume],
    out: &mut Vec<[f32; 3]>,
) -> bool {
    let sim = volume.simulation.sanitized();
    let cols = field.cols as i32;
    let rows = field.rows as i32;
    if sim.wind_stress <= 0.0 || cols < 1 || rows < 1 {
        return false;
    }
    let winds: Vec<&FluidVolume> = fluids
        .iter()
        .filter(|v| v.kind == FluidKind::Wind && !v.is_neutral())
        .collect();
    if winds.is_empty() {
        return false;
    }
    let n = (cols * rows) as usize;
    if out.len() != n {
        out.resize(n, [0.0; 3]);
    } else {
        out.fill([0.0; 3]);
    }
    let mut any = false;
    for iz in 0..rows {
        let cz = field.origin[1] + iz as f32 * field.cell_size[1];
        for ix in 0..cols {
            let cx = field.origin[0] + ix as f32 * field.cell_size[0];
            // 采样点贴着瞬时自由水面（略抬 0.05m 避免落在水面以下），只取风体积。
            let surface = field.surface_y_clamped(cx, cz) + 0.05;
            let wp = [cx, surface, cz];
            let mut total = 0.0_f32;
            let mut vx = 0.0_f32;
            let mut vz = 0.0_f32;
            for v in &winds {
                let w = fluid_volume_factor(v, wp);
                if w <= 1.0e-6 {
                    continue;
                }
                total += w;
                vx += v.velocity[0] * w;
                vz += v.velocity[2] * w;
            }
            if total > 1.0e-6 {
                let weight = total.min(1.0);
                if weight > 1.0e-6 {
                    let i = (iz * cols + ix) as usize;
                    out[i] = [vx / total, vz / total, weight];
                    any = true;
                }
            }
        }
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3e_core::{sample_fluid, FogVolumeShape};

    fn volume(
        kind: FluidKind,
        center: [f32; 3],
        extents: [f32; 3],
        feather: f32,
        velocity: [f32; 3],
    ) -> FluidVolume {
        FluidVolume {
            name: String::new(),
            kind,
            shape: FogVolumeShape::Box,
            center,
            extents,
            feather,
            velocity,
            density: 1.0,
            ..FluidVolume::default()
        }
    }

    #[test]
    fn wind_forcing_matches_sample_fluid_reference() {
        let water = volume(
            FluidKind::Water,
            [0.0, 1.0, 0.0],
            [5.0, 1.0, 5.0],
            0.2,
            [0.0; 3],
        );
        let mut field = FluidField::new(0, 12, 12, [-4.5, -4.5], [0.8, 0.8], 2.0, 0.0);
        for i in 0..field.eta.len() {
            field.eta[i] = 0.08 * ((i % 7) as f32 - 3.0);
        }
        let mut wind_a = volume(
            FluidKind::Wind,
            [0.0, 3.0, 0.0],
            [6.0, 2.5, 5.0],
            0.3,
            [5.0, 0.0, -1.0],
        );
        wind_a.simulation.wind_stress = 0.4;
        let wind_b = volume(
            FluidKind::Wind,
            [2.0, 3.0, 0.0],
            [4.0, 2.5, 4.0],
            0.0,
            [2.0, 0.0, 0.0],
        );
        let fluids = [water, wind_a.clone(), wind_b];
        let wind_refs: Vec<FluidVolume> = fluids
            .iter()
            .filter(|v| v.kind == FluidKind::Wind)
            .cloned()
            .collect();
        let mut out = Vec::new();
        let any = wind_forcing_field(&field, &wind_a, &fluids, &mut out);
        assert!(any);
        assert_eq!(out.len(), field.cell_count());
        for iz in 0..field.rows as i32 {
            for ix in 0..field.cols as i32 {
                let cx = field.origin[0] + ix as f32 * field.cell_size[0];
                let cz = field.origin[1] + iz as f32 * field.cell_size[1];
                let surface = field.surface_y_clamped(cx, cz) + 0.05;
                let wp = [cx, surface, cz];
                let i = (iz * field.cols as i32 + ix) as usize;
                match sample_fluid(&wind_refs, wp) {
                    Some(s) if s.weight > 1.0e-6 => {
                        assert!((out[i][0] - s.velocity[0]).abs() < 1.0e-6, "cell {ix},{iz}");
                        assert!((out[i][1] - s.velocity[2]).abs() < 1.0e-6, "cell {ix},{iz}");
                        assert!((out[i][2] - s.weight).abs() < 1.0e-6, "cell {ix},{iz}");
                    }
                    _ => assert_eq!(out[i], [0.0; 3], "cell {ix},{iz}"),
                }
            }
        }
        // 风应力为 0：直接返回 false，不触碰输出缓冲。
        let mut calm = wind_a.clone();
        calm.simulation.wind_stress = 0.0;
        assert!(!wind_forcing_field(&field, &calm, &fluids, &mut out));
    }
}
