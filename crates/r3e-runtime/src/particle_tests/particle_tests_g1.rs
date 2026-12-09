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

#[allow(clippy::field_reassign_with_default)] // 测试夹具逐字段构造非法/边界值，可读性优先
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
    let sprites = particles.sprites(&scene).0;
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
    let before = particles.sprites(&scene).0;
    assert_eq!(before.len(), 1);
    assert!(before[0].position[0] > 0.9);
    particles.set_paused(id, true).unwrap();
    assert!(particles.update(&scene, 0.1).is_empty());
    assert_eq!((particles.sprites(&scene).0), before);
    particles
        .set_transform(id, Mat4::from_translation(Vec3::X * 2.0))
        .unwrap();
    assert!(
        ((particles.sprites(&scene).0)[0].position[0] - before[0].position[0] - 1.0).abs() < 1e-5
    );
    particles.stop(id).unwrap();
    assert_eq!(particles.alive_count(id).unwrap(), 0);
    particles.set_paused(id, false).unwrap();
    assert!(particles.update(&scene, 0.1).is_empty());
    assert_eq!(particles.alive_count(id).unwrap(), 1);
    particles.destroy(id).unwrap();
    assert!((particles.sprites(&scene).0).is_empty());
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
fn dissolve_amount_runtime_channel_updates_next_gpu_frame() {
    let scene = Scene::default();
    let mut particles = ParticleSystem::default();
    let mut effect = EffectAsset::default();
    effect.emitters[0].renderers[0].sprite_material = Some(particle_core::MaterialAsset {
        dissolve_amount: 0.0,
        dissolve_edge: 0.2,
        ..Default::default()
    });
    let id = particles
        .spawn_effect_with_backend(effect, &scene, None, Mat4::IDENTITY, ParticleBackend::Wgpu)
        .unwrap();
    assert_eq!(particles.dissolve_amount(id).unwrap(), 0.0);

    particles.set_dissolve(id, 0.6, None).unwrap();
    let frames = particles.gpu_frames(&scene);
    let material = frames[0]
        .effect
        .resolve_material(&frames[0].effect.emitters[0].renderers[0]);
    assert_eq!(material.dissolve_amount, 0.6);
    // edge=None 不动过渡带。
    assert_eq!(material.dissolve_edge, 0.2);

    particles.set_dissolve(id, 0.8, Some(0.05)).unwrap();
    let frames = particles.gpu_frames(&scene);
    let material = frames[0]
        .effect
        .resolve_material(&frames[0].effect.emitters[0].renderers[0]);
    assert_eq!(material.dissolve_amount, 0.8);
    assert_eq!(material.dissolve_edge, 0.05);

    for (amount, edge) in [(f32::NAN, None), (1.1, None), (0.5, Some(-1.0))] {
        assert!(particles.set_dissolve(id, amount, edge).is_err());
    }
    assert_eq!(particles.dissolve_amount(id).unwrap(), 0.8);
    particles.destroy(id).unwrap();
    assert!(particles.set_dissolve(id, 0.3, None).is_err());
}

#[allow(clippy::field_reassign_with_default)] // 测试夹具逐字段构造非法/边界值，可读性优先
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
    let before = (particles.sprites(&scene).0)[0].position;
    scene.get_mut(node).unwrap().transform.position.x += 3.0;
    scene.update_world_transforms();
    let after = (particles.sprites(&scene).0)[0].position;
    assert!((after[0] - before[0] - 3.0).abs() < 1e-5);
    scene.despawn_id(node);
    assert_eq!(particles.update(&scene, 0.1).len(), 1);
    assert!((particles.sprites(&scene).0).is_empty());
    assert_eq!(particles.alive_count(id).unwrap(), 1);
}

// ---------------- FX-22 单粒子拖尾（决策见 docs/已完成/FX22_TRAIL_DECISIONS.md） ----------------
