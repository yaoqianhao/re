use particle_runtime::CpuParticleWorld;
use std::path::Path;

#[test]
fn magic_baseline_loads_and_replays_with_fixed_steps() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("assets")
        .join("effects")
        .join("MagicEnergyBaseline.ron");
    let effect = particle_core::load_effect(&path).unwrap();
    #[cfg(feature = "wgpu-backend")]
    particle_runtime::gpu::wgpu_backend::validate_effect(&effect).unwrap();
    let mut world = CpuParticleWorld::new(effect.seed);
    for _ in 0..120 {
        world.update(&effect, 1.0 / 60.0).unwrap();
    }
    let expected = world.particles.clone();
    assert!(!expected.is_empty());
    world.clear();
    for _ in 0..120 {
        world.update(&effect, 1.0 / 60.0).unwrap();
    }
    assert_eq!(world.particles, expected);
}
