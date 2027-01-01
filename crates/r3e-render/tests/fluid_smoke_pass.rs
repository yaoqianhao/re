//! B13 流体求解 headless 探针：在真实 wgpu device 上跑 `FluidSmokePass`，
//! 验证两种源都能累积密度，关闭态零命令。

use r3e_core::{FluidSmokeSettings, FluidSourceMode};
use r3e_render::fluid_smoke::FluidSmokePass;

fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("fluid-smoke-probe"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .ok()?;
    Some((device, queue))
}

fn read_u32_region(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    buffer: &wgpu::Buffer,
    offset_bytes: u64,
    size: u64,
) -> Vec<u32> {
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("fluid-readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    enc.copy_buffer_to_buffer(buffer, offset_bytes, &readback, 0, size);
    queue.submit(Some(enc.finish()));
    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let bytes = slice.get_mapped_range().unwrap();
    bytemuck::cast_slice::<u8, u32>(&bytes[..]).to_vec()
}

fn read_density(device: &wgpu::Device, queue: &wgpu::Queue, pass: &FluidSmokePass) -> Vec<f32> {
    let size = pass.stats().cells as u64 * 16;
    let words = read_u32_region(
        device,
        queue,
        pass.density_buffer(),
        pass.density_offset() as u64 * 16,
        size,
    );
    words
        .chunks_exact(4)
        .map(|w| f32::from_bits(w[0]))
        .collect()
}

fn scene_like_settings(source_mode: FluidSourceMode) -> FluidSmokeSettings {
    FluidSmokeSettings {
        enabled: true,
        source_mode,
        resolution: 24,
        dt: 0.016,
        buoyancy: 14.0,
        vorticity: 3.0,
        dissipation: 0.997,
        pressure_iterations: 14,
        emitter_center: [0.0, 0.6, 0.0],
        emitter_radius: 1.8,
        emitter_strength: 32.0,
        density_scale: 0.35,
        bounds_min: [-4.0, 0.0, -4.0],
        bounds_max: [4.0, 8.0, 4.0],
        ..FluidSmokeSettings::default()
    }
}

#[test]
fn programmatic_source_accumulates_density() {
    let Some((device, queue)) = headless_device() else {
        eprintln!("无图形适配器，跳过流体探针");
        return;
    };
    let dim = 24u32;
    let placeholder = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("froxel-placeholder"),
        size: 4,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let mut pass = FluidSmokePass::new(&device);
    for _ in 0..150 {
        let mut enc = device.create_command_encoder(&Default::default());
        pass.encode(
            &device,
            &queue,
            &mut enc,
            &scene_like_settings(FluidSourceMode::Programmatic),
            &placeholder,
            dim,
            None,
        );
        queue.submit(Some(enc.finish()));
    }

    assert!(pass.stats().enabled);
    assert_eq!(pass.stats().dim, dim);
    let dens = read_density(&device, &queue, &pass);
    let max = dens.iter().copied().fold(0.0f32, f32::max);
    let nonzero = dens.iter().filter(|&&v| v > 1e-4).count();
    assert!(max > 0.5, "程序化源 150 帧后应形成明显密度, max={max}");
    assert!(nonzero > dim as usize * 4, "密度不应只落在几个格内");

    // 中心相机射线必须穿过密度场：cam=(5,1.8,6) target=(0,0.8,0)。
    let cam = [5.0f32, 1.8, 6.0];
    let target = [0.0f32, 0.8, 0.0];
    let mut dir = [target[0] - cam[0], target[1] - cam[1], target[2] - cam[2]];
    let len = dir.iter().map(|v| v * v).sum::<f32>().sqrt();
    for v in &mut dir {
        *v /= len;
    }
    let sample = |wx: f32, wy: f32, wz: f32| -> f32 {
        let ix =
            (((wx + 4.0) / 8.0 * dim as f32 - 0.5).round() as isize).clamp(0, dim as isize - 1);
        let iy =
            (((wy - 0.0) / 8.0 * dim as f32 - 0.5).round() as isize).clamp(0, dim as isize - 1);
        let iz =
            (((wz + 4.0) / 8.0 * dim as f32 - 0.5).round() as isize).clamp(0, dim as isize - 1);
        dens[(iz as usize * dim as usize + iy as usize) * dim as usize + ix as usize]
    };
    let ray_max = (0..32)
        .map(|k| {
            let t = (k as f32 + 0.5) * 8.0 / 32.0;
            sample(
                cam[0] + dir[0] * t,
                cam[1] + dir[1] * t,
                cam[2] + dir[2] * t,
            )
        })
        .fold(0.0f32, f32::max);
    assert!(ray_max > 0.5, "中心射线应穿过烟团, ray_max={ray_max}");
}

#[test]
fn particle_source_consumes_froxel_grid() {
    let Some((device, queue)) = headless_device() else {
        return;
    };
    let dim = 24u32;
    let cells = (dim * dim * dim) as usize;
    let froxel = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("froxel-grid"),
        size: cells as u64 * 4,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut counts = vec![0u32; cells];
    // 世界原点附近的 2×2×2 格各放 4 个粒子。
    for z in 11..13 {
        for y in 1..3 {
            for x in 11..13 {
                counts[(z * dim as usize + y) * dim as usize + x] = 4;
            }
        }
    }
    queue.write_buffer(&froxel, 0, bytemuck::cast_slice(&counts));

    let mut settings = scene_like_settings(FluidSourceMode::Particles);
    settings.emitter_strength = 0.0;
    settings.density_scale = 1.0;
    let mut pass = FluidSmokePass::new(&device);
    for _ in 0..60 {
        let mut enc = device.create_command_encoder(&Default::default());
        pass.encode(&device, &queue, &mut enc, &settings, &froxel, dim, None);
        queue.submit(Some(enc.finish()));
    }

    assert!(pass.stats().particle_source);
    let dens = read_density(&device, &queue, &pass);
    let max = dens.iter().copied().fold(0.0f32, f32::max);
    assert!(max > 0.1, "粒子源应从 froxel 格注入密度, max={max}");
}

#[test]
fn fluid_disabled_submits_nothing() {
    let Some((device, queue)) = headless_device() else {
        return;
    };
    let placeholder = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("froxel-placeholder"),
        size: 4,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let mut pass = FluidSmokePass::new(&device);
    let mut enc = device.create_command_encoder(&Default::default());
    pass.encode(
        &device,
        &queue,
        &mut enc,
        &FluidSmokeSettings::default(),
        &placeholder,
        8,
        None,
    );
    assert!(!pass.stats().enabled);
    assert_eq!(pass.stats().dispatches, 0);
}

#[test]
fn wind_coupling_transports_smoke_downstream() {
    let Some((device, queue)) = headless_device() else {
        return;
    };
    let dim = 16u32;
    let placeholder = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("froxel-placeholder"),
        size: 4,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let base = FluidSmokeSettings {
        enabled: true,
        source_mode: FluidSourceMode::Programmatic,
        resolution: dim,
        bounds_min: [-4.0, 0.0, -4.0],
        bounds_max: [4.0, 4.0, 4.0],
        dt: 0.016,
        buoyancy: 0.2,
        vorticity: 0.0,
        dissipation: 0.998,
        pressure_iterations: 8,
        emitter_center: [-2.0, 2.0, 0.0],
        emitter_radius: 0.6,
        emitter_strength: 30.0,
        density_scale: 1.0,
        ..FluidSmokeSettings::default()
    };
    let run = |wind_coupling: f32| -> f32 {
        let settings = FluidSmokeSettings {
            wind_coupling,
            ..base
        };
        let mut field =
            r3e_core::FluidCouplingField::new(dim, settings.bounds_min, settings.bounds_max);
        for c in &mut field.cells {
            c[0] = 4.0;
        }
        let mut pass = FluidSmokePass::new(&device);
        for _ in 0..120 {
            let mut enc = device.create_command_encoder(&Default::default());
            pass.encode(
                &device,
                &queue,
                &mut enc,
                &settings,
                &placeholder,
                dim,
                Some(&field),
            );
            queue.submit(Some(enc.finish()));
        }
        let dens = read_density(&device, &queue, &pass);
        let mut total = 0.0f32;
        let mut weighted = 0.0f32;
        let d = dim as usize;
        for z in 0..d {
            for y in 0..d {
                for x in 0..d {
                    let v = dens[(z * d + y) * d + x];
                    let wx = -4.0 + (x as f32 + 0.5) / d as f32 * 8.0;
                    total += v;
                    weighted += v * wx;
                }
            }
        }
        if total <= 1e-6 {
            f32::NAN
        } else {
            weighted / total
        }
    };
    let x_off = run(0.0);
    let x_on = run(3.0);
    assert!(x_off.is_finite() && x_on.is_finite());
    // 无风耦合：烟基本停在发射器 x≈-2 附近（浮力主导）；开风耦合应明显被吹向下游。
    assert!(
        x_on > x_off + 0.5,
        "风耦合应把烟雾输运到 +X 下游: off={x_off:.3}, on={x_on:.3}"
    );
}

#[test]
fn coupling_field_drives_wind_and_particle_density() {
    let Some((device, queue)) = headless_device() else {
        return;
    };
    let dim = 24u32;
    let placeholder = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("froxel-placeholder"),
        size: 4,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let mut settings = scene_like_settings(FluidSourceMode::Programmatic);
    settings.emitter_strength = 0.0;
    settings.buoyancy = 0.0;
    settings.vorticity = 0.0;
    settings.density_scale = 1.0;
    settings.wind_coupling = 4.0;
    settings.particle_coupling = 2.0;
    // 耦合场：全格 +X 风 4 m/s，原点附近格带粒子密度。
    let mut field =
        r3e_core::FluidCouplingField::new(dim, settings.bounds_min, settings.bounds_max);
    for c in &mut field.cells {
        c[0] = 4.0;
    }
    // 盒中心格（世界约 (0,4,0)）注入粒子密度 10.0（风会迅速把它带走，需足够源强）。
    let mid = r3e_core::fluid_cell_index([12, 12, 12], dim) as usize;
    field.cells[mid][3] = 10.0;

    let mut pass = FluidSmokePass::new(&device);
    for _ in 0..90 {
        let mut enc = device.create_command_encoder(&Default::default());
        pass.encode(
            &device,
            &queue,
            &mut enc,
            &settings,
            &placeholder,
            dim,
            Some(&field),
        );
        queue.submit(Some(enc.finish()));
    }
    assert!(pass.stats().enabled);
    assert!(pass.stats().wind_coupled);
    assert!(pass.stats().particle_coupled);
    let dens = read_density(&device, &queue, &pass);
    let max = dens.iter().copied().fold(0.0f32, f32::max);
    assert!(max > 0.05, "粒子密度耦合应注入烟雾, max={max}");

    // 网格不匹配时耦合被忽略，统计标记为未耦合。
    let mut wrong = field.clone();
    wrong.dim = 8;
    let mut enc = device.create_command_encoder(&Default::default());
    pass.encode(
        &device,
        &queue,
        &mut enc,
        &settings,
        &placeholder,
        dim,
        Some(&wrong),
    );
    assert!(!pass.stats().wind_coupled);
    assert!(!pass.stats().particle_coupled);
}
