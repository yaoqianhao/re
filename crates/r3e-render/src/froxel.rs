//! B7f froxel 注入：把 GPU 粒子位置原子 splat 进线性化 3D 密度格。
//!
//! 每帧一个 compute pass：先 `atomicStore` 清零整格，再对每个 GPU 粒子实例
//! dispatch 一次 `inject`（读该实例的双缓冲当前粒子 buffer，按 alive 标记与
//! 世界包围盒过滤，乘实例 world 变换后落到格心）。
//!
//! 密度 buffer 同时被 `volfog.wgsl` 以 `var<storage, read>` 采样，叠加到程序噪声
//! 密度场上。关闭态一个 GPU 命令都不发，旧场景逐像素不变。
//!
//! 数值口径（世界坐标 → 格 / 线性化索引 / alive 判据）由
//! `r3e_core::volumetric_fog::{froxel_cell_index, FroxelSettings}` 锁定。

use bytemuck::{Pod, Zeroable};
use r3e_core::FroxelSettings;

/// 每轴默认格数：与 `r3e_core::DEFAULT_FROXEL_RESOLUTION` 同源。
pub const DEFAULT_FROXEL_DIM: u32 = r3e_core::DEFAULT_FROXEL_RESOLUTION;

/// 与 `froxel.wgsl::FroxelParams` 逐字段一致（96 字节，16 对齐）。
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct FroxelParams {
    bounds_min_count: [f32; 4],
    bounds_max_dim: [f32; 4],
    world: [[f32; 4]; 4],
}

const _: () = assert!(std::mem::size_of::<FroxelParams>() == 96);
const _: () = assert!(std::mem::size_of::<FroxelParams>() % 16 == 0);

/// 一个待注入的 GPU 粒子实例。`buffer` 是 `ResidentSimulator` 双缓冲里的当前 buffer，
/// `capacity` 是槽位数，`world` 是实例的 local→world 矩阵。
#[derive(Clone)]
pub struct FroxelSource {
    pub buffer: wgpu::Buffer,
    pub capacity: u32,
    pub world: [[f32; 4]; 4],
}

/// 本帧 froxel 统计，供探针与测试读取。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FroxelStats {
    /// 是否真的提交了 compute pass。
    pub enabled: bool,
    /// 本帧注入的实例数。
    pub sources: u32,
    /// 每轴格数。
    pub dim: u32,
    /// 本帧 dispatch 覆盖的粒子槽位数（含被 alive/包围盒过滤掉的）。
    pub scanned: u32,
}

pub struct FroxelPass {
    dim: u32,
    grid_buffer: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    clear_pipeline: wgpu::ComputePipeline,
    inject_pipeline: wgpu::ComputePipeline,
    clear_params: wgpu::Buffer,
    clear_bind_group: wgpu::BindGroup,
    inject_params: Vec<wgpu::Buffer>,
    dummy_particles: wgpu::Buffer,
    stats: FroxelStats,
    /// 诊断读回计数（`R3E_FROXEL_DIAG=1` 时每 60 帧打印格占用，默认零开销）。
    diag_frames: u32,
}

impl FroxelPass {
    pub fn new(device: &wgpu::Device) -> Self {
        let dim = DEFAULT_FROXEL_DIM;
        let grid_buffer = create_grid(device, dim);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r3e-froxel-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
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
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("r3e-froxel-pl"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("r3e-froxel-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("froxel.wgsl").into()),
        });
        let compute_pipeline = |entry_point: &'static str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry_point),
                layout: Some(&pipeline_layout),
                module: &shader,
                entry_point: Some(entry_point),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let clear_pipeline = compute_pipeline("clear");
        let inject_pipeline = compute_pipeline("inject");

        let clear_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-froxel-clear-params"),
            size: std::mem::size_of::<FroxelParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // clear 的 shader 不读 particles，但仍绑定一个合法 buffer 填布局。
        let dummy_particles = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-froxel-dummy-particles"),
            size: 112,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let clear_bind_group = make_bind_group(
            device,
            &layout,
            &clear_params,
            &dummy_particles,
            &grid_buffer,
        );

        Self {
            dim,
            grid_buffer,
            layout,
            clear_pipeline,
            inject_pipeline,
            clear_params,
            clear_bind_group,
            inject_params: Vec::new(),
            dummy_particles,
            stats: FroxelStats::default(),
            diag_frames: 0,
        }
    }

    /// 当前密度 buffer：`volfog.wgsl` 以 storage read 采样，布局固定 `array<u32>`。
    pub fn density_buffer(&self) -> &wgpu::Buffer {
        &self.grid_buffer
    }

    pub fn stats(&self) -> FroxelStats {
        self.stats
    }

    /// 场景切换 / 分辨率改动后按需重建格 buffer 与 clear 绑定。
    fn ensure_dim(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, dim: u32) {
        if dim == self.dim {
            return;
        }
        self.dim = dim;
        self.grid_buffer = create_grid(device, dim);
        self.clear_bind_group = make_bind_group(
            device,
            &self.layout,
            &self.clear_params,
            &self.dummy_particles,
            &self.grid_buffer,
        );
        let params = FroxelParams {
            bounds_min_count: [0.0; 4],
            bounds_max_dim: [0.0, 0.0, 0.0, dim as f32],
            world: glam::Mat4::IDENTITY.to_cols_array_2d(),
        };
        queue.write_buffer(&self.clear_params, 0, bytemuck::bytes_of(&params));
    }

    /// 提交本帧注入。关闭 / 无粒子源时不发任何 GPU 命令。
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        sources: &[FroxelSource],
        settings: &FroxelSettings,
    ) {
        log::debug!(
            "[B7f] encode: enabled={} strength={} sources={}",
            settings.enabled,
            settings.strength,
            sources.len()
        );
        if settings.is_neutral() || sources.is_empty() {
            self.stats = FroxelStats::default();
            return;
        }
        let dim = settings.resolution;
        if dim != self.dim {
            self.ensure_dim(device, queue, dim);
        }
        // clear 参数首次创建时也要写一次（new 里 dim 未变，ensure_dim 不会触发）。
        let clear_params = FroxelParams {
            bounds_min_count: [0.0; 4],
            bounds_max_dim: [0.0, 0.0, 0.0, dim as f32],
            world: glam::Mat4::IDENTITY.to_cols_array_2d(),
        };
        queue.write_buffer(&self.clear_params, 0, bytemuck::bytes_of(&clear_params));

        while self.inject_params.len() < sources.len() {
            self.inject_params.push(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("r3e-froxel-inject-params"),
                size: std::mem::size_of::<FroxelParams>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }

        let mut bind_groups = Vec::with_capacity(sources.len());
        let mut scanned = 0u32;
        for (slot, source) in sources.iter().enumerate() {
            let params = FroxelParams {
                bounds_min_count: [
                    settings.bounds_min[0],
                    settings.bounds_min[1],
                    settings.bounds_min[2],
                    source.capacity as f32,
                ],
                bounds_max_dim: [
                    settings.bounds_max[0],
                    settings.bounds_max[1],
                    settings.bounds_max[2],
                    dim as f32,
                ],
                world: source.world,
            };
            queue.write_buffer(&self.inject_params[slot], 0, bytemuck::bytes_of(&params));
            bind_groups.push(make_bind_group(
                device,
                &self.layout,
                &self.inject_params[slot],
                &source.buffer,
                &self.grid_buffer,
            ));
            scanned += source.capacity;
        }

        let cells = dim * dim * dim;
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("r3e-froxel"),
                timestamp_writes: None,
            });
            // 同一 compute pass 内连续 dispatch 之间有隐式 storage barrier，
            // 后一个 inject 一定看到前一个 clear 的清零结果。
            pass.set_pipeline(&self.clear_pipeline);
            pass.set_bind_group(0, &self.clear_bind_group, &[]);
            pass.dispatch_workgroups(cells.div_ceil(64), 1, 1);
            pass.set_pipeline(&self.inject_pipeline);
            for (bg, source) in bind_groups.iter().zip(sources) {
                pass.set_bind_group(0, bg, &[]);
                pass.dispatch_workgroups(source.capacity.div_ceil(64), 1, 1);
            }
        }
        self.stats = FroxelStats {
            enabled: true,
            sources: sources.len() as u32,
            dim,
            scanned,
        };

        // 诊断开关：把上一帧的格占用读回并打印（只给排查用，默认不跑）。
        self.diag_frames += 1;
        if std::env::var_os("R3E_FROXEL_DIAG").is_some() && self.diag_frames % 60 == 0 {
            self.debug_readback(device, queue);
        }
    }

    fn debug_readback(&self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r3e-froxel-diag-readback"),
            size: self.grid_buffer.size(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(
            &self.grid_buffer,
            0,
            &readback,
            0,
            readback.size(),
        );
        queue.submit(Some(encoder.finish()));
        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        if rx.recv().ok().and_then(|r| r.ok()).is_none() {
            return;
        }
        let bytes = slice.get_mapped_range().unwrap();
        let cells: &[u32] = bytemuck::cast_slice(&bytes[..]);
        let nonzero = cells.iter().filter(|&&v| v > 0).count();
        let total: u32 = cells.iter().sum();
        let max_cell = cells.iter().copied().max().unwrap_or(0);
        log::warn!(
            "[B7f][diag] cells={} nonzero={} total={} max={} dim={}",
            cells.len(),
            nonzero,
            total,
            max_cell,
            self.dim
        );
    }
}

fn create_grid(device: &wgpu::Device, dim: u32) -> wgpu::Buffer {
    let cells = (dim * dim * dim) as u64;
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("r3e-froxel-grid"),
        size: cells * std::mem::size_of::<u32>() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

fn make_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    params: &wgpu::Buffer,
    particles: &wgpu::Buffer,
    grid: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("r3e-froxel-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: particles.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: grid.as_entire_binding(),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn froxel_params_layout_matches_wgsl() {
        assert_eq!(std::mem::size_of::<FroxelParams>(), 96);
        assert_eq!(std::mem::size_of::<FroxelParams>() % 16, 0);
    }

    #[test]
    fn shader_contains_clear_inject_and_alive_filter() {
        let wgsl = include_str!("froxel.wgsl");
        for token in [
            "fn clear",
            "fn inject",
            "size_alive_emitter.y <= 0.5",
            "atomicStore(&grid.density[gid.x], 0u)",
            "atomicAdd(&grid.density[idx], 1u)",
            "(cell.z * d + cell.y) * d + cell.x",
        ] {
            assert!(wgsl.contains(token), "WGSL 缺少契约片段: {token}");
        }
    }
}
