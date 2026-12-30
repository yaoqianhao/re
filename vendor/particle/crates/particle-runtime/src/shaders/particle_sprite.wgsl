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

struct SpawnPlan {
    count: u32,
    offset: u32,
    seed_start: u32,
    render_base: u32,
};

struct SpritePushConstants {
    screen: vec4<f32>,
    center_scale: vec4<f32>,
    view_right: vec4<f32>,
    view_up: vec4<f32>,
    renderer: vec4<f32>,
    tint: vec4<f32>,
    indices: vec4<u32>,
    // Fragment-stage fog params (mirror r3e gpu_particle.wgsl::DrawParams).
    fog: vec4<f32>,             // x=mode, yz=axis, w=exponent
    fog2: vec4<f32>,            // x=aspect, y=inner_radius, zw=uv_scroll
    fog3: vec4<f32>,            // x=bottom, y=top, z=feather, w=cone_angle(deg)
    fog4: vec4<f32>,            // x=noise_scale, y=noise_strength, z=time, w=shadow_strength
    anim: vec4<f32>,            // x=pulse_amp, y=pulse_freq, z=pulse_speed, w=spare
    light: vec4<f32>,           // xyz=light_dir, w=light_strength
    light_tint: vec4<f32>,      // rgb=light_color, a=ambient
    gobo: vec4<f32>,            // x=strength, y=scale, zw=scroll
    density_dissolve: vec4<f32>,// x=density, y=suppression, z=dissolve_amount, w=dissolve_edge
};

@group(0) @binding(0)
var<storage, read> particles: array<Particle>;
@group(0) @binding(1)
var<storage, read> alive_counts: array<u32>;
@group(0) @binding(2)
var<storage, read> plans: array<SpawnPlan>;
var<immediate> draw: SpritePushConstants;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) age: f32,
};

@vertex
fn vs_main(
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
) -> VertexOutput {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    let emitter_index = draw.indices.x;
    let render_base = plans[emitter_index].render_base;
    let particle_index =
        alive_counts[draw.indices.y + render_base + instance_index];
    let particle = particles[particle_index];
    let corner = corners[vertex_index];
    let radius = clamp(
        particle.size_alive_emitter.x * draw.center_scale.z * 2.0
            * clamp(draw.renderer.x, 0.1, 10.0),
        1.0,
        draw.center_scale.w,
    );
    let projected_x = dot(particle.position_age.xyz, draw.view_right.xyz);
    let projected_y = dot(particle.position_age.xyz, draw.view_up.xyz);
    let screen_position = draw.center_scale.xy
        + vec2<f32>(projected_x, -projected_y) * draw.center_scale.z
        + corner * radius;
    let ndc_position = vec2<f32>(
        screen_position.x * 2.0 / draw.screen.x - 1.0,
        1.0 - screen_position.y * 2.0 / draw.screen.y,
    );
    var output: VertexOutput;
    output.position = vec4<f32>(ndc_position, 0.0, 1.0);
    output.color = particle.color * draw.tint;
    output.uv = corner;
    output.age = max(particle.position_age.w, 0.0);
    return output;
}

// ---- 以下雾公式与 r3e::gpu_particle.wgsl / particle_core::fog.rs 逐字同源 ----

// 径向软边：中心 1、边缘 0（与 particle_core::soft_falloff_at 一致）。
fn fog_soft_falloff(r: f32, soft_distance: f32) -> f32 {
    if r <= 0.0 { return 1.0; }
    if r >= 1.0 { return 0.0; }
    let exponent = clamp(1.15 - 0.2 * clamp(soft_distance, 0.01, 5.0), 0.25, 1.15);
    return pow(1.0 - r * r, exponent);
}

fn fog_height_band(coord: f32, bottom: f32, top: f32, feather: f32) -> f32 {
    let hi = max(top, bottom + 1e-3);
    let f = max(feather, 0.0);
    let lower = (coord - bottom + f) / max(f, 1e-4);
    let upper = (hi - coord + f) / max(f, 1e-4);
    return clamp(lower, 0.0, 1.0) * clamp(upper, 0.0, 1.0);
}

fn fog_hash(ix: i32, iy: i32) -> f32 {
    var n: u32 = bitcast<u32>(ix) * 374761393u ^ bitcast<u32>(iy) * 668265263u;
    n = (n ^ (n >> 13u)) * 1274126177u;
    n = n ^ (n >> 16u);
    return f32(n) / 4294967296.0;
}

fn fog_smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = clamp((x - edge0) / max(edge1 - edge0, 1e-5), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn fog_value_noise(p: vec2<f32>) -> f32 {
    let ix = floor(p.x);
    let iy = floor(p.y);
    let fx = p.x - ix;
    let fy = p.y - iy;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let ixi = i32(ix);
    let iyi = i32(iy);
    let a = fog_hash(ixi, iyi);
    let b = fog_hash(ixi + 1, iyi);
    let c = fog_hash(ixi, iyi + 1);
    let d = fog_hash(ixi + 1, iyi + 1);
    let top = a + (b - a) * ux;
    let bottom = c + (d - c) * ux;
    return top + (bottom - top) * uy;
}

fn fog_noise_alpha(uv: vec2<f32>, time: f32) -> f32 {
    let strength = clamp(draw.fog4.y, 0.0, 1.0);
    if strength <= 0.0 { return 1.0; }
    let scale = max(draw.fog4.x, 0.01);
    let sp = uv * scale + draw.fog2.zw * time * scale;
    var n = fog_value_noise(sp);
    n = (n - 0.5) * 2.2 + 0.5;
    let threshold = strength - 0.5;
    return fog_smoothstep(threshold - 0.3, threshold + 0.3, n);
}

fn fog_pulse_brightness(age: f32, time: f32) -> f32 {
    let amp = draw.anim.x;
    if amp <= 0.0 { return 1.0; }
    let phase = 6.2831853 * (age * draw.anim.y - draw.anim.z * time);
    return 1.0 + amp * cos(phase);
}

fn fog_lighting_rgb(uv: vec2<f32>) -> vec3<f32> {
    let r2 = clamp(dot(uv, uv), 0.0, 1.0);
    let nz = sqrt(1.0 - r2);
    let len = max(sqrt(dot(uv, uv) + nz * nz), 1e-4);
    let n = vec3<f32>(uv.x / len, uv.y / len, nz / len);
    let d = draw.light.xyz;
    let dl = length(d);
    let ndl = select(dot(n, d) / max(dl, 1e-4), 0.0, dl <= 1e-4);
    let bright = draw.light_tint.a + draw.light.w * max(ndl, 0.0);
    return draw.light_tint.rgb * bright;
}

fn fog_density_alpha(alpha: f32, density: f32, suppression: f32) -> f32 {
    let raw = clamp(alpha, 0.0, 1.0) * max(density, 0.0);
    let s = clamp(suppression, 0.0, 1.0);
    if s <= 0.0 { return clamp(raw, 0.0, 1.0); }
    return clamp(raw / (1.0 + s * raw), 0.0, 1.0);
}

fn fog_gobo_pattern(light_uv: vec2<f32>, scale: f32, scroll: vec2<f32>) -> f32 {
    let s = max(scale, 0.5);
    let u = light_uv.x * s + scroll.x;
    let v = light_uv.y * s + scroll.y;
    return f32((i32(floor(u)) + i32(floor(v))) & 1);
}

fn fog_gobo_rgb(pattern: f32, strength: f32) -> f32 {
    let s = clamp(strength, 0.0, 1.0);
    return 1.0 - s * (1.0 - clamp(pattern, 0.0, 1.0));
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let radius_squared = dot(input.uv, input.uv);
    if radius_squared > 1.0 {
        discard;
    }
    // 无纹理时的基础软边，等价于旧 shader 的 edge_alpha（零迁移基线）。
    var texel = vec4<f32>(1.0, 1.0, 1.0, 1.0 - smoothstep(0.82, 1.0, radius_squared));

    let time = draw.fog4.z;
    let uv = input.uv;
    let soft_distance = draw.renderer.y; // 由渲染器传入 soft_distance，默认 1.0

    // 雾形状：9 模式，与引擎 gpu_particle.wgsl 同一公式。
    // mode 0/1 = none/soft 走基础软边，其余覆盖形状。
    var fog_shape = 1.0;
    let fog_mode = u32(draw.fog.x + 0.5);
    if fog_mode >= 2u {
        let base_soft = fog_soft_falloff(length(uv), soft_distance);
        if fog_mode == 2u {
            fog_shape = clamp(1.0 - length(uv), 0.0, 1.0);
        } else if fog_mode == 3u {
            let axis = normalize(vec2<f32>(draw.fog.y, draw.fog.z));
            fog_shape = clamp(0.5 - dot(uv, axis) * 0.5, 0.0, 1.0);
        } else if fog_mode == 4u {
            let axis = normalize(vec2<f32>(draw.fog.y, draw.fog.z));
            let side = vec2<f32>(-axis.y, axis.x);
            let along = dot(uv, axis);
            let across = dot(uv, side) * max(draw.fog2.x, 1.0);
            let r2 = along * along + across * across;
            fog_shape = pow(clamp(1.0 - r2, 0.0, 1.0), max(draw.fog.w, 0.01));
        } else if fog_mode == 5u {
            let r = length(uv);
            let inner = clamp(draw.fog2.y, 0.0, 0.95);
            let t = clamp((r - inner) / max(1.0 - inner, 1e-4), 0.0, 1.0);
            fog_shape = pow(1.0 - abs(2.0 * t - 1.0), max(draw.fog.w, 0.01));
        } else if fog_mode == 6u {
            // Height：编辑器无世界坐标，用 quad 局部 y 映射到高度带（虚拟预览）。
            let lo = draw.fog3.x - draw.fog3.z;
            let hi = draw.fog3.y + draw.fog3.z;
            let virtual_y = lo + (uv.y + 1.0) * 0.5 * (hi - lo);
            fog_shape = fog_height_band(virtual_y, draw.fog3.x, draw.fog3.y, draw.fog3.z)
                * base_soft;
        } else if fog_mode == 7u {
            let axis = normalize(vec2<f32>(draw.fog.y, draw.fog.z));
            let along = dot(uv, axis);
            let side = abs(dot(uv, vec2<f32>(-axis.y, axis.x)));
            let slope = tan(clamp(draw.fog3.w, 1.0, 89.0) * 3.14159265 / 180.0);
            let cone = select(1.0 - clamp(side / max(along * slope, 1e-4), 0.0, 1.0), 0.0, along <= 0.0);
            fog_shape = cone * base_soft;
        } else if fog_mode == 8u {
            fog_shape = base_soft * fog_noise_alpha(uv, time);
        }
    }

    // 呼吸脉动 + 受光 + gobo：只调制 RGB。
    let pulse = fog_pulse_brightness(input.age, time);
    let lighting = fog_lighting_rgb(uv);
    var gobo_rgb = 1.0;
    if draw.gobo.x > 0.0 {
        // 编辑器无光空间投影：用 quad 局部 uv 近似光空间坐标。
        let guv = vec2<f32>(uv.x * 0.5 + 0.5, uv.y * 0.5 + 0.5);
        gobo_rgb = fog_gobo_rgb(fog_gobo_pattern(guv, draw.gobo.y, draw.gobo.zw), draw.gobo.x);
    }
    let rgb = input.color.rgb * pulse * lighting.rgb * gobo_rgb;

    // dissolve：按纹理亮度掩码阈值裁剪。
    var dissolve_alpha = 1.0;
    let d_amount = draw.density_dissolve.z;
    if d_amount > 0.0 {
        let luma = dot(texel.rgb, vec3<f32>(0.299, 0.587, 0.114));
        let mask = texel.a * luma;
        let edge_w = max(draw.density_dissolve.w, 1e-4);
        dissolve_alpha = smoothstep(d_amount, d_amount + edge_w, mask);
        if dissolve_alpha <= 0.001 { discard; }
    }

    let base_alpha = clamp(
        input.color.a * texel.a * fog_shape * dissolve_alpha,
        0.0, 1.0);
    let alpha = fog_density_alpha(base_alpha, draw.density_dissolve.x, draw.density_dissolve.y);
    return vec4<f32>(rgb, alpha);
}
