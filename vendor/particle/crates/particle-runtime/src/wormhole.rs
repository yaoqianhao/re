use std::collections::HashMap;
use std::io;

use glam::{Affine3A, EulerRot, Quat, Vec3};
use particle_core::{
    EffectAsset, EmitterTrack, Particle, WormholeBlock, WormholeDecay, WormholeDirection,
    WormholeEndpoint, WormholePair, WormholeShape, WormholeVelocity,
};

use crate::ObjMesh;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WormholeStats {
    pub a_to_b: u64,
    pub b_to_a: u64,
    pub paired: u64,
    pub destroyed: u64,
}

#[derive(Debug, Default)]
pub(crate) struct WormholeState {
    pub stats: WormholeStats,
    fraction: f64,
}

struct Endpoint<'a> {
    asset: &'a WormholeEndpoint,
    transform: Affine3A,
    inverse: Affine3A,
    mesh: Option<&'a ObjMesh>,
    bounds: Option<(Vec3, Vec3)>,
}

impl<'a> Endpoint<'a> {
    fn new(asset: &'a WormholeEndpoint, meshes: &'a HashMap<String, ObjMesh>) -> io::Result<Self> {
        let scale = Vec3::from_array(asset.scale);
        let position = Vec3::from_array(asset.position);
        let rotation = Vec3::from_array(asset.rotation_degrees) * (std::f32::consts::PI / 180.0);
        if !scale.is_finite()
            || scale.abs().min_element() < 0.00001
            || !position.is_finite()
            || !rotation.is_finite()
            || !asset.radius.is_finite()
            || asset.radius <= 0.0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid wormhole endpoint transform or radius",
            ));
        }
        let mesh = if asset.shape == WormholeShape::Mesh {
            let path = asset
                .mesh_path
                .as_ref()
                .filter(|path| !path.is_empty())
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "wormhole mesh has no OBJ path")
                })?;
            let mesh = meshes.get(path).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("wormhole mesh '{path}' is not loaded"),
                )
            })?;
            if mesh.acceleration().bounds().is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("wormhole mesh '{path}' has invalid vertices or no non-degenerate triangles"),
                ));
            }
            Some(mesh)
        } else {
            None
        };
        let transform = Affine3A::from_scale_rotation_translation(
            scale,
            Quat::from_euler(EulerRot::XYZ, rotation.x, rotation.y, rotation.z),
            position,
        );
        let bounds = mesh.and_then(|mesh| mesh.acceleration().bounds());
        Ok(Self {
            asset,
            transform,
            inverse: transform.inverse(),
            mesh,
            bounds,
        })
    }

    fn hit(&self, start: Vec3, end: Vec3) -> Option<(f32, Vec3)> {
        let origin = self.inverse.transform_point3(start);
        let delta = self.inverse.transform_point3(end) - origin;
        if delta.length_squared() <= 1.0e-12 {
            return None;
        }
        let (t, local_normal) = if let Some(mesh) = self.mesh {
            if let Some((min, max)) = self.bounds {
                let end = origin + delta;
                if !origin.min(end).cmple(max).all() || !origin.max(end).cmpge(min).all() {
                    return None;
                }
            }
            let mut nearest: Option<(f32, usize, Vec3)> = None;
            mesh.acceleration().visit_ray(origin, delta, 1.0, |index| {
                let triangle = mesh.triangles()[index];
                let [a, b, c] = triangle.map(|index| mesh.vertices()[index]);
                let e1 = b - a;
                let e2 = c - a;
                let p = delta.cross(e2);
                let determinant = e1.dot(p);
                if determinant.abs() <= f32::EPSILON * e1.length() * e2.length() * delta.length() {
                    return true;
                }
                let inverse = determinant.recip();
                let offset = origin - a;
                let u = offset.dot(p) * inverse;
                if !(0.0..=1.0).contains(&u) {
                    return true;
                }
                let q = offset.cross(e1);
                let v = delta.dot(q) * inverse;
                let t = e2.dot(q) * inverse;
                if v < 0.0 || u + v > 1.0 || t <= 1.0e-6 || t > 1.0 {
                    return true;
                }
                if nearest.is_none_or(|(best, best_index, _)| {
                    t < best || (t == best && index < best_index)
                }) {
                    nearest = Some((t, index, e1.cross(e2).normalize_or_zero()));
                }
                true
            });
            let (time, _, normal) = nearest?;
            (time, normal)
        } else {
            let radius = self.asset.radius;
            if origin.length_squared() <= radius * radius {
                return None;
            }
            let a = delta.length_squared();
            let b = origin.dot(delta);
            let discriminant = b * b - a * (origin.length_squared() - radius * radius);
            if discriminant < 0.0 {
                return None;
            }
            let t = (-b - discriminant.sqrt()) / a;
            if t <= 1.0e-6 || t > 1.0 {
                return None;
            }
            (t, (origin + delta * t).normalize_or_zero())
        };
        let mut normal: Vec3 =
            (self.inverse.matrix3.transpose() * glam::Vec3A::from(local_normal)).into();
        normal = normal.normalize_or_zero();
        if normal.dot(end - start) > 0.0 {
            normal = -normal;
        }
        Some((t, normal))
    }
}

struct Pair<'a> {
    asset: &'a WormholePair,
    a: Endpoint<'a>,
    b: Endpoint<'a>,
}

struct Hit {
    particle: usize,
    pair: usize,
    from_a: bool,
    t: f32,
    normal: Vec3,
}

fn decay_velocity(velocity: Vec3, mode: WormholeDecay, decay: f32) -> Vec3 {
    let speed = velocity.length();
    let factor = match mode {
        WormholeDecay::Proportional => 1.0 - decay,
        WormholeDecay::Fixed if speed > 0.0 => (speed - decay).max(0.0) / speed,
        WormholeDecay::Fixed => 0.0,
        WormholeDecay::SpeedDependent => 1.0 / (1.0 + decay * speed),
    };
    velocity * factor
}

pub(crate) fn validate(
    effect: &EffectAsset,
    meshes: &HashMap<String, ObjMesh>,
    dt: f32,
    skip_gpu: bool,
) -> io::Result<bool> {
    let mut found = false;
    for emitter in &effect.emitters {
        if skip_gpu && emitter.track == EmitterTrack::Gpu && !emitter.source.is_mesh() {
            continue;
        }
        for pair in emitter.wormholes.iter().filter(|pair| pair.enabled) {
            found = true;
            pair.validate_response()
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
            if !dt.is_finite() || dt < 0.0 || !pair.rate.is_finite() || pair.rate < 0.0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "wormhole delta time and rate must be finite and nonnegative",
                ));
            }
            Endpoint::new(&pair.a, meshes)?;
            Endpoint::new(&pair.b, meshes)?;
        }
    }
    Ok(found)
}

#[cfg(test)]
pub(crate) fn apply(
    effect: &EffectAsset,
    particles: &mut [Particle],
    previous: &[Vec3],
    meshes: &HashMap<String, ObjMesh>,
    states: &mut HashMap<String, WormholeState>,
    dt: f32,
    skip_gpu: bool,
    seed: u64,
) -> io::Result<(usize, usize)> {
    apply_with_overrides(
        effect,
        particles,
        previous,
        meshes,
        states,
        dt,
        skip_gpu,
        seed,
        &Default::default(),
    )
}

pub(crate) fn apply_with_overrides(
    effect: &EffectAsset,
    particles: &mut [Particle],
    previous: &[Vec3],
    meshes: &HashMap<String, ObjMesh>,
    states: &mut HashMap<String, WormholeState>,
    dt: f32,
    skip_gpu: bool,
    seed: u64,
    motion_overrides: &super::PreviewMotionOverrides,
) -> io::Result<(usize, usize)> {
    let mut pairs = Vec::new();
    for (emitter_index, emitter) in effect.emitters.iter().enumerate() {
        if skip_gpu && emitter.track == EmitterTrack::Gpu && !emitter.source.is_mesh() {
            continue;
        }
        for pair in emitter.wormholes.iter().filter(|pair| pair.enabled) {
            pair.validate_response()
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
            if !pair.rate.is_finite() || pair.rate < 0.0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "wormhole rate must be finite and nonnegative",
                ));
            }
            let a = Endpoint::new(&pair.a, meshes)?;
            let b = Endpoint::new(&pair.b, meshes)?;
            pairs.push((emitter_index, Pair { asset: pair, a, b }));
        }
    }
    let mut hits: Vec<Vec<Hit>> = (0..pairs.len()).map(|_| Vec::new()).collect();
    for (index, particle) in particles
        .iter()
        .enumerate()
        .filter(|(_, particle)| particle.alive && !motion_overrides.controls(particle))
    {
        let mut best: Option<Hit> = None;
        for (pair_index, (emitter_index, pair)) in pairs.iter().enumerate() {
            if *emitter_index != particle.emitter_index
                || (pair.asset.direction == WormholeDirection::Block
                    && pair.asset.block == WormholeBlock::PassThrough)
            {
                continue;
            }
            for (from_a, endpoint) in [(true, &pair.a), (false, &pair.b)] {
                let enabled = match pair.asset.direction {
                    WormholeDirection::AToB => from_a,
                    WormholeDirection::BToA => !from_a,
                    WormholeDirection::Both | WormholeDirection::Block => true,
                };
                if !enabled {
                    continue;
                }
                if let Some((t, normal)) = endpoint.hit(previous[index], particle.position) {
                    if best.as_ref().is_none_or(|hit| t < hit.t) {
                        best = Some(Hit {
                            particle: index,
                            pair: pair_index,
                            from_a,
                            t,
                            normal,
                        });
                    }
                }
            }
        }
        if let Some(hit) = best {
            hits[hit.pair].push(hit);
        }
    }
    let mut destroyed = 0;
    let mut collisions = 0;
    for ((emitter_index, pair), hits) in pairs.iter().zip(hits) {
        let state = states.entry(pair.asset.id.clone()).or_default();
        if pair.asset.direction == WormholeDirection::Block {
            for hit in hits {
                collisions += 1;
                let particle = &mut particles[hit.particle];
                if crate::record_collision(particle, effect.emitters[*emitter_index].max_collisions)
                {
                    destroyed += 1;
                    continue;
                }
                let impact = previous[hit.particle].lerp(particle.position, hit.t);
                particle.position = impact + hit.normal * 0.0001;
                particle.velocity -=
                    (1.0 + pair.asset.restitution) * particle.velocity.dot(hit.normal) * hit.normal;
                particle.velocity =
                    decay_velocity(particle.velocity, pair.asset.decay_mode, pair.asset.decay);
            }
            continue;
        }
        let accumulated = state.fraction + f64::from(pair.asset.rate) * f64::from(dt);
        let budget = accumulated.floor();
        state.fraction = accumulated - budget;
        let count_a = hits.iter().filter(|hit| hit.from_a).count();
        let count_b = hits.len() - count_a;
        let paired = count_a.min(count_b);
        let allowance = (budget as usize).min(count_a.max(count_b) - paired);
        state.stats.paired = state.stats.paired.saturating_add(paired as u64);
        let mut rank = [0_usize; 2];
        for hit in hits {
            let direction = usize::from(!hit.from_a);
            let accepted = rank[direction] < paired + allowance;
            rank[direction] += 1;
            let particle = &mut particles[hit.particle];
            if !accepted {
                particle.alive = false;
                destroyed += 1;
                state.stats.destroyed = state.stats.destroyed.saturating_add(1);
                continue;
            }
            if hit.from_a {
                state.stats.a_to_b = state.stats.a_to_b.saturating_add(1);
            } else {
                state.stats.b_to_a = state.stats.b_to_a.saturating_add(1);
            }
            let (source, target) = if hit.from_a {
                (&pair.a, &pair.b)
            } else {
                (&pair.b, &pair.a)
            };
            particle.position = target
                .transform
                .transform_point3(source.inverse.transform_point3(particle.position));
            if pair.asset.velocity == WormholeVelocity::Random {
                let key = seed as u32
                    ^ (hit.particle as u32).wrapping_mul(0x9E37_79B9)
                    ^ (particle.age.to_bits());
                let y = crate::random01(key) * 2.0 - 1.0;
                let angle = crate::random01(key.wrapping_add(0x85EB_CA6B)) * std::f32::consts::TAU;
                let horizontal = (1.0 - y * y).max(0.0).sqrt();
                particle.velocity =
                    Vec3::new(horizontal * angle.cos(), y, horizontal * angle.sin())
                        * particle.velocity.length();
            }
            particle.velocity =
                decay_velocity(particle.velocity, pair.asset.decay_mode, pair.asset.decay);
            particle.position += particle.velocity.normalize_or_zero() * 0.0001;
        }
    }
    Ok((destroyed, collisions))
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec4;

    #[test]
    fn small_triangle_wormhole_detects_crossing() {
        let mesh = ObjMesh::from_obj_str("v 0 0 0\nv 0.0001 0 0\nv 0 0.0001 0\nf 1 2 3\n").unwrap();
        let meshes = HashMap::from([("small.obj".to_owned(), mesh)]);
        let endpoint = WormholeEndpoint {
            shape: WormholeShape::Mesh,
            mesh_path: Some("small.obj".into()),
            ..Default::default()
        };
        let endpoint = Endpoint::new(&endpoint, &meshes).unwrap();
        let hit = endpoint.hit(
            Vec3::new(0.00002, 0.00002, 0.001),
            Vec3::new(0.00002, 0.00002, -0.001),
        );
        assert!(hit.is_some());
        assert!((hit.unwrap().0 - 0.5).abs() < 0.0001);
    }

    fn particle(position: Vec3, velocity: Vec3) -> Particle {
        Particle {
            position,
            velocity,
            color: Vec4::ONE,
            size: 1.0,
            age: 0.1,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        }
    }

    #[test]
    fn spline_kinematic_particles_do_not_enter_wormholes() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].wormholes.push(WormholePair {
            direction: WormholeDirection::AToB,
            rate: 100.0,
            ..Default::default()
        });
        let p = particle(Vec3::new(-2.5, 0.0, 0.0), Vec3::X * 10.0);
        let mut free = p;
        free.random_seed = 1;
        let mut particles = [p, free];
        let overrides = super::super::PreviewMotionOverrides {
            emitters: [0].into(),
            free_particles: [(0, 1)].into(),
        };
        apply_with_overrides(
            &effect,
            &mut particles,
            &[Vec3::new(-4.0, 0.0, 0.0); 2],
            &HashMap::new(),
            &mut HashMap::new(),
            0.1,
            false,
            1,
            &overrides,
        )
        .unwrap();
        assert_eq!(particles[0].position, p.position);
        assert_ne!(particles[1].position, free.position);
    }

    #[test]
    fn teleport_decay_modes_and_reflection_restitution() {
        let cases = [
            (WormholeDecay::Proportional, 0.25, 7.5),
            (WormholeDecay::Proportional, 1.0, 0.0),
            (WormholeDecay::Fixed, 2.0, 8.0),
            (WormholeDecay::Fixed, 20.0, 0.0),
            (WormholeDecay::SpeedDependent, 0.1, 5.0),
            (WormholeDecay::SpeedDependent, 0.0, 10.0),
        ];
        for (mode, decay, expected) in cases {
            for velocity_mode in [WormholeVelocity::Preserve, WormholeVelocity::Random] {
                let mut effect = EffectAsset::default();
                effect.emitters[0].wormholes.push(WormholePair {
                    direction: WormholeDirection::AToB,
                    velocity: velocity_mode,
                    decay_mode: mode,
                    decay,
                    rate: 100.0,
                    ..WormholePair::default()
                });
                let mut particles = [particle(Vec3::new(-2.5, 0.0, 0.0), Vec3::X * 10.0)];
                apply(
                    &effect,
                    &mut particles,
                    &[Vec3::new(-4.0, 0.0, 0.0)],
                    &HashMap::new(),
                    &mut HashMap::new(),
                    0.1,
                    false,
                    1,
                )
                .unwrap();
                assert!((particles[0].velocity.length() - expected).abs() < 0.0001);
                assert_eq!(particles[0].collision_count, 0);
            }
        }

        for (mode, decay, factor) in [
            (WormholeDecay::Proportional, 0.5, 0.5),
            (WormholeDecay::Fixed, 2.0, 0.6),
            (WormholeDecay::SpeedDependent, 0.2, 0.5),
            (WormholeDecay::Proportional, 1.0, 0.0),
        ] {
            let mut effect = EffectAsset::default();
            effect.emitters[0].wormholes.push(WormholePair {
                direction: WormholeDirection::Block,
                restitution: 0.5,
                decay_mode: mode,
                decay,
                ..WormholePair::default()
            });
            let mut particles = [particle(
                Vec3::new(-2.5, 0.0, 0.0),
                Vec3::new(6.0, 4.0, 0.0),
            )];
            apply(
                &effect,
                &mut particles,
                &[Vec3::new(-4.0, 0.0, 0.0)],
                &HashMap::new(),
                &mut HashMap::new(),
                0.1,
                false,
                1,
            )
            .unwrap();
            assert!((particles[0].velocity - Vec3::new(-3.0, 4.0, 0.0) * factor).length() < 1e-6);
            assert_eq!(particles[0].collision_count, 1);
        }
    }

    #[test]
    fn block_reflection_counts_towards_lifetime_limit() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].max_collisions = 2;
        effect.emitters[0].wormholes.push(WormholePair {
            direction: WormholeDirection::Block,
            ..WormholePair::default()
        });
        let mut particles = [particle(Vec3::new(-2.5, 0.0, 0.0), Vec3::X * 10.0)];
        particles[0].collision_count = 1;
        let result = apply(
            &effect,
            &mut particles,
            &[Vec3::new(-4.0, 0.0, 0.0)],
            &HashMap::new(),
            &mut HashMap::new(),
            0.1,
            false,
            1,
        )
        .unwrap();
        assert_eq!(result, (1, 1));
        assert_eq!(particles[0].collision_count, 2);
        assert!(!particles[0].alive);
    }

    #[test]
    fn bidirectional_pairing_and_rate_limit() {
        let mut effect = EffectAsset::default();
        let pair = WormholePair {
            rate: 10.0,
            ..WormholePair::default()
        };
        effect.emitters[0].wormholes.push(pair.clone());
        let mut particles = vec![
            particle(Vec3::new(-2.5, 0.0, 0.0), Vec3::X),
            particle(Vec3::new(-2.5, 0.1, 0.0), Vec3::X),
            particle(Vec3::new(-2.5, -0.1, 0.0), Vec3::X),
            particle(Vec3::new(2.5, 0.0, 0.0), -Vec3::X),
        ];
        let previous = vec![
            Vec3::new(-4.0, 0.0, 0.0),
            Vec3::new(-4.0, 0.1, 0.0),
            Vec3::new(-4.0, -0.1, 0.0),
            Vec3::new(4.0, 0.0, 0.0),
        ];
        let mut states = HashMap::new();
        apply(
            &effect,
            &mut particles,
            &previous,
            &HashMap::new(),
            &mut states,
            0.1,
            false,
            1,
        )
        .unwrap();
        assert_eq!(
            particles.iter().filter(|particle| particle.alive).count(),
            3
        );
        assert!(particles[0].position.x > 1.0 && particles[3].position.x < -1.0);
        assert_eq!(particles[0].velocity, Vec3::X * 0.9);
        assert_eq!(
            states[&pair.id].stats,
            WormholeStats {
                a_to_b: 2,
                b_to_a: 1,
                paired: 1,
                destroyed: 1
            }
        );
    }

    #[test]
    fn mesh_crossing_and_block_reflection() {
        let mesh = ObjMesh::from_obj_str("v -1 -1 0\nv 1 -1 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        let meshes = HashMap::from([("plane.obj".to_owned(), mesh)]);
        let mut effect = EffectAsset::default();
        let mut pair = WormholePair::default();
        pair.a.shape = WormholeShape::Mesh;
        pair.a.mesh_path = Some("plane.obj".to_owned());
        pair.a.position = [0.0; 3];
        pair.b.position = [0.0, 0.0, 10.0];
        pair.rate = 100.0;
        effect.emitters[0].wormholes.push(pair);
        let previous = [Vec3::Z];
        let mut particles = [particle(-Vec3::Z, -Vec3::Z)];
        let mut states = HashMap::new();
        apply(
            &effect,
            &mut particles,
            &previous,
            &meshes,
            &mut states,
            0.1,
            false,
            1,
        )
        .unwrap();
        assert!((particles[0].position.z - 9.0).abs() < 0.001);
        assert_eq!(particles[0].velocity, -Vec3::Z * 0.9);

        effect.emitters[0].wormholes[0].direction = WormholeDirection::Block;
        let mut particles = [particle(-Vec3::Z, -Vec3::Z)];
        apply(
            &effect,
            &mut particles,
            &previous,
            &meshes,
            &mut states,
            0.1,
            false,
            1,
        )
        .unwrap();
        assert!(particles[0].position.z > 0.0);
        assert_eq!(particles[0].velocity, Vec3::Z * 0.9);
        effect.emitters[0].wormholes[0].block = WormholeBlock::PassThrough;
        let mut particles = [particle(-Vec3::Z, -Vec3::Z)];
        apply(
            &effect,
            &mut particles,
            &previous,
            &meshes,
            &mut states,
            0.1,
            false,
            1,
        )
        .unwrap();
        assert_eq!(particles[0].position, -Vec3::Z);
    }

    #[test]
    fn fractional_budget_and_one_way_mode() {
        let mut effect = EffectAsset::default();
        let pair = WormholePair {
            rate: 3.0,
            direction: WormholeDirection::AToB,
            ..WormholePair::default()
        };
        effect.emitters[0].wormholes.push(pair.clone());
        let mut states = HashMap::new();
        for frame in 0..4 {
            let mut particles = [
                particle(Vec3::new(-2.5, 0.0, 0.0), Vec3::X),
                particle(Vec3::new(2.5, 0.0, 0.0), -Vec3::X),
            ];
            let previous = [Vec3::new(-4.0, 0.0, 0.0), Vec3::new(4.0, 0.0, 0.0)];
            apply(
                &effect,
                &mut particles,
                &previous,
                &HashMap::new(),
                &mut states,
                0.1,
                false,
                1,
            )
            .unwrap();
            assert_eq!(particles[0].alive, frame == 3);
            assert!(particles[1].alive);
            assert_eq!(particles[1].position, Vec3::new(2.5, 0.0, 0.0));
        }
        assert_eq!(
            states[&pair.id].stats,
            WormholeStats {
                a_to_b: 1,
                b_to_a: 0,
                paired: 0,
                destroyed: 3
            }
        );
    }

    #[test]
    fn zero_rate_still_allows_matched_bidirectional_crossings() {
        let mut effect = EffectAsset::default();
        let pair = WormholePair {
            rate: 0.0,
            ..WormholePair::default()
        };
        effect.emitters[0].wormholes.push(pair.clone());
        let mut particles = [
            particle(Vec3::new(-2.5, 0.0, 0.0), Vec3::X),
            particle(Vec3::new(2.5, 0.0, 0.0), -Vec3::X),
        ];
        let previous = [Vec3::new(-4.0, 0.0, 0.0), Vec3::new(4.0, 0.0, 0.0)];
        let mut states = HashMap::new();
        apply(
            &effect,
            &mut particles,
            &previous,
            &HashMap::new(),
            &mut states,
            0.1,
            false,
            1,
        )
        .unwrap();
        assert!(particles.iter().all(|particle| particle.alive));
        assert_eq!(states[&pair.id].stats.paired, 1);
        assert_eq!(states[&pair.id].stats.destroyed, 0);
    }

    #[test]
    fn earliest_crossing_wins_when_multiple_pairs_overlap_a_trajectory() {
        let mut effect = EffectAsset::default();
        let mut first = WormholePair {
            rate: 100.0,
            direction: WormholeDirection::AToB,
            ..WormholePair::default()
        };
        first.a.position = [0.0, 0.0, 0.0];
        first.b.position = [10.0, 0.0, 0.0];
        let mut second = WormholePair {
            rate: 100.0,
            direction: WormholeDirection::AToB,
            ..WormholePair::default()
        };
        second.a.position = [-2.0, 0.0, 0.0];
        second.b.position = [20.0, 0.0, 0.0];
        effect.emitters[0].wormholes.extend([first, second.clone()]);
        let mut particles = [particle(Vec3::ZERO, Vec3::X)];
        let mut states = HashMap::new();
        apply(
            &effect,
            &mut particles,
            &[Vec3::new(-5.0, 0.0, 0.0)],
            &HashMap::new(),
            &mut states,
            0.1,
            false,
            1,
        )
        .unwrap();
        assert!((particles[0].position.x - 22.0).abs() < 0.001);
        assert_eq!(states[&second.id].stats.a_to_b, 1);
    }

    #[test]
    fn world_update_applies_wormholes_and_clear_resets_statistics() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules.clear();
        let pair = WormholePair {
            direction: WormholeDirection::AToB,
            rate: 10.0,
            ..WormholePair::default()
        };
        effect.emitters[0].wormholes.push(pair.clone());
        let mut world = crate::CpuParticleWorld::new(1);
        world
            .particles
            .push(particle(Vec3::new(-4.0, 0.0, 0.0), Vec3::X * 15.0));
        world.update(&effect, 0.1).unwrap();
        assert!(world.particles[0].position.x > 1.0);
        assert_eq!(world.wormhole_stats(&pair.id).unwrap().a_to_b, 1);
        world.clear();
        assert!(world.wormhole_stats(&pair.id).is_none());
    }

    #[test]
    fn newly_spawned_particles_can_cross_during_their_first_update() {
        let mut effect = EffectAsset::default();
        let emitter = &mut effect.emitters[0];
        emitter.modules.retain(|module| module.id != "gravity");
        for module in &mut emitter.modules {
            if module.id == "spawn_rate" {
                module.parameters.insert("rate".into(), 10.0);
            } else if module.id == "initialize_particle" {
                module.parameters.extend([
                    ("speed".into(), 20.0),
                    ("direction_x".into(), 1.0),
                    ("direction_y".into(), 0.0),
                    ("direction_z".into(), 0.0),
                    ("cone_angle".into(), 0.0),
                ]);
            }
        }
        let mut pair = WormholePair {
            direction: WormholeDirection::AToB,
            velocity: WormholeVelocity::Random,
            rate: 10.0,
            ..WormholePair::default()
        };
        pair.a.position = [1.0, 0.0, 0.0];
        pair.a.radius = 0.5;
        pair.b.position = [5.0, 0.0, 0.0];
        emitter.wormholes.push(pair);
        let mut world = crate::CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.1).unwrap();
        assert_eq!(world.particles.len(), 1);
        assert!((world.particles[0].position.x - 6.0).abs() < 0.001);
        assert!((world.particles[0].velocity.length() - 18.0).abs() < 0.0001);
    }

    #[test]
    fn transformed_mesh_maps_local_position_and_reports_missing_mesh_before_update() {
        let mesh = ObjMesh::from_obj_str("v -1 -1 0\nv 1 -1 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules.clear();
        let mut pair = WormholePair {
            direction: WormholeDirection::AToB,
            rate: 100.0,
            ..WormholePair::default()
        };
        pair.a.shape = WormholeShape::Mesh;
        pair.a.mesh_path = Some("plane.obj".into());
        pair.a.position = [0.0; 3];
        pair.a.rotation_degrees = [0.0, 90.0, 0.0];
        pair.b.position = [10.0, 0.0, 0.0];
        pair.b.scale = [2.0; 3];
        effect.emitters[0].wormholes.push(pair);
        let mut world = crate::CpuParticleWorld::new(1);
        world.particles.push(particle(Vec3::X, -Vec3::X * 20.0));
        let before = world.particles.clone();
        assert!(world.update(&effect, 0.1).is_err());
        assert_eq!(world.particles, before);
        world.set_wormhole_meshes(HashMap::from([("plane.obj".into(), mesh)]));
        world.update(&effect, 0.1).unwrap();
        assert!((world.particles[0].position - Vec3::new(10.0, 0.0, -2.0)).length() < 0.001);
        assert_eq!(world.particles[0].velocity, -Vec3::X * 18.0);
    }
}
