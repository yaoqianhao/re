// B7f froxel 注入：GPU 粒子位置 → 线性化 3D 密度格。
//
// 格用 storage buffer 线性化（x 最快：idx = (z*dim + y)*dim + x），
// 这是 WebGPU 基线最稳的路径；先 atomicStore 清零，再逐实例 atomicAdd splat。
// 密度解释在 volfog.wgsl::froxel_density_at 中做三线性采样。

struct Particle {
    position_age: vec4<f32>,
    velocity_life: vec4<f32>,
    color: vec4<f32>,
    size_alive_emitter: vec4<f32>,
    gravity_drag: vec4<f32>,
    collision: vec4<f32>,
    previous_position: vec3<f32>,
    collision_count: u32,
};

struct Grid {
    density: array<atomic<u32>>,
};

struct FroxelParams {
    // xyz = 包围盒最小角，w = 本实例待扫描的粒子槽数（capacity）
    bounds_min_count: vec4<f32>,
    // xyz = 包围盒最大角，w = 每轴格数
    bounds_max_dim: vec4<f32>,
    // 实例的 local → world 变换（粒子 buffer 存 local 坐标）
    world: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> params: FroxelParams;
@group(0) @binding(1) var<storage, read> particles: array<Particle>;
@group(0) @binding(2) var<storage, read_write> grid: Grid;

@compute @workgroup_size(64)
fn clear(@builtin(global_invocation_id) gid: vec3<u32>) {
    let d = u32(params.bounds_max_dim.w);
    let cells = d * d * d;
    if gid.x < cells {
        atomicStore(&grid.density[gid.x], 0u);
    }
}

@compute @workgroup_size(64)
fn inject(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if i >= u32(params.bounds_min_count.w) {
        return;
    }
    let p = particles[i];
    // 与 particle-runtime 的 alive 判据逐字一致：size_alive_emitter.y > 0.5。
    if p.size_alive_emitter.y <= 0.5 {
        return;
    }
    let wpos = params.world * vec4<f32>(p.position_age.xyz, 1.0);
    let lo = params.bounds_min_count.xyz;
    let hi = params.bounds_max_dim.xyz;
    let d = u32(params.bounds_max_dim.w);
    var cell = vec3<u32>(0u);
    let tx = (wpos.x - lo.x) / max(hi.x - lo.x, 0.001);
    let ty = (wpos.y - lo.y) / max(hi.y - lo.y, 0.001);
    let tz = (wpos.z - lo.z) / max(hi.z - lo.z, 0.001);
    if tx < 0.0 || tx > 1.0 || ty < 0.0 || ty > 1.0 || tz < 0.0 || tz > 1.0 {
        return;
    }
    cell.x = min(u32(tx * f32(d)), d - 1u);
    cell.y = min(u32(ty * f32(d)), d - 1u);
    cell.z = min(u32(tz * f32(d)), d - 1u);
    let idx = (cell.z * d + cell.y) * d + cell.x;
    atomicAdd(&grid.density[idx], 1u);
}
