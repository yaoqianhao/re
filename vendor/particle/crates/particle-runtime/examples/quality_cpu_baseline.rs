use particle_runtime::CpuParticleWorld;
use std::io::{self, Write};
use std::path::Path;
use std::time::Instant;

const STEP: f32 = 1.0 / 60.0;
const WARMUP_FRAMES: usize = 300;
const SAMPLE_FRAMES: usize = 1_800;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let path = args
        .next()
        .ok_or("usage: quality_cpu_baseline EFFECT.ron [--empty]")?;
    let empty = match args.next() {
        None => false,
        Some(value) if value == "--empty" => true,
        Some(_) => return Err("usage: quality_cpu_baseline EFFECT.ron [--empty]".into()),
    };
    if args.next().is_some() {
        return Err("usage: quality_cpu_baseline EFFECT.ron [--empty]".into());
    }

    let mut effect = particle_core::load_effect(Path::new(&path))?;
    if empty {
        effect.emitters.clear();
    }
    let mut world = CpuParticleWorld::new(effect.seed);
    for _ in 0..WARMUP_FRAMES {
        world.update(&effect, STEP)?;
    }
    let mut samples = Vec::with_capacity(SAMPLE_FRAMES);
    for frame in 0..SAMPLE_FRAMES {
        let start = Instant::now();
        world.update(&effect, STEP)?;
        let elapsed_ns = start.elapsed().as_nanos();
        samples.push((frame, elapsed_ns, world.alive_count()));
    }
    eprintln!(
        "CPU-only simulation: seed={}, dt={STEP}, warmup={WARMUP_FRAMES}, samples={SAMPLE_FRAMES}, empty={empty}; simulated time, not wall-clock or render timing",
        effect.seed
    );
    let stdout = io::stdout();
    let mut output = io::BufWriter::new(stdout.lock());
    writeln!(output, "frame,cpu_update_ns,alive_particles")?;
    for (frame, elapsed_ns, alive) in samples {
        writeln!(output, "{frame},{elapsed_ns},{alive}")?;
    }
    output.flush()?;
    Ok(())
}
