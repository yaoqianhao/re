//! 风吹水面（Phase 5+）：风洞体积 → 网格水体风应力回归测试。

use glam::Vec3;
use r3e_core::{
    FluidField, FluidKind, FluidSimMode, FluidSimulation, FluidVolume, FogVolumeShape, Scene,
};
use r3e_physics::{FluidSolver, NullBackend};

fn pool() -> FluidVolume {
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
            mode: FluidSimMode::Grid,
            resolution: 24,
            damping: 0.05,
            gravity: 9.81,
            wind_stress: 0.0,
        },
        ..FluidVolume::default()
    }
}

fn wind_volume() -> FluidVolume {
    FluidVolume {
        name: "wind".into(),
        kind: FluidKind::Wind,
        shape: FogVolumeShape::Box,
        center: [0.0, 3.0, 0.0],
        extents: [4.5, 2.0, 4.5],
        feather: 0.2,
        velocity: [6.0, 0.0, 0.0],
        density: 0.0,
        drag: 0.0,
        buoyancy: 0.0,
        viscosity: 0.0,
        ..FluidVolume::default()
    }
}

fn run(wind_stress: f32) -> FluidField {
    let mut scene = Scene::new();
    let mut p = pool();
    p.simulation.wind_stress = wind_stress;
    scene.fluids.push(p);
    scene.fluids.push(wind_volume());
    let mut solver = FluidSolver::new();
    let mut backend = NullBackend::new();
    for _ in 0..90 {
        solver.step(&mut backend, Vec3::new(0.0, -9.81, 0.0), &scene, 1.0 / 60.0);
    }
    solver.fields().remove(0)
}

#[test]
fn wind_stress_drives_surface_flow_and_downwind_setup() {
    let off = run(0.0);
    let on = run(0.1);
    // 关闭风应力：静水无风生流（旧行为不变）。
    assert!(
        off.stats().max_speed < 1.0e-4,
        "wind_stress=0 不应产生流动: {:?}",
        off.stats()
    );
    // 开启风应力：表层流速被吹向 +X，且下风侧水位抬升（风壅水）。
    let mean_vx: f32 = on.vx.iter().sum::<f32>() / on.vx.len() as f32;
    assert!(mean_vx > 0.05, "风应力应驱动 +X 表层流: mean_vx={mean_vx}");
    let cols = on.cols as usize;
    let rows = on.rows as usize;
    let (mut left, mut right, mut count) = (0.0_f32, 0.0_f32, 0.0_f32);
    for iz in 0..rows {
        for ix in 0..cols {
            let e = on.eta[iz * cols + ix];
            if ix < 4 {
                left += e;
                count += 1.0;
            }
            if ix >= cols - 4 {
                right += e;
            }
        }
    }
    let left = left / count;
    let right = right / count;
    assert!(
        right > left + 1.0e-4,
        "下风侧水位应抬升: left={left}, right={right}"
    );
    assert!(on.stats().max_abs_eta > 1.0e-4);
    assert!(
        on.stats().max_abs_eta < 1.0,
        "风生水位应在物理量级（不应数值发散）: {:?}",
        on.stats()
    );
    assert!(on.vx.iter().all(|v| v.is_finite()));
}

#[test]
fn wind_stress_zero_ignores_wind_volume() {
    // 有风洞体积但 windStress=0：与无风场景完全一致（零迁移）。
    let mut scene = Scene::new();
    scene.fluids.push(pool());
    scene.fluids.push(wind_volume());
    let mut solver = FluidSolver::new();
    let mut backend = NullBackend::new();
    for _ in 0..60 {
        solver.step(&mut backend, Vec3::new(0.0, -9.81, 0.0), &scene, 1.0 / 60.0);
    }
    let field = solver.fields().remove(0);
    assert!(field.vx.iter().all(|v| v.abs() < 1.0e-5));
    assert!(field.vz.iter().all(|v| v.abs() < 1.0e-5));
    assert!(field.eta.iter().all(|v| v.abs() < 1.0e-5));
}
