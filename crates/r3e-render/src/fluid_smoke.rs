//! B13 3D Navier–Stokes 流体烟雾求解的 GPU 侧：一个 compute pass 内完成
//! 注入 → 速度对流 → 散度 → Jacobi 压力投影 → 梯度回减 → 旋度约束 → 密度对流。
//!
//! 所有场装进同一个 `array<vec4<f32>>` storage buffer 的 8 个分区，ping-pong
//! 通过 uniform 里的区索引切换，避免绑定别名。每步写 params 环的一个槽，
//! 用 dynamic uniform offset 在同一 compute pass 内切换。
//!
//! 输出的密度区（vec4 的 x 分量）由 `density_buffer()` + `density_offset()`
//! 暴露给 `volfog.wgsl` 采样。关闭态零 GPU 命令，旧场景逐像素一致。

use bytemuck::{Pod, Zeroable};
use r3e_core::FluidSmokeSettings;

/// 每步 dispatch 的 workgroup 大小，与 WGSL 一致。
const WORKGROUP: u32 = 64;
/// 参数环槽数：足够覆盖 inject + advect_v + divergence + clear + N×jacobi + gradient + curl + vorticity + advect_d。
const PARAM_SLOTS: usize = 40;
/// uniform dynamic offset 对齐（wgpu 要求 256）。
const PARAM_STRIDE: u64 = 256;

/// 与 `fluid_smoke.wgsl::FluidParams` 逐字段一致，11×vec4 = 176 字节（槽按 256 对齐）。
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct FluidParams {
    bounds_min_dim: [f32; 4],
    bounds_max_dt: [f32; 4],
    forces: [f32; 4],
    emitter: [f32; 4],
    source: [f32; 4],
    off_ab: [u32; 4],
    off_cd: [u32; 4],
    ping: [u32; 4],
    solve: [f32; 4],
    solve2: [f32; 4],
    couple: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<FluidParams>() == 176);

/// 本帧 compute 统计。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FluidSmokeStats {
    pub enabled: bool,
    pub dim: u32,
    pub cells: u32,
    /// 本帧提交的 dispatch 数（含 N 次 Jacobi）。
    pub dispatches: u32,
    /// 是否走了粒子源分支。
    pub particle_source: bool,
    /// Phase 5：本帧是否绑定了外部风场耦合。
    pub wind_coupled: bool,
    /// Phase 5：本帧是否绑定了粒子密度耦合。
    pub particle_coupled: bool,
}

/// 分区布局（以 vec4 为单位，每格一个 vec4）。
#[derive(Clone, Copy, Debug)]
struct Layout {
    cells: u32,
    vel_a: u32,
    vel_b: u32,
    den_a: u32,
    den_b: u32,
    pre_a: u32,
    pre_b: u32,
    div: u32,
    curl: u32,
    total: u32,
}

impl Layout {
    fn new(dim: u32) -> Self {
        let c = dim * dim * dim;
        Self {
            cells: c,
            vel_a: 0,
            vel_b: c,
            den_a: c * 2,
            den_b: c * 3,
            pre_a: c * 4,
            pre_b: c * 5,
            div: c * 6,
            curl: c * 7,
            total: c * 8,
        }
    }
}

pub struct FluidSmokePass {
    dim: u32,
    layout: Layout,
    field: wgpu::Buffer,
    params: wgpu::Buffer,
    froxel_placeholder: wgpu::Buffer,
    /// Phase 5：耦合场缓冲（每格 vec4，xyz=外部介质流速，w=粒子密度）。
    coupling: wgpu::Buffer,
    /// 无耦合时的合法占位绑定（WGSL 不会读）。
    coupling_placeholder: wgpu::Buffer,
    bind_group_layout: wgpu::BindGroupLayout,
    /// Phase 7：绑定组缓存（仅 froxel 源或耦合开关变化时重建）。
    bind_group: Option<wgpu::BindGroup>,
    bg_key: (usize, bool),
    pipelines: Pipelines,
    stats: FluidSmokeStats,
    /// 当前速度/密度所在区（0=A, 1=B）；帧间持久，保证连续对流。
    vel_bank: u32,
    den_bank: u32,
    /// Phase 5：本帧待消费的耦合场（渲染器 `set_fluid_coupling` 写入，`encode` 取走）。
    pending_coupling: Option<r3e_core::FluidCouplingField>,
}

struct Pipelines {
    inject: wgpu::ComputePipeline,
    advect_velocity: wgpu::ComputePipeline,
    divergence: wgpu::ComputePipeline,
    clear_pressure: wgpu::ComputePipeline,
    pressure_jacobi: wgpu::ComputePipeline,
    subtract_gradient: wgpu::ComputePipeline,
    curl: wgpu::ComputePipeline,
    vorticity: wgpu::ComputePipeline,
    advect_density: wgpu::ComputePipeline,
}

fn make_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    entry: &'static str,
) -> wgpu::ComputePipeline {
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(entry),
        layout: Some(layout),
        module,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    })
}

impl FluidSmokePass {
    pub fn new(device: &wgpu::Device) -> Self {
        let dim = r3e_core::DEFAULT_FLUID_RESOLUTION;
        let layout = Layout::new(dim);
        let field = create_field(device, layout.total);
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-fluid-params"),
            size: PARAM_STRIDE * PARAM_SLOTS as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let froxel_placeholder = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-fluid-froxel-placeholder"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let coupling = create_coupling_buffer(device, dim);
        let coupling_placeholder = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-fluid-coupling-placeholder"),
            size: 16,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-fluid-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: Some(
                            std::num::NonZeroU64::new(std::mem::size_of::<FluidParams>() as u64)
                                .unwrap(),
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("r3e-fluid-pl"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("r3e-fluid-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("fluid_smoke.wgsl").into()),
        });
        let pipelines = Pipelines {
            inject: make_pipeline(device, &pipeline_layout, &module, "inject"),
            advect_velocity: make_pipeline(device, &pipeline_layout, &module, "advect_velocity"),
            divergence: make_pipeline(device, &pipeline_layout, &module, "divergence"),
            clear_pressure: make_pipeline(device, &pipeline_layout, &module, "clear_pressure"),
            pressure_jacobi: make_pipeline(device, &pipeline_layout, &module, "pressure_jacobi"),
            subtract_gradient: make_pipeline(
                device,
                &pipeline_layout,
                &module,
                "subtract_gradient",
            ),
            curl: make_pipeline(device, &pipeline_layout, &module, "curl"),
            vorticity: make_pipeline(device, &pipeline_layout, &module, "vorticity"),
            advect_density: make_pipeline(device, &pipeline_layout, &module, "advect_density"),
        };
        Self {
            dim,
            layout,
            field,
            params,
            froxel_placeholder,
            coupling,
            coupling_placeholder,
            bind_group_layout,
            bind_group: None,
            bg_key: (0, false),
            pipelines,
            stats: FluidSmokeStats::default(),
            vel_bank: 0,
            den_bank: 0,
            pending_coupling: None,
        }
    }

    /// Phase 5：写入待消费的耦合场（下一帧 `encode` 取走并上传；`None` 清空）。
    pub fn set_pending_coupling(&mut self, coupling: Option<r3e_core::FluidCouplingField>) {
        self.pending_coupling = coupling;
    }

    /// 取走待消费的耦合场（每帧消费一次，避免跨帧残留）。
    pub fn take_pending_coupling(&mut self) -> Option<r3e_core::FluidCouplingField> {
        self.pending_coupling.take()
    }

    /// 密度 storage buffer（整个 field buffer，volfog 以 `array<vec4<f32>>` 采样）。
    pub fn density_buffer(&self) -> &wgpu::Buffer {
        &self.field
    }

    /// 当前密度区起始格偏移（以 vec4 为单位）。volfog 用它定位 `field[base+idx].x`。
    pub fn density_offset(&self) -> u32 {
        if self.den_bank == 1 {
            self.layout.den_b
        } else {
            self.layout.den_a
        }
    }

    pub fn stats(&self) -> FluidSmokeStats {
        self.stats
    }

    /// 分辨率变化时重建 field buffer 与绑定组（froxel 源 buffer 也重绑）。
    fn ensure_dim(&mut self, device: &wgpu::Device, dim: u32) {
        if dim == self.dim {
            return;
        }
        self.dim = dim;
        self.layout = Layout::new(dim);
        self.field = create_field(device, self.layout.total);
        self.coupling = create_coupling_buffer(device, dim);
        // 场 / 耦合缓冲已重建：旧绑定组失效。
        self.bind_group = None;
    }

    /// 提交本帧求解。关闭 / 非法配置时不发任何 GPU 命令。
    /// `froxel_grid` 是 B7f 的密度格（粒子源模式读取）。
    /// Phase 5：`coupling` 是 CPU 构建的耦合场（外部风 / 粒子密度），网格不匹配或为 `None`
    /// 时忽略（`couple.w = 0`，旧场景逐位一致）。
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        settings: &FluidSmokeSettings,
        froxel_grid: &wgpu::Buffer,
        froxel_dim: u32,
        coupling: Option<&r3e_core::FluidCouplingField>,
    ) {
        if settings.is_neutral() {
            self.stats = FluidSmokeStats::default();
            return;
        }
        let s = settings.sanitized();
        if s.is_neutral() {
            self.stats = FluidSmokeStats::default();
            return;
        }
        self.ensure_dim(device, s.resolution);
        // Phase 5：耦合场必须与烟雾网格几何一致；不一致视为无耦合。
        let coupled = s.has_coupling()
            && coupling.is_some_and(|c| c.matches_settings(&s) && !c.cells.is_empty());
        if coupled {
            if let Some(c) = coupling {
                queue.write_buffer(&self.coupling, 0, bytemuck::cast_slice(&c.cells));
            }
        }
        let coupling_ref = if coupled {
            &self.coupling
        } else {
            &self.coupling_placeholder
        };
        // 粒子源时重绑真实 froxel buffer；程序源绑占位避免未使用绑定非法。
        let froxel_ref = if s.source_mode == r3e_core::FluidSourceMode::Particles {
            froxel_grid
        } else {
            &self.froxel_placeholder
        };
        // Phase 7：仅 froxel 源 / 耦合绑定变化时重建绑定组（稳态每帧零重建）。
        let bg_key = (froxel_ref as *const wgpu::Buffer as usize, coupled);
        if self.bind_group.is_none() || self.bg_key != bg_key {
            self.bg_key = bg_key;
            self.bind_group = Some(make_bind_group(
                device,
                &self.bind_group_layout,
                &self.params,
                &self.field,
                froxel_ref,
                coupling_ref,
            ));
        }

        let layout = self.layout;
        let d = s.resolution as f32;
        let ext = [
            s.bounds_max[0] - s.bounds_min[0],
            s.bounds_max[1] - s.bounds_min[1],
            s.bounds_max[2] - s.bounds_min[2],
        ];
        let dt_cells = [
            s.dt * d / ext[0].max(0.001),
            s.dt * d / ext[1].max(0.001),
            s.dt * d / ext[2].max(0.001),
        ];
        let source_mode = match s.source_mode {
            r3e_core::FluidSourceMode::Programmatic => 0.0,
            r3e_core::FluidSourceMode::Particles => 1.0,
        };

        // ping-pong 状态：0=A, 1=B，帧间持久。每步源=cur，目标=1-cur。
        let mut vel_cur = self.vel_bank;
        let mut den_cur = self.den_bank;
        let mut slot = 0usize;

        // Phase 7：参数环先写满本地缓冲，compute pass 结束后一次 `write_buffer` 提交，
        // 替代原先每步一次的小块写入（默认 8 次压力迭代下 19 次 → 1 次）。
        let mut ring = [0u8; PARAM_STRIDE as usize * PARAM_SLOTS];
        let mut used_slots = 0usize;
        let mut write = |slot: usize, vc: u32, dc: u32, pre_src: u32, pre_dst: u32| {
            let p = FluidParams {
                bounds_min_dim: [s.bounds_min[0], s.bounds_min[1], s.bounds_min[2], d],
                bounds_max_dt: [s.bounds_max[0], s.bounds_max[1], s.bounds_max[2], s.dt],
                forces: [s.buoyancy, s.vorticity, s.dissipation, d],
                emitter: [
                    s.emitter_center[0],
                    s.emitter_center[1],
                    s.emitter_center[2],
                    s.emitter_radius,
                ],
                source: [
                    s.emitter_strength,
                    source_mode,
                    froxel_dim as f32,
                    layout.cells as f32,
                ],
                off_ab: [layout.vel_a, layout.vel_b, layout.den_a, layout.den_b],
                off_cd: [layout.pre_a, layout.pre_b, layout.div, layout.curl],
                ping: [vc, 1 - vc, dc, 1 - dc],
                solve: [dt_cells[0], dt_cells[1], dt_cells[2], pre_src as f32],
                solve2: [pre_dst as f32, 0.0, 0.0, 0.0],
                couple: [
                    s.wind_coupling,
                    s.particle_coupling,
                    0.0,
                    if coupled { 1.0 } else { 0.0 },
                ],
            };
            let off = slot * PARAM_STRIDE as usize;
            ring[off..off + std::mem::size_of::<FluidParams>()]
                .copy_from_slice(bytemuck::bytes_of(&p));
            used_slots = used_slots.max(slot + 1);
        };

        // 粒子源的 froxel dim 需要与 fluid dim 一致才按格索引读；把实际 froxel dim
        // 写进 source.z 需要外部传入，这里约定两者同分辨率（样例保证）。
        // 程序源也写 0（占位 buffer 不会被读）。
        let groups = layout.cells.div_ceil(WORKGROUP);
        let mut dispatches = 0u32;

        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("r3e-fluid-ns"),
                timestamp_writes: None,
            });
            let offset = |slot: usize| [(slot as u32) * PARAM_STRIDE as u32];
            let dispatch = |pass: &mut wgpu::ComputePass<'_>,
                            pipeline: &wgpu::ComputePipeline,
                            slot: usize| {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(
                    0,
                    self.bind_group.as_ref().expect("fluid bg"),
                    &offset(slot),
                );
                pass.dispatch_workgroups(groups, 1, 1);
            };

            // 1. 注入源：vel/den 都从 cur → dst
            write(slot, vel_cur, den_cur, 0, 0);
            dispatch(&mut pass, &self.pipelines.inject, slot);
            slot += 1;
            vel_cur ^= 1;
            den_cur ^= 1;
            dispatches += 1;

            // 2. 速度自对流
            write(slot, vel_cur, den_cur, 0, 0);
            dispatch(&mut pass, &self.pipelines.advect_velocity, slot);
            slot += 1;
            vel_cur ^= 1;
            dispatches += 1;

            // 3. 散度（读当前速度写区6）
            write(slot, vel_cur, den_cur, 0, 0);
            dispatch(&mut pass, &self.pipelines.divergence, slot);
            slot += 1;
            dispatches += 1;

            // 4. 清零两个压力区
            write(slot, vel_cur, den_cur, 0, 0);
            dispatch(&mut pass, &self.pipelines.clear_pressure, slot);
            slot += 1;
            write(slot, vel_cur, den_cur, 0, 1);
            dispatch(&mut pass, &self.pipelines.clear_pressure, slot);
            slot += 1;
            dispatches += 2;

            // 5. Jacobi 压力迭代：preA → preB → preA ...
            let mut pre_cur = 0u32;
            for _ in 0..s.pressure_iterations {
                write(slot, vel_cur, den_cur, pre_cur, 1 - pre_cur);
                dispatch(&mut pass, &self.pipelines.pressure_jacobi, slot);
                slot += 1;
                pre_cur ^= 1;
                dispatches += 1;
            }
            // 迭代结束后最终压力在 pre_cur（最后一次写入区）。
            // 注意 write 里 ping 用的是 vc/dc（速度/密度），压力用 solve.w/z。

            // 6. 梯度回减：读最终压力 pre_cur，速度 cur → dst
            write(slot, vel_cur, den_cur, pre_cur, pre_cur);
            dispatch(&mut pass, &self.pipelines.subtract_gradient, slot);
            slot += 1;
            vel_cur ^= 1;
            dispatches += 1;

            // 7. 旋度（读投影后速度写区7）
            write(slot, vel_cur, den_cur, pre_cur, pre_cur);
            dispatch(&mut pass, &self.pipelines.curl, slot);
            slot += 1;
            dispatches += 1;

            // 8. 涡旋约束：速度 cur → dst
            write(slot, vel_cur, den_cur, pre_cur, pre_cur);
            dispatch(&mut pass, &self.pipelines.vorticity, slot);
            slot += 1;
            vel_cur ^= 1;
            dispatches += 1;

            // 9. 密度对流：den cur → dst（vel 用当前）
            write(slot, vel_cur, den_cur, pre_cur, pre_cur);
            dispatch(&mut pass, &self.pipelines.advect_density, slot);
            den_cur ^= 1;
            dispatches += 1;
        }
        debug_assert!(
            used_slots <= PARAM_SLOTS,
            "param ring overflow: {used_slots}"
        );
        queue.write_buffer(&self.params, 0, &ring[..used_slots * PARAM_STRIDE as usize]);

        log::debug!(
            "[B13] fluid encode: dim={} cells={} dispatches={} particle_src={}",
            s.resolution,
            layout.cells,
            dispatches,
            s.source_mode == r3e_core::FluidSourceMode::Particles
        );
        self.vel_bank = vel_cur;
        self.den_bank = den_cur;
        self.stats = FluidSmokeStats {
            enabled: true,
            dim: s.resolution,
            cells: layout.cells,
            dispatches,
            particle_source: s.source_mode == r3e_core::FluidSourceMode::Particles,
            wind_coupled: coupled && s.wind_coupling > 0.0,
            particle_coupled: coupled && s.particle_coupling > 0.0,
        };
    }
}

fn create_field(device: &wgpu::Device, total_vecs: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("r3e-fluid-field"),
        size: total_vecs as u64 * std::mem::size_of::<[f32; 4]>() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

fn create_coupling_buffer(device: &wgpu::Device, dim: u32) -> wgpu::Buffer {
    let cells = (dim as u64).max(1).pow(3);
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("r3e-fluid-coupling"),
        size: cells * std::mem::size_of::<[f32; 4]>() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn make_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    params: &wgpu::Buffer,
    field: &wgpu::Buffer,
    froxel: &wgpu::Buffer,
    coupling: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("r3e-fluid-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: params,
                    offset: 0,
                    size: std::num::NonZeroU64::new(std::mem::size_of::<FluidParams>() as u64),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: field.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: froxel.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: coupling.as_entire_binding(),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b13_fluid_params_layout_matches_wgsl() {
        assert_eq!(std::mem::size_of::<FluidParams>(), 176);
        assert_eq!(std::mem::size_of::<FluidParams>() % 16, 0);
    }

    #[test]
    fn b13_layout_partitions_are_disjoint() {
        let l = Layout::new(8);
        assert_eq!(l.cells, 512);
        assert_eq!(l.vel_a, 0);
        assert_eq!(l.vel_b, 512);
        assert_eq!(l.den_a, 1024);
        assert_eq!(l.den_b, 1536);
        assert_eq!(l.pre_a, 2048);
        assert_eq!(l.pre_b, 2560);
        assert_eq!(l.div, 3072);
        assert_eq!(l.curl, 3584);
        assert_eq!(l.total, 4096);
    }

    #[test]
    fn b13_wgsl_has_all_entry_points_and_pipeline_steps() {
        let wgsl = include_str!("fluid_smoke.wgsl");
        for token in [
            "fn inject",
            "fn advect_velocity",
            "fn divergence",
            "fn clear_pressure",
            "fn pressure_jacobi",
            "fn subtract_gradient",
            "fn curl",
            "fn vorticity",
            "fn advect_density",
            "var<storage, read_write> field",
            "var<storage, read> froxel",
            "var<storage, read> coupling",
            "params.couple.w > 0.5",
            "v = v + (ext.xyz - v) * k",
            "(sum - div) / 6.0",
            "params.forces.y * cross(n, w)",
        ] {
            assert!(wgsl.contains(token), "WGSL 缺少契约片段: {token}");
        }
    }

    #[test]
    fn b13_param_slots_fit_max_jacobi_iterations() {
        // inject(1) + advect_v(1) + div(1) + clear(2) + jacobi(24) + grad(1) + curl(1) + vort(1) + advect_d(1) = 33
        let max_steps = 1 + 1 + 1 + 2 + r3e_core::MAX_FLUID_PRESSURE_ITERATIONS + 1 + 1 + 1 + 1;
        assert!(
            max_steps <= PARAM_SLOTS as u32,
            "参数环槽位不足: {max_steps} > {PARAM_SLOTS}"
        );
    }
}
