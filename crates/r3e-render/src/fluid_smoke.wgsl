// B13 3D Navier–Stokes 流体烟雾求解（稳定流体法，Jos Stam）。
//
// 所有场装进同一个 storage buffer，每格一个 vec4<f32>，按固定分区线性化：
//   区0/1: 速度 ping-pong (xyz = u)
//   区2/3: 密度 ping-pong (x = density)
//   区4/5: 压力 ping-pong (x = p)
//   区6:   散度 (x = div)
//   区7:   旋度 (xyz = ω)
// 每步一个 compute entry point，用 params 里的 src/dst 区索引切换 ping-pong，
// 避免同一 buffer 同时 read+write 的绑定别名。
//
// 线性化格 x 最快：idx = (z*d + y)*d + x，与 r3e_core::fluid_cell_index 同源。
// 公式逐字对应 r3e_core::fluid_smoke 的纯函数。

struct FluidParams {
    // xyz = 包围盒最小角, w = 每轴格数
    bounds_min_dim: vec4<f32>,
    // xyz = 包围盒最大角, w = dt
    bounds_max_dt: vec4<f32>,
    // x = 浮力, y = 涡旋强度, z = 耗散, w = 每轴格数(整数)
    forces: vec4<f32>,
    // xyz = 发射器中心, w = 半径
    emitter: vec4<f32>,
    // x = 注入强度, y = 源模式(0=程序,1=粒子), z = froxel 格数, w = 总格数
    source: vec4<f32>,
    // 各区起始格偏移 (以 vec4 为单位): x=velA y=velB z=denA w=denB
    off_ab: vec4<u32>,
    // x=preA y=preB z=div w=curl
    off_cd: vec4<u32>,
    // x=当前速度区 y=目标速度区 z=当前密度区 w=目标密度区
    ping: vec4<u32>,
    // x = dt/格 x, y = dt/格 y, z = dt/格 z, w = 当前压力区(0=A,1=B)
    solve: vec4<f32>,
    // x = 目标压力区(0=A,1=B), yzw 保留
    solve2: vec4<f32>,
    // Phase 5：x = 风耦合强度(1/s), y = 粒子密度耦合倍率, z 保留, w = 是否有耦合场(0/1)
    couple: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: FluidParams;
@group(0) @binding(1) var<storage, read_write> field: array<vec4<f32>>;
// B13 粒子源：froxel 3D 计数格（array<u32>），仅 source_mode=1 时读。
@group(0) @binding(2) var<storage, read> froxel: array<u32>;
// Phase 5 耦合场：每格 vec4(xyz = 外部介质流速, w = 粒子密度)，与烟雾格同分辨率同序。
@group(0) @binding(3) var<storage, read> coupling: array<vec4<f32>>;

fn cell_index(cell: vec3<u32>) -> u32 {
    let d = u32(params.bounds_min_dim.w);
    return (cell.z * d + cell.y) * d + cell.x;
}

fn cell_of(idx: u32) -> vec3<u32> {
    let d = u32(params.bounds_min_dim.w);
    return vec3<u32>(idx % d, (idx / d) % d, idx / (d * d));
}

fn total_cells() -> u32 {
    return u32(params.source.w);
}

fn clamp_cell(c: vec3<i32>) -> vec3<i32> {
    let d = i32(params.bounds_min_dim.w);
    return clamp(c, vec3<i32>(0), vec3<i32>(d - 1));
}

fn flat_idx(c: vec3<i32>) -> u32 {
    let d = u32(params.bounds_min_dim.w);
    return (u32(c.z) * d + u32(c.y)) * d + u32(c.x);
}

// 三线性采样标量区。coord = uvw*dim - 0.5，与 core::fluid_sample_scalar 同源。
fn sample_scalar(base: u32, coord: vec3<f32>) -> f32 {
    let d = i32(params.bounds_min_dim.w);
    let b = vec3<i32>(floor(coord));
    let f = coord - vec3<f32>(b);
    var sum = 0.0;
    for (var dz = 0; dz < 2; dz = dz + 1) {
        for (var dy = 0; dy < 2; dy = dy + 1) {
            for (var dx = 0; dx < 2; dx = dx + 1) {
                let c = b + vec3<i32>(dx, dy, dz);
                if c.x < 0 || c.x >= d || c.y < 0 || c.y >= d || c.z < 0 || c.z >= d {
                    continue;
                }
                let wx = select(1.0 - f.x, f.x, dx == 1);
                let wy = select(1.0 - f.y, f.y, dy == 1);
                let wz = select(1.0 - f.z, f.z, dz == 1);
                let w = wx * wy * wz;
                sum = sum + field[base + flat_idx(c)].x * w;
            }
        }
    }
    return sum;
}

// 采样速度区（xyz 三分量），用于半拉格朗日回溯。
fn sample_velocity(base: u32, coord: vec3<f32>) -> vec3<f32> {
    let d = i32(params.bounds_min_dim.w);
    let b = vec3<i32>(floor(coord));
    let f = coord - vec3<f32>(b);
    var sum = vec3<f32>(0.0);
    for (var dz = 0; dz < 2; dz = dz + 1) {
        for (var dy = 0; dy < 2; dy = dy + 1) {
            for (var dx = 0; dx < 2; dx = dx + 1) {
                let c = b + vec3<i32>(dx, dy, dz);
                if c.x < 0 || c.x >= d || c.y < 0 || c.y >= d || c.z < 0 || c.z >= d {
                    continue;
                }
                let wx = select(1.0 - f.x, f.x, dx == 1);
                let wy = select(1.0 - f.y, f.y, dy == 1);
                let wz = select(1.0 - f.z, f.z, dz == 1);
                let w = wx * wy * wz;
                sum = sum + field[base + flat_idx(c)].xyz * w;
            }
        }
    }
    return sum;
}

// 具名邻居采样：避免 WGSL 无闭包的限制。
fn vel_comp(base: u32, c: vec3<i32>, k: u32) -> f32 {
    return field[base + flat_idx(clamp_cell(c))][k];
}
fn pressure_at(base: u32, c: vec3<i32>) -> f32 {
    return field[base + flat_idx(clamp_cell(c))].x;
}
fn curl_mag(base: u32, c: vec3<i32>) -> f32 {
    return length(field[base + flat_idx(clamp_cell(c))].xyz);
}

// 每格世界中心（发射器判定用）；格心在整数 + 0.5。
fn world_of(cell: vec3<u32>) -> vec3<f32> {
    let lo = params.bounds_min_dim.xyz;
    let hi = params.bounds_max_dt.xyz;
    let d = params.bounds_min_dim.w;
    let t = (vec3<f32>(cell) + vec3<f32>(0.5)) / d;
    return lo + (hi - lo) * t;
}

// ping区选择 helper
fn vel_src() -> u32 { return select(params.off_ab.x, params.off_ab.y, params.ping.x == 1u); }
fn vel_dst() -> u32 { return select(params.off_ab.x, params.off_ab.y, params.ping.y == 1u); }
fn den_src() -> u32 { return select(params.off_ab.z, params.off_ab.w, params.ping.z == 1u); }
fn den_dst() -> u32 { return select(params.off_ab.z, params.off_ab.w, params.ping.w == 1u); }
fn pre_src() -> u32 { return select(params.off_cd.x, params.off_cd.y, params.solve.w == 1.0); }
fn pre_dst() -> u32 { return select(params.off_cd.x, params.off_cd.y, params.solve2.x == 1.0); }

// 步骤 1：注入源。程序模式在发射器圆盘加密度与向上速度；粒子模式读 froxel 计数格。
@compute @workgroup_size(64)
fn inject(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if i >= total_cells() {
        return;
    }
    let cell = cell_of(i);
    var v = field[vel_src() + i].xyz;
    var dens = field[den_src() + i].x;

    let mode = u32(params.source.y);
    if mode == 1u {
        // 粒子源：从 froxel 计数格取密度（同一 dim 时直接按格索引）。
        let fd = u32(params.source.z);
        if fd == u32(params.bounds_min_dim.w) {
            dens = dens + f32(froxel[i]) * 0.35;
        }
        v = v + vec3<f32>(0.0, dens * params.forces.x * params.bounds_max_dt.w * 0.25, 0.0);
    } else {
        let wp = world_of(cell);
        let e = params.emitter.xyz;
        // 球形判定：低分辨率下格心间隔大，圆盘+窄 y 窗口会漏掉所有格。
        let dist = length(wp - e);
        if dist < params.emitter.w {
            let falloff = 1.0 - dist / max(params.emitter.w, 0.001);
            dens = dens + params.source.x * falloff * params.bounds_max_dt.w;
            v = v + vec3<f32>(0.0, params.forces.x * falloff * params.bounds_max_dt.w, 0.0);
        }
    }
    // Phase 5：风耦合（速度向外部介质速度松弛）+ 粒子密度注入。
    // 与 core::fluid_couple_step 同源；couple.w=0 时整段跳过（旧场景零行为变化）。
    if params.couple.w > 0.5 {
        let ext = coupling[i];
        let dt = params.bounds_max_dt.w;
        let k = clamp(params.couple.x * dt, 0.0, 1.0);
        v = v + (ext.xyz - v) * k;
        dens = dens + max(ext.w, 0.0) * params.couple.y * dt;
    }
    field[vel_dst() + i] = vec4<f32>(v, 0.0);
    field[den_dst() + i] = vec4<f32>(dens, 0.0, 0.0, 0.0);
}

// 步骤 2：半拉格朗日对流速度。从当前速度场回溯采样自身。
@compute @workgroup_size(64)
fn advect_velocity(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if i >= total_cells() {
        return;
    }
    let cell = cell_of(i);
    let src = vel_src();
    // 格心在整数坐标（与 sample_scalar / fluid_grid_coord 同源），不可再加 0.5，
    // 否则回溯点恒偏移半格，把密度/速度系统性地抹向 -X。
    let p = vec3<f32>(cell);
    let dt_cells = vec3<f32>(params.solve.x, params.solve.y, params.solve.z);
    let back = p - field[src + i].xyz * dt_cells;
    let v = sample_velocity(src, back) * params.forces.z;
    field[vel_dst() + i] = vec4<f32>(v, 0.0);
}

// 步骤 3：计算散度 → 区6。
@compute @workgroup_size(64)
fn divergence(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if i >= total_cells() {
        return;
    }
    let c = vec3<i32>(cell_of(i));
    let vel = vel_src();
    let div = 0.5 * (
        vel_comp(vel, c + vec3<i32>(1, 0, 0), 0u) - vel_comp(vel, c - vec3<i32>(1, 0, 0), 0u)
        + vel_comp(vel, c + vec3<i32>(0, 1, 0), 1u) - vel_comp(vel, c - vec3<i32>(0, 1, 0), 1u)
        + vel_comp(vel, c + vec3<i32>(0, 0, 1), 2u) - vel_comp(vel, c - vec3<i32>(0, 0, 1), 2u)
    );
    field[params.off_cd.z + i] = vec4<f32>(div, 0.0, 0.0, 0.0);
}

// 步骤 4a：清零目标压力区（solve2.x 选区），每帧投影前必须清。
@compute @workgroup_size(64)
fn clear_pressure(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if i >= total_cells() {
        return;
    }
    field[pre_dst() + i] = vec4<f32>(0.0);
}

// 步骤 4b：Jacobi 压力迭代（N 次，预压力区清零后 ping-pong）。
@compute @workgroup_size(64)
fn pressure_jacobi(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if i >= total_cells() {
        return;
    }
    let c = vec3<i32>(cell_of(i));
    let p_src_base = pre_src();
    let sum = pressure_at(p_src_base, c + vec3<i32>(1, 0, 0))
        + pressure_at(p_src_base, c - vec3<i32>(1, 0, 0))
        + pressure_at(p_src_base, c + vec3<i32>(0, 1, 0))
        + pressure_at(p_src_base, c - vec3<i32>(0, 1, 0))
        + pressure_at(p_src_base, c + vec3<i32>(0, 0, 1))
        + pressure_at(p_src_base, c - vec3<i32>(0, 0, 1));
    let div = field[params.off_cd.z + i].x;
    field[pre_dst() + i] = vec4<f32>((sum - div) / 6.0, 0.0, 0.0, 0.0);
}

// 步骤 5：梯度回减，vel -= ∇p，写回目标速度区。
@compute @workgroup_size(64)
fn subtract_gradient(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if i >= total_cells() {
        return;
    }
    let c = vec3<i32>(cell_of(i));
    let p_base = pre_src();
    let grad = vec3<f32>(
        0.5 * (pressure_at(p_base, c + vec3<i32>(1, 0, 0)) - pressure_at(p_base, c - vec3<i32>(1, 0, 0))),
        0.5 * (pressure_at(p_base, c + vec3<i32>(0, 1, 0)) - pressure_at(p_base, c - vec3<i32>(0, 1, 0))),
        0.5 * (pressure_at(p_base, c + vec3<i32>(0, 0, 1)) - pressure_at(p_base, c - vec3<i32>(0, 0, 1))),
    );
    let v = field[vel_src() + i].xyz - grad;
    field[vel_dst() + i] = vec4<f32>(v, 0.0);
}

// 步骤 6：计算旋度 → 区7。
@compute @workgroup_size(64)
fn curl(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if i >= total_cells() {
        return;
    }
    let c = vec3<i32>(cell_of(i));
    let vel = vel_src();
    let w = vec3<f32>(
        0.5 * (vel_comp(vel, c + vec3<i32>(0, 1, 0), 2u) - vel_comp(vel, c - vec3<i32>(0, 1, 0), 2u))
            - 0.5 * (vel_comp(vel, c + vec3<i32>(0, 0, 1), 1u) - vel_comp(vel, c - vec3<i32>(0, 0, 1), 1u)),
        0.5 * (vel_comp(vel, c + vec3<i32>(0, 0, 1), 0u) - vel_comp(vel, c - vec3<i32>(0, 0, 1), 0u))
            - 0.5 * (vel_comp(vel, c + vec3<i32>(1, 0, 0), 2u) - vel_comp(vel, c - vec3<i32>(1, 0, 0), 2u)),
        0.5 * (vel_comp(vel, c + vec3<i32>(1, 0, 0), 1u) - vel_comp(vel, c - vec3<i32>(1, 0, 0), 1u))
            - 0.5 * (vel_comp(vel, c + vec3<i32>(0, 1, 0), 0u) - vel_comp(vel, c - vec3<i32>(0, 1, 0), 0u)),
    );
    field[params.off_cd.w + i] = vec4<f32>(w, 0.0);
}

// 步骤 7：涡旋约束，vel += ε·(N×ω)，N = ∇|ω| / |∇|ω||。
@compute @workgroup_size(64)
fn vorticity(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if i >= total_cells() {
        return;
    }
    let c = vec3<i32>(cell_of(i));
    let cb = params.off_cd.w;
    let grad = vec3<f32>(
        (curl_mag(cb, c + vec3<i32>(1, 0, 0)) - curl_mag(cb, c - vec3<i32>(1, 0, 0))) * 0.5,
        (curl_mag(cb, c + vec3<i32>(0, 1, 0)) - curl_mag(cb, c - vec3<i32>(0, 1, 0))) * 0.5,
        (curl_mag(cb, c + vec3<i32>(0, 0, 1)) - curl_mag(cb, c - vec3<i32>(0, 0, 1))) * 0.5,
    );
    let len = length(grad);
    let n = select(vec3<f32>(0.0), grad / max(len, 1e-6), len > 1e-6);
    let w = field[cb + i].xyz;
    let force = params.forces.y * cross(n, w);
    let v = field[vel_src() + i].xyz + force * params.bounds_max_dt.w;
    field[vel_dst() + i] = vec4<f32>(v, 0.0);
}

// 步骤 8：半拉格朗日对流密度（用投影后的无散速度）。
@compute @workgroup_size(64)
fn advect_density(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if i >= total_cells() {
        return;
    }
    let cell = cell_of(i);
    let vel = vel_src();
    // 同 advect_velocity：格心整数坐标；dt 逐轴取 solve.xyz（原 solve2.x 是压力区号）。
    let p = vec3<f32>(cell);
    let dt_cells = vec3<f32>(params.solve.x, params.solve.y, params.solve.z);
    let back = p - field[vel + i].xyz * dt_cells;
    let dens = sample_scalar(den_src(), back) * params.forces.z;
    field[den_dst() + i] = vec4<f32>(dens, 0.0, 0.0, 0.0);
}
