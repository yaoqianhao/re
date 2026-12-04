use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use glam::Mat4;
use particle_core::{EffectAsset, EmitterTrack, UserParameter, WormholeShape};
use particle_runtime::{CpuParticleWorld, GpuEmitterSchedule};
use r3e_core::{NodeId, Scene};
use r3e_render::ParticleSprite;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ParticleInstanceId(u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParticleBackend {
    #[default]
    Cpu,
    Wgpu,
}

struct Instance {
    effect: Arc<EffectAsset>,
    world: CpuParticleWorld,
    node: Option<(NodeId, String)>,
    transform: Mat4,
    paused: bool,
    backend: ParticleBackend,
    generation: u64,
    gpu_step: Option<f32>,
    gpu_failed: bool,
}

#[derive(Default)]
pub struct ParticleSystem {
    instances: BTreeMap<ParticleInstanceId, Instance>,
    next_id: u64,
}

impl ParticleSystem {
    pub fn spawn(
        &mut self,
        path: &Path,
        scene: &Scene,
        node: Option<NodeId>,
        transform: Mat4,
    ) -> Result<ParticleInstanceId, String> {
        self.spawn_with_backend(path, scene, node, transform, ParticleBackend::Cpu)
    }

    pub fn spawn_with_backend(
        &mut self,
        path: &Path,
        scene: &Scene,
        node: Option<NodeId>,
        transform: Mat4,
        backend: ParticleBackend,
    ) -> Result<ParticleInstanceId, String> {
        let effect = particle_core::load_effect(path)
            .map_err(|error| format!("cannot load particle effect {}: {error}", path.display()))?;
        self.spawn_effect_with_backend(effect, scene, node, transform, backend)
            .map_err(|error| {
                format!(
                    "cannot instantiate particle effect {}: {error}",
                    path.display()
                )
            })
    }

    pub fn spawn_effect(
        &mut self,
        effect: EffectAsset,
        scene: &Scene,
        node: Option<NodeId>,
        transform: Mat4,
    ) -> Result<ParticleInstanceId, String> {
        self.spawn_effect_with_backend(effect, scene, node, transform, ParticleBackend::Cpu)
    }

    pub fn spawn_effect_with_backend(
        &mut self,
        mut effect: EffectAsset,
        scene: &Scene,
        node: Option<NodeId>,
        transform: Mat4,
        backend: ParticleBackend,
    ) -> Result<ParticleInstanceId, String> {
        particle_core::validate_effect(&effect).map_err(|error| error.to_string())?;
        if backend == ParticleBackend::Wgpu {
            for emitter in &mut effect.emitters {
                emitter.track = EmitterTrack::Gpu;
            }
            particle_runtime::gpu::wgpu_backend::validate_effect(&effect)?;
        }
        if effect
            .user_params
            .get("Intensity")
            .is_some_and(|parameter| !parameter.default.is_finite())
        {
            return Err("particle Intensity must be finite".into());
        }
        if !transform.is_finite() {
            return Err("particle transform must be finite".into());
        }
        let node = node
            .map(|id| {
                scene
                    .get(id)
                    .map(|node| (id, node.name.clone()))
                    .ok_or_else(|| format!("particle attachment node {id} does not exist"))
            })
            .transpose()?;
        for emitter in &effect.emitters {
            if emitter
                .modules
                .iter()
                .any(|module| module.enabled && module.id == "emitter_state")
            {
                return Err(format!(
                    "emitter_state is not implemented for emitter '{}'",
                    emitter.name
                ));
            }
            if emitter.source.is_mesh() {
                return Err(format!(
                    "mesh source is not supported for emitter '{}'",
                    emitter.name
                ));
            }
            if emitter
                .renderers
                .iter()
                .any(|r| r.enabled && r.kind != "sprite")
            {
                return Err(format!(
                    "only sprite renderers are supported for emitter '{}'",
                    emitter.name
                ));
            }
            if emitter.obstacles.iter().any(|o| o.enabled) {
                return Err(format!(
                    "obstacles are not implemented for emitter '{}'",
                    emitter.name
                ));
            }
            if emitter.max_frame_contacts != particle_core::DEFAULT_MAX_FRAME_CONTACTS
                && emitter.max_frame_contacts != particle_core::UNLIMITED_FRAME_CONTACTS
            {
                return Err(format!(
                    "custom frame contact limits are not implemented for emitter '{}'",
                    emitter.name
                ));
            }
            if emitter.wormholes.iter().any(|w| {
                w.enabled && (w.a.shape == WormholeShape::Mesh || w.b.shape == WormholeShape::Mesh)
            }) {
                return Err(format!(
                    "mesh wormholes are not supported for emitter '{}'",
                    emitter.name
                ));
            }
        }
        let next = self
            .next_id
            .checked_add(1)
            .ok_or("particle instance IDs exhausted")?;
        let id = ParticleInstanceId(next);
        self.next_id = next;
        self.instances.insert(
            id,
            Instance {
                world: CpuParticleWorld::new(effect.seed),
                effect: Arc::new(effect),
                node,
                transform,
                paused: false,
                backend,
                generation: 0,
                gpu_step: None,
                gpu_failed: false,
            },
        );
        Ok(id)
    }

    pub fn set_paused(&mut self, id: ParticleInstanceId, paused: bool) -> Result<(), String> {
        let instance = self
            .instances
            .get_mut(&id)
            .ok_or("unknown particle instance")?;
        if !paused && instance.gpu_failed {
            return Err("GPU particle instance failed; stop it before restarting".into());
        }
        instance.paused = paused;
        Ok(())
    }

    pub fn set_transform(&mut self, id: ParticleInstanceId, transform: Mat4) -> Result<(), String> {
        if !transform.is_finite() {
            return Err("particle transform must be finite".into());
        }
        self.instances
            .get_mut(&id)
            .ok_or("unknown particle instance")?
            .transform = transform;
        Ok(())
    }

    pub fn intensity(&self, id: ParticleInstanceId) -> Result<f32, String> {
        let instance = self.instances.get(&id).ok_or("unknown particle instance")?;
        Ok(instance
            .effect
            .user_params
            .get("Intensity")
            .map_or(1.0, |parameter| parameter.default.clamp(0.0, 3.0)))
    }

    pub fn set_intensity(&mut self, id: ParticleInstanceId, value: f32) -> Result<(), String> {
        let instance = self
            .instances
            .get_mut(&id)
            .ok_or("unknown particle instance")?;
        if !value.is_finite() || !(0.0..=3.0).contains(&value) {
            return Err("particle Intensity must be finite and between 0 and 3".into());
        }
        Arc::make_mut(&mut instance.effect)
            .user_params
            .entry("Intensity".into())
            .or_insert_with(UserParameter::default)
            .default = value;
        Ok(())
    }

    pub fn stop(&mut self, id: ParticleInstanceId) -> Result<(), String> {
        let instance = self
            .instances
            .get_mut(&id)
            .ok_or("unknown particle instance")?;
        instance.generation = instance
            .generation
            .checked_add(1)
            .ok_or("particle instance generation exhausted")?;
        instance.world.clear();
        instance.paused = true;
        instance.gpu_step = None;
        instance.gpu_failed = false;
        Ok(())
    }

    pub fn destroy(&mut self, id: ParticleInstanceId) -> Result<(), String> {
        self.instances
            .remove(&id)
            .ok_or("unknown particle instance")?;
        Ok(())
    }

    /// 当前实例数量（脚本按序号寻址的合法范围上界）。
    pub fn len(&self) -> usize {
        self.instances.len()
    }

    /// 按序号（创建顺序，0 基）取内部实例 id。
    pub fn id_at(&self, index: u32) -> Option<ParticleInstanceId> {
        self.instances
            .keys()
            .nth(usize::try_from(index).ok()?)
            .copied()
    }

    /// 内部实例 id → 序号（创建顺序）；未知 id 返回 `None`。
    pub fn index_of(&self, id: ParticleInstanceId) -> Option<u32> {
        u32::try_from(self.instances.keys().position(|key| *key == id)?).ok()
    }

    pub(crate) fn remove_attached(&mut self) -> usize {
        let before = self.instances.len();
        self.instances.retain(|_, instance| instance.node.is_none());
        before - self.instances.len()
    }

    pub fn alive_count(&self, id: ParticleInstanceId) -> Result<usize, String> {
        let instance = self.instances.get(&id).ok_or("unknown particle instance")?;
        if instance.backend == ParticleBackend::Wgpu {
            return Err("GPU particle counts are not available without readback".into());
        }
        Ok(instance.world.alive_count())
    }

    pub fn update(&mut self, scene: &Scene, dt: f32) -> Vec<String> {
        let mut errors = Vec::new();
        for (id, instance) in &mut self.instances {
            if instance.paused {
                continue;
            }
            if instance.node.as_ref().is_some_and(|(id, name)| {
                scene
                    .get(*id)
                    .is_none_or(|node| node.name != *name || !node.world.is_finite())
            }) {
                instance.paused = true;
                errors.push(format!("particle instance {id:?}: attachment node is missing, replaced, or has an invalid transform"));
                continue;
            }
            if !dt.is_finite() || dt < 0.0 {
                instance.paused = true;
                errors.push(format!("particle instance {id:?}: invalid time step {dt}"));
                continue;
            }
            let result = if instance.backend == ParticleBackend::Wgpu {
                if instance.gpu_step.is_some() {
                    instance.paused = true;
                    errors.push(format!(
                        "particle instance {id:?}: previous GPU step has not been submitted"
                    ));
                    continue;
                }
                instance
                    .world
                    .update_with_gpu_tracks(&instance.effect, dt, &[])
            } else {
                instance.world.update(&instance.effect, dt)
            };
            if let Err(error) = result {
                instance.paused = true;
                errors.push(format!("particle instance {id:?}: {error}"));
            } else if instance.backend == ParticleBackend::Wgpu {
                instance.gpu_step = Some(dt);
            }
        }
        errors
    }

    pub fn sprites(&self, scene: &Scene) -> Vec<ParticleSprite> {
        let mut sprites = Vec::new();
        for instance in self.instances.values() {
            if instance.backend == ParticleBackend::Wgpu {
                continue;
            }
            let transform = match &instance.node {
                Some((id, name)) => match scene.get(*id) {
                    Some(node) if node.name == *name && node.world.is_finite() => {
                        node.world * instance.transform
                    }
                    None => continue,
                    Some(_) => continue,
                },
                None => instance.transform,
            };
            let scale = transform
                .x_axis
                .truncate()
                .length()
                .max(transform.y_axis.truncate().length())
                .max(transform.z_axis.truncate().length());
            for particle in instance.world.particles.iter().filter(|p| p.alive) {
                let emitter = &instance.effect.emitters[particle.emitter_index];
                for renderer in emitter
                    .renderers
                    .iter()
                    .filter(|r| r.enabled && r.kind == "sprite")
                {
                    sprites.push(ParticleSprite {
                        position: transform.transform_point3(particle.position).to_array(),
                        size: particle.size * renderer.size_multiplier * scale,
                        color: particle.color.to_array(),
                    });
                }
            }
        }
        sprites
    }

    pub(crate) fn gpu_frames(
        &mut self,
        scene: &Scene,
    ) -> Vec<r3e_render::gpu_particle::GpuParticleFrame> {
        self.instances
            .iter_mut()
            .filter_map(|(id, instance)| {
                if instance.backend != ParticleBackend::Wgpu || instance.gpu_failed {
                    return None;
                }
                let node_transform = match &instance.node {
                    Some((node_id, name)) => scene
                        .get(*node_id)
                        .filter(|node| node.name == *name && node.world.is_finite())
                        .map(|node| node.world),
                    None => Some(Mat4::IDENTITY),
                };
                let schedules = if instance.world.gpu_emitter_schedules.len()
                    == instance.effect.emitters.len()
                {
                    instance.world.gpu_emitter_schedules.clone()
                } else {
                    (0..instance.effect.emitters.len())
                        .map(|emitter_index| GpuEmitterSchedule {
                            emitter_index,
                            rate: 0.0,
                            burst_count: 0,
                        })
                        .collect()
                };
                Some(r3e_render::gpu_particle::GpuParticleFrame {
                    id: id.0,
                    generation: instance.generation,
                    effect: Arc::clone(&instance.effect),
                    schedules,
                    dt: instance.gpu_step.take(),
                    transform: node_transform.unwrap_or(Mat4::IDENTITY) * instance.transform,
                    visible: node_transform.is_some(),
                })
            })
            .collect()
    }

    pub(crate) fn report_gpu_error(&mut self, id: u64, error: &str) {
        if let Some(instance) = self.instances.get_mut(&ParticleInstanceId(id)) {
            instance.paused = true;
            instance.gpu_failed = true;
        }
        log::error!("GPU particle instance {id}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;
    use particle_core::{EmitterAsset, EmitterTrack, ModuleAsset, ModuleStage};
    use std::path::PathBuf;

    struct EffectFile(PathBuf);

    impl EffectFile {
        fn save(effect: &EffectAsset) -> Self {
            // Scratch dir under the cargo target directory: the system Temp
            // folder can be restricted for the GNU-linked test executables on
            // this machine (os error 5 on create/write), while the target
            // directory is always writable and cleaned by `cargo clean`.
            // CARGO_TARGET_TMPDIR is only set for integration tests, so fall
            // back to the manifest-relative target path for lib tests.
            let base = std::env::var("CARGO_TARGET_TMPDIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"))
                .join("r3e-test-tmp");
            std::fs::create_dir_all(&base).expect("create target scratch dir");
            let directory = base.join(format!(
                "r3e-particle-{}-{}",
                std::process::id(),
                effect.emitters[0].id
            ));
            std::fs::create_dir(&directory)
                .unwrap_or_else(|error| panic!("cannot create {}: {error}", directory.display()));
            let path = directory.join("effect.ron");
            particle_core::save_effect(&path, effect).unwrap();
            Self(path)
        }
    }

    impl Drop for EffectFile {
        fn drop(&mut self) {
            if let Err(error) = std::fs::remove_file(&self.0) {
                eprintln!("could not remove test effect {}: {error}", self.0.display());
            }
            if let Some(directory) = self.0.parent() {
                if let Err(error) = std::fs::remove_dir(directory) {
                    eprintln!(
                        "could not remove test directory {}: {error}",
                        directory.display()
                    );
                }
            }
        }
    }

    #[test]
    fn editor_export_loads_and_runs_multiple_emitters() {
        let mut effect = EffectAsset::default();
        let mut cpu_emitter = EmitterAsset::default();
        cpu_emitter.track = EmitterTrack::Cpu;
        cpu_emitter.initial_color = [0.2, 0.4, 0.6, 1.0];
        effect.emitters.push(cpu_emitter);
        for emitter in &mut effect.emitters {
            emitter.modules[0].parameters.insert("rate".into(), 10.0);
            emitter.modules[1].parameters.insert("speed".into(), 0.0);
        }
        effect.emitters[0].modules.push(ModuleAsset {
            id: "size_over_life".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: Default::default(),
            curve: Some("life_fade".into()),
            color_gradient: None,
            curve_is_absolute: true,
            force_region: None,
        });
        effect.emitters[0].renderers[0].size_multiplier = 2.0;
        let file = EffectFile::save(&effect);

        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let id = particles
            .spawn(&file.0, &scene, None, Mat4::from_translation(Vec3::X))
            .unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(id).unwrap(), 2);
        let sprites = particles.sprites(&scene);
        assert_eq!(sprites.len(), 2);
        assert!((sprites[0].position[0] - 1.0).abs() < 1e-5);
        assert!((sprites[0].size - 1.9).abs() < 1e-5);
        assert!((sprites[1].color[0] - 0.2).abs() < 1e-5);
    }

    #[test]
    fn editor_export_reports_unsupported_features_and_file_errors() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules.push(ModuleAsset {
            id: "size_over_life".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: Default::default(),
            curve: Some("life_fade".into()),
            color_gradient: None,
            curve_is_absolute: true,
            force_region: None,
        });
        effect.emitters[0].modules.push(ModuleAsset {
            id: "emitter_state".into(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: Default::default(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        let file = EffectFile::save(&effect);
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let error = particles
            .spawn(&file.0, &scene, None, Mat4::IDENTITY)
            .unwrap_err();
        assert!(error.contains("emitter_state"));
        assert!(error.contains(&file.0.display().to_string()));
        assert!(particles.instances.is_empty());

        effect.emitters[0].modules.last_mut().unwrap().enabled = false;
        particle_core::save_effect(&file.0, &effect).unwrap();
        let id = particles
            .spawn(&file.0, &scene, None, Mat4::IDENTITY)
            .unwrap();
        particles.destroy(id).unwrap();

        let text = std::fs::read_to_string(&file.0).unwrap();
        assert!(text.contains("\"life_fade\":"));
        let text = text.replacen("\"life_fade\":", "\"removed_curve\":", 1);
        std::fs::write(&file.0, text).unwrap();
        let error = particles
            .spawn(&file.0, &scene, None, Mat4::IDENTITY)
            .unwrap_err();
        assert!(error.contains("unknown curve 'life_fade'"));
        assert!(error.contains(&file.0.display().to_string()));
        assert!(particles.instances.is_empty());

        std::fs::write(&file.0, "not a valid RON effect").unwrap();
        let error = particles
            .spawn(&file.0, &scene, None, Mat4::IDENTITY)
            .unwrap_err();
        assert!(error.contains(&file.0.display().to_string()));
        assert!(particles.instances.is_empty());
    }

    #[test]
    fn instances_advance_pause_transform_and_destroy() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let mut effect = EffectAsset::default();
        effect.emitters[0]
            .modules
            .iter_mut()
            .find(|m| m.id == "spawn_rate")
            .unwrap()
            .parameters
            .insert("rate".into(), 10.0);
        let id = particles
            .spawn_effect(effect, &scene, None, Mat4::from_translation(Vec3::X))
            .unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(id).unwrap(), 1);
        let before = particles.sprites(&scene);
        assert_eq!(before.len(), 1);
        assert!(before[0].position[0] > 0.9);
        particles.set_paused(id, true).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.sprites(&scene), before);
        particles
            .set_transform(id, Mat4::from_translation(Vec3::X * 2.0))
            .unwrap();
        assert!(
            (particles.sprites(&scene)[0].position[0] - before[0].position[0] - 1.0).abs() < 1e-5
        );
        particles.stop(id).unwrap();
        assert_eq!(particles.alive_count(id).unwrap(), 0);
        particles.set_paused(id, false).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(id).unwrap(), 1);
        particles.destroy(id).unwrap();
        assert!(particles.sprites(&scene).is_empty());
        assert!(particles.alive_count(id).is_err());
    }

    #[test]
    fn intensity_is_independent_per_instance_and_controls_emission() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules[0]
            .parameters
            .insert("rate".into(), 10.0);
        let first = particles
            .spawn_effect(effect.clone(), &scene, None, Mat4::IDENTITY)
            .unwrap();
        let second = particles
            .spawn_effect(effect, &scene, None, Mat4::IDENTITY)
            .unwrap();

        particles.set_intensity(first, 0.0).unwrap();
        particles.set_intensity(second, 2.0).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(first).unwrap(), 0);
        assert_eq!(particles.alive_count(second).unwrap(), 2);

        particles.set_intensity(first, 1.0).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(first).unwrap(), 1);
        assert_eq!(particles.alive_count(second).unwrap(), 4);
        assert_eq!(particles.intensity(second).unwrap(), 2.0);
        particles.stop(first).unwrap();
        particles.set_paused(first, false).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(first).unwrap(), 1);
    }

    #[test]
    fn intensity_rejects_invalid_values_without_changing_instance() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let mut effect = EffectAsset::default();
        effect.user_params.remove("Intensity");
        let id = particles
            .spawn_effect(effect, &scene, None, Mat4::IDENTITY)
            .unwrap();
        assert_eq!(particles.intensity(id).unwrap(), 1.0);
        for value in [f32::NAN, f32::INFINITY, -0.1, 3.1] {
            assert!(particles.set_intensity(id, value).is_err());
            assert_eq!(particles.intensity(id).unwrap(), 1.0);
        }
        particles.set_intensity(id, 3.0).unwrap();
        assert_eq!(particles.intensity(id).unwrap(), 3.0);
        particles.destroy(id).unwrap();
        assert!(particles.set_intensity(id, 1.0).is_err());
        assert!(particles.intensity(id).is_err());

        let mut invalid = EffectAsset::default();
        invalid.user_params.get_mut("Intensity").unwrap().default = f32::NAN;
        assert!(particles
            .spawn_effect(invalid, &scene, None, Mat4::IDENTITY)
            .unwrap_err()
            .contains("Intensity"));
    }

    #[test]
    fn intensity_does_not_change_one_shot_bursts() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules.push(ModuleAsset {
            id: "spawn_burst".into(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: [("count".into(), 3.0)].into(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        let id = particles
            .spawn_effect(effect, &scene, None, Mat4::IDENTITY)
            .unwrap();
        particles.set_intensity(id, 0.0).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(id).unwrap(), 3);
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(id).unwrap(), 3);
    }

    #[test]
    fn gpu_backend_uses_all_tracks_and_preserves_instance_lifecycle() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let mut effect = EffectAsset::default();
        let mut second = EmitterAsset::default();
        second.track = EmitterTrack::Cpu;
        effect.emitters.push(second);
        let id = particles
            .spawn_effect_with_backend(effect, &scene, None, Mat4::IDENTITY, ParticleBackend::Wgpu)
            .unwrap();
        assert!(particles.alive_count(id).unwrap_err().contains("GPU"));
        let initial = particles.gpu_frames(&scene);
        assert!(initial[0]
            .effect
            .emitters
            .iter()
            .all(|e| e.track == EmitterTrack::Gpu));
        assert!(initial[0].dt.is_none());
        assert_eq!(initial[0].schedules.len(), 2);
        particles.set_intensity(id, 2.0).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        let frame = particles.gpu_frames(&scene);
        assert_eq!(frame[0].dt, Some(0.1));
        assert_eq!(frame[0].schedules[0].rate, 300.0);
        assert_eq!(frame[0].schedules[1].rate, 300.0);
        particles.set_paused(id, true).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert!(particles.gpu_frames(&scene)[0].dt.is_none());
        particles.stop(id).unwrap();
        assert_eq!(particles.gpu_frames(&scene)[0].generation, 1);
        particles.set_paused(id, false).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.gpu_frames(&scene)[0].dt, Some(0.1));
        particles.report_gpu_error(id.0, "test failure");
        assert!(particles.gpu_frames(&scene).is_empty());
        assert!(particles.set_paused(id, false).is_err());
        particles.stop(id).unwrap();
        particles.set_paused(id, false).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.gpu_frames(&scene)[0].generation, 2);
        particles.destroy(id).unwrap();
        assert!(particles.gpu_frames(&scene).is_empty());
    }

    #[test]
    fn gpu_backend_rejects_unsupported_collision_without_affecting_cpu() {
        let scene = Scene::default();
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules.push(ModuleAsset {
            id: "collision".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: Default::default(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        let mut particles = ParticleSystem::default();
        assert!(particles
            .spawn_effect(effect.clone(), &scene, None, Mat4::IDENTITY)
            .is_ok());
        let error = particles
            .spawn_effect_with_backend(effect, &scene, None, Mat4::IDENTITY, ParticleBackend::Wgpu)
            .unwrap_err();
        assert!(error.contains("collision"));
    }

    #[test]
    fn rejects_missing_attachment_and_mesh_source() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        assert!(particles
            .spawn_effect(
                EffectAsset::default(),
                &scene,
                Some(u64::MAX),
                Mat4::IDENTITY
            )
            .is_err());
        let mut effect = EffectAsset::default();
        effect.emitters[0].source.mesh_path = Some("missing.obj".into());
        assert!(particles
            .spawn_effect(effect, &scene, None, Mat4::IDENTITY)
            .is_err());
    }

    #[test]
    fn attached_particles_follow_node_and_report_removal() {
        let mut scene = Scene::default();
        let node = scene
            .spawn(r3e_core::ObjectDesc {
                name: "emitter".into(),
                position: Some([5.0, 0.0, 0.0]),
                ..Default::default()
            })
            .unwrap();
        scene.update_world_transforms();
        let mut effect = EffectAsset::default();
        effect.emitters[0]
            .modules
            .iter_mut()
            .find(|m| m.id == "spawn_rate")
            .unwrap()
            .parameters
            .insert("rate".into(), 10.0);
        let mut particles = ParticleSystem::default();
        let id = particles
            .spawn_effect(effect, &scene, Some(node), Mat4::IDENTITY)
            .unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        let before = particles.sprites(&scene)[0].position;
        scene.get_mut(node).unwrap().transform.position.x += 3.0;
        scene.update_world_transforms();
        let after = particles.sprites(&scene)[0].position;
        assert!((after[0] - before[0] - 3.0).abs() < 1e-5);
        scene.despawn_id(node);
        assert_eq!(particles.update(&scene, 0.1).len(), 1);
        assert!(particles.sprites(&scene).is_empty());
        assert_eq!(particles.alive_count(id).unwrap(), 1);
    }
}
