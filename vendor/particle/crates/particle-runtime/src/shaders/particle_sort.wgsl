// 视深分桶排序（阶段 2 Sprite 透明排序首版）。
//
// 三个入口，插在 emit 之后、finalize 之后跑（多 emitter 时按 emitter 区间分别排序）：
//
//   count_buckets   —— 对该 emitter 的每个活跃 render 索引槽位，
//                      按视线深度量化成 BUCKET_COUNT 个桶并原子计数。
//   prefix_cursors  —— 单线程按「远桶在前」的降序求桶前缀和写入桶游标
//                      （桶数很小，串行开销可忽略；必须在单独的 dispatch 里跑，
//                      保证所有 scatter 线程看到完整前缀和）。
//   scatter_buckets —— 每个槽位把自己的粒子索引按桶游标写入 sorted_indices。
//
// 排序结果落在独立的 sorted_indices 缓冲（与 render 索引数组同布局：
// [render_base .. render_base+active]）。渲染 vertex shader 查 sorted_indices：
// 数组前部是视深最大的粒子（最远），先绘制；加法混合与顺序无关，
// alpha / premultiplied 从远到近层叠才正确。
//
// 活跃槽位数（active）由 GPU 端 alive_counts[emitter_index + 2] 决定，
// host 只提供 dispatch 上界（emitter capacity）；count / scatter 对
// 超出 active 的线程直接返回。

const BUCKET_COUNT: u32 = 64u;

struct SortViewParams {
    // 相机 view 矩阵第 3 行（z 行）：view_z = dot(pos, row.xyz) + row.w。
    // 右手系相机空间 -Z 朝前，视深 = -view_z。
    view_z_row: vec4<f32>,
    znear: f32,
    zfar: f32,
    emitter_index: u32,
    render_base: u32,
    padding: u32,
};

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

@group(0) @binding(0)
var<storage, read_write> alive_counts: array<atomic<u32>>;
@group(0) @binding(1)
var<storage, read> compacted_particles: array<Particle>;
@group(0) @binding(2)
var<uniform> params: SortViewParams;
@group(0) @binding(3)
var<storage, read_write> bucket_counts: array<atomic<u32>>;
@group(0) @binding(4)
var<storage, read_write> bucket_cursors: array<atomic<u32>>;
@group(0) @binding(5)
var<storage, read_write> sorted_indices: array<atomic<u32>>;

// 该 emitter 的活跃粒子数（GPU 端计数）。
fn active_count() -> u32 {
    return atomicLoad(&alive_counts[params.emitter_index + 2u]);
}

// 槽位 i 的粒子视深桶号（0 = 最近，BUCKET_COUNT-1 = 最远）。
fn depth_key(slot: u32) -> u32 {
    let particle_index = atomicLoad(&alive_counts[params.render_base + slot]);
    let pos = compacted_particles[particle_index].position_age.xyz;
    let view_z = dot(pos, params.view_z_row.xyz) + params.view_z_row.w;
    let depth = max(-view_z, 0.0);
    let span = max(params.zfar - params.znear, 1e-4);
    let t = clamp((depth - params.znear) / span, 0.0, 1.0);
    return min(u32(t * f32(BUCKET_COUNT)), BUCKET_COUNT - 1u);
}

@compute @workgroup_size(128)
fn count_buckets(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let slot = global_id.x;
    if slot >= active_count() {
        return;
    }
    let key = depth_key(slot);
    atomicAdd(&bucket_counts[key], 1u);
}

// 单线程：降序前缀和（桶号大 = 更远 = 目标位置靠前）写入桶游标。
// 必须独立 dispatch，确保 scatter 所有线程看到完整前缀和。
@compute @workgroup_size(128)
fn prefix_cursors(@builtin(global_invocation_id) global_id: vec3<u32>) {
    if global_id.x != 0u {
        return;
    }
    var running = 0u;
    for (var i = 0u; i < BUCKET_COUNT; i = i + 1u) {
        let bucket = BUCKET_COUNT - 1u - i;
        let count = atomicLoad(&bucket_counts[bucket]);
        atomicStore(&bucket_cursors[bucket], running);
        running = running + count;
    }
}

@compute @workgroup_size(128)
fn scatter_buckets(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let slot = global_id.x;
    if slot >= active_count() {
        return;
    }
    let key = depth_key(slot);
    let dest = atomicAdd(&bucket_cursors[key], 1u);
    let particle_index = atomicLoad(&alive_counts[params.render_base + slot]);
    // 写入独立的排序数组（与 render 索引数组同布局），无原地读写冲突。
    atomicStore(&sorted_indices[params.render_base + dest], particle_index);
}
