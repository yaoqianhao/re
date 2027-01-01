//! 环境介质受力（Phase 1）：风 / 水体积 → 动态刚体冲量。
//!
//! 每帧在 `Physics::step` 里、`backend.step` 之前调用：按刚体位置采样场景 `fluids[]`，
//! 计算阻力 / 浮力 / 粘性力，再通过后端既有的 `apply_impulse` 施加（`F * dt`）。
//! 不引入 CFD，也不改后端积分器；`NullBackend` 不申报 `body_kind`，自然跳过。

use glam::Vec3;
use r3e_core::{sample_fluid, FluidVolume, Scene};

use crate::{BodyDesc, BodyHandle, BodyKind, ColliderShape, PhysicsBackend};

/// 由碰撞体形状与半尺寸估算排水体积（立方米），用于浮力与迎流面积。
pub fn body_volume(shape: ColliderShape, half_extents: Vec3) -> f32 {
    let h = half_extents.abs().max(Vec3::splat(1.0e-3));
    match shape {
        ColliderShape::Box => 8.0 * h.x * h.y * h.z,
        ColliderShape::Sphere => 4.0 / 3.0 * std::f32::consts::PI * h.x * h.x * h.x,
        ColliderShape::Capsule => {
            let r = h.x;
            let cyl_half = (h.y - r).max(0.0);
            std::f32::consts::PI * r * r * (2.0 * cyl_half)
                + 4.0 / 3.0 * std::f32::consts::PI * r * r * r
        }
        ColliderShape::Cylinder => std::f32::consts::PI * h.x * h.x * (2.0 * h.y),
    }
}

/// 单个刚体在 `pos` 处受到的介质合力（牛顿）。
///
/// * 阻力：`drag * area * |v_rel| * v_rel`，`v_rel = v_fluid - v_body`；
/// * 浮力：`-gravity * density * buoyancy * volume`；
/// * 粘性：`-viscosity * area * v_body`；
///
/// 其中 `area = volume^(2/3)` 作为迎流面积的统一近似，边缘羽化权重整体缩放合力。
pub fn fluid_force_at(
    volumes: &[FluidVolume],
    pos: Vec3,
    body_velocity: Vec3,
    gravity: Vec3,
    volume: f32,
) -> Vec3 {
    let Some(s) = sample_fluid(volumes, [pos.x, pos.y, pos.z]) else {
        return Vec3::ZERO;
    };
    let area = volume.max(1.0e-4).powf(2.0 / 3.0);
    let rel = Vec3::from_array(s.velocity) - body_velocity;
    let drag = rel * rel.length() * (s.drag * area);
    let buoyancy = -gravity * (s.density * s.buoyancy * volume);
    let viscosity = -body_velocity * (s.viscosity * area);
    (drag + buoyancy + viscosity) * s.weight
}

/// 对场景内所有绑定了动态刚体的节点施加介质受力，返回施加了非零冲量的刚体数。
///
/// 网格求解水体（`uses_grid_solver`）由 [`crate::fluid_solver::FluidSolver`] 负责
/// 双向受力，这里跳过以免重复计入。
pub fn apply_fluid_forces(
    backend: &mut dyn PhysicsBackend,
    gravity: Vec3,
    scene: &Scene,
    dt: f32,
) -> usize {
    if scene.fluids.is_empty() || !dt.is_finite() || dt <= 0.0 {
        return 0;
    }
    let analytic: Vec<FluidVolume> = scene
        .fluids
        .iter()
        .filter(|v| !v.uses_grid_solver())
        .cloned()
        .collect();
    if analytic.is_empty() {
        return 0;
    }
    let mut impulses: Vec<(BodyHandle, Vec3)> = Vec::new();
    for node in scene.iter() {
        let Some(raw) = node.body else {
            continue;
        };
        let handle = BodyHandle(raw);
        // 只对动态刚体施力；静态 / 运动学 / 未知后端（未实现 body_kind）一律跳过。
        if !matches!(backend.body_kind(handle), Some(BodyKind::Dynamic)) {
            continue;
        }
        let pos = backend.body_position(handle);
        let vel = backend.body_linear_velocity(handle);
        let desc = BodyDesc::from_node(node).unwrap_or_else(|| BodyDesc::infer(node));
        let volume = body_volume(desc.shape, desc.half_extents);
        let force = fluid_force_at(&analytic, pos, vel, gravity, volume);
        if force.length_squared() > 1.0e-12 {
            impulses.push((handle, force * dt));
        }
    }
    let count = impulses.len();
    for (handle, impulse) in impulses {
        backend.apply_impulse(handle, impulse);
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3e_core::{FluidKind, FogVolumeShape};

    fn water_volume() -> FluidVolume {
        FluidVolume {
            name: "water".into(),
            kind: FluidKind::Water,
            shape: FogVolumeShape::Box,
            center: [0.0, 1.0, 0.0],
            extents: [4.0, 2.0, 4.0],
            feather: 0.0,
            velocity: [0.0, 0.0, 0.0],
            density: 1.0,
            drag: 0.5,
            buoyancy: 1.8,
            viscosity: 0.0,
            ..FluidVolume::default()
        }
    }

    #[test]
    fn body_volume_matches_shapes() {
        let box_v = body_volume(ColliderShape::Box, Vec3::splat(0.5));
        assert!((box_v - 1.0).abs() < 1e-5);
        let sphere_v = body_volume(ColliderShape::Sphere, Vec3::splat(0.5));
        assert!((sphere_v - 4.0 / 3.0 * std::f32::consts::PI * 0.125).abs() < 1e-5);
        assert!(body_volume(ColliderShape::Cylinder, Vec3::new(0.5, 1.0, 0.5)) > 0.0);
    }

    #[test]
    fn wind_pushes_resting_body_and_water_lifts_it() {
        let gravity = Vec3::new(0.0, -9.81, 0.0);
        let wind = FluidVolume {
            name: "wind".into(),
            kind: FluidKind::Wind,
            shape: FogVolumeShape::Box,
            center: [0.0, 0.0, 0.0],
            extents: [5.0, 5.0, 5.0],
            feather: 0.0,
            velocity: [6.0, 0.0, 0.0],
            density: 0.0,
            drag: 1.2,
            buoyancy: 0.0,
            viscosity: 0.0,
            ..FluidVolume::default()
        };
        let f = fluid_force_at(&[wind], Vec3::ZERO, Vec3::ZERO, gravity, 1.0);
        assert!(f.x > 0.0 && f.y.abs() < 1e-5 && f.z.abs() < 1e-5);

        let w = water_volume();
        let f = fluid_force_at(&[w], Vec3::new(0.0, 1.0, 0.0), Vec3::ZERO, gravity, 1.0);
        assert!(f.y > 0.0, "buoyancy should point up: {f:?}");
        // 浮力 1.8 倍重力 → 净向上；关闭浮力后只剩重力方向下沉
        let mut no_buoy = water_volume();
        no_buoy.buoyancy = 0.0;
        let f = fluid_force_at(
            &[no_buoy],
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::ZERO,
            gravity,
            1.0,
        );
        assert!(f.y.abs() < 1e-5);
    }

    #[test]
    fn outside_volume_has_no_force() {
        let w = water_volume();
        let f = fluid_force_at(
            &[w],
            Vec3::new(20.0, 1.0, 0.0),
            Vec3::ZERO,
            Vec3::new(0.0, -9.81, 0.0),
            1.0,
        );
        assert_eq!(f, Vec3::ZERO);
    }

    #[cfg(feature = "rapier")]
    #[test]
    fn rapier_step_applies_buoyancy_to_dynamic_body() {
        use crate::{Physics, PhysicsKind};
        use r3e_core::{ObjectDesc, PhysicsDesc};

        let mut scene = Scene::new();
        let id = scene
            .spawn(ObjectDesc {
                name: "float_box".into(),
                mesh: Some("cube".into()),
                position: Some([0.0, 1.0, 0.0]),
                scale: Some([1.0, 1.0, 1.0]),
                physics: Some(PhysicsDesc {
                    body: "dynamic".into(),
                    mass: 1.0,
                    collider: Some("box".into()),
                    half_extents: Some([0.5, 0.5, 0.5]),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .expect("spawn");
        scene.fluids.push(water_volume());
        scene.update_world_transforms();
        let mut physics = Physics::with_kind(PhysicsKind::Rapier, Vec3::new(0.0, -9.81, 0.0), 0.0)
            .expect("rapier backend");
        let desc = BodyDesc::from_node(scene.get(id).unwrap()).unwrap();
        let handle = physics.create_body(id, desc);
        scene.get_mut(id).unwrap().body = Some(handle.0);
        let y0 = scene.get(id).unwrap().transform.position.y;
        for _ in 0..30 {
            physics.step(1.0 / 60.0, &mut scene);
        }
        let y1 = scene.get(id).unwrap().transform.position.y;
        assert!(y1 > y0 + 0.05, "water should lift box: y0={y0} y1={y1}");
    }
}
