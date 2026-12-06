// L4 程序噪声密度场（B7a）：半分辨率 raymarch → 散射图 → alpha 混合进 HDR。
//
// 流程夹在「主通道画完」与「composite 写 surface」之间：
//   主通道(HDR+深度) → [本模块] 半分辨率 raymarch + HDR 混合 → SSAO → composite
//
// 数值公式的权威实现在 `r3e_core::volumetric_fog`
// （hash3 / value_noise3 / fbm3 / fog_density_at / raymarch_fog），
// 这里只做逐字搬运；二者由 `tests/volumetric_fog_shader.rs` 锁住常量与函数体。
// 关闭态（density=0）渲染层一个 pass 都不提交，HDR 与旧场景逐像素一致。

struct VolFogParams {
    // 相机 view·projection 的逆：屏幕 uv + 深度 → 世界点 / 世界射线
    inv_view_proj: mat4x4<f32>,
    // xyz = 相机世界位置，w = 场景时间（噪声漂移）
    camera_pos_time: vec4<f32>,
    // B13: 相机世界正交基。xyz = right，w = tan(fov/2)
    cam_basis0: vec4<f32>,
    // B13: xyz = up（已正交化），w 保留
    cam_basis1: vec4<f32>,
    // B13: xyz = forward，w 保留
    cam_basis2: vec4<f32>,
    // x = density, y = noise_scale, z = time_scale, w = absorption
    fog0: vec4<f32>,
    // x = height_top, y = height_falloff, z = max_distance, w = steps
    fog1: vec4<f32>,
    // rgb = scatter_color, a 保留
    scatter: vec4<f32>,
    // xy = 1/全尺寸, zw = 全尺寸像素
    screen: vec4<f32>,
    // B7f: xyz = froxel 包围盒最小角, w = 每轴格数（0 = 关闭）
    froxel0: vec4<f32>,
    // B7f: xyz = froxel 包围盒最大角, w = 每粒子密度贡献
    froxel1: vec4<f32>,
    // B11: xyz = 指向光源的单位方向, w = 散射强度（0 = 关闭）
    beam0: vec4<f32>,
    // B11: rgb = 入射光色, w = HG 各向异性 g
    beam1: vec4<f32>,
    // B11: x = 朝光遮挡步进数, y = 遮挡射线长度
    beam2: vec4<f32>,
    // B13: xyz = 流体包围盒最小角, w = 每轴格数（0 = 关闭）
    fluid0: vec4<f32>,
    // B13: xyz = 流体包围盒最大角, w = 密度显示倍率
    fluid1: vec4<f32>,
    // B13: x = 密度区在 field 中的 vec4 偏移, yzw 保留
    fluid2: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: VolFogParams;
// 主通道深度预通道写出的单采样深度（全尺寸），仅 textureLoad
@group(1) @binding(0) var depth_tex: texture_depth_2d;
// 混合 pass 的输入：刚算出的半分辨率散射图（rgb=scatter, a=coverage）
@group(1) @binding(1) var t_scatter: texture_2d<f32>;
@group(1) @binding(2) var s_scatter: sampler;
// B7f: froxel compute 写出的线性化 3D 格（x 最快，array<u32> = 每格粒子计数）
@group(2) @binding(0) var<storage, read> froxel_grid: array<u32>;
// B13: NS 求解的 field buffer（每格 vec4，密度在 x；区偏移由 params.fluid2.x 给出）
@group(2) @binding(1) var<storage, read> fluid_field: array<vec4<f32>>;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> VsOut {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = corners[index];
    var out: VsOut;
    out.clip = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>((p.x + 1.0) * 0.5, 1.0 - (p.y + 1.0) * 0.5);
    return out;
}

// ---- 以下函数与 core::volumetric_fog 逐字对应 ----

fn hash3(p: vec3<i32>) -> f32 {
    var h: u32 = u32(p.x) * 374761393u
        + u32(p.y) * 668265263u
        + u32(p.z) * 1274126177u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    h = h ^ (h >> 16u);
    return f32(h & 0x00FFFFFFu) / 16777215.0;
}

fn vsmooth(t: f32) -> f32 {
    return t * t * (3.0 - 2.0 * t);
}

fn vlerp(a: f32, b: f32, t: f32) -> f32 {
    return a + (b - a) * t;
}

fn value_noise3(p: vec3<f32>) -> f32 {
    let i = vec3<i32>(floor(p));
    let f = p - floor(p);
    let u = vec3<f32>(vsmooth(f.x), vsmooth(f.y), vsmooth(f.z));
    let c000 = hash3(i + vec3<i32>(0, 0, 0));
    let c100 = hash3(i + vec3<i32>(1, 0, 0));
    let c010 = hash3(i + vec3<i32>(0, 1, 0));
    let c110 = hash3(i + vec3<i32>(1, 1, 0));
    let c001 = hash3(i + vec3<i32>(0, 0, 1));
    let c101 = hash3(i + vec3<i32>(1, 0, 1));
    let c011 = hash3(i + vec3<i32>(0, 1, 1));
    let c111 = hash3(i + vec3<i32>(1, 1, 1));
    let x00 = vlerp(c000, c100, u.x);
    let x10 = vlerp(c010, c110, u.x);
    let x01 = vlerp(c001, c101, u.x);
    let x11 = vlerp(c011, c111, u.x);
    return vlerp(vlerp(x00, x10, u.y), vlerp(x01, x11, u.y), u.z);
}

fn fbm3(p0: vec3<f32>) -> f32 {
    var sum = 0.0;
    var amp = 0.5;
    var q = p0;
    // VOLFOG_OCTAVES = 4（常量由契约测试锁住）
    for (var k = 0; k < 4; k = k + 1) {
        sum = sum + amp * value_noise3(q);
        q = q * 2.0;
        amp = amp * 0.5;
    }
    return clamp(sum / 0.9375, 0.0, 1.0);
}

// B7f: froxel 格密度三线性采样，与 core::volumetric_fog::froxel_density_at 逐字对应。
// 半格偏移让格心位于整数 + 0.5；包围盒外直接返回 0。
fn froxel_density_at(wp: vec3<f32>) -> f32 {
    let strength = params.froxel1.w;
    if strength <= 0.0 {
        return 0.0;
    }
    let d = u32(params.froxel0.w);
    let lo = params.froxel0.xyz;
    let hi = params.froxel1.xyz;
    let uvw = vec3<f32>(
        (wp.x - lo.x) / max(hi.x - lo.x, 0.001),
        (wp.y - lo.y) / max(hi.y - lo.y, 0.001),
        (wp.z - lo.z) / max(hi.z - lo.z, 0.001),
    );
    if uvw.x < 0.0 || uvw.x > 1.0 || uvw.y < 0.0 || uvw.y > 1.0 || uvw.z < 0.0 || uvw.z > 1.0 {
        return 0.0;
    }
    let coord = uvw * f32(d) - vec3<f32>(0.5);
    let base = vec3<i32>(floor(coord));
    let frac = coord - floor(coord);
    let dim_i = i32(d);
    var sum = 0.0;
    for (var dz = 0; dz < 2; dz = dz + 1) {
        for (var dy = 0; dy < 2; dy = dy + 1) {
            for (var dx = 0; dx < 2; dx = dx + 1) {
                let wx = select(1.0 - frac.x, frac.x, dx == 1);
                let wy = select(1.0 - frac.y, frac.y, dy == 1);
                let wz = select(1.0 - frac.z, frac.z, dz == 1);
                let w = wx * wy * wz;
                if w <= 0.0 {
                    continue;
                }
                let cell = vec3<u32>(
                    u32(clamp(base.x + dx, 0, dim_i - 1)),
                    u32(clamp(base.y + dy, 0, dim_i - 1)),
                    u32(clamp(base.z + dz, 0, dim_i - 1)),
                );
                let idx = (cell.z * d + cell.y) * d + cell.x;
                sum = sum + f32(froxel_grid[idx]) * w;
            }
        }
    }
    return strength * sum;
}

// B13: NS 求解出的密度场三线性采样。field 每格 vec4，密度在 x，
// 密度区起点 = params.fluid2.x（vec4 单位）。与 core::fluid_sample_scalar 同源。
fn fluid_density_at(wp: vec3<f32>) -> f32 {
    let scale = params.fluid1.w;
    if scale <= 0.0 {
        return 0.0;
    }
    let d = u32(params.fluid0.w);
    let lo = params.fluid0.xyz;
    let hi = params.fluid1.xyz;
    let uvw = vec3<f32>(
        (wp.x - lo.x) / max(hi.x - lo.x, 0.001),
        (wp.y - lo.y) / max(hi.y - lo.y, 0.001),
        (wp.z - lo.z) / max(hi.z - lo.z, 0.001),
    );
    if uvw.x < 0.0 || uvw.x > 1.0 || uvw.y < 0.0 || uvw.y > 1.0 || uvw.z < 0.0 || uvw.z > 1.0 {
        return 0.0;
    }
    let base = u32(params.fluid2.x);
    let coord = uvw * f32(d) - vec3<f32>(0.5);
    let b = vec3<i32>(floor(coord));
    let frac = coord - floor(coord);
    let dim_i = i32(d);
    var sum = 0.0;
    for (var dz = 0; dz < 2; dz = dz + 1) {
        for (var dy = 0; dy < 2; dy = dy + 1) {
            for (var dx = 0; dx < 2; dx = dx + 1) {
                let wx = select(1.0 - frac.x, frac.x, dx == 1);
                let wy = select(1.0 - frac.y, frac.y, dy == 1);
                let wz = select(1.0 - frac.z, frac.z, dz == 1);
                let w = wx * wy * wz;
                if w <= 0.0 {
                    continue;
                }
                let cell = vec3<u32>(
                    u32(clamp(b.x + dx, 0, dim_i - 1)),
                    u32(clamp(b.y + dy, 0, dim_i - 1)),
                    u32(clamp(b.z + dz, 0, dim_i - 1)),
                );
                let idx = (cell.z * d + cell.y) * d + cell.x;
                sum = sum + fluid_field[base + idx].x * w;
            }
        }
    }
    return scale * sum;
}

fn fog_density_at(wp: vec3<f32>) -> f32 {
    // 固定偏移 17.3/9.1/5.7：与 core 同值，避免世界原点落在格点上密度塌成 0。
    let q = vec3<f32>(
        wp.x * params.fog0.y + 17.3,
        wp.y * params.fog0.y + 9.1,
        wp.z * params.fog0.y + 5.7 + params.camera_pos_time.w * params.fog0.z,
    );
    let n = fbm3(q);
    // 密度整形：与 core 同式，smoothstep 自映射拉开 fbm 中值区的对比。
    let shaped = n * n * (3.0 - 2.0 * n);
    let hw = clamp((params.fog1.x - wp.y) / max(params.fog1.y, 0.01), 0.0, 1.0);
    return params.fog0.x * shaped * hw + froxel_density_at(wp) + fluid_density_at(wp);
}

// B11: HG 相函数，1/4π 折进 intensity。与 core::hg_phase 逐字对应。
fn hg_phase(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = max(1.0 + g2 - 2.0 * g * cos_theta, 1e-4);
    return (1.0 - g2) / (denom * sqrt(denom));
}

// B11: 样本 → 光源方向的介质自遮挡积分，返回 exp(-τ)。
// 复用 fog_density_at（程序噪声 + froxel），与 core::beam_light_visibility 逐字对应。
fn light_visibility(p: vec3<f32>) -> f32 {
    let steps = i32(params.beam2.x);
    if steps <= 0 {
        return 1.0;
    }
    let step_len = params.beam2.y / f32(steps);
    var tau = 0.0;
    for (var i = 0; i < steps; i = i + 1) {
        let q = p + params.beam0.xyz * ((f32(i) + 0.5) * step_len);
        tau = tau + fog_density_at(q) * params.fog0.w * step_len;
    }
    return clamp(exp(-tau), 0.0, 1.0);
}

// B11: 样本处的方向光入射散射辐亮度。
fn beam_inscatter(rd: vec3<f32>, p: vec3<f32>) -> vec3<f32> {
    if params.beam0.w <= 0.0 {
        return vec3<f32>(0.0);
    }
    let cos_theta = clamp(dot(rd, params.beam0.xyz), -1.0, 1.0);
    let phase = hg_phase(cos_theta, params.beam1.w);
    return params.beam1.rgb * (params.beam0.w * phase * light_visibility(p));
}

// 屏幕 uv + NDC 深度 → 世界位置（DirectX 风格 NDC 深度 0..1）
fn world_at(ndc: vec2<f32>, depth: f32) -> vec3<f32> {
    let p = params.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
    if (abs(p.w) < 1e-6) {
        return params.camera_pos_time.xyz;
    }
    return p.xyz / p.w;
}

fn raymarch_fog(ro: vec3<f32>, rd: vec3<f32>, max_dist: f32) -> vec4<f32> {
    let n = i32(clamp(params.fog1.w, 1.0, 32.0));
    let step_len = max_dist / f32(n);
    var transmittance = 1.0;
    var scatter = vec3<f32>(0.0);
    for (var i = 0; i < n; i = i + 1) {
        let t = (f32(i) + 0.5) * step_len;
        let p = ro + rd * t;
        let d = fog_density_at(p);
        let a = clamp(1.0 - exp(-d * params.fog0.w * step_len), 0.0, 1.0);
        scatter = scatter + transmittance * a * (params.scatter.rgb + beam_inscatter(rd, p));
        transmittance = transmittance * (1.0 - a);
    }
    return vec4<f32>(scatter, 1.0 - transmittance);
}

// pass 1：半分辨率 raymarch → 散射图（rgb = scatter, a = coverage）
@fragment
fn fs_raymarch(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    // 注意：raymarch pass 的 t_scatter 绑定的是占位纹理，不能用它的尺寸。
    // 真实半分辨率由 uniform 的全尺寸除以 VOLFOG_DIVISOR 得到。
    let half_size = vec2<f32>(params.screen.z, params.screen.w) * 0.5;
    let uv = frag.xy / half_size;
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let ro = params.camera_pos_time.xyz;

    // 世界射线方向：直接用相机正交基构造，避免矩阵布局歧义。
    // ndc.y 向上为正，与 camera.ndc_ray 同源。
    let tan_half = params.cam_basis0.w;
    let aspect = params.screen.z / max(params.screen.w, 1.0);
    let rd = normalize(
        params.cam_basis2.xyz
        + params.cam_basis0.xyz * (ndc.x * tan_half * aspect)
        + params.cam_basis1.xyz * (ndc.y * tan_half)
    );

    // 深度终止：全尺寸深度纹理按同一 uv 取最近不透明表面距离
    let full_size = vec2<i32>(vec2<f32>(params.screen.z, params.screen.w));
    let coord = clamp(vec2<i32>(uv * vec2<f32>(params.screen.z, params.screen.w)),
                      vec2<i32>(0, 0), full_size - vec2<i32>(1, 1));
    let depth = textureLoad(depth_tex, coord, 0);
    var max_dist = params.fog1.z;
    if (depth < 1.0) {
        let hit = world_at(ndc, depth);
        max_dist = min(distance(hit, ro), max_dist);
    }

    if (max_dist <= 0.0) {
        return vec4<f32>(0.0);
    }
    return raymarch_fog(ro, rd, max_dist);
}

// pass 2：散射图放大并 alpha 混合进 HDR 目标。
// 混合状态 color=(One, OneMinusSrcAlpha) → dst = scatter + hdr·(1-coverage)，
// coverage 正是 raymarch 输出的 a。HDR 是线性空间，散射在 tonemap 之前合入。
@fragment
fn fs_blend(in: VsOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(t_scatter, s_scatter, in.uv, 0.0);
}
