// 临时探针：velocity_field 参数矩阵扫描——找拖尾连续（速度 > min_distance/dt）且
// 不过冲（单帧位移不击穿插值精度）的 speed_scale × follow_strength 组合。
// 判据（外层 trail min_distance 0.018, dt = 1/60）：稳态速度 1.08 ~ 2.2 u/s 为目标带。
use particle_core::*;
use particle_runtime::CpuParticleWorld;

fn particle(id: &str, params: &[(&str, f32)]) -> ModuleAsset {
    ModuleAsset {
        id: id.to_owned(),
        enabled: true,
        stage: ModuleStage::ParticleUpdate,
        parameters: params.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect(),
        curve: None,
        color_gradient: None,
        curve_is_absolute: false,
        force_region: None,
    }
}

/// 单组合 7 秒模拟，返回最后 4 秒的稳态速度统计（min/avg/max）。
fn run(speed_scale: f32, follow_strength: f32, strength: f32) -> (f32, f32, f32) {
    let mut effect = EffectAsset::default();
    effect.emitters[0]
        .modules
        .retain(|m| m.id != "gravity" && m.id != "spawn_rate" && m.id != "initialize_particle");
    effect.emitters[0].modules.push(particle(
        "vortex",
        &[
            ("center_x", 0.0),
            ("center_y", 1.4),
            ("center_z", 0.0),
            ("axis_x", 0.0),
            ("axis_y", 1.0),
            ("axis_z", 0.0),
            ("strength", 4.0),
            ("radial_strength", 0.35),
            ("axial_strength", 0.0),
            ("radius", 3.0),
        ],
    ));
    effect.emitters[0]
        .modules
        .push(particle("drag", &[("amount", 1.6)]));
    effect.emitters[0].modules.push(particle(
        "velocity_field",
        &[
            ("resolution", 32.0),
            ("bounds_min_x", -2.2),
            ("bounds_min_y", 0.2),
            ("bounds_min_z", -2.2),
            ("bounds_max_x", 2.2),
            ("bounds_max_y", 2.8),
            ("bounds_max_z", 2.2),
            ("base_scale", 0.35),
            ("octaves", 3.0),
            ("speed_scale", speed_scale),
            ("strength", strength),
            ("follow_strength", follow_strength),
            ("time_scale", 0.8),
            ("seed", 11.0),
        ],
    ));
    let mut world = CpuParticleWorld::new(421);
    world.particles.push(particle_core::Particle {
        position: glam::Vec3::new(1.6, 1.4, 0.0),
        velocity: glam::Vec3::ZERO,
        color: glam::Vec4::ONE,
        size: 0.02,
        age: 0.0,
        life: 7.0,
        alive: true,
        emitter_index: 0,
        collision_count: 0,
        ribbon_group: 0,
        random_seed: 0,
    });
    let dt = 1.0 / 60.0;
    let mut speeds = Vec::new();
    for i in 0..420 {
        world.update(&effect, dt).unwrap();
        if world.particles.is_empty() {
            break;
        }
        if i >= 180 {
            speeds.push(world.particles[0].velocity.length());
        }
    }
    let min = speeds.iter().cloned().fold(f32::INFINITY, f32::min);
    let max = speeds.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    let avg = speeds.iter().sum::<f32>() / speeds.len().max(1) as f32;
    (min, avg, max)
}

fn main() {
    println!("外层组（vortex 4.0/0.35 + drag 1.6）velocity_field 参数矩阵");
    println!("目标带：稳态速度 1.08（拖尾阈值）~ 2.2（过冲警戒）u/s");
    println!(
        "{:>8} {:>8} {:>8} | {:>7} {:>7} {:>7} | 判定",
        "speed", "follow", "strength", "min", "avg", "max"
    );
    for speed_scale in [1.6, 2.0, 2.6, 3.0, 3.4] {
        for follow in [2.0, 3.5] {
            for strength in [1.0, 1.6] {
                let (min, avg, max) = run(speed_scale, follow, strength);
                let verdict = if max > 3.5 {
                    "过冲"
                } else if avg >= 1.08 && max <= 2.8 {
                    "✓ 目标带"
                } else if avg < 1.08 {
                    "欠速"
                } else {
                    "偏快"
                };
                println!(
                    "{:>8.1} {:>8.1} {:>8.1} | {:>7.2} {:>7.2} {:>7.2} | {}",
                    speed_scale, follow, strength, min, avg, max, verdict
                );
            }
        }
    }
}
