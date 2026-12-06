// 屏幕空间 God Rays（B8）：遮挡图（程序化太阳盘 + 深度可见性）→ 径向累积 → HDR 加法混合。
//
// 数值权威在 r3e_core::god_rays，本文件逐字搬运 sun_disk / occlusion_value /
// radial_accumulate；tests/god_rays_shader.rs 用常量比对 + CPU 锚点锁住两边。

struct Params {
    // xy = 光源屏幕 uv（左上原点），zw = 屏幕尺寸（全尺寸像素）
    light_uv_screen: vec4<f32>,
    // x = density, y = decay, z = weight, w = exposure
    radial0: vec4<f32>,
    // x = intensity, y = threshold, z = sun_radius, w = samples
    radial1: vec4<f32>,
    // rgb = 光束颜色, a = disk_strength
    tint: vec4<f32>,
    // x = aspect（w/h），yz = 预留，w = 预留
    misc: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;

// group(1) 与 volfog 同构：occlusion pass 读 HDR 颜色（0）+ 深度（1）；
// radial pass 读遮挡图（0），深度/采样器仍占位填布局。
@group(1) @binding(0) var t_primary: texture_2d<f32>;
@group(1) @binding(1) var t_depth: texture_depth_2d;
@group(1) @binding(2) var s_primary: sampler;

const LUMA_WEIGHTS: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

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

/// 与 core::god_rays::sun_disk 逐字对应。
fn sun_disk(uv: vec2<f32>, light_uv: vec2<f32>, aspect: f32, radius: f32) -> f32 {
    let dx = (uv.x - light_uv.x) * max(aspect, 1e-4);
    let dy = uv.y - light_uv.y;
    let d = sqrt(dx * dx + dy * dy) / max(radius, 1e-4);
    return clamp(1.0 - d, 0.0, 1.0);
}

/// 与 core::god_rays::occlusion_value 逐字对应。
fn occlusion_value(disk: f32, disk_strength: f32, hdr_luma: f32, threshold: f32, depth: f32) -> f32 {
    var visible = 0.0;
    if (depth >= 0.9999) {
        visible = 1.0;
    }
    let procedural = disk * disk_strength * visible;
    let bright = max(hdr_luma - threshold, 0.0) * visible;
    return min(procedural + bright, 8.0);
}

/// pass 1：半分辨率遮挡图。程序化太阳盘提供稳定光源；深度预通道挡住的部分归零，
/// HDR 真实高光（>threshold）额外贡献，两者共用同一可见性掩码。
@fragment
fn fs_occlusion(in: VsOut) -> @location(0) vec4<f32> {
    let full_size = vec2<i32>(vec2<f32>(params.light_uv_screen.z, params.light_uv_screen.w));
    let coord = clamp(
        vec2<i32>(in.uv * vec2<f32>(params.light_uv_screen.z, params.light_uv_screen.w)),
        vec2<i32>(0, 0),
        full_size - vec2<i32>(1, 1),
    );
    let depth = textureLoad(t_depth, coord, 0);
    let hdr = textureSampleLevel(t_primary, s_primary, in.uv, 0.0).rgb;
    let luma = dot(max(hdr, vec3<f32>(0.0)), LUMA_WEIGHTS);
    let disk = sun_disk(
        in.uv,
        params.light_uv_screen.xy,
        params.misc.x,
        params.radial1.z,
    );
    let occ = occlusion_value(disk, params.tint.a, luma, params.radial1.y, depth);
    return vec4<f32>(occ, occ, occ, occ);
}

/// pass 2：径向累积。与 core::god_rays::radial_accumulate 逐字对应：
/// delta = (uv - light_uv) * density / samples，每步向光源靠近一个 delta，
/// 权重 decay^i * weight，末乘 exposure * intensity。
@fragment
fn fs_radial(in: VsOut) -> @location(0) vec4<f32> {
    let samples = u32(params.radial1.w);
    let delta = (in.uv - params.light_uv_screen.xy)
        * (params.radial0.x / params.radial1.w);
    var coord = in.uv;
    var decay = 1.0;
    var sum = 0.0;
    for (var i = 0u; i < samples; i = i + 1u) {
        coord = coord - delta;
        sum = sum + textureSampleLevel(t_primary, s_primary, coord, 0.0).r * decay * params.radial0.z;
        decay = decay * params.radial0.y;
    }
    let scatter = params.tint.rgb * (sum * params.radial0.w * params.radial1.x);
    // 加法混合进 HDR：color=(One, One)，alpha 不改变目标。
    return vec4<f32>(scatter, 0.0);
}
