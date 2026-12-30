use particle_core::EmitterTrack;
use particle_runtime::{gpu::GpuParticleSimulator, CpuParticleWorld};
use std::fs::OpenOptions;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

const STEP: f32 = 1.0 / 60.0;
const WARMUP: Duration = Duration::from_secs(5);
const SAMPLE_DURATION: Duration = Duration::from_secs(30);
const MIN_SAMPLES: usize = 1_800;

struct Sample {
    wall_s: f64,
    interval_ns: u128,
    cpu_update_ns: u128,
    submit_wait_ns: u128,
    gpu: Option<(usize, f64, [f64; 5])>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let usage = "usage: quality_vulkan_baseline EFFECT.ron OUTPUT.csv [--empty]";
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or(usage)?;
    let output_path = args.next().ok_or(usage)?;
    let empty = match args.next() {
        None => false,
        Some(value) if value == "--empty" => true,
        Some(_) => return Err(usage.into()),
    };
    if args.next().is_some() {
        return Err(usage.into());
    }
    if Path::new(&output_path).exists() {
        return Err("output file already exists; choose a new path".into());
    }

    let mut effect = particle_core::load_effect(Path::new(&path))?;
    if empty {
        effect.emitters.clear();
    }
    if effect.emitters.iter().any(|e| e.track != EmitterTrack::Gpu) {
        return Err("this benchmark requires GPU-track emitters only".into());
    }
    let mut world = CpuParticleWorld::new(effect.seed);
    let mut simulator = GpuParticleSimulator::new_vulkan()?;
    if !simulator.supports_gpu_timestamps() {
        return Err("Vulkan simulation timestamps are unavailable".into());
    }
    simulator.set_gpu_stage_profiling_enabled(true);
    eprintln!("Vulkan adapter: {}", simulator.adapter_name());

    let period = Duration::from_secs_f64(1.0 / 60.0);
    let start = Instant::now();
    let mut next = start;
    let mut previous = None;
    let mut sample_start = None;
    let mut samples = Vec::with_capacity(MIN_SAMPLES + 100);
    let mut gpu_samples = 0;
    loop {
        let now = Instant::now();
        if now < next {
            thread::sleep(next - now);
        }
        let frame_start = Instant::now();
        next = (next + period).max(frame_start + period);
        let interval = previous.map(|last| frame_start.duration_since(last));
        previous = Some(frame_start);

        let cpu_start = Instant::now();
        world.update_with_gpu_tracks(&effect, STEP, &[])?;
        let cpu_update_ns = cpu_start.elapsed().as_nanos();
        let submit_start = Instant::now();
        simulator.simulate_resident_with_burst_events(
            &world.gpu_emitter_schedules,
            &world.gpu_burst_events,
            &effect,
            STEP,
        )?;
        let submit_wait_ns = submit_start.elapsed().as_nanos();
        let gpu = simulator.poll_gpu_timing_sample()?;

        if frame_start.duration_since(start) >= WARMUP {
            let first = *sample_start.get_or_insert(frame_start);
            let wall = frame_start.duration_since(first);
            let gpu = match gpu {
                Some((total, Some(stages))) => {
                    gpu_samples += 1;
                    Some((gpu_samples, total, stages))
                }
                Some((_, None)) => return Err("GPU stage timestamps were not recorded".into()),
                None => None,
            };
            samples.push(Sample {
                wall_s: wall.as_secs_f64(),
                interval_ns: interval
                    .ok_or("missing previous frame interval")?
                    .as_nanos(),
                cpu_update_ns,
                submit_wait_ns,
                gpu,
            });
            if wall >= SAMPLE_DURATION && samples.len() >= MIN_SAMPLES {
                break;
            }
        }
    }
    if gpu_samples == 0 {
        return Err("no completed GPU timing samples".into());
    }

    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&output_path)?;
    let mut output = BufWriter::new(file);
    writeln!(
        output,
        "frame,wall_s,interval_ns,cpu_update_ns,submit_wait_ns,gpu_sample_id,gpu_total_ms,gpu_update_ms,gpu_compact_ms,gpu_schedule_ms,gpu_emit_ms,gpu_finalize_ms"
    )?;
    for (frame, sample) in samples.iter().enumerate() {
        write!(
            output,
            "{frame},{:.9},{},{},{}",
            sample.wall_s, sample.interval_ns, sample.cpu_update_ns, sample.submit_wait_ns
        )?;
        if let Some((id, total, stages)) = sample.gpu {
            writeln!(
                output,
                ",{id},{total:.9},{:.9},{:.9},{:.9},{:.9},{:.9}",
                stages[0], stages[1], stages[2], stages[3], stages[4]
            )?;
        } else {
            writeln!(output, ",,,,,,,")?;
        }
    }
    output.flush()?;
    eprintln!(
        "Vulkan compute only: seed={}, empty={empty}, fixed dt={STEP}, warmup {:.3} s, sample span {:.3} s, frames={}, GPU samples={gpu_samples}; stage profiling enabled; submit includes queue_wait_idle; no rendering",
        effect.seed, sample_start.unwrap().duration_since(start).as_secs_f64(), samples.last().unwrap().wall_s, samples.len()
    );
    Ok(())
}
