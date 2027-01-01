// 水模拟视觉层（Phase 2）：水面着色 + 水下整屏效果。
//
// 水面：每个可见 `water` 介质体积画一张顶面网格（Box = 顶面矩形，Sphere = 过球心的
// 圆盘），顶点按程序波位移，片元做解析法线 / Fresnel / 天空反射 / 屏幕空间折射
// （采样 scene_snapshot）/ 吸收染色 / 浪尖与边界泡沫。
// 水下：相机进入水体后叠一层全屏染色 + 边缘压暗（alpha 混合，不改写深度）。

struct WaterUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,      // xyz = 相机位置，w = 时间（秒）
    resolution: vec4<f32>,      // xy = 宽高像素，zw = 1/宽高
    ambient: vec4<f32>,         // rgb = 环境光
    sun_dir: vec4<f32>,         // xyz = 指向光源的方向，w = 强度
    sun_color: vec4<f32>,       // rgb = 平行光颜色
    underwater: vec4<f32>,      // rgb = 水体染色，w = 相机在水下的强度（0..1）
    underwater_fog: vec4<f32>,  // x = 水下雾化强度（0..1）
    counts: vec4<f32>,          // x = 体积数量
    volume_a: array<vec4<f32>, 8>, // xyz = center，w = kind（0 water / 1 wind）
    volume_b: array<vec4<f32>, 8>, // xyz = extents，w = shape（0 box / 1 sphere）
    volume_c: array<vec4<f32>, 8>, // xyz = velocity，w = wave_height
    volume_d: array<vec4<f32>, 8>, // x = wave_scale，y = foam，z = refraction，w = extinction
    volume_e: array<vec4<f32>, 8>, // rgb = tint，w = feather
};

@group(0) @binding(0) var<uniform> water: WaterUniform;
@group(0) @binding(1) var scene_snapshot: texture_2d<f32>;
@group(0) @binding(2) var scene_sampler: sampler;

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
    let h = wave_height_at(xz, c.xz, time, d.x, c.w);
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

    // 解析法线 + 高频细碎涟漪（让高光更活泼）。
    let base_normal = wave_normal_at(in.world.xz, c.xz, time, wave_scale, wave_h);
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

    // 屏幕空间折射：按法线扰动采样已解析的场景快照。
    let screen_uv = in.clip.xy * water.resolution.zw;
    let refract_uv = clamp(
        screen_uv + normal.xz * refraction * 0.5,
        vec2<f32>(0.001),
        vec2<f32>(0.999),
    );
    let behind = textureSample(scene_snapshot, scene_sampler, refract_uv).rgb;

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

    // 泡沫：浪尖 + 体积边界。
    let crest_raw = wave_height_at(in.world.xz, c.xz, time, wave_scale, wave_h)
        / max(wave_h, 1.0e-4);
    let crest = smoothstep(0.55, 1.0, crest_raw * 0.5 + 0.5);
    let axis = max(abs(in.local.x), abs(in.local.y));
    var edge: f32;
    if (shape < 0.5) {
        edge = smoothstep(0.88, 1.0, axis);
    } else {
        edge = smoothstep(0.82, 1.0, length(in.local));
    }
    let foam = clamp(foam_amt * (crest * 0.8 + edge * 0.9), 0.0, 1.0);
    let foam_color = vec3<f32>(0.86, 0.93, 0.96);

    var color = mix(refracted, reflection, fresnel);
    color = mix(color, foam_color, foam);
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

@fragment
fn fs_overlay(in: OverlayOut) -> @location(0) vec4<f32> {
    let strength = water.underwater.w;
    if (strength <= 0.001) {
        discard;
    }
    let fog = water.underwater_fog.x;
    let tint = water.underwater.rgb;
    let uv = in.clip.xy * water.resolution.zw;
    let centered = uv * 2.0 - 1.0;
    let vignette = smoothstep(0.35, 1.15, length(centered));
    // 中心略亮、边缘压暗，模拟水下光衰减。
    let body = tint * (0.75 + 0.45 * (1.0 - vignette));
    let alpha = clamp(strength * (0.16 + 0.42 * fog + 0.18 * vignette), 0.0, 0.88);
    return vec4<f32>(body, alpha);
}
