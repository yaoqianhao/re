// 水模拟视觉层（Phase 2）：水面着色 + 水下整屏效果。
//
// 水面：每个可见 `water` 介质体积画一张顶面网格（Box = 顶面矩形，Sphere = 过球心的
// 圆盘），顶点按程序波位移，片元做解析法线 / Fresnel / 天空反射 / 屏幕空间折射
// （采样 scene_snapshot）/ 吸收染色 / 浪尖与边界泡沫。
// 水下：相机进入水体后叠一层全屏染色 + 边缘压暗（alpha 混合，不改写深度）。

struct WaterUniform {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>, // Phase 4：逆视图投影（世界空间体积光柱射线重建）
    camera_pos: vec4<f32>,      // xyz = 相机位置，w = 时间（秒）
    resolution: vec4<f32>,      // xy = 宽高像素，zw = 1/宽高
    ambient: vec4<f32>,         // rgb = 环境光
    sun_dir: vec4<f32>,         // xyz = 指向光源的方向，w = 强度
    sun_color: vec4<f32>,       // rgb = 平行光颜色
    underwater: vec4<f32>,      // rgb = 水体染色，w = 相机在水下的强度（0..1）
    underwater_fog: vec4<f32>,  // x = 雾化强度，y = light_shafts，z = caustics，w = extinction
    underwater_geo_a: vec4<f32>, // x = 可见槽位（-1 = 无），y = 静水面 y，z = 底面 y，w = shape
    underwater_geo_b: vec4<f32>, // xyz = 相机所在水体中心
    underwater_geo_c: vec4<f32>, // xyz = 相机所在水体半尺寸（Sphere 取半径）
    counts: vec4<f32>,          // x = 体积数量
    volume_a: array<vec4<f32>, 8>, // xyz = center，w = kind（0 water / 1 wind）
    volume_b: array<vec4<f32>, 8>, // xyz = extents，w = shape（0 box / 1 sphere）
    volume_c: array<vec4<f32>, 8>, // xyz = velocity，w = wave_height
    volume_d: array<vec4<f32>, 8>, // x = wave_scale，y = foam，z = refraction，w = extinction
    volume_e: array<vec4<f32>, 8>, // rgb = tint，w = feather
    volume_f: array<vec4<f32>, 8>, // x = caustics，y = light_shafts，z = dispersion，w = shoreline
    sim_a: array<vec4<f32>, 8>,    // x = has_field，y = cols，z = rows，w = base_surface_y
    sim_b: array<vec4<f32>, 8>,    // xy = origin_xz，zw = cell_size_xz
};

@group(0) @binding(0) var<uniform> water: WaterUniform;
@group(0) @binding(1) var scene_snapshot: texture_2d<f32>;
@group(0) @binding(2) var scene_sampler: sampler;
// Phase 3 网格求解场：8 层 Rgba32Float（η, vx, vz, vy），按整数格点 textureLoad 双线性采样。
@group(0) @binding(3) var sim_tex: texture_2d_array<f32>;

fn sim_enabled(idx: u32) -> bool {
    return water.sim_a[idx].x > 0.5;
}

// 在网格层 idx 上采样世界 xz 处的 (η, vx, vz, vy)，手动双线性（纹理不可过滤）。
fn sim_sample(idx: u32, xz: vec2<f32>) -> vec4<f32> {
    let a = water.sim_a[idx];
    let b = water.sim_b[idx];
    let dims = vec2<i32>(i32(a.y), i32(a.z));
    let max_i = dims - vec2<i32>(1);
    let u = clamp((xz - b.xy) / max(b.zw, vec2<f32>(1.0e-4)), vec2<f32>(0.0), vec2<f32>(max_i));
    let i0 = vec2<i32>(floor(u));
    let i1 = min(i0 + vec2<i32>(1), max_i);
    let f = fract(u);
    let layer = i32(idx);
    let c00 = textureLoad(sim_tex, i0, layer, 0);
    let c10 = textureLoad(sim_tex, vec2<i32>(i1.x, i0.y), layer, 0);
    let c01 = textureLoad(sim_tex, vec2<i32>(i0.x, i1.y), layer, 0);
    let c11 = textureLoad(sim_tex, i1, layer, 0);
    let x0 = mix(c00, c10, f.x);
    let x1 = mix(c01, c11, f.x);
    return mix(x0, x1, f.y);
}

// 程序波高度：三组正弦叠加，流向 velocity.xz 平移波形相位。
fn wave_height_at(xz: vec2<f32>, vel: vec2<f32>, t: f32, scale: f32, amp: f32) -> f32 {
    let p = xz - vel * t;
    let k = max(scale, 0.05);
    let h = sin(p.x * k + t * 1.7) * 0.5
        + sin(p.y * k * 1.3 - t * 2.1) * 0.3
        + sin((p.x + p.y) * k * 0.7 + t * 1.1) * 0.2;
    return h * amp;
}

// 解析法线：对同一组正弦求 xz 偏导。
fn wave_normal_at(xz: vec2<f32>, vel: vec2<f32>, t: f32, scale: f32, amp: f32) -> vec3<f32> {
    let p = xz - vel * t;
    let k = max(scale, 0.05);
    let dx = amp * (
        cos(p.x * k + t * 1.7) * k * 0.5
        + cos((p.x + p.y) * k * 0.7 + t * 1.1) * k * 0.7 * 0.2
    );
    let dz = amp * (
        cos(p.y * k * 1.3 - t * 2.1) * k * 1.3 * 0.3
        + cos((p.x + p.y) * k * 0.7 + t * 1.1) * k * 0.7 * 0.2
    );
    return normalize(vec3<f32>(-dx, 1.0, -dz));
}

struct SurfaceOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) local: vec2<f32>,
    @location(2) @interpolate(flat) volume: u32,
}

@vertex
fn vs_surface(
    @location(0) corner: vec2<f32>,
    @builtin(instance_index) instance: u32,
) -> SurfaceOut {
    let idx = min(instance, 7u);
    let a = water.volume_a[idx];
    let b = water.volume_b[idx];
    let c = water.volume_c[idx];
    let d = water.volume_d[idx];
    let center = a.xyz;
    let extents = b.xyz;
    let shape = b.w;
    let time = water.camera_pos.w;
    var xz: vec2<f32>;
    var base_y: f32;
    if (shape < 0.5) {
        // Box：顶面位于 center.y + extents.y，覆盖 xz 半尺寸 extents.xz。
        xz = center.xz + corner * extents.xz;
        base_y = center.y + extents.y;
    } else {
        // Sphere：水面取过球心的圆盘（半径 = extents.x），下方半球为水体。
        xz = center.xz + corner * extents.x;
        base_y = center.y;
    }
    var h = wave_height_at(xz, c.xz, time, d.x, c.w);
    if (sim_enabled(idx)) {
        // Phase 3：网格求解场直接给水面高度偏移（相对 base_surface_y）。
        h = sim_sample(idx, xz).x;
    }
    let world = vec3<f32>(xz.x, base_y + h, xz.y);
    var out: SurfaceOut;
    out.clip = water.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    out.local = corner;
    out.volume = idx;
    return out;
}

@fragment
fn fs_surface(in: SurfaceOut) -> @location(0) vec4<f32> {
    let idx = min(in.volume, 7u);
    let b = water.volume_b[idx];
    let c = water.volume_c[idx];
    let d = water.volume_d[idx];
    let e = water.volume_e[idx];
    let shape = b.w;
    if (shape > 0.5 && length(in.local) > 1.0) {
        discard;
    }
    let time = water.camera_pos.w;
    let extents = b.xyz;
    let wave_h = c.w;
    let wave_scale = d.x;
    let foam_amt = d.y;
    let refraction = d.z;
    let extinction = d.w;
    let tint = e.rgb;

    // 解析法线 + 高频细碎涟漪（让高光更活泼）；网格求解场改用高度梯度法线。
    var base_normal = wave_normal_at(in.world.xz, c.xz, time, wave_scale, wave_h);
    var sim_flow = vec4<f32>(0.0);
    if (sim_enabled(idx)) {
        let sb = water.sim_b[idx];
        sim_flow = sim_sample(idx, in.world.xz);
        let cell = max(sb.zw, vec2<f32>(1.0e-4));
        let hx = sim_sample(idx, in.world.xz + vec2<f32>(cell.x, 0.0)).x
            - sim_sample(idx, in.world.xz - vec2<f32>(cell.x, 0.0)).x;
        let hz = sim_sample(idx, in.world.xz + vec2<f32>(0.0, cell.y)).x
            - sim_sample(idx, in.world.xz - vec2<f32>(0.0, cell.y)).x;
        let grad = vec2<f32>(hx, hz) / (2.0 * cell);
        base_normal = normalize(vec3<f32>(-grad.x, 1.0, -grad.y));
    }
    let ripple = vec2<f32>(
        sin(in.world.x * 7.3 + time * 3.1),
        cos(in.world.z * 6.7 - time * 2.7),
    ) * 0.04 * wave_h;
    let normal = normalize(base_normal + vec3<f32>(ripple.x, 0.0, ripple.y));

    let to_cam = water.camera_pos.xyz - in.world;
    let dist = max(length(to_cam), 1.0e-3);
    let view = to_cam / dist;
    let ndv = max(dot(normal, view), 0.0);
    // Schlick Fresnel，水的 F0 ≈ 0.02。
    let fresnel = 0.02 + 0.98 * pow(1.0 - ndv, 5.0);

    // 屏幕空间折射：按法线扰动采样已解析的场景快照；Phase 4 支持 RGB 色散。
    let screen_uv = in.clip.xy * water.resolution.zw;
    let refract_off = normal.xz * refraction * 0.5;
    let dispersion = water.volume_f[idx].z;
    var behind: vec3<f32>;
    if (dispersion > 1.0e-4) {
        let k = dispersion * 6.0;
        let r_uv = clamp(screen_uv + refract_off * (1.0 + k), vec2<f32>(0.001), vec2<f32>(0.999));
        let g_uv = clamp(screen_uv + refract_off, vec2<f32>(0.001), vec2<f32>(0.999));
        let b_uv = clamp(screen_uv + refract_off * (1.0 - k), vec2<f32>(0.001), vec2<f32>(0.999));
        behind = vec3<f32>(
            textureSample(scene_snapshot, scene_sampler, r_uv).r,
            textureSample(scene_snapshot, scene_sampler, g_uv).g,
            textureSample(scene_snapshot, scene_sampler, b_uv).b,
        );
    } else {
        let refract_uv = clamp(screen_uv + refract_off, vec2<f32>(0.001), vec2<f32>(0.999));
        behind = textureSample(scene_snapshot, scene_sampler, refract_uv).rgb;
    }

    // 吸收/散射近似：水体厚度决定透射率，越深越接近水体染色。
    var depth = max(extents.y * 2.0, 0.05);
    if (shape > 0.5) {
        depth = extents.x * 2.0 * sqrt(max(1.0 - dot(in.local, in.local), 0.0));
    }
    let path = depth / max(ndv, 0.25);
    let trans = exp(-extinction * path);
    let refracted = mix(tint, behind * (vec3<f32>(0.75) + 0.25 * tint), trans);

    // 反射：解析天空（环境光 + 地平线偏蓝）+ 太阳高光。
    let refl_dir = reflect(-view, normal);
    let sun_dir = normalize(water.sun_dir.xyz + vec3<f32>(0.0, 1.0e-4, 0.0));
    let sky_t = clamp(refl_dir.y * 0.5 + 0.5, 0.0, 1.0);
    let sky = mix(
        water.ambient.rgb * 1.6,
        water.ambient.rgb * 0.9 + vec3<f32>(0.05, 0.10, 0.18),
        sky_t,
    );
    let sun_spec = pow(max(dot(refl_dir, sun_dir), 0.0), 180.0)
        * water.sun_dir.w
        * water.sun_color.rgb
        * 4.0;
    let reflection = sky + sun_spec;

    // 泡沫：浪尖 + 体积边界；网格场再叠加流速 / 垂向冲击泡沫。
    var crest_raw = wave_height_at(in.world.xz, c.xz, time, wave_scale, wave_h)
        / max(wave_h, 1.0e-4);
    if (sim_enabled(idx)) {
        crest_raw = sim_flow.x / max(wave_h, 1.0e-4);
    }
    let crest = smoothstep(0.55, 1.0, crest_raw * 0.5 + 0.5);
    let axis = max(abs(in.local.x), abs(in.local.y));
    var edge: f32;
    if (shape < 0.5) {
        edge = smoothstep(0.88, 1.0, axis);
    } else {
        edge = smoothstep(0.82, 1.0, length(in.local));
    }
    var foam = clamp(foam_amt * (crest * 0.8 + edge * 0.9), 0.0, 1.0);
    if (sim_enabled(idx)) {
        let speed = length(sim_flow.yz);
        let churn = smoothstep(0.35, 2.2, speed) * 0.55
            + smoothstep(0.12, 0.9, abs(sim_flow.w)) * 0.75;
        foam = clamp(foam + foam_amt * churn, 0.0, 1.0);
    }
    let foam_color = vec3<f32>(0.86, 0.93, 0.96);

    // Phase 4：水位线湿边（体积边界附近压暗并带一点水色湿润感）。
    let shoreline = water.volume_f[idx].w;
    let wet = clamp(smoothstep(0.72, 0.98, axis) * shoreline, 0.0, 1.0);

    var color = mix(refracted, reflection, fresnel);
    color = mix(color, foam_color, foam);
    color = mix(color, color * 0.45 + tint * 0.18, wet * 0.55);
    return vec4<f32>(color, 1.0);
}

// ---- Phase 4：池底焦散（水平贴底面片，加法混合）----

struct CausticsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) local: vec2<f32>,
    @location(2) @interpolate(flat) volume: u32,
}

@vertex
fn vs_caustics(
    @location(0) corner: vec2<f32>,
    @builtin(instance_index) instance: u32,
) -> CausticsOut {
    let idx = min(instance, 7u);
    let a = water.volume_a[idx];
    let b = water.volume_b[idx];
    let center = a.xyz;
    let extents = b.xyz;
    // 焦散贴在底面（或球底）上方 1.5cm；Box 覆盖矩形，Sphere 覆盖圆形投影。
    let sphere = b.w > 0.5;
    var y = center.y - extents.y + 0.015;
    var half = extents.xz;
    if (sphere) {
        y = center.y - extents.x + 0.015;
        half = vec2<f32>(extents.x, extents.x);
    }
    let xz = center.xz + corner * half;
    let world = vec3<f32>(xz.x, y, xz.y);
    var out: CausticsOut;
    out.clip = water.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    out.local = corner;
    out.volume = idx;
    return out;
}

@fragment
fn fs_caustics(in: CausticsOut) -> @location(0) vec4<f32> {
    let idx = min(in.volume, 7u);
    let b = water.volume_b[idx];
    let sphere = b.w > 0.5;
    let strength = water.volume_f[idx].x;
    if (strength <= 0.001) {
        discard;
    }
    let time = water.camera_pos.w;
    let xz = in.world.xz;
    // 焦散强度受水面梯度 / 波高调制：波峰附近聚焦更亮。
    var wave_grad = 0.0;
    var eta = 0.0;
    if (sim_enabled(idx)) {
        let sb = water.sim_b[idx];
        let cell = max(sb.zw, vec2<f32>(1.0e-4));
        eta = sim_sample(idx, xz).x;
        let hx = sim_sample(idx, xz + vec2<f32>(cell.x, 0.0)).x
            - sim_sample(idx, xz - vec2<f32>(cell.x, 0.0)).x;
        let hz = sim_sample(idx, xz + vec2<f32>(0.0, cell.y)).x
            - sim_sample(idx, xz - vec2<f32>(0.0, cell.y)).x;
        wave_grad = length(vec2<f32>(hx, hz) / (2.0 * cell));
    } else {
        let c = water.volume_c[idx];
        let d = water.volume_d[idx];
        let h0 = wave_height_at(xz, c.xz, time, d.x, c.w);
        let hx = wave_height_at(xz + vec2<f32>(0.15, 0.0), c.xz, time, d.x, c.w) - h0;
        let hz = wave_height_at(xz + vec2<f32>(0.0, 0.15), c.xz, time, d.x, c.w) - h0;
        wave_grad = length(vec2<f32>(hx, hz) / 0.15);
        eta = h0;
    }
    let t = time * 0.9;
    let p = xz * 2.1;
    let a1 = sin(p.x * 1.1 + t + sin(p.y * 0.9 + t * 0.6) * 1.4);
    let a2 = sin(p.y * 1.3 - t * 1.2 + sin(p.x * 1.2 - t * 0.5) * 1.4);
    let a3 = sin((p.x + p.y) * 0.8 + t * 0.7 + sin((p.x - p.y) * 1.1 + t * 0.4) * 1.2);
    let inter = abs(a1 + a2 + a3) / 3.0;
    var caustic = pow(1.0 - inter, 7.0) * 2.4 + pow(max(0.0, 1.0 - inter * 1.5), 3.0) * 0.4;
    caustic *= 0.55 + 2.2 * wave_grad + 0.35 * smoothstep(-0.05, 0.12, eta);
    // 形状淡出：Box 按方形边界，Sphere 按圆形投影（圆外丢弃）。
    var fade: f32;
    if (sphere) {
        let r = length(in.local);
        if (r > 1.0) {
            discard;
        }
        fade = 1.0 - smoothstep(0.80, 1.0, r);
    } else {
        let axis = max(abs(in.local.x), abs(in.local.y));
        fade = 1.0 - smoothstep(0.82, 1.0, axis);
    }
    var depth = max(b.y * 2.0, 0.1);
    if (sphere) {
        depth = max(b.x * 2.0, 0.1);
    }
    let atten = exp(-0.35 * depth) + 0.35;
    let sun = water.sun_color.rgb * max(water.sun_dir.w, 0.2) * (0.6 + 0.4 * water.ambient.rgb);
    let color = (sun * 1.6 + vec3<f32>(0.12, 0.3, 0.38)) * caustic * strength * fade * atten;
    return vec4<f32>(color, 1.0);
}

struct OverlayOut {
    @builtin(position) clip: vec4<f32>,
}

@vertex
fn vs_overlay(@builtin(vertex_index) vi: u32) -> OverlayOut {
    // 全屏三角形：(-1,-1) (3,-1) (-1,3)。
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    var out: OverlayOut;
    out.clip = vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
    return out;
}

// 世界空间光柱图案：沿太阳投影方向的多频条纹（受水面波高场扰动）。
fn shaft_pattern(xz: vec2<f32>, t: f32, sun: vec3<f32>) -> f32 {
    let p = xz * 1.15 + sun.xz * 1.9;
    let s1 = sin(p.x * 2.3 + t * 0.42 + sin(p.y * 1.9 + t * 0.31) * 1.35);
    let s2 = sin(p.y * 2.9 - t * 0.36 + sin(p.x * 2.1 - t * 0.27) * 1.2);
    let s3 = sin((p.x + p.y) * 1.7 + t * 0.3 + sin(p.x - p.y * 0.7) * 0.9);
    let v = 0.5 + 0.5 * (s1 * s2 * 0.72 + s3 * 0.28);
    return pow(max(v, 0.0), 4.5) * 2.6;
}

// 世界空间焦散纹（与池底焦散同源，用于水下体积内的散射闪烁）。
fn world_caustic(xz: vec2<f32>, t: f32) -> f32 {
    let p = xz * 2.1;
    let a1 = sin(p.x * 1.1 + t + sin(p.y * 0.9 + t * 0.6) * 1.4);
    let a2 = sin(p.y * 1.3 - t * 1.2 + sin(p.x * 1.2 - t * 0.5) * 1.4);
    let a3 = sin((p.x + p.y) * 0.8 + t * 0.7 + sin((p.x - p.y) * 1.1 + t * 0.4) * 1.2);
    let inter = abs(a1 + a2 + a3) / 3.0;
    return pow(1.0 - inter, 6.0) * 2.0;
}

// 射线与相机所在水体求交，返回 (t_enter, t_exit)；未命中时 t_exit <= t_enter。
fn intersect_water_volume(ro: vec3<f32>, rd: vec3<f32>) -> vec2<f32> {
    if (water.underwater_geo_a.x < 0.0) {
        return vec2<f32>(0.0, -1.0);
    }
    let center = water.underwater_geo_b.xyz;
    let ext = water.underwater_geo_c.xyz;
    if (water.underwater_geo_a.w > 0.5) {
        let oc = ro - center;
        let b = dot(oc, rd);
        let c = dot(oc, oc) - ext.x * ext.x;
        let h = b * b - c;
        if (h < 0.0) {
            return vec2<f32>(0.0, -1.0);
        }
        let s = sqrt(h);
        return vec2<f32>(-b - s, -b + s);
    }
    let denom = select(
        rd,
        select(vec3<f32>(-1.0e-6), vec3<f32>(1.0e-6), rd >= vec3<f32>(0.0)),
        abs(rd) < vec3<f32>(1.0e-6),
    );
    let inv_rd = 1.0 / denom;
    let ta = (center - ext - ro) * inv_rd;
    let tb = (center + ext - ro) * inv_rd;
    let tmin = min(ta, tb);
    let tmax = max(ta, tb);
    let enter = max(max(tmin.x, tmin.y), tmin.z);
    let exit = min(min(tmax.x, tmax.y), tmax.z);
    return vec2<f32>(enter, exit);
}

@fragment
fn fs_overlay(in: OverlayOut) -> @location(0) vec4<f32> {
    let strength = water.underwater.w;
    if (strength <= 0.001) {
        discard;
    }
    let fog = water.underwater_fog.x;
    let shaft_amt = water.underwater_fog.y;
    let caustic_amt = water.underwater_fog.z;
    let tint = water.underwater.rgb;
    let time = water.camera_pos.w;
    let uv = in.clip.xy * water.resolution.zw;
    let centered = uv * 2.0 - 1.0;
    let vignette = smoothstep(0.35, 1.15, length(centered));
    // 中心略亮、边缘压暗，模拟水下光衰减。
    var body = tint * (0.75 + 0.45 * (1.0 - vignette));
    // Phase 4：世界空间体积光柱（沿视线在相机所在水体内射线步进，
    // 按水深指数衰减 + 前向散射相位 + 世界空间光柱/焦散图案）。
    if (shaft_amt > 0.001 && water.underwater_geo_a.x >= 0.0) {
        let slot = min(u32(water.underwater_geo_a.x), 7u);
        let base_y = water.underwater_geo_a.y;
        let bottom_y = water.underwater_geo_a.z;
        let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
        let far_h = water.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
        let far_p = far_h.xyz / max(far_h.w, 1.0e-5);
        let ro = water.camera_pos.xyz;
        let rd = normalize(far_p - ro);
        let hit = intersect_water_volume(ro, rd);
        let t_enter = max(hit.x, 0.0);
        let t_exit = min(hit.y, t_enter + 18.0);
        if (t_exit > t_enter + 1.0e-3) {
            let steps = 16;
            let dt = (t_exit - t_enter) / f32(steps);
            let sun = normalize(water.sun_dir.xyz + vec3<f32>(0.0, 1.0e-4, 0.0));
            let sun_int = max(water.sun_dir.w, 0.2);
            let extinction = max(water.underwater_fog.w, 0.01);
            let cos_t = dot(rd, sun);
            let phase = 0.4 + 0.6 * pow(max(cos_t, 0.0), 3.0) + 0.12 * pow(max(-cos_t, 0.0), 2.0);
            let shaft_col = water.sun_color.rgb * sun_int * vec3<f32>(0.55, 0.85, 0.95);
            var accum = vec3<f32>(0.0);
            for (var s = 0; s < steps; s = s + 1) {
                let t = t_enter + (f32(s) + 0.5) * dt;
                let p = ro + rd * t;
                // 水面高度：网格求解场优先，否则解析波。
                var surf_y = base_y;
                if (sim_enabled(slot)) {
                    surf_y = base_y + sim_sample(slot, p.xz).x;
                } else {
                    let c = water.volume_c[slot];
                    let d = water.volume_d[slot];
                    surf_y = base_y + wave_height_at(p.xz, c.xz, time, d.x, c.w);
                }
                if (p.y > surf_y || p.y < bottom_y) {
                    continue;
                }
                let depth = max(surf_y - p.y, 0.0);
                let att = exp(-extinction * depth * 0.75);
                let beam = shaft_pattern(p.xz + sun.xz * depth * 0.35, time, sun);
                let caustic = world_caustic(p.xz + sun.xz * depth * 0.2, time * 0.9);
                let lit = beam + caustic * caustic_amt * 0.45;
                accum += shaft_col * (lit * att * phase) * dt;
            }
            body += accum * shaft_amt * 0.55;
        }
    }
    let alpha = clamp(strength * (0.16 + 0.42 * fog + 0.18 * vignette), 0.0, 0.88);
    return vec4<f32>(body, alpha);
}
