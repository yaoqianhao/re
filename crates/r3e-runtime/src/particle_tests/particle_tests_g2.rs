use super::*;
use glam::Vec3;
use particle_core::{EmitterAsset, EmitterTrack};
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
fn trail_sprites_accumulate_then_saturate_at_the_budget() {
    let effect = trail_effect(1.0, 8);
    let file = EffectFile::save(&effect);
    let scene = Scene::default();
    let mut particles = ParticleSystem::default();
    let _id = particles
        .spawn(&file.0, &scene, None, Mat4::from_translation(Vec3::X))
        .unwrap();

    particles.update(&scene, 0.1);
    let base = (particles.sprites(&scene).0).len();
    assert!(base >= 1, "粒子本体应至少 1 个 sprite");

    // 稳态：lifetime 1.0 / dt 0.1 → 每条轨迹最多 ~10 个活样本，
    // 推远超 lifetime 后 sprite 数应饱和（环形覆盖 + 到期回收平衡）。
    let mut saturated = 0;
    for _ in 0..40 {
        particles.update(&scene, 0.1);
        saturated = (particles.sprites(&scene).0).len();
    }
    assert!(
        saturated > base,
        "拖尾应贡献额外 sprite: {saturated} vs 本体 {base}"
    );
    // 预算上界：本体 + 轨迹样本不超 max_samples + 1（本体粒子 1 个）。
    assert!(
        saturated <= base + 8 + 2,
        "拖尾样本应受 max_samples 预算约束: {saturated}"
    );
}

#[test]
fn trail_only_hides_body_but_keeps_trail_samples() {
    let normal = trail_effect(1.0, 8);
    let mut pure = trail_effect(1.0, 8);
    pure.emitters[0].renderers[1].trail_only = true;

    let scene = Scene::default();
    let sprite_count = |effect: &EffectAsset| -> usize {
        let file = EffectFile::save(effect);
        let mut particles = ParticleSystem::default();
        let _id = particles
            .spawn(&file.0, &scene, None, Mat4::from_translation(Vec3::X))
            .unwrap();
        particles.update(&scene, 0.1);
        (particles.sprites(&scene).0).len()
    };

    let with_body = sprite_count(&normal);
    let trail_only = sprite_count(&pure);
    assert_eq!(
        with_body - trail_only,
        1,
        "trail_only 只应少一个粒子本体 sprite，拖尾样本必须保留: {with_body} vs {trail_only}"
    );
    assert!(trail_only > 0, "纯拖尾仍应有轨迹样本");
}

#[test]
fn vortex_bends_velocity_tangentially() {
    // 物理结论固化：vortex 是纯切向力，只拐弯速度方向、不提供向心
    // 分量——单靠它无法维持圆轨道（FX-22 人眼验证结论）。圆周观感
    // 由源运动保证，此测试只断言"速度方向确实被拐弯"。
    use particle_core::{ModuleAsset, ModuleStage};

    let mut effect = trail_effect(8.0, 128);
    // 弱化拖尾干扰，专注 vortex：移除 trail renderer。
    effect.emitters[0]
        .renderers
        .retain(|renderer| renderer.kind != "trail");
    effect.emitters[0].modules.clear();
    effect.emitters[0].modules.push(ModuleAsset {
        id: "spawn_burst".into(),
        enabled: true,
        stage: ModuleStage::EmitterUpdate,
        parameters: [("count".into(), 1.0)].into_iter().collect(),
        curve: None,
        color_gradient: None,
        curve_is_absolute: false,
        force_region: None,
    });
    effect.emitters[0].modules.push(ModuleAsset {
        id: "initialize_particle".into(),
        enabled: true,
        stage: ModuleStage::ParticleSpawn,
        parameters: [
            ("speed".into(), 1.1f32),
            ("life".into(), 8.0),
            ("direction_x".into(), 1.0),
            ("direction_y".into(), 0.0),
            ("direction_z".into(), 0.0),
            ("cone_angle".into(), 0.0),
        ]
        .into_iter()
        .collect(),
        curve: None,
        color_gradient: None,
        curve_is_absolute: false,
        force_region: None,
    });
    effect.emitters[0].modules.push(ModuleAsset {
        id: "vortex".into(),
        enabled: true,
        stage: ModuleStage::ParticleUpdate,
        parameters: [
            ("center_x".into(), 0.0f32),
            ("center_y".into(), 1.4),
            ("center_z".into(), 0.0),
            ("axis_x".into(), 0.0),
            ("axis_y".into(), 1.0),
            ("axis_z".into(), 0.0),
            ("strength".into(), 6.5),
            ("radius".into(), 4.0),
        ]
        .into_iter()
        .collect(),
        curve: None,
        color_gradient: None,
        curve_is_absolute: false,
        force_region: None,
    });
    let file = EffectFile::save(&effect);
    let scene = Scene::default();
    let mut particles = ParticleSystem::default();
    let id = particles
        .spawn(
            &file.0,
            &scene,
            None,
            Mat4::from_translation(Vec3::new(0.0, 1.4, 0.0)),
        )
        .unwrap();
    particles.update(&scene, 1.0 / 60.0);
    let before = particles.alive_count(id).unwrap();
    // 记录初始速度方向（用两个连续帧的位置差近似）
    particles.update(&scene, 1.0 / 60.0);
    let p_a = (particles.sprites(&scene).0)[0].position;
    particles.update(&scene, 1.0 / 60.0);
    let p_b = (particles.sprites(&scene).0)[0].position;
    for _ in 0..60 {
        particles.update(&scene, 1.0 / 60.0);
    }
    let p_c = (particles.sprites(&scene).0)[0].position;
    let dx1 = p_b[0] - p_a[0];
    let dz1 = p_b[2] - p_a[2];
    let dx2 = p_c[0] - p_a[0];
    let dz2 = p_c[2] - p_a[2];
    println!(
        "[vortex-diag] alive={before} early_dir=({dx1:.3},{dz1:.3}) late_dir=({dx2:.3},{dz2:.3})"
    );
    let turned = (dx1 * dz2 - dz1 * dx2).abs() > 0.01;
    assert!(turned, "vortex 应拐弯速度方向（切向力生效）");
}

#[test]
fn trail_is_frozen_while_paused_and_gone_after_destroy() {
    let effect = trail_effect(5.0, 64);
    let file = EffectFile::save(&effect);
    let scene = Scene::default();
    let mut particles = ParticleSystem::default();
    let id = particles
        .spawn(&file.0, &scene, None, Mat4::from_translation(Vec3::X))
        .unwrap();
    particles.update(&scene, 0.1);
    particles.update(&scene, 0.1);
    let frozen = (particles.sprites(&scene).0).len();

    // 实例暂停：轨迹完全静止（样本数不变）。
    particles.set_paused(id, true).unwrap();
    assert_eq!(
        (particles.sprites(&scene).0).len(),
        frozen,
        "暂停时轨迹静止"
    );

    // 实例销毁：轨迹立即消失（决策 §3）。
    particles.destroy(id).unwrap();
    assert!(
        (particles.sprites(&scene).0).is_empty(),
        "销毁实例后轨迹随实例消失"
    );
}

#[test]
fn trail_on_gpu_backend_is_rejected_explicitly() {
    let mut effect = trail_effect(1.0, 64);
    effect.emitters[0].track = EmitterTrack::Gpu;
    let file = EffectFile::save(&effect);
    let scene = Scene::default();
    let mut particles = ParticleSystem::default();
    let error = particles
        .spawn_with_backend(&file.0, &scene, None, Mat4::IDENTITY, ParticleBackend::Wgpu)
        .unwrap_err();
    assert!(
        error.contains("trail"),
        "GPU + 拖尾应显式报错（不静默忽略）: {error}"
    );
}

#[allow(clippy::field_reassign_with_default)] // 测试夹具逐字段构造非法/边界值，可读性优先
#[test]
fn mixed_backend_runs_cpu_trails_and_gpu_schedules_together() {
    let scene = Scene::default();
    let mut particles = ParticleSystem::default();

    // CPU 丝层：burst 1 个粒子 + trail renderer。
    let mut effect = trail_effect(4.0, 64);
    effect.emitters[0].track = EmitterTrack::Cpu;

    // GPU 雾层：只有 sprite renderer，track = Gpu。
    let mut fog = EmitterAsset::default();
    fog.id = "fog".to_owned();
    fog.name = "Fog".to_owned();
    fog.track = EmitterTrack::Gpu;
    fog.capacity = 64;
    fog.modules
        .iter_mut()
        .find(|module| module.id == "spawn_rate")
        .unwrap()
        .parameters
        .insert("rate".into(), 12.0);
    fog.renderers.retain(|renderer| renderer.kind == "sprite");
    effect.emitters.push(fog);

    let id = particles
        .spawn_effect_with_backend(effect, &scene, None, Mat4::IDENTITY, ParticleBackend::Mixed)
        .unwrap();
    assert!(particles.update(&scene, 0.1).is_empty());

    // CPU 半边：本体 + trail 样本都进入 sprite 通道，alive_count 可读。
    assert_eq!(particles.alive_count(id).unwrap(), 1);
    let (alpha, additive) = particles.sprites(&scene);
    assert!(
        alpha.len() + additive.len() >= 2,
        "CPU 丝层应同时产出本体与 trail sprite"
    );

    // GPU 半边：帧产出，schedule 只含 GPU emitter 并带上真实 rate。
    let frames = particles.gpu_frames(&scene);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].schedules.len(), 1);
    assert_eq!(frames[0].schedules[0].emitter_index, 1);
    assert_eq!(frames[0].schedules[0].rate, 12.0);
    assert_eq!(frames[0].dt, Some(0.1));
}

// ---- 方案 C：连续 ribbon 收集 ----

#[test]
fn ribbon_meshes_are_empty_by_default_zero_migration() {
    let effect = trail_effect(1.0, 8);
    let file = EffectFile::save(&effect);
    let scene = Scene::default();
    let mut particles = ParticleSystem::default();
    particles
        .spawn(&file.0, &scene, None, Mat4::from_translation(Vec3::X))
        .unwrap();
    particles.update(&scene, 0.1);
    let (vertices, indices) = particles.ribbon_meshes(&scene);
    assert!(
        vertices.is_empty() && indices.is_empty(),
        "trail_ribbon 缺省 false 时不得产出任何 ribbon 数据"
    );
}

#[test]
fn ribbon_meshes_replace_capsule_sprites_when_enabled() {
    // 关闭时：胶囊 sprite 正常产出、无 ribbon。
    let effect = trail_effect(1.0, 8);
    let file = EffectFile::save(&effect);
    let scene = Scene::default();
    let mut particles = ParticleSystem::default();
    particles
        .spawn(&file.0, &scene, None, Mat4::IDENTITY)
        .unwrap();
    for _ in 0..6 {
        particles.update(&scene, 0.05);
    }
    let (sprites_before, _) = particles.sprites(&scene);
    assert!(!sprites_before.is_empty(), "胶囊路径应先有轨迹样本");
    assert!(
        particles.ribbon_meshes(&scene).0.is_empty(),
        "关闭时无 ribbon"
    );

    // 启用 ribbon：重新 spawn 一份带 trail_ribbon 的 effect。
    let mut rib_effect = effect;
    rib_effect.emitters[0]
        .renderers
        .last_mut()
        .unwrap()
        .trail_ribbon = true;
    rib_effect.emitters[0].id = "ribbon-emitter".to_owned();
    let file2 = EffectFile::save(&rib_effect);
    let mut particles2 = ParticleSystem::default();
    particles2
        .spawn(&file2.0, &scene, None, Mat4::IDENTITY)
        .unwrap();
    for _ in 0..6 {
        particles2.update(&scene, 0.05);
    }
    let (vertices, indices) = particles2.ribbon_meshes(&scene);
    assert!(
        !vertices.is_empty() && !indices.is_empty(),
        "启用后应产出 ribbon 顶点/索引"
    );
    assert_eq!(indices.len() % 6, 0, "每段 ribbon 6 个索引（2 三角形）");
    assert!(
        indices.iter().copied().max().unwrap() < vertices.len() as u32,
        "索引不得越界"
    );
    let (sprites_after, _) = particles2.sprites(&scene);
    assert!(
        sprites_after.len() < sprites_before.len(),
        "启用 ribbon 后 trail 样本不再产出胶囊 sprite，只剩本体: {} vs {}",
        sprites_after.len(),
        sprites_before.len()
    );
}

// ---- 方案 C：emit_from_trail 桥接 ----

#[test]
fn emit_from_trail_spawns_child_on_parent_trail_point() {
    let scene = Scene::default();
    let mut particles = ParticleSystem::default();

    let mut effect = trail_effect(4.0, 64);
    effect.emitters[0].id = "parent".to_owned();
    for module in &mut effect.emitters[0].modules {
        if module.id == "initialize_particle" {
            module.parameters.insert("speed".into(), 2.0);
            module.parameters.insert("life".into(), 100.0);
            module.parameters.insert("direction_y".into(), 1.0);
            module.parameters.insert("cone_angle".into(), 0.0);
        }
    }
    let child = child_for_parent("parent", 20.0);
    effect.emitters.push(child);
    let id = particles
        .spawn_effect_with_backend(effect, &scene, None, Mat4::IDENTITY, ParticleBackend::Cpu)
        .unwrap();
    for _ in 0..5 {
        particles.update(&scene, 0.05);
    }
    let (alpha, additive) = particles.sprites(&scene);
    let sprites = alpha.iter().chain(additive.iter());
    // 子 sprite 使用紫色 initial_color；父丝是紫红——用位置判断：
    // 父丝点沿 +Y 到约 0.5，子应出生在父丝当前点附近（Y 明显 > 0.1）。
    let high_y = sprites.filter(|s| s.position[1] > 0.25).count();
    assert!(high_y > 0, "emit_from_trail 子粒子应出生在父丝移动后的位置");
    particles.destroy(id).unwrap();
}

#[allow(clippy::field_reassign_with_default)] // 测试夹具逐字段构造非法/边界值，可读性优先
fn child_for_parent(parent_id: &str, life: f32) -> EmitterAsset {
    let mut child = EmitterAsset::default();
    child.id = format!("child_{parent_id}");
    child.name = "Child".to_owned();
    child.track = EmitterTrack::Cpu;
    child.capacity = 32;
    child.initial_color = [1.0, 1.0, 1.0, 1.0];
    child.source = particle_core::EmitterSource {
        kind: EmitterSourceKind::Trail,
        trail: Some(TrailEmitSettings {
            parent_emitter: parent_id.to_owned(),
            mode: particle_core::TrailEmitMode::Newest,
            jitter: 0.0,
            velocity_mode: particle_core::TrailEmitVelocity::Cone,
            ..TrailEmitSettings::default()
        }),
        ..particle_core::EmitterSource::default()
    };
    for module in &mut child.modules {
        module.parameters.insert("rate".into(), 8.0);
        module.parameters.insert("speed".into(), 0.0);
        module.parameters.insert("life".into(), life);
    }
    child
}

#[test]
fn emit_from_trail_rejects_invalid_config_and_gpu_backend() {
    let scene = Scene::default();
    let mut particles = ParticleSystem::default();

    // 父不存在 → validate_effect 报错。
    let mut effect = trail_effect(2.0, 32);
    effect.emitters.push(child_for_parent("missing", 1.0));
    assert!(particles
        .spawn_effect(effect, &scene, None, Mat4::IDENTITY)
        .is_err());

    // Wgpu backend 强制全 GPU 后含 Trail source → 显式拒绝。
    let mut effect = trail_effect(2.0, 32);
    effect.emitters[0].id = "p".to_owned();
    effect.emitters.push(child_for_parent("p", 1.0));
    let error = particles
        .spawn_effect_with_backend(effect, &scene, None, Mat4::IDENTITY, ParticleBackend::Wgpu)
        .unwrap_err();
    assert!(error.contains("emit_from_trail"), "{error}");
}
