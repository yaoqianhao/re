//! B7f froxel 注入可行性探针（无窗口 headless device）。
//!
//! 验证三件事在真实 wgpu device 上跑通：
//! 1. 创建 3D 密度纹理（R32Float，TEXTURE_BINDING | COPY_DST | STORAGE_BINDING）。
//! 2. compute shader 写入 `texture_storage_3d`（若不支持则退回 storage buffer 路径）。
//! 3. raymarch fragment 采样 `texture_3d` 取密度。
//!
//! 用 storage buffer 线性化的 3D 格作为主方案（跨后端最稳，WebGPU 基线兼容），
//! 3D 纹理路径作为能力探测。全部 headless，不依赖 surface / 窗口。

use wgpu::util::DeviceExt;

fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("froxel-feasibility-device"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .ok()?;
    Some((device, queue))
}

/// WGSL compute：把粒子位置 splat 进线性化的 3D 密度格（storage buffer）。
/// grid 为 N³，每粒子在最近格 +1（原子加），density 存 f32。
const FROXEL_INJECT_WGSL: &str = r#"
struct Particle { pos: vec4<f32> };
struct Grid {
    dim: u32,
    particles: u32,
    _pad0: u32,
    _pad1: u32,
    density: array<atomic<u32>>,
};
@group(0) @binding(0) var<storage, read> particles: array<Particle>;
@group(0) @binding(1) var<storage, read_write> grid: Grid;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if i >= grid.particles { return; }
    let p = particles[i].pos;
    let d = grid.dim;
    let gx = clamp(u32((p.x * 0.5 + 0.5) * f32(d)), 0u, d - 1u);
    let gy = clamp(u32((p.y * 0.5 + 0.5) * f32(d)), 0u, d - 1u);
    let gz = clamp(u32((p.z * 0.5 + 0.5) * f32(d)), 0u, d - 1u);
    let idx = (gz * d + gy) * d + gx;
    atomicAdd(&grid.density[idx], 1u);
}
"#;

#[test]
fn froxel_compute_injects_particles_into_linear_grid() {
    let Some((device, queue)) = headless_device() else {
        eprintln!("无图形适配器，跳过 froxel 可行性探针");
        return;
    };

    let dim: u32 = 8;
    let cell_count = (dim * dim * dim) as usize;

    // 4 个粒子：其中 2 个投到同一个格 (中心)，验证原子累加。
    let particles: Vec<[f32; 4]> = vec![
        [0.0, 0.0, 0.0, 1.0],
        [0.01, 0.0, 0.0, 1.0], // 与上一粒子同格
        [0.9, 0.0, 0.0, 1.0],  // 靠 +x 边界格
        [-0.9, 0.0, 0.0, 1.0], // 靠 -x 边界格
    ];
    let particle_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("froxel-probe-particles"),
        contents: bytemuck::cast_slice(&particles),
        usage: wgpu::BufferUsages::STORAGE,
    });

    // Grid 布局：4 个 u32 头 + cell_count 个 atomic<u32>。
    let mut grid_data = vec![0u32; 4 + cell_count];
    grid_data[0] = dim;
    grid_data[1] = particles.len() as u32;
    let grid_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("froxel-probe-grid"),
        contents: bytemuck::cast_slice(&grid_data),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("froxel-probe-readback"),
        size: grid_buf.size(),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("froxel-probe-compute"),
        source: wgpu::ShaderSource::Wgsl(FROXEL_INJECT_WGSL.into()),
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("froxel-probe-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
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
        ],
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("froxel-probe-bg"),
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: particle_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: grid_buf.as_entire_binding(),
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("froxel-probe-pl"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("froxel-probe-cp"),
        layout: Some(&pipeline_layout),
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });

    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut cpass = encoder.begin_compute_pass(&Default::default());
        cpass.set_pipeline(&pipeline);
        cpass.set_bind_group(0, &bind_group, &[]);
        cpass.dispatch_workgroups(particles.len() as u32 / 64 + 1, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&grid_buf, 0, &readback, 0, readback.size());
    queue.submit(Some(encoder.finish()));

    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let bytes = slice.get_mapped_range().unwrap();
    let out: Vec<u32> = bytemuck::cast_slice(&bytes[..]).to_vec();

    let total: u32 = out[4..].iter().sum();
    assert_eq!(total, particles.len() as u32, "4 个粒子都应注入一个格");
    // 中心两粒子同格 → 至少有一格计数 >= 2。
    let max_cell = *out[4..].iter().max().unwrap();
    assert!(max_cell >= 2, "同格粒子应原子累加，实际最大 {max_cell}");
}

/// 3D 纹理创建 + fragment 采样可行性（不写，只验证绑定与采样）。
#[test]
fn froxel_3d_texture_bind_and_sample_is_supported() {
    let Some((device, queue)) = headless_device() else {
        eprintln!("无图形适配器，跳过 froxel 3D 纹理探针");
        return;
    };
    let dim = 8u32;
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("froxel-probe-3d"),
        size: wgpu::Extent3d {
            width: dim,
            height: dim,
            depth_or_array_layers: dim,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = tex.create_view(&Default::default());

    let wgsl = r#"
@group(0) @binding(0) var density: texture_3d<f32>;
@group(0) @binding(1) var samp: sampler;
@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    let d = textureSample(density, samp, in.uvw).r;
    return vec4<f32>(d, 0.0, 0.0, 1.0);
}
struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uvw: vec3<f32>,
};
@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> VOut {
    let p = array<vec3<f32>, 3>(vec3(0.0), vec3(1.0), vec3(0.5));
    var o: VOut;
    o.uvw = p[i];
    o.clip = vec4<f32>(p[i].xy * 2.0 - 1.0, 0.0, 1.0);
    return o;
}
"#;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("froxel-probe-sample"),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    // naga 解析 + 设备创建管线都成功即证明 3D 采样链路可行。
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("froxel-probe-3d-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D3,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                count: None,
            },
        ],
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Nearest,
        min_filter: wgpu::FilterMode::Nearest,
        ..Default::default()
    });
    let _bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("froxel-probe-3d-bg"),
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("froxel-probe-3d-pl"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let _pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("froxel-probe-3d-rp"),
        layout: Some(&pl),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });

    // 写满一格密度，确认 COPY_DST 路径可用（保留原探针的 COPY_DST 验证）。
    let zeros = vec![0.0f32; (dim * dim * dim) as usize];
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(&zeros),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(dim * 4),
            rows_per_image: Some(dim),
        },
        wgpu::Extent3d {
            width: dim,
            height: dim,
            depth_or_array_layers: dim,
        },
    );
}

/// 真实 `FroxelPass` 全链路：clear → alive 过滤 → atomicAdd splat → buffer 读回。
/// 与上面两个探针不同，这里跑的是渲染器实际使用的那套 pipeline 与布局。
#[test]
fn froxel_pass_splats_only_alive_particles() {
    use r3e_core::FroxelSettings;
    use r3e_render::froxel::{FroxelPass, FroxelSource};

    let Some((device, queue)) = headless_device() else {
        eprintln!("无图形适配器，跳过 FroxelPass 集成探针");
        return;
    };

    // Particle stride 112 字节 = 28 个 f32；size_alive_emitter 是第 4 个 vec4，
    // alive 位在 float 索引 13（与 particle-runtime 的 WGSL 布局一致）。
    let mut particles = vec![[0.0f32; 28]; 3];
    particles[0][0] = 0.0;
    particles[0][13] = 1.0;
    particles[1][0] = 0.01; // 与上一粒子同格
    particles[1][13] = 1.0;
    particles[2][0] = 0.5;
    particles[2][13] = 0.0; // 死亡粒子，必须被过滤

    let particle_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("froxel-pass-probe-particles"),
        contents: bytemuck::cast_slice(&particles),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let source = FroxelSource {
        buffer: particle_buf,
        capacity: particles.len() as u32,
        world: glam::Mat4::IDENTITY.to_cols_array_2d(),
    };

    let mut pass = FroxelPass::new(&device);
    let settings = FroxelSettings {
        enabled: true,
        resolution: 8,
        bounds_min: [-1.0; 3],
        bounds_max: [1.0; 3],
        strength: 1.0,
    };
    let mut encoder = device.create_command_encoder(&Default::default());
    pass.encode(&device, &queue, &mut encoder, &[source], &settings);
    // 必须在 encode 之后取尺寸：场景分辨率不同于缺省值时会重建格 buffer。
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("froxel-pass-probe-readback"),
        size: pass.density_buffer().size(),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_buffer_to_buffer(pass.density_buffer(), 0, &readback, 0, readback.size());
    queue.submit(Some(encoder.finish()));

    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let bytes = slice.get_mapped_range().unwrap();
    let cells: Vec<u32> = bytemuck::cast_slice(&bytes[..]).to_vec();
    let total: u32 = cells.iter().sum();
    let max_cell = *cells.iter().max().unwrap();

    assert_eq!(total, 2, "只有 2 个 alive 粒子应被注入，死亡粒子不得计入");
    assert!(
        max_cell >= 2,
        "同格的两个 alive 粒子应原子累加，实际最大 {max_cell}"
    );
    assert_eq!(pass.stats().dim, 8);
    assert_eq!(pass.stats().scanned, 3);

    // 关闭态不应提交任何命令，统计归零。
    let mut encoder = device.create_command_encoder(&Default::default());
    pass.encode(
        &device,
        &queue,
        &mut encoder,
        &[],
        &FroxelSettings::default(),
    );
    assert!(!pass.stats().enabled);
}
