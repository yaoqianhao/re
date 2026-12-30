use std::collections::{HashMap, HashSet, VecDeque};
use std::io;

use glam::{Vec3, Vec4};
use particle_core::{BeamEndpoint, BeamGroup, BeamMode, EffectAsset, EmitterAsset, Particle};

use crate::burst::BurstEvent;

#[derive(Debug, Clone)]
struct Section {
    id: u64,
    count: u32,
    total: u32,
}

#[derive(Debug, Clone)]
struct Instance {
    born_at: f64,
    seed: u64,
    continuous: bool,
    duration: f32,
    sections: Vec<Section>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Topology {
    mode: BeamMode,
    points: u32,
    duration: f32,
    branch_min: u32,
    branch_max: u32,
    branch_points: u32,
}

impl From<&BeamGroup> for Topology {
    fn from(group: &BeamGroup) -> Self {
        Self {
            mode: group.mode,
            points: group.points,
            duration: group.duration,
            branch_min: group.branch_min,
            branch_max: group.branch_max,
            branch_points: group.branch_points,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct BeamWorld {
    instances: HashMap<(String, String), VecDeque<Instance>>,
    topology: HashMap<(String, String), Topology>,
    clocks: HashMap<String, f64>,
    pub(crate) inputs: HashMap<String, Vec3>,
    dropped: HashMap<String, u64>,
}

impl BeamWorld {
    pub(crate) fn set_input(&mut self, name: &str, value: Vec3) -> io::Result<()> {
        if name.trim().is_empty() || !value.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Beam input",
            ));
        }
        self.inputs.insert(name.to_owned(), value);
        Ok(())
    }

    pub(crate) fn validate(&self, emitter: &EmitterAsset) -> io::Result<()> {
        particle_core::validate_beam_groups(emitter)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        for group in emitter.beam_groups.iter().filter(|group| group.enabled) {
            self.endpoints(group)?;
            if self
                .topology
                .get(&(emitter.id.clone(), group.id.clone()))
                .is_some_and(|topology| *topology != Topology::from(group))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "clear Beam preview after changing topology or duration",
                ));
            }
        }
        if self.used(&emitter.id) > emitter.capacity as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "clear Beam preview after reducing capacity",
            ));
        }
        Ok(())
    }

    fn endpoint(&self, endpoint: &BeamEndpoint) -> io::Result<Vec3> {
        let value = match &endpoint.binding {
            Some(name) => *self.inputs.get(name).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("missing Beam input '{name}'"),
                )
            })?,
            None => Vec3::from_array(endpoint.position),
        };
        let result = value + Vec3::from_array(endpoint.offset);
        if !result.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "non-finite Beam endpoint",
            ));
        }
        Ok(result)
    }

    fn endpoints(&self, group: &BeamGroup) -> io::Result<(Vec3, Vec3)> {
        let start = self.endpoint(&group.start)?;
        let end = self.endpoint(&group.end)?;
        let delta = end - start;
        if !delta.is_finite() || !delta.length_squared().is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Beam endpoint separation is non-finite",
            ));
        }
        if delta.length_squared() <= 1.0e-12 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Beam endpoints coincide",
            ));
        }
        Ok((start, end))
    }

    pub(crate) fn particle_groups(&self) -> HashSet<u64> {
        self.instances
            .values()
            .flatten()
            .flat_map(|instance| instance.sections.iter().map(|section| section.id))
            .collect()
    }

    pub(crate) fn clear(&mut self) {
        self.instances.clear();
        self.topology.clear();
        self.clocks.clear();
        self.dropped.clear();
    }

    pub(crate) fn dropped(&self, emitter_id: &str) -> u64 {
        self.dropped.get(emitter_id).copied().unwrap_or(0)
    }

    pub(crate) fn prune(&mut self, effect: &EffectAsset) {
        self.instances.retain(|(emitter_id, group_id), _| {
            effect.emitters.iter().any(|emitter| {
                &emitter.id == emitter_id
                    && emitter
                        .beam_groups
                        .iter()
                        .any(|group| group.enabled && &group.id == group_id)
            })
        });
        self.dropped
            .retain(|id, _| effect.emitters.iter().any(|emitter| &emitter.id == id));
        self.topology
            .retain(|key, _| self.instances.contains_key(key));
        self.clocks
            .retain(|id, _| effect.emitters.iter().any(|emitter| &emitter.id == id));
    }

    pub(crate) fn update(
        &mut self,
        emitter: &EmitterAsset,
        emitter_index: usize,
        dt: f32,
        events: &[BurstEvent],
        seed: u64,
        next_group: &mut u64,
    ) -> io::Result<(Vec<Particle>, usize)> {
        self.instances.retain(|(emitter_id, group_id), _| {
            emitter_id != &emitter.id
                || emitter
                    .beam_groups
                    .iter()
                    .any(|group| group.enabled && &group.id == group_id)
        });
        for group in emitter.beam_groups.iter().filter(|group| group.enabled) {
            let key = (emitter.id.clone(), group.id.clone());
            self.instances.entry(key.clone()).or_default();
            self.topology
                .entry(key)
                .or_insert_with(|| Topology::from(group));
        }
        let frame_start = self.clocks.get(&emitter.id).copied().unwrap_or(0.0);
        let frame_end = frame_start + f64::from(dt);
        let mut used = self.used(&emitter.id);
        let mut emitted = 0;
        for group in emitter
            .beam_groups
            .iter()
            .filter(|group| group.enabled && group.mode == BeamMode::Continuous)
        {
            let key = (emitter.id.clone(), group.id.clone());
            if self.instances[&key].is_empty() {
                let available = (emitter.capacity as usize).saturating_sub(used);
                let (instance, dropped) = make_instance(
                    group,
                    seed_for(seed, &emitter.id, &group.id, 0),
                    true,
                    frame_start,
                    available,
                    next_group,
                )?;
                self.record_dropped(&emitter.id, dropped)?;
                if let Some(instance) = instance {
                    emitted += instance.point_count();
                    used += instance.point_count();
                    self.instances
                        .get_mut(&key)
                        .expect("group was inserted")
                        .push_back(instance);
                }
            }
        }
        let mut events = events.to_vec();
        events.sort_by(|a, b| {
            a.offset
                .total_cmp(&b.offset)
                .then(a.module_index.cmp(&b.module_index))
                .then(a.ordinal.cmp(&b.ordinal))
        });
        for event in &events {
            let offset = event.offset.min(f64::from(dt));
            let now = frame_start + offset;
            used -= self.expire(&emitter.id, now);
            for group in emitter
                .beam_groups
                .iter()
                .filter(|group| group.enabled && group.mode == BeamMode::Pulse)
            {
                let available = (emitter.capacity as usize).saturating_sub(used);
                let instance_seed = seed_for(
                    seed,
                    &emitter.id,
                    &group.id,
                    event.ordinal ^ (event.module_index as u64).rotate_left(32),
                );
                let (instance, dropped) =
                    make_instance(group, instance_seed, false, now, available, next_group)?;
                self.record_dropped(&emitter.id, dropped)?;
                if let Some(instance) = instance {
                    emitted += instance.point_count();
                    used += instance.point_count();
                    self.instances
                        .get_mut(&(emitter.id.clone(), group.id.clone()))
                        .expect("group was inserted")
                        .push_back(instance);
                }
            }
        }
        self.expire(&emitter.id, frame_end);
        self.clocks.insert(emitter.id.clone(), frame_end);
        let mut particles = Vec::new();
        for group in emitter.beam_groups.iter().filter(|group| group.enabled) {
            let (start, end) = self.endpoints(group)?;
            for instance in &self.instances[&(emitter.id.clone(), group.id.clone())] {
                append_instance(
                    &mut particles,
                    group,
                    instance,
                    emitter,
                    emitter_index,
                    start,
                    end,
                    frame_end - instance.born_at,
                );
            }
        }
        if particles
            .iter()
            .any(|particle| !particle.position.is_finite() || !particle.size.is_finite())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Beam geometry is non-finite",
            ));
        }
        Ok((particles, emitted))
    }

    fn used(&self, emitter_id: &str) -> usize {
        self.instances
            .iter()
            .filter(|((id, _), _)| id == emitter_id)
            .flat_map(|(_, instances)| instances)
            .flat_map(|instance| &instance.sections)
            .map(|section| section.count as usize)
            .sum()
    }

    fn record_dropped(&mut self, emitter_id: &str, count: u64) -> io::Result<()> {
        let total = self.dropped.entry(emitter_id.to_owned()).or_default();
        *total = total.checked_add(count).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Beam dropped-point count overflow",
            )
        })?;
        Ok(())
    }

    fn expire(&mut self, emitter_id: &str, now: f64) -> usize {
        let mut freed = 0;
        for ((id, _), instances) in &mut self.instances {
            if id != emitter_id {
                continue;
            }
            while instances.front().is_some_and(|instance| {
                !instance.continuous && instance.born_at + f64::from(instance.duration) <= now
            }) {
                freed += instances
                    .pop_front()
                    .expect("front was checked")
                    .point_count();
            }
        }
        freed
    }
}

impl Instance {
    fn point_count(&self) -> usize {
        self.sections
            .iter()
            .map(|section| section.count as usize)
            .sum()
    }
}

fn make_instance(
    group: &BeamGroup,
    seed: u64,
    continuous: bool,
    born_at: f64,
    capacity: usize,
    next_group: &mut u64,
) -> io::Result<(Option<Instance>, u64)> {
    let branches =
        group.branch_min + (mix(seed) % u64::from(group.branch_max - group.branch_min + 1)) as u32;
    let mut remaining = capacity;
    let mut sections = Vec::new();
    let requested = u64::from(group.points) + u64::from(branches) * u64::from(group.branch_points);
    for total in std::iter::once(group.points)
        .chain(std::iter::repeat(group.branch_points).take(branches as usize))
    {
        let count = (total as usize).min(remaining) as u32;
        if count == 0 {
            break;
        }
        let id = *next_group;
        *next_group = id.checked_add(1).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Beam ribbon group ID exhausted",
            )
        })?;
        sections.push(Section { id, count, total });
        remaining -= count as usize;
    }
    let dropped = requested - (capacity - remaining) as u64;
    if sections.is_empty() {
        return Ok((None, dropped));
    }
    Ok((
        Some(Instance {
            born_at,
            seed,
            continuous,
            duration: group.duration,
            sections,
        }),
        dropped,
    ))
}

fn append_instance(
    particles: &mut Vec<Particle>,
    group: &BeamGroup,
    instance: &Instance,
    emitter: &EmitterAsset,
    emitter_index: usize,
    start: Vec3,
    end: Vec3,
    age: f64,
) {
    let axis = (end - start).normalize();
    let reference = if axis.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    let right = axis.cross(reference).normalize();
    let up = right.cross(axis).normalize();
    let phase = (mix(instance.seed) >> 40) as f32 / (1_u32 << 24) as f32 * std::f32::consts::TAU
        + age as f32 * group.animation_speed;
    let main = |t: f32| {
        if t <= 0.0 {
            return start;
        }
        if t >= 1.0 {
            return end;
        }
        let envelope = (std::f32::consts::PI * t).sin();
        start.lerp(end, t)
            + right
                * ((t * group.frequency * std::f32::consts::TAU + phase).sin()
                    * group.jitter
                    * envelope)
    };
    for (index, section) in instance.sections.iter().enumerate() {
        let (from, to, width) = if index == 0 {
            (start, end, 1.0)
        } else {
            let random = mix(instance.seed ^ index as u64);
            let root = 0.15 + ((random >> 40) as f32 / (1_u32 << 24) as f32) * 0.7;
            let angle = ((mix(random) >> 40) as f32 / (1_u32 << 24) as f32) * std::f32::consts::TAU;
            let direction = (axis * 0.5 + right * angle.cos() + up * angle.sin()).normalize();
            let from = main(root);
            (
                from,
                from + direction * group.branch_length,
                group.branch_width,
            )
        };
        for point in 0..section.count {
            let t = point as f32 / (section.total - 1) as f32;
            let position = if index == 0 {
                main(t)
            } else if t <= 0.0 {
                from
            } else if t >= 1.0 {
                to
            } else {
                let envelope = (std::f32::consts::PI * t).sin();
                let phase = phase + index as f32 * 1.7;
                from.lerp(to, t)
                    + right
                        * ((t * group.frequency * std::f32::consts::TAU + phase).sin()
                            * group.jitter
                            * 0.5
                            * envelope)
            };
            particles.push(Particle {
                position,
                velocity: Vec3::ZERO,
                color: Vec4::from_array(emitter.initial_color),
                size: emitter.initial_size * width,
                age: age as f32,
                life: if instance.continuous {
                    f32::MAX
                } else {
                    instance.duration
                },
                alive: true,
                emitter_index,
                collision_count: 0,
                ribbon_group: section.id,
                random_seed: (section.id as u32 ^ point) & 0x00ff_ffff,
            });
        }
    }
}

fn seed_for(seed: u64, emitter: &str, group: &str, ordinal: u64) -> u64 {
    let mut hash = seed ^ 0xcbf2_9ce4_8422_2325;
    for byte in emitter.bytes().chain([0]).chain(group.bytes()) {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
    }
    mix(hash ^ ordinal)
}

fn mix(value: u64) -> u64 {
    let mut x = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;
    use particle_core::{BeamMode, EffectAsset, EmitterTrack, ModuleAsset, ModuleStage};
    use std::collections::BTreeMap;

    fn effect(mode: BeamMode) -> EffectAsset {
        let mut effect = EffectAsset::default();
        let emitter = &mut effect.emitters[0];
        emitter.track = EmitterTrack::Cpu;
        emitter.capacity = 32;
        emitter.modules.clear();
        emitter.renderers[0].kind = "ribbon".to_owned();
        let mut group = BeamGroup::default();
        group.mode = mode;
        group.points = 5;
        group.jitter = 0.0;
        group.branch_min = 2;
        group.branch_max = 2;
        group.branch_points = 3;
        group.duration = 0.4;
        emitter.beam_groups.push(group);
        if mode == BeamMode::Pulse {
            emitter.modules.push(ModuleAsset {
                id: "spawn_burst".to_owned(),
                enabled: true,
                stage: ModuleStage::EmitterUpdate,
                parameters: BTreeMap::from([
                    ("count".to_owned(), 1.0),
                    ("repeat_count".to_owned(), 0.0),
                    ("interval".to_owned(), 0.2),
                ]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            });
        }
        effect
    }

    #[test]
    fn continuous_beam_tracks_bound_target_and_preserves_branch_groups() {
        let mut effect = effect(BeamMode::Continuous);
        effect.emitters[0].beam_groups[0].end.binding = Some("target".to_owned());
        let mut world = crate::CpuParticleWorld::new(effect.seed);
        assert!(world
            .update(&effect, 0.1)
            .unwrap_err()
            .to_string()
            .contains("target"));
        world
            .set_beam_input("target", Vec3::new(4.0, 0.0, 0.0))
            .unwrap();
        world.update(&effect, 0.1).unwrap();
        assert_eq!(world.particles.len(), 11);
        assert_eq!(world.emitted_count, 11);
        assert_eq!(world.particles[4].position, Vec3::new(4.0, 0.0, 0.0));
        let groups: Vec<_> = world.particles.iter().map(|p| p.ribbon_group).collect();
        assert_eq!(groups[..5], [groups[0]; 5]);
        assert_eq!(groups[5..8], [groups[5]; 3]);
        assert_eq!(groups[8..], [groups[8]; 3]);
        assert_ne!(groups[0], groups[5]);
        assert_ne!(groups[5], groups[8]);
        world
            .set_beam_input("target", Vec3::new(2.0, 1.0, 0.0))
            .unwrap();
        world.update(&effect, 0.1).unwrap();
        assert_eq!(world.emitted_count, 0);
        assert_eq!(world.particles[4].position, Vec3::new(2.0, 1.0, 0.0));
        assert_eq!(
            groups,
            world
                .particles
                .iter()
                .map(|p| p.ribbon_group)
                .collect::<Vec<_>>()
        );
        world.remove_beam_input("target");
        assert!(world
            .update(&effect, 0.1)
            .unwrap_err()
            .to_string()
            .contains("target"));
        world
            .set_beam_input("target", Vec3::new(2.0, 1.0, 0.0))
            .unwrap();
        world.clear();
        world.update(&effect, 0.1).unwrap();
        assert_eq!(
            groups,
            world
                .particles
                .iter()
                .map(|p| p.ribbon_group)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn pulses_have_independent_instances_and_respect_capacity_and_time() {
        let mut effect = effect(BeamMode::Pulse);
        effect.emitters[0].capacity = 14;
        let mut world = crate::CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.21).unwrap();
        assert_eq!(world.particles.len(), 14);
        assert_eq!(world.beam_dropped_count(&effect.emitters[0].id), 8);
        let groups: Vec<_> = world.particles.iter().map(|p| p.ribbon_group).collect();
        assert_ne!(groups[0], groups[11]);
        assert!(groups[11..].iter().all(|id| *id == groups[11]));
        assert!((world.particles[0].age - 0.21).abs() < 0.0001);
        assert!((world.particles[11].age - 0.01).abs() < 0.0001);
        world.update(&effect, 0.2).unwrap();
        assert!(world.particles.len() <= 14);
        assert!(!world
            .particles
            .iter()
            .any(|particle| particle.ribbon_group == groups[0]));
    }

    #[test]
    fn beam_rejects_bad_endpoints_and_gpu_use() {
        let mut effect = effect(BeamMode::Continuous);
        effect.emitters[0].beam_groups[0].end.position =
            effect.emitters[0].beam_groups[0].start.position;
        let mut world = crate::CpuParticleWorld::new(effect.seed);
        assert!(world
            .update(&effect, 0.1)
            .unwrap_err()
            .to_string()
            .contains("coincide"));
        effect.emitters[0].beam_groups[0].end.position = [1.0, 0.0, 0.0];
        effect.emitters[0].track = EmitterTrack::Gpu;
        assert!(world
            .update_with_gpu_tracks(&effect, 0.1, &[])
            .unwrap_err()
            .to_string()
            .contains("GPU Beam"));
    }

    #[test]
    fn pulse_events_match_across_frame_splits_and_zero_probability() {
        let mut effect = effect(BeamMode::Pulse);
        effect.emitters[0].capacity = 100;
        effect.emitters[0].beam_groups[0].jitter = 0.2;
        let mut whole = crate::CpuParticleWorld::new(effect.seed);
        let mut split = crate::CpuParticleWorld::new(effect.seed);
        whole.update(&effect, 0.31).unwrap();
        split.update(&effect, 0.1).unwrap();
        split.update(&effect, 0.21).unwrap();
        assert_eq!(whole.particles.len(), split.particles.len());
        for (a, b) in whole.particles.iter().zip(&split.particles) {
            assert_eq!(a.ribbon_group, b.ribbon_group);
            assert!((a.age - b.age).abs() < 1.0e-5);
            assert!(a.position.distance(b.position) < 1.0e-5);
        }
        effect.emitters[0].modules[0]
            .parameters
            .insert("probability".to_owned(), 0.0);
        whole.clear();
        whole.update(&effect, 0.31).unwrap();
        assert!(whole.particles.is_empty());
    }

    #[test]
    fn beam_groups_on_multiple_emitters_keep_separate_capacity() {
        let mut effect = effect(BeamMode::Continuous);
        let mut other = effect.emitters[0].clone();
        other.id = "second".to_owned();
        other.capacity = 4;
        effect.emitters.push(other);
        let mut world = crate::CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.1).unwrap();
        assert_eq!(
            world
                .particles
                .iter()
                .filter(|p| p.emitter_index == 0)
                .count(),
            11
        );
        assert_eq!(
            world
                .particles
                .iter()
                .filter(|p| p.emitter_index == 1)
                .count(),
            4
        );
        let first = world.particles[0].ribbon_group;
        let second = world
            .particles
            .iter()
            .find(|p| p.emitter_index == 1)
            .unwrap()
            .ribbon_group;
        assert_ne!(first, second);
    }

    #[test]
    fn beam_groups_on_one_emitter_have_independent_paths() {
        let mut effect = effect(BeamMode::Continuous);
        let mut second = effect.emitters[0].beam_groups[0].clone();
        second.id = "second-group".to_owned();
        second.start.position[1] = 2.0;
        second.end.position[1] = 2.0;
        effect.emitters[0].beam_groups.push(second);
        let mut world = crate::CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.1).unwrap();
        assert_eq!(world.particles.len(), 22);
        assert_ne!(
            world.particles[0].ribbon_group,
            world.particles[11].ribbon_group
        );
        assert_eq!(world.particles[0].position.y, 0.0);
        assert_eq!(world.particles[11].position.y, 2.0);
    }

    #[test]
    fn topology_changes_and_capacity_reductions_require_clear() {
        let mut effect = effect(BeamMode::Continuous);
        let mut world = crate::CpuParticleWorld::new(effect.seed);
        world.update(&effect, 0.1).unwrap();
        effect.emitters[0].beam_groups[0].points = 6;
        assert!(world
            .update(&effect, 0.1)
            .unwrap_err()
            .to_string()
            .contains("clear Beam"));
        world.clear();
        world.update(&effect, 0.1).unwrap();
        effect.emitters[0].capacity = 2;
        assert!(world
            .update(&effect, 0.1)
            .unwrap_err()
            .to_string()
            .contains("capacity"));
        world.clear();
        world.update(&effect, 0.1).unwrap();
        assert_eq!(world.particles.len(), 2);
    }

    #[test]
    fn many_pulses_remain_bounded_by_capacity() {
        let mut effect = effect(BeamMode::Pulse);
        effect.emitters[0].capacity = 100;
        effect.emitters[0].beam_groups[0].duration = 10.0;
        effect.emitters[0].beam_groups[0].points = 2;
        effect.emitters[0].beam_groups[0].branch_min = 0;
        effect.emitters[0].beam_groups[0].branch_max = 0;
        effect.emitters[0].modules[0]
            .parameters
            .insert("interval".to_owned(), 0.001);
        let mut world = crate::CpuParticleWorld::new(effect.seed);
        world.update(&effect, 1.0).unwrap();
        assert_eq!(world.particles.len(), 100);
        assert!(world.beam_dropped_count(&effect.emitters[0].id) > 0);
    }
}
