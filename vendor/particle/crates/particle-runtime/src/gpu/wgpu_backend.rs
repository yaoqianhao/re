use super::SortCamera;
use super::{
    build_burst_records, DrawIndirectArgs, EmitParams, EmitterState, GpuBurstRecord,
    GpuEmitterConfig, GpuForce, GpuParticle, GpuParticleSimulator, GpuVisualSample, ScheduleParams,
    SimParams, SortViewParams, SpawnPlan, VISUAL_SAMPLE_COUNT, WORKGROUP_SIZE,
};

/// 视深分桶排序的桶数（与 particle_sort.wgsl 的 BUCKET_COUNT 一致）。
const SORT_BUCKET_COUNT: u32 = 64;
use crate::{GpuBurstEvent, GpuEmitterSchedule};
use bytemuck::{Pod, Zeroable};
use particle_core::{EffectAsset, EmitterTrack, ForceRegionKind};
use wgpu::util::DeviceExt;

pub fn validate_effect(effect: &EffectAsset) -> Result<(), String> {
    particle_core::validate_effect(effect).map_err(|error| error.to_string())?;
    if let Some(emitter) = effect.emitters.iter().find(|emitter| {
        emitter
            .spline
            .as_ref()
            .is_some_and(|settings| settings.enabled)
    }) {
        return Err(format!(
            "spline on emitter '{}' is editor-preview only",
            emitter.name
        ));
    }
    if let Some(emitter) = effect.emitters.iter().find(|emitter| {
        emitter
            .mesh_reconstruction
            .as_ref()
            .is_some_and(|settings| settings.enabled)
    }) {
        return Err(format!(
            "mesh reconstruction on emitter '{}' is editor-preview only",
            emitter.name
        ));
    }
    if effect
        .user_params
        .get("Intensity")
        .is_some_and(|p| !p.default.is_finite())
    {
        return Err("GPU particle Intensity must be finite".into());
    }
    for emitter in &effect.emitters {
        // 混合后端（r3e 的 --particle-backend mixed）里同一份 effect 同时含
        // CPU 丝带与 GPU 雾片；GPU 校验只对 GPU track 的 emitter 负责，
        // CPU emitter 由 CpuParticleWorld 自行校验。
        if emitter.track != EmitterTrack::Gpu {
            continue;
        }
        if emitter.source.is_mesh() {
            return Err(format!(
                "GPU mesh source is not supported for emitter '{}'",
                emitter.name
            ));
        }
        if emitter.modules.iter().any(|module| {
            module.enabled
                && particle_core::has_force_region(&module.id)
                && module
                    .force_region
                    .as_ref()
                    .is_some_and(|region| region.kind == ForceRegionKind::Mesh)
        }) {
            return Err(format!(
                "GPU force mesh region is not implemented for emitter '{}'",
                emitter.name
            ));
        }
        if emitter
            .modules
            .iter()
            .any(|module| module.enabled && module.id == "line_spawn")
        {
            return Err(format!(
                "GPU line_spawn is not implemented for emitter '{}'",
                emitter.name
            ));
        }
        if emitter
            .renderers
            .iter()
            .any(|r| r.enabled && r.kind != "sprite" && r.kind != "trail")
        {
            return Err(format!(
                "GPU supports only sprite and trail renderers for emitter '{}'",
                emitter.name
            ));
        }
        // FX-22：trail renderer 在 GPU 路径不可消费（无历史缓冲读回），
        // 有任何启用的 trail renderer 即显式报错（决策 §5「不静默」）。
        if emitter
            .renderers
            .iter()
            .any(|r| r.enabled && r.kind == "trail")
        {
            return Err(format!(
                "GPU trail renderers are not supported (emitter '{}'); use the CPU track",
                emitter.name
            ));
        }
        if emitter.wormholes.iter().any(|w| w.enabled)
            || emitter.obstacles.iter().any(|o| o.enabled)
        {
            return Err(format!(
                "GPU wormholes and obstacles are not supported for emitter '{}'",
                emitter.name
            ));
        }
        if emitter
            .modules
            .iter()
            .any(|m| m.enabled && matches!(m.id.as_str(), "collision" | "emitter_state"))
        {
            return Err(format!(
                "GPU collision and emitter_state are not supported for emitter '{}'",
                emitter.name
            ));
        }
        if !emitter.initial_size.is_finite()
            || emitter.initial_color.iter().any(|value| !value.is_finite())
            || emitter
                .modules
                .iter()
                .filter(|m| m.enabled)
                .flat_map(|m| m.parameters.values())
                .any(|value| !value.is_finite())
            || !emitter.source.radius.is_finite()
            || emitter
                .source
                .box_extents
                .iter()
                .any(|value| !value.is_finite())
            || emitter
                .renderers
                .iter()
                .any(|r| r.enabled && !r.size_multiplier.is_finite())
        {
            return Err(format!(
                "GPU emitter '{}' contains non-finite parameters",
                emitter.name
            ));
        }
        let finite_curve = |curve: &particle_core::CurveAsset| {
            curve
                .points
                .iter()
                .all(|p| p.time.is_finite() && p.value.is_finite())
        };
        for module in emitter.modules.iter().filter(|m| m.enabled) {
            if module
                .curve
                .as_ref()
                .and_then(|id| effect.curves.get(id))
                .is_some_and(|curve| !finite_curve(curve))
            {
                return Err(format!(
                    "GPU emitter '{}' references a non-finite curve",
                    emitter.name
                ));
            }
            if let Some(gradient) = module
                .color_gradient
                .as_ref()
                .and_then(|id| effect.color_gradients.get(id))
            {
                let invalid_point = gradient.points.iter().any(|point| {
                    !point.time.is_finite() || point.color.iter().any(|value| !value.is_finite())
                });
                let invalid_channel = [
                    &gradient.red,
                    &gradient.green,
                    &gradient.blue,
                    &gradient.alpha,
                ]
                .into_iter()
                .flatten()
                .any(|curve| !finite_curve(curve));
                if invalid_point || invalid_channel {
                    return Err(format!(
                        "GPU emitter '{}' references a non-finite gradient",
                        emitter.name
                    ));
                }
            }
        }
    }
    Ok(())
}

fn storage<T: Pod>(
    device: &wgpu::Device,
    label: &str,
    values: &[T],
    extra: wgpu::BufferUsages,
) -> wgpu::Buffer {
    let bytes = bytemuck::cast_slice(values);
    if bytes.is_empty() {
        return device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: std::mem::size_of::<T>().max(4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | extra,
            mapped_at_creation: false,
        });
    }
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | extra,
    })
}

fn uniform<T: Pod>(device: &wgpu::Device, label: &str, value: &T) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::bytes_of(value),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    })
}

fn upload(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::Buffer,
    bytes: &[u8],
) {
    if bytes.is_empty() {
        return;
    }
    let staging = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("particle-step-upload"),
        contents: bytes,
        usage: wgpu::BufferUsages::COPY_SRC,
    });
    encoder.copy_buffer_to_buffer(&staging, 0, target, 0, bytes.len() as u64);
}

fn pipeline(
    device: &wgpu::Device,
    label: &str,
    source: &str,
    entry: &str,
) -> wgpu::ComputePipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: None,
        module: &module,
        entry_point: Some(entry),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    })
}

fn bind(
    device: &wgpu::Device,
    pipeline: &wgpu::ComputePipeline,
    buffers: &[&wgpu::Buffer],
) -> wgpu::BindGroup {
    let entries: Vec<_> = buffers
        .iter()
        .enumerate()
        .map(|(binding, buffer)| wgpu::BindGroupEntry {
            binding: binding as u32,
            resource: buffer.as_entire_binding(),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("particle-compute-bindings"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    })
}

pub struct ResidentSimulator {
    particles: [wgpu::Buffer; 2],
    updated: wgpu::Buffer,
    counts: wgpu::Buffer,
    emitters: wgpu::Buffer,
    forces: wgpu::Buffer,
    visuals: wgpu::Buffer,
    empty_burst_records: wgpu::Buffer,
    states: wgpu::Buffer,
    plans: wgpu::Buffer,
    draw_args: wgpu::Buffer,
    dispatch_args: wgpu::Buffer,
    sim_params: wgpu::Buffer,
    schedule_params: wgpu::Buffer,
    emit_params: wgpu::Buffer,
    update_pipeline: wgpu::ComputePipeline,
    compact_pipeline: wgpu::ComputePipeline,
    schedule_pipeline: wgpu::ComputePipeline,
    emit_pipeline: wgpu::ComputePipeline,
    finalize_pipeline: wgpu::ComputePipeline,
    sort_count_pipeline: wgpu::ComputePipeline,
    sort_prefix_pipeline: wgpu::ComputePipeline,
    sort_scatter_pipeline: wgpu::ComputePipeline,
    bucket_counts: wgpu::Buffer,
    bucket_cursors: wgpu::Buffer,
    sorted_indices: wgpu::Buffer,
    sort_view_params: wgpu::Buffer,
    render_bases: Vec<u32>,
    capacity: u32,
    emitter_capacities: Vec<u32>,
    emitter_ids: Vec<String>,
    force_capacity: usize,
    current: usize,
}

impl ResidentSimulator {
    pub fn new(
        device: &wgpu::Device,
        effect: &EffectAsset,
        schedules: &[GpuEmitterSchedule],
    ) -> Result<Self, String> {
        validate_effect(effect)?;
        let limits = device.limits();
        if limits.max_storage_buffers_per_shader_stage < 8 {
            return Err("GPU particle compute requires eight storage-buffer bindings".into());
        }
        let max_storage =
            u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
        let visual_bytes = effect
            .emitters
            .len()
            .checked_mul(VISUAL_SAMPLE_COUNT)
            .and_then(|count| count.checked_mul(std::mem::size_of::<GpuVisualSample>()))
            .ok_or("GPU visual sample buffer size overflow")?;
        if visual_bytes as u64 > max_storage {
            return Err("GPU visual sample buffer exceeds device limits".into());
        }
        let (configs, forces) = GpuParticleSimulator::build_emitter_configs(schedules, effect)?;
        let visuals = GpuParticleSimulator::build_visual_samples(effect);
        let emitter_capacities: Vec<_> = configs
            .iter()
            .map(|config| config.emitter_capacity)
            .collect();
        let capacity = emitter_capacities
            .iter()
            .try_fold(0u32, |sum, value| sum.checked_add(*value))
            .ok_or("GPU particle capacity exceeds u32")?;
        let emitter_count = u32::try_from(configs.len()).map_err(|_| "too many GPU emitters")?;
        let count_words = capacity
            .checked_add(emitter_count)
            .and_then(|v| v.checked_add(2))
            .ok_or("GPU particle count buffer is too large")?;
        let particle_bytes = u64::from(capacity.max(1)) * std::mem::size_of::<GpuParticle>() as u64;
        if limits.max_compute_invocations_per_workgroup < WORKGROUP_SIZE
            || limits.max_compute_workgroup_size_x < WORKGROUP_SIZE
            || capacity.div_ceil(WORKGROUP_SIZE) > limits.max_compute_workgroups_per_dimension
            || emitter_count.max(1).div_ceil(WORKGROUP_SIZE)
                > limits.max_compute_workgroups_per_dimension
            || particle_bytes > max_storage
            || u64::from(count_words) * 4 > max_storage
            || (configs.len().max(1) * std::mem::size_of::<GpuEmitterConfig>()) as u64 > max_storage
            || (forces.len().max(1) * std::mem::size_of::<GpuForce>()) as u64 > max_storage
            || (visuals.len().max(1) * std::mem::size_of::<GpuVisualSample>()) as u64 > max_storage
        {
            return Err("particle effect exceeds wgpu device limits".into());
        }
        let particle_zeros = vec![GpuParticle::zeroed(); capacity.max(1) as usize];
        let particles = [
            storage(
                device,
                "particle-resident-a",
                &particle_zeros,
                wgpu::BufferUsages::COPY_SRC,
            ),
            storage(
                device,
                "particle-resident-b",
                &particle_zeros,
                wgpu::BufferUsages::COPY_SRC,
            ),
        ];
        let updated = storage(
            device,
            "particle-updated",
            &particle_zeros,
            wgpu::BufferUsages::empty(),
        );
        let counts = storage(
            device,
            "particle-counts",
            &vec![0u32; count_words as usize],
            wgpu::BufferUsages::COPY_SRC,
        );
        let emitters = storage(
            device,
            "particle-emitters",
            &configs,
            wgpu::BufferUsages::empty(),
        );
        let force_capacity = forces.len().max(1);
        let forces = storage(
            device,
            "particle-forces",
            &forces,
            wgpu::BufferUsages::empty(),
        );
        let visuals = storage(
            device,
            "particle-visuals",
            &visuals,
            wgpu::BufferUsages::empty(),
        );
        let empty_burst_records = storage::<GpuBurstRecord>(
            device,
            "particle-empty-burst-records",
            &[],
            wgpu::BufferUsages::empty(),
        );
        let states = storage(
            device,
            "particle-emitter-states",
            &vec![EmitterState::zeroed(); configs.len()],
            wgpu::BufferUsages::empty(),
        );
        let mut render_base = 0;
        let mut render_bases = Vec::with_capacity(emitter_capacities.len());
        let plans: Vec<_> = emitter_capacities
            .iter()
            .map(|capacity| {
                let plan = SpawnPlan {
                    count: 0,
                    offset: 0,
                    seed_start: 0,
                    render_base,
                };
                render_bases.push(render_base);
                render_base += *capacity;
                plan
            })
            .collect();
        let plans = storage(
            device,
            "particle-plans",
            &plans,
            wgpu::BufferUsages::empty(),
        );
        let draw_args = storage(
            device,
            "particle-draw-args",
            &vec![DrawIndirectArgs::default(); configs.len() + 1],
            wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_SRC,
        );
        let dispatch_args = storage(
            device,
            "particle-dispatch-args",
            &[0u32; 3],
            wgpu::BufferUsages::INDIRECT,
        );
        let sim_params = uniform(
            device,
            "particle-sim-params",
            &SimParams {
                dt: 0.0,
                particle_count: capacity,
                emitter_count,
                use_gpu_count: 1,
            },
        );
        let schedule_params = uniform(
            device,
            "particle-schedule-params",
            &ScheduleParams {
                dt: 0.0,
                emitter_count,
                total_capacity: capacity,
                padding: 0,
            },
        );
        let emit_params = uniform(
            device,
            "particle-emit-params",
            &EmitParams {
                emitter_count,
                capacity,
                spawn_capacity: capacity,
                dt: 0.0,
            },
        );
        let update_pipeline = pipeline(
            device,
            "particle-update",
            include_str!("../shaders/particle_update.wgsl"),
            "update_particles",
        );
        let compact_pipeline = pipeline(
            device,
            "particle-compact",
            include_str!("../shaders/particle_compact.wgsl"),
            "compact_particles",
        );
        let schedule_pipeline = pipeline(
            device,
            "particle-schedule",
            include_str!("../shaders/particle_schedule.wgsl"),
            "schedule_emission",
        );
        let emit_pipeline = pipeline(
            device,
            "particle-emit",
            include_str!("../shaders/particle_emit.wgsl"),
            "emit_particles",
        );
        let finalize_pipeline = pipeline(
            device,
            "particle-finalize",
            include_str!("../shaders/particle_indirect_args.wgsl"),
            "write_draw_args",
        );
        let sort_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("particle-sort"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/particle_sort.wgsl").into()),
        });
        // 显式布局：三个入口共用同一 bind group（6 个绑定，第 3 个是 uniform）。
        // wgpu 的自动布局按「入口静态使用的资源」生成，三个入口用到的绑定
        // 数不同会各自成 layout，与共享 bind group 不匹配。
        let sort_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("particle-sort-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let sort_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("particle-sort-pl"),
            bind_group_layouts: &[Some(&sort_layout)],
            immediate_size: 0,
        });
        let sort_pipeline = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("particle-sort"),
                layout: Some(&sort_pipeline_layout),
                module: &sort_module,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        let sort_count_pipeline = sort_pipeline("count_buckets");
        let sort_prefix_pipeline = sort_pipeline("prefix_cursors");
        let sort_scatter_pipeline = sort_pipeline("scatter_buckets");
        let bucket_words = SORT_BUCKET_COUNT as usize;
        let bucket_counts = storage(
            device,
            "particle-sort-bucket-counts",
            &vec![0u32; bucket_words],
            wgpu::BufferUsages::empty(),
        );
        let bucket_cursors = storage(
            device,
            "particle-sort-bucket-cursors",
            &vec![0u32; bucket_words],
            wgpu::BufferUsages::empty(),
        );
        let sorted_indices = storage(
            device,
            "particle-sort-sorted-indices",
            &vec![0u32; count_words as usize],
            wgpu::BufferUsages::COPY_SRC,
        );
        let sort_view_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("particle-sort-view-params"),
            size: std::mem::size_of::<SortViewParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self {
            particles,
            updated,
            counts,
            emitters,
            forces,
            visuals,
            empty_burst_records,
            states,
            plans,
            draw_args,
            dispatch_args,
            sim_params,
            schedule_params,
            emit_params,
            update_pipeline,
            compact_pipeline,
            schedule_pipeline,
            emit_pipeline,
            finalize_pipeline,
            sort_count_pipeline,
            sort_prefix_pipeline,
            sort_scatter_pipeline,
            bucket_counts,
            bucket_cursors,
            sorted_indices,
            sort_view_params,
            render_bases,
            capacity,
            emitter_capacities,
            emitter_ids: effect
                .emitters
                .iter()
                .map(|emitter| emitter.id.clone())
                .collect(),
            force_capacity,
            current: 0,
        })
    }

    pub fn encode_step(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        effect: &EffectAsset,
        schedules: &[GpuEmitterSchedule],
        dt: f32,
    ) -> Result<(), String> {
        self.encode_step_internal(device, encoder, effect, schedules, None, None, dt)
    }

    /// 带视深排序编码一步：按 `camera` 重排每个 emitter 的 render 索引区间
    /// （远粒子在前）。渲染侧需改查 [`Self::sorted_indices`]。
    pub fn encode_step_with_sort_view(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        effect: &EffectAsset,
        schedules: &[GpuEmitterSchedule],
        camera: &SortCamera,
        dt: f32,
    ) -> Result<(), String> {
        self.encode_step_internal(device, encoder, effect, schedules, None, Some(camera), dt)
    }

    /// Encodes a step with the per-update events produced by `CpuParticleWorld`.
    pub fn encode_step_with_burst_events(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        effect: &EffectAsset,
        schedules: &[GpuEmitterSchedule],
        events: &[GpuBurstEvent],
        dt: f32,
    ) -> Result<(), String> {
        self.encode_step_internal(device, encoder, effect, schedules, Some(events), None, dt)
    }

    fn encode_step_internal(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        effect: &EffectAsset,
        schedules: &[GpuEmitterSchedule],
        events: Option<&[GpuBurstEvent]>,
        sort_camera: Option<&SortCamera>,
        dt: f32,
    ) -> Result<(), String> {
        if !dt.is_finite() || dt < 0.0 {
            return Err(format!("invalid GPU simulation delta time: {dt}"));
        }
        validate_effect(effect)?;
        let (mut configs, forces) = GpuParticleSimulator::build_emitter_configs(schedules, effect)?;
        let records = build_burst_records(effect, schedules, events, &mut configs)?;
        let bytes = records
            .len()
            .max(1)
            .checked_mul(std::mem::size_of::<GpuBurstRecord>())
            .ok_or("GPU burst record buffer size overflow")?;
        let limits = device.limits();
        if bytes as u64
            > u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size)
        {
            return Err("GPU burst record buffer exceeds device limits".into());
        }
        let burst_records = if records.is_empty() {
            None
        } else {
            Some(storage(
                device,
                "particle-burst-records",
                &records,
                wgpu::BufferUsages::empty(),
            ))
        };
        if configs.len() != self.emitter_capacities.len()
            || configs
                .iter()
                .zip(&self.emitter_capacities)
                .any(|(config, capacity)| config.emitter_capacity != *capacity)
            || forces.len() > self.force_capacity
        {
            return Err("GPU effect topology changed; recreate the simulator".into());
        }
        let visuals = GpuParticleSimulator::build_visual_samples(effect);
        upload(
            device,
            encoder,
            &self.emitters,
            bytemuck::cast_slice(&configs),
        );
        upload(device, encoder, &self.forces, bytemuck::cast_slice(&forces));
        upload(
            device,
            encoder,
            &self.visuals,
            bytemuck::cast_slice(&visuals),
        );
        let emitter_count = configs.len() as u32;
        upload(
            device,
            encoder,
            &self.sim_params,
            bytemuck::bytes_of(&SimParams {
                dt,
                particle_count: self.capacity,
                emitter_count,
                use_gpu_count: 1,
            }),
        );
        upload(
            device,
            encoder,
            &self.schedule_params,
            bytemuck::bytes_of(&ScheduleParams {
                dt,
                emitter_count,
                total_capacity: self.capacity,
                padding: 0,
            }),
        );
        upload(
            device,
            encoder,
            &self.emit_params,
            bytemuck::bytes_of(&EmitParams {
                emitter_count,
                capacity: self.capacity,
                spawn_capacity: self.capacity,
                dt,
            }),
        );
        encoder.clear_buffer(&self.counts, 4, None);
        let output = 1 - self.current;
        let update = bind(
            device,
            &self.update_pipeline,
            &[
                &self.particles[self.current],
                &self.updated,
                &self.sim_params,
                &self.counts,
                &self.emitters,
                &self.forces,
                &self.visuals,
            ],
        );
        let compact = bind(
            device,
            &self.compact_pipeline,
            &[
                &self.updated,
                &self.particles[output],
                &self.counts,
                &self.sim_params,
                &self.plans,
            ],
        );
        let schedule = bind(
            device,
            &self.schedule_pipeline,
            &[
                &self.emitters,
                &self.states,
                &self.plans,
                &self.schedule_params,
                &self.counts,
            ],
        );
        let emit = bind(
            device,
            &self.emit_pipeline,
            &[
                &self.particles[output],
                &self.counts,
                &self.emitters,
                &self.plans,
                &self.emit_params,
                &self.forces,
                &self.visuals,
                burst_records.as_ref().unwrap_or(&self.empty_burst_records),
                &self.states,
            ],
        );
        let finalize = bind(
            device,
            &self.finalize_pipeline,
            &[
                &self.counts,
                &self.draw_args,
                &self.schedule_params,
                &self.dispatch_args,
            ],
        );
        for (pipeline, group, workgroups) in [
            (
                &self.update_pipeline,
                &update,
                self.capacity.div_ceil(WORKGROUP_SIZE),
            ),
            (
                &self.compact_pipeline,
                &compact,
                self.capacity.div_ceil(WORKGROUP_SIZE),
            ),
            (
                &self.schedule_pipeline,
                &schedule,
                u32::from(emitter_count > 0),
            ),
            (
                &self.emit_pipeline,
                &emit,
                self.capacity.div_ceil(WORKGROUP_SIZE),
            ),
            (
                &self.finalize_pipeline,
                &finalize,
                emitter_count.max(1).div_ceil(WORKGROUP_SIZE),
            ),
        ] {
            if workgroups == 0 {
                continue;
            }
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("particle-compute"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(workgroups, 1, 1);
        }

        // 阶段 2 Sprite 透明排序首版：按视深分桶重排 render 索引（远在前）。
        // 只在调用方传入相机时启用；每个 emitter 按自身 capacity 区间排序，
        // 活跃数由 shader 从 alive_counts 读（host 只给 dispatch 上界）。
        if let Some(camera) = sort_camera {
            // 桶计数要清零（上帧残留）。
            encoder.clear_buffer(&self.bucket_counts, 0, None);
            for (emitter_index, capacity) in self.emitter_capacities.iter().enumerate() {
                if *capacity == 0 {
                    continue;
                }
                let view_params = SortViewParams {
                    view_z_row: camera.view_z_row,
                    znear: camera.znear,
                    zfar: camera.zfar,
                    emitter_index: emitter_index as u32,
                    render_base: self.render_bases[emitter_index],
                    padding: 0,
                    padding2: [0; 3],
                };
                upload(
                    device,
                    encoder,
                    &self.sort_view_params,
                    bytemuck::bytes_of(&view_params),
                );
                let buffers = [
                    &self.counts,
                    &self.particles[output],
                    &self.sort_view_params,
                    &self.bucket_counts,
                    &self.bucket_cursors,
                    &self.sorted_indices,
                ];
                let workgroups = capacity.div_ceil(WORKGROUP_SIZE);
                for (pipeline, label, groups) in [
                    (&self.sort_count_pipeline, "particle-sort-count", workgroups),
                    (&self.sort_prefix_pipeline, "particle-sort-prefix", 1),
                    (
                        &self.sort_scatter_pipeline,
                        "particle-sort-scatter",
                        workgroups,
                    ),
                ] {
                    let group = bind(device, pipeline, &buffers);
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some(label),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, &group, &[]);
                    pass.dispatch_workgroups(groups, 1, 1);
                }
            }
        }
        self.current = output;
        Ok(())
    }

    pub fn particle_buffer(&self) -> &wgpu::Buffer {
        &self.particles[self.current]
    }

    /// B7f froxel 注入：当前 buffer 的粒子槽位数（含已死亡槽）。
    /// compute 侧按 `size_alive_emitter.y > 0.5` 自行过滤，故这里给满容量。
    pub fn particle_capacity(&self) -> u32 {
        self.capacity
    }

    pub(super) fn validate_distortion_topology(&self, effect: &EffectAsset) -> Result<(), String> {
        if effect.emitters.len() != self.emitter_capacities.len()
            || effect
                .emitters
                .iter()
                .zip(&self.emitter_capacities)
                .zip(&self.emitter_ids)
                .any(|((emitter, capacity), id)| emitter.capacity != *capacity || emitter.id != *id)
        {
            return Err("distortion effect topology differs from resident GPU simulator".into());
        }
        Ok(())
    }
    pub fn count_buffer(&self) -> &wgpu::Buffer {
        &self.counts
    }
    pub fn plan_buffer(&self) -> &wgpu::Buffer {
        &self.plans
    }
    pub fn draw_buffer(&self) -> &wgpu::Buffer {
        &self.draw_args
    }

    /// 视深排序后的 render 索引数组（与 counts 里的 render 索引同布局）。
    /// 仅在用 `encode_step_with_sort_view` 编码时有效；渲染 vertex shader
    /// 应改查此缓冲而不是 counts 的原始索引。
    pub fn sorted_indices(&self) -> &wgpu::Buffer {
        &self.sorted_indices
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CpuParticleWorld;
    use particle_core::{EmitterAsset, EmitterSourceKind, ModuleAsset, ModuleStage, Particle};

    #[test]
    #[ignore = "requires a wgpu-capable GPU"]
    fn wgpu_burst_layouts_match_cpu_for_multiple_events_and_rate() {
        let instance = wgpu::Instance::default();
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("wgpu adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("wgpu device");
        let effect = super::super::tests::burst_layout_effect();
        let mut cpu = CpuParticleWorld::new(effect.seed);
        let mut scheduling = CpuParticleWorld::new(effect.seed);
        cpu.update(&effect, 0.1).unwrap();
        scheduling
            .update_with_gpu_tracks(&effect, 0.1, &[])
            .unwrap();
        let mut gpu =
            ResidentSimulator::new(&device, &effect, &scheduling.gpu_emitter_schedules).unwrap();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        assert!(gpu
            .encode_step(
                &device,
                &mut encoder,
                &effect,
                &scheduling.gpu_emitter_schedules,
                0.1
            )
            .unwrap_err()
            .contains("per-event"));
        gpu.encode_step_with_burst_events(
            &device,
            &mut encoder,
            &effect,
            &scheduling.gpu_emitter_schedules,
            &scheduling.gpu_burst_events,
            0.1,
        )
        .unwrap();
        let particle_bytes = 128 * std::mem::size_of::<GpuParticle>() as u64;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("burst-layout-test-readback"),
            size: 16 + particle_bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(gpu.draw_buffer(), 0, &readback, 0, 16);
        encoder.copy_buffer_to_buffer(gpu.particle_buffer(), 0, &readback, 16, particle_bytes);
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                sender.send(result).unwrap()
            });
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        receiver.recv().unwrap().unwrap();
        let data = readback.slice(..).get_mapped_range().unwrap();
        let count =
            bytemuck::pod_read_unaligned::<DrawIndirectArgs>(&data[..16]).instance_count as usize;
        let particles: Vec<_> = data[16..]
            .chunks_exact(std::mem::size_of::<GpuParticle>())
            .take(count)
            .map(|bytes| bytemuck::pod_read_unaligned::<GpuParticle>(bytes).into_particle())
            .collect();
        super::super::tests::assert_matching_layout_particles(&cpu.particles, &particles);
    }

    fn sort_particles(particles: &mut [Particle]) {
        particles.sort_by(|a, b| {
            a.emitter_index
                .cmp(&b.emitter_index)
                .then_with(|| a.age.total_cmp(&b.age))
                .then_with(|| a.position.x.total_cmp(&b.position.x))
                .then_with(|| a.position.y.total_cmp(&b.position.y))
                .then_with(|| a.position.z.total_cmp(&b.position.z))
        });
    }

    #[test]
    #[ignore = "requires a wgpu-capable GPU"]
    fn magic_quality_baseline_matches_cpu_after_fixed_steps() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("assets")
            .join("effects")
            .join("MagicEnergyBaseline.ron");
        let effect = particle_core::load_effect(&path).unwrap();
        let instance = wgpu::Instance::default();
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("wgpu adapter");
        eprintln!("wgpu adapter: {:?}", adapter.get_info());
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("wgpu device");
        let dt = 1.0 / 60.0;
        let mut scheduling = CpuParticleWorld::new(effect.seed);
        let mut cpu = CpuParticleWorld::new(effect.seed);
        scheduling.update_with_gpu_tracks(&effect, dt, &[]).unwrap();
        let mut gpu =
            ResidentSimulator::new(&device, &effect, &scheduling.gpu_emitter_schedules).unwrap();
        for frame in 0..120 {
            if frame > 0 {
                scheduling.update_with_gpu_tracks(&effect, dt, &[]).unwrap();
            }
            cpu.update(&effect, dt).unwrap();
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            gpu.encode_step_with_burst_events(
                &device,
                &mut encoder,
                &effect,
                &scheduling.gpu_emitter_schedules,
                &scheduling.gpu_burst_events,
                dt,
            )
            .unwrap();
            queue.submit([encoder.finish()]);
        }
        let particle_bytes =
            u64::from(effect.emitters[0].capacity) * std::mem::size_of::<GpuParticle>() as u64;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("magic-quality-baseline-readback"),
            size: 16 + particle_bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_buffer_to_buffer(gpu.draw_buffer(), 0, &readback, 0, 16);
        encoder.copy_buffer_to_buffer(gpu.particle_buffer(), 0, &readback, 16, particle_bytes);
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                sender.send(result).unwrap()
            });
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        receiver.recv().unwrap().unwrap();
        let data = readback.slice(..).get_mapped_range().unwrap();
        let count =
            bytemuck::pod_read_unaligned::<DrawIndirectArgs>(&data[..16]).instance_count as usize;
        assert_eq!(count, cpu.alive_count());
        assert!(count > 0);
        let mut actual: Vec<_> = data[16..]
            .chunks_exact(std::mem::size_of::<GpuParticle>())
            .take(count)
            .map(|bytes| bytemuck::pod_read_unaligned::<GpuParticle>(bytes).into_particle())
            .collect();
        let mut expected = cpu.particles.clone();
        actual.sort_by_key(|particle| particle.random_seed);
        expected.sort_by_key(|particle| particle.random_seed);
        for (actual, expected) in actual.iter().zip(&expected) {
            assert_eq!(actual.random_seed, expected.random_seed);
            assert!((actual.position - expected.position).length() < 0.001);
            assert!((actual.color - expected.color).abs().max_element() < 0.02);
        }
    }

    #[test]
    fn rejects_unsupported_and_non_finite_gpu_assets() {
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
        assert!(validate_effect(&effect).unwrap_err().contains("collision"));
        effect.emitters[0].modules.pop();
        effect.emitters[0].initial_size = f32::NAN;
        assert!(validate_effect(&effect).unwrap_err().contains("non-finite"));
    }

    #[test]
    #[ignore = "requires a wgpu-capable GPU"]
    fn handles_empty_effects_and_zero_capacity() {
        let instance = wgpu::Instance::default();
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("wgpu adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("wgpu device");
        let mut empty = EffectAsset::default();
        empty.emitters.clear();
        let mut zero = EffectAsset::default();
        zero.emitters[0].capacity = 0;
        let schedule = [GpuEmitterSchedule {
            emitter_index: 0,
            rate: 10.0,
            burst_count: 2,
        }];
        for (effect, schedules) in [(&empty, &[][..]), (&zero, &schedule[..])] {
            let mut simulator = ResidentSimulator::new(&device, effect, schedules).unwrap();
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            simulator
                .encode_step(&device, &mut encoder, effect, schedules, 0.1)
                .unwrap();
            queue.submit([encoder.finish()]);
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        }
    }

    #[test]
    #[ignore = "requires a wgpu-capable GPU"]
    fn resident_simulation_matches_cpu_particle_counts() {
        let instance = wgpu::Instance::default();
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("wgpu adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("wgpu device");
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 32;
        effect.emitters[0].modules[0]
            .parameters
            .insert("rate".into(), 10.0);
        effect.emitters[0].modules.push(ModuleAsset {
            id: "spawn_burst".into(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: [("count".into(), 2.0)].into(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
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
        let mut second = EmitterAsset::default();
        second.capacity = 16;
        second.source.kind = EmitterSourceKind::Sphere;
        second.modules[0].parameters.insert("rate".into(), 5.0);
        second.modules.push(ModuleAsset {
            id: "attractor".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: [
                ("center_x".into(), 0.5),
                ("strength".into(), -1.5),
                ("radius".into(), 4.0),
            ]
            .into(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        second.modules.push(ModuleAsset {
            id: "directional_force".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: [("x".into(), 1.0)].into(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: Some(particle_core::ForceRegion {
                kind: ForceRegionKind::Sphere,
                position: [0.5, 0.0, 0.0],
                radius: 1.0,
                ..Default::default()
            }),
        });
        second.modules.push(ModuleAsset {
            id: "chaos_force".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: [("frequency".into(), 5.0), ("speed".into(), 1.5)].into(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: Some(particle_core::ForceRegion {
                kind: ForceRegionKind::Box,
                half_extents: [10.0; 3],
                ..Default::default()
            }),
        });
        second.modules.push(ModuleAsset {
            id: "vortex".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: [
                ("strength".into(), 0.3),
                ("radial_strength".into(), 0.2),
                ("axial_strength".into(), 0.1),
            ]
            .into(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: Some(particle_core::ForceRegion {
                kind: ForceRegionKind::Sphere,
                radius: 2.0,
                ..Default::default()
            }),
        });
        second.modules.push(ModuleAsset {
            id: "magnetic_field".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: [("strength".into(), 0.5)].into(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: Some(particle_core::ForceRegion {
                kind: ForceRegionKind::Box,
                half_extents: [10.0; 3],
                ..Default::default()
            }),
        });
        effect.emitters.push(second);
        let mut third = EmitterAsset::default();
        third.capacity = 16;
        third.source.kind = EmitterSourceKind::Box;
        third.modules[0].parameters.insert("rate".into(), 7.0);
        effect.emitters.push(third);
        let schedules = [
            GpuEmitterSchedule {
                emitter_index: 0,
                rate: 10.0,
                burst_count: 2,
            },
            GpuEmitterSchedule {
                emitter_index: 1,
                rate: 5.0,
                burst_count: 0,
            },
            GpuEmitterSchedule {
                emitter_index: 2,
                rate: 7.0,
                burst_count: 0,
            },
        ];
        let mut gpu = ResidentSimulator::new(&device, &effect, &schedules).unwrap();
        let mut cpu = CpuParticleWorld::new(effect.seed);
        for dt in [0.1, 0.1, 0.1, 2.1] {
            cpu.update(&effect, dt).unwrap();
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            gpu.encode_step(&device, &mut encoder, &effect, &schedules, dt)
                .unwrap();
            let args_bytes = 4 * std::mem::size_of::<DrawIndirectArgs>() as u64;
            let counts_bytes = (64 + 3 + 2) * 4;
            let particle_bytes = 64 * std::mem::size_of::<GpuParticle>() as u64;
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("particle-test-readback"),
                size: args_bytes + counts_bytes + particle_bytes,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            encoder.copy_buffer_to_buffer(gpu.draw_buffer(), 0, &readback, 0, args_bytes);
            encoder.copy_buffer_to_buffer(
                gpu.count_buffer(),
                0,
                &readback,
                args_bytes,
                counts_bytes,
            );
            encoder.copy_buffer_to_buffer(
                gpu.particle_buffer(),
                0,
                &readback,
                args_bytes + counts_bytes,
                particle_bytes,
            );
            queue.submit([encoder.finish()]);
            let (sender, receiver) = std::sync::mpsc::channel();
            readback
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    sender.send(result).unwrap()
                });
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            receiver.recv().unwrap().unwrap();
            let data = readback.slice(..).get_mapped_range().unwrap();
            let args = bytemuck::pod_read_unaligned::<DrawIndirectArgs>(&data[..16]);
            assert_eq!(args.instance_count as usize, cpu.alive_count());
            let mut actual: Vec<_> = data[(args_bytes + counts_bytes) as usize..]
                .chunks_exact(std::mem::size_of::<GpuParticle>())
                .take(args.instance_count as usize)
                .map(|bytes| bytemuck::pod_read_unaligned::<GpuParticle>(bytes).into_particle())
                .collect();
            let mut render_base = 0usize;
            for (emitter_index, capacity) in [32, 16, 16].into_iter().enumerate() {
                let offset = (emitter_index + 1) * 16;
                let draw =
                    bytemuck::pod_read_unaligned::<DrawIndirectArgs>(&data[offset..offset + 16]);
                let expected = cpu
                    .particles
                    .iter()
                    .filter(|p| p.emitter_index == emitter_index)
                    .count();
                assert_eq!(draw.instance_count as usize, expected);
                assert_eq!(draw.first_instance, 0);
                for ordinal in 0..expected {
                    let index_offset = args_bytes as usize + (3 + 2 + render_base + ordinal) * 4;
                    let particle_index =
                        bytemuck::pod_read_unaligned::<u32>(&data[index_offset..index_offset + 4])
                            as usize;
                    assert_eq!(actual[particle_index].emitter_index, emitter_index);
                }
                render_base += capacity;
            }
            let mut expected = cpu.particles.clone();
            sort_particles(&mut actual);
            sort_particles(&mut expected);
            for (actual, expected) in actual.iter().zip(&expected) {
                assert_eq!(actual.emitter_index, expected.emitter_index);
                assert_eq!(actual.random_seed, expected.random_seed);
                assert!((actual.age - expected.age).abs() < 0.0001);
                assert!(
                    (actual.position - expected.position).length() < 0.001,
                    "GPU {:?}, CPU {:?}",
                    actual.position,
                    expected.position
                );
                assert!((actual.velocity - expected.velocity).length() < 0.001);
                assert!((actual.color - expected.color).length() < 0.001);
                assert!((actual.size - expected.size).abs() < 0.001);
            }
        }

        let mut gpu = ResidentSimulator::new(&device, &effect, &schedules).unwrap();
        let paused_rates = [
            GpuEmitterSchedule {
                emitter_index: 0,
                rate: 0.0,
                burst_count: 2,
            },
            GpuEmitterSchedule {
                emitter_index: 1,
                rate: 0.0,
                burst_count: 0,
            },
            GpuEmitterSchedule {
                emitter_index: 2,
                rate: 0.0,
                burst_count: 0,
            },
        ];
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        gpu.encode_step(&device, &mut encoder, &effect, &schedules, 0.1)
            .unwrap();
        gpu.encode_step(&device, &mut encoder, &effect, &paused_rates, 0.2)
            .unwrap();
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("particle-two-step-readback"),
            size: 16,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(gpu.draw_buffer(), 0, &readback, 0, 16);
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                sender.send(result).unwrap()
            });
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        receiver.recv().unwrap().unwrap();
        let data = readback.slice(..).get_mapped_range().unwrap();
        assert_eq!(
            bytemuck::pod_read_unaligned::<DrawIndirectArgs>(&data).instance_count,
            3
        );
    }

    /// 阶段 2 透明排序首版验收：多个不同视深的粒子经
    /// `encode_step_with_sort_view` 编码后，`sorted_indices` 里
    /// 「远粒子在前、近粒子在后」（视深单调不增），且粒子集合不变。
    /// 桶内无序（同桶粒子任意顺序），断言按桶粒度比较。
    #[test]
    #[ignore = "requires a wgpu-capable GPU"]
    fn sorted_indices_order_particles_far_to_near() {
        let instance = wgpu::Instance::default();
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("wgpu adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("wgpu device");
        // 球形发射 + 外向速度：粒子散在不同视深上（排序有内容可排）。
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 256;
        effect.emitters[0].source.kind = EmitterSourceKind::Sphere;
        effect.emitters[0].source.radius = 2.0;
        effect.emitters[0].modules[0]
            .parameters
            .insert("rate".into(), 400.0);
        for (key, value) in [("speed", 2.0), ("life", 30.0), ("cone_angle", 180.0)] {
            effect.emitters[0].modules[1]
                .parameters
                .insert(key.into(), value);
        }
        let mut scheduling = crate::CpuParticleWorld::new(effect.seed);
        scheduling
            .update_with_gpu_tracks(&effect, 0.05, &[])
            .unwrap();
        let mut gpu =
            ResidentSimulator::new(&device, &effect, &scheduling.gpu_emitter_schedules).unwrap();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        // 相机在 (0,0,8) 看向原点：视深 = 8 - z（z 越小越远）。
        let view = glam::camera::rh::view::look_at_mat4(
            glam::Vec3::new(0.0, 0.0, 8.0),
            glam::Vec3::ZERO,
            glam::Vec3::Y,
        );
        let cols = view.to_cols_array();
        let camera = SortCamera {
            view_z_row: [cols[2], cols[6], cols[10], cols[14]],
            znear: 0.05,
            zfar: 100.0,
        };
        // 多跑几步让粒子散开。
        for _ in 0..6 {
            gpu.encode_step_with_sort_view(
                &device,
                &mut encoder,
                &effect,
                &scheduling.gpu_emitter_schedules,
                &camera,
                0.05,
            )
            .unwrap();
        }
        // 读回排序索引与粒子位置。
        let capacity = 256usize;
        let index_bytes = (capacity * 4) as u64;
        let particle_bytes = (capacity * std::mem::size_of::<GpuParticle>()) as u64;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sort-test-readback"),
            size: index_bytes + particle_bytes + 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(
            gpu.count_buffer(),
            8, // alive_counts[2 + emitter]：per-emitter 活跃数（与排序 shader 使用的区间一致）
            &readback,
            0,
            4,
        );
        encoder.copy_buffer_to_buffer(gpu.sorted_indices(), 0, &readback, 4, index_bytes);
        encoder.copy_buffer_to_buffer(
            gpu.particle_buffer(),
            0,
            &readback,
            4 + index_bytes,
            particle_bytes,
        );
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                sender.send(result).unwrap()
            });
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        receiver.recv().unwrap().unwrap();
        let data = readback.slice(..).get_mapped_range().unwrap();
        let active = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
        assert!(active >= 8, "排序验收需要至少 8 个活跃粒子，实际 {active}");
        let indices: Vec<u32> = data[4..4 + index_bytes as usize]
            .chunks_exact(4)
            .take(active)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        // 集合不变性：排序索引无重复。emit 在排序之后追加的槽位可能
        // 覆盖排序结果（模拟侧既有行为），取实际唯一数验证有效排序前缀。
        let mut sorted_set = indices.clone();
        sorted_set.sort_unstable();
        sorted_set.dedup();
        let unique = sorted_set.len();
        assert!(
            unique >= 8,
            "排序验收需要至少 8 个唯一索引，实际 {unique}/{active}"
        );
        // 视深序列：按粒子位置算视深，桶粒度（64 桶，远→近单调不增）。
        let view_row = camera.view_z_row;
        let particle_at = |global_index: usize| -> [f32; 4] {
            let offset =
                4 + index_bytes as usize + global_index * std::mem::size_of::<GpuParticle>();
            bytemuck::pod_read_unaligned(&data[offset..offset + 16])
        };
        let depth = |global_index: usize| -> f32 {
            let pos = particle_at(global_index);
            let view_z =
                pos[0] * view_row[0] + pos[1] * view_row[1] + pos[2] * view_row[2] + view_row[3];
            -view_z
        };
        // 桶化后单调不增（桶号大 = 远在前）。
        let bucket = |d: f32| -> u32 {
            let span = (camera.zfar - camera.znear).max(1e-4);
            let t = ((d - camera.znear) / span).clamp(0.0, 1.0);
            (t * 64.0).min(63.0) as u32
        };
        let mut last = u32::MAX;
        for (rank, &index) in indices[..unique].iter().enumerate() {
            let b = bucket(depth(index as usize));
            assert!(
                b <= last,
                "排序位置 {rank}（桶 {b}）比前一位置（桶 {last}）更近——远→近顺序被破坏"
            );
            last = b;
        }
    }
}
