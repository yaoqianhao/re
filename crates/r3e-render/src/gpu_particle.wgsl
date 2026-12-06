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

struct DrawParams {
    view_projection: mat4x4<f32>,
    world: mat4x4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    tint: vec4<f32>,
    // x = emissive_intensity, y = soft_distance, z = dissolve_amount, w = dissolve_edge
    material: vec4<f32>,
    // xy = uv_scroll, zw = sub_uv_tiles (as f32)
    uv_anim: vec4<f32>,
    // x = znear, y = zfar, z = soft_particle (0/1), w = use_texture (0/1)
    depth_flags: vec4<f32>,
    // x = FogMode index (0 none, 1 soft, 2 linear, 3 directional, 4 anisotropic,
    //     5 ring, 6 height, 7 conical)
    // yz = fog_axis, w = fog_exponent
    fog: vec4<f32>,
    // x = fog_aspect, y = fog_inner_radius, zw = distance_fade (near, far)
    fog2: vec4<f32>,
    // x = fog_bottom, y = fog_top, z = fog_feather, w = fog_cone_angle(deg)
    fog3: vec4<f32>,
    emitter_index: u32,
    emitter_count: u32,
    size_multiplier: f32,
    world_scale: f32,
};

@group(0) @binding(0) var<uniform> params: DrawParams;
@group(0) @binding(1) var<storage, read> particles: array<Particle>;
@group(0) @binding(2) var<storage, read> counts: array<u32>;
@group(0) @binding(3) var<storage, read> plans: array<SpawnPlan>;
@group(0) @binding(4) var scene_depth: texture_depth_2d;
@group(0) @binding(5) var sprite_texture: texture_2d<f32>;
@group(0) @binding(6) var sprite_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) local_uv: vec2<f32>,
    @location(2) tex_uv: vec2<f32>,
    // B2 Height：粒子世界 Y，从 vs 的 world 变换中心传入。
    @location(3) world_y: f32,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) index: u32) -> VertexOutput {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let particle_index = counts[params.emitter_count + 2u + plans[params.emitter_index].render_base + index];
    let particle = particles[particle_index];
    let local_uv = corners[vertex];
    let center = (params.world * vec4<f32>(particle.position_age.xyz, 1.0)).xyz;
    let size = particle.size_alive_emitter.x * params.size_multiplier * params.world_scale;
    let position = center + (params.right.xyz * local_uv.x + params.up.xyz * local_uv.y) * size;

    let age = max(particle.position_age.w, 0.0);
    let life = max(particle.velocity_life.w, 1e-4);
    let norm_age = clamp(age / life, 0.0, 0.9999);
    let uv01 = vec2<f32>(local_uv.x * 0.5 + 0.5, 0.5 - local_uv.y * 0.5);
    let tiles_x = max(1u, u32(params.uv_anim.z));
    let tiles_y = max(1u, u32(params.uv_anim.w));
    let tile_count = tiles_x * tiles_y;
    let frame_idx = min(tile_count - 1u, u32(norm_age * f32(tile_count)));
    let tx = frame_idx % tiles_x;
    let ty = frame_idx / tiles_x;
    let tex_uv = (uv01 + vec2<f32>(f32(tx), f32(ty))) / vec2<f32>(f32(tiles_x), f32(tiles_y))
        + params.uv_anim.xy * age;

    var output: VertexOutput;
    output.position = params.view_projection * vec4<f32>(position, 1.0);
    output.color = particle.color;
    output.local_uv = local_uv;
    output.tex_uv = tex_uv;
    output.world_y = center.y;
    return output;
}

// 与 particle_core::soft_falloff_at 一致：中心 1、边缘 0 的径向软边。
fn fog_soft_falloff(r: f32, soft_distance: f32) -> f32 {
    if r <= 0.0 { return 1.0; }
    if r >= 1.0 { return 0.0; }
    let exponent = clamp(1.15 - 0.2 * clamp(soft_distance, 0.01, 5.0), 0.25, 1.15);
    return pow(1.0 - r * r, exponent);
}

// 与 particle_core::height_band_at 一致：带内 1、带外 feather 羽化。
fn fog_height_band(coord: f32, bottom: f32, top: f32, feather: f32) -> f32 {
    let hi = max(top, bottom + 1e-3);
    let f = max(feather, 0.0);
    let lower = (coord - bottom + f) / max(f, 1e-4);
    let upper = (hi - coord + f) / max(f, 1e-4);
    return clamp(lower, 0.0, 1.0) * clamp(upper, 0.0, 1.0);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    var texel = vec4<f32>(1.0, 1.0, 1.0, 1.0);
    if params.depth_flags.w > 0.5 {
        texel = textureSample(sprite_texture, sprite_sampler, input.tex_uv);
    } else {
        let radius_squared = dot(input.local_uv, input.local_uv);
        if radius_squared > 1.0 {
            discard;
        }
        let edge = 1.0 - smoothstep(0.82, 1.0, radius_squared);
        texel = vec4<f32>(1.0, 1.0, 1.0, edge);
    }

    var dissolve_alpha = 1.0;
    if params.material.z > 0.0 {
        let luma = dot(texel.rgb, vec3<f32>(0.299, 0.587, 0.114));
        let mask = texel.a * luma;
        let threshold = params.material.z;
        let edge_w = max(params.material.w, 1e-4);
        dissolve_alpha = smoothstep(threshold, threshold + edge_w, mask);
        if dissolve_alpha <= 0.001 {
            discard;
        }
    }

    var soft_fade = 1.0;
    if params.depth_flags.z > 0.5 {
        let dims = textureDimensions(scene_depth, 0);
        let coord = clamp(
            vec2<i32>(input.position.xy),
            vec2<i32>(0, 0),
            vec2<i32>(dims) - vec2<i32>(1, 1),
        );
        let scene_z_ndc = textureLoad(scene_depth, coord, 0);
        if scene_z_ndc < 0.99999 {
            let n = params.depth_flags.x;
            let f = params.depth_flags.y;
            let scene_lin = (n * f) / max(f - scene_z_ndc * (f - n), 1e-6);
            let part_lin = (n * f) / max(f - input.position.z * (f - n), 1e-6);
            let diff = scene_lin - part_lin;
            soft_fade = clamp(diff / max(params.material.y, 1e-4), 0.0, 1.0);
        }
    }

    // 雾形状：与 particle_core::fog_shape_alpha 同一公式（B1 新增 anisotropic / ring）。
    // Soft 由上面的深度软相交负责；其余模式用局部 quad 坐标。
    var fog_shape = 1.0;
    let fog_mode = u32(params.fog.x);
    let uv = input.local_uv;
    if fog_mode == 2u {
        fog_shape = clamp(1.0 - length(uv), 0.0, 1.0);
    } else if fog_mode == 3u {
        let axis = normalize(vec2<f32>(params.fog.y, params.fog.z));
        fog_shape = clamp(0.5 - dot(uv, axis) * 0.5, 0.0, 1.0);
    } else if fog_mode == 4u {
        // Anisotropic：长轴沿 axis（归一化），短轴乘 aspect；长半轴 = 1。
        let axis = normalize(vec2<f32>(params.fog.y, params.fog.z));
        let side = vec2<f32>(-axis.y, axis.x);
        let along = dot(uv, axis);
        let across = dot(uv, side) * max(params.fog2.x, 1.0);
        let r2 = along * along + across * across;
        fog_shape = pow(clamp(1.0 - r2, 0.0, 1.0), max(params.fog.w, 0.01));
    } else if fog_mode == 5u {
        // Ring：内透明半径到外缘的带状峰值，exponent 控制带宽。
        let r = length(uv);
        let inner = clamp(params.fog2.y, 0.0, 0.95);
        let t = clamp((r - inner) / max(1.0 - inner, 1e-4), 0.0, 1.0);
        fog_shape = pow(1.0 - abs(2.0 * t - 1.0), max(params.fog.w, 0.01));
    } else if fog_mode == 6u {
        // Height：粒子世界 Y 高度带（world_y 由顶点阶段传入）× quad 径向软边。
        let band = fog_height_band(input.world_y, params.fog3.x, params.fog3.y, params.fog3.z);
        fog_shape = band * fog_soft_falloff(length(uv), params.material.y);
    } else if fog_mode == 7u {
        // Conical：从中心沿 axis 张开的楔形，半角 fog3.w（度）× 径向软边。
        let axis = normalize(vec2<f32>(params.fog.y, params.fog.z));
        let along = dot(uv, axis);
        let side = abs(dot(uv, vec2<f32>(-axis.y, axis.x)));
        let slope = tan(clamp(params.fog3.w, 1.0, 89.0) * 3.14159265 / 180.0);
        let cone = select(1.0 - clamp(side / max(along * slope, 1e-4), 0.0, 1.0), 0.0, along <= 0.0);
        fog_shape = cone * fog_soft_falloff(length(uv), params.material.y);
    }

    // B1 距离淡出：按片元视深线性 fade-in，near 之前全隐、far 之后全显。
    var distance_fade = 1.0;
    let fade_near = params.fog2.z;
    let fade_far = params.fog2.w;
    if fade_far > fade_near {
        let n = params.depth_flags.x;
        let f = params.depth_flags.y;
        let view_depth = (n * f) / max(f - input.position.z * (f - n), 1e-6);
        distance_fade = clamp((view_depth - fade_near) / (fade_far - fade_near), 0.0, 1.0);
    }

    let rgb = input.color.rgb * params.tint.rgb * texel.rgb * params.material.x;
    let alpha = clamp(
        input.color.a * params.tint.a * texel.a * dissolve_alpha * soft_fade * fog_shape * distance_fade,
        0.0,
        1.0,
    );
    return vec4<f32>(rgb, alpha);
}
