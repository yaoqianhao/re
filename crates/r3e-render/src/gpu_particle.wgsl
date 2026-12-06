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
    // B3: x = fog_noise_scale, y = fog_noise_strength, z = time, w = spare
    fog4: vec4<f32>,
    // B3: x = pulse_amplitude, y = pulse_frequency, z = pulse_speed, w = spare
    anim: vec4<f32>,
    // B4: xyz = light_dir (billboard local, z toward viewer), w = light_strength (0 = off)
    light: vec4<f32>,
    // B4: rgb = light_color, a = light_ambient
    light_tint: vec4<f32>,
    // B7b: x = gobo_strength (0 = off), y = gobo_scale, zw = gobo_scroll
    gobo: vec4<f32>,
    // B12: x = fog_density (emitter 级 alpha 乘子), y = fog_overlap_suppression (0 = off)
    density: vec4<f32>,
    // B6: fog4.w = fog_shadow_strength (0 = off); fog4.xyz 仍为 noise_scale/strength/time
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
// B6 L2 阴影：直接复用引擎方向光级联阴影图（视图/采样器/uniform 由 Renderer 传入）。
@group(0) @binding(7) var fog_shadow_map: texture_depth_2d_array;
@group(0) @binding(8) var fog_shadow_sampler: sampler_comparison;
@group(0) @binding(9) var<uniform> fog_shadow: FogShadow;
// B6 L3 场景雾体积：与 shader.wgsl::Camera 尾部同源的紧凑表（count + 4×3 vec4）。
@group(0) @binding(10) var<uniform> fog_volume_uniform: FogVolumeUniform;

// 与 renderer/uniforms.rs::ShadowUniform 逐字段一致（4 级级联）。
struct FogShadow {
    light_view_proj: array<mat4x4<f32>, 4>,
    split_ndc: vec4<f32>,
    // x = 1/size, y = depth bias, z = enabled (0/1), w = normal bias × texel
    params: vec4<f32>,
    // x = strength, y = levels, z = cascade blend, w = spare
    params2: vec4<f32>,
};

// B6 L3：粒子层复用场景雾体积表，空表（count=0）时逐像素无变化。
// shape: 1=box(extents=三轴半尺寸) 2=sphere(extents.x=半径)。
struct FogVolumeUniform {
    count: vec4<f32>,
    volumes: array<vec4<f32>, 12>,
};

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) local_uv: vec2<f32>,
    @location(2) tex_uv: vec2<f32>,
    // B2 Height：粒子世界 Y，从 vs 的 world 变换中心传入。
    @location(3) world_y: f32,
    // B3 呼吸脉动：粒子年龄，驱动 brightness = 1 + amp·cos(TAU·(age·freq − speed·t))。
    @location(4) age: f32,
    // B6 阴影：粒子世界位置（用于级联选择与阴影图投影）。
    @location(5) world_position: vec3<f32>,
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
    output.age = age;
    output.world_position = center;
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

// ---- B3 噪声侵蚀：与 particle_core::fog_noise_alpha / fog_hash / value_noise 逐字对应 ----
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
    let strength = clamp(params.fog4.y, 0.0, 1.0);
    if strength <= 0.0 { return 1.0; }
    let scale = max(params.fog4.x, 0.01);
    let sp = uv * scale + params.uv_anim.xy * time * scale;
    var n = fog_value_noise(sp);
    n = (n - 0.5) * 2.2 + 0.5;
    let threshold = strength - 0.5;
    return fog_smoothstep(threshold - 0.3, threshold + 0.3, n);
}

// 呼吸脉动亮度：与 particle_core::fog_pulse_brightness 同一公式。
fn fog_pulse_brightness(age: f32, time: f32) -> f32 {
    let amp = params.anim.x;
    if amp <= 0.0 { return 1.0; }
    let phase = 6.2831853 * (age * params.anim.y - params.anim.z * time);
    return 1.0 + amp * cos(phase);
}

// B4 受光 RGB 乘子：与 particle_core::fog_lighting_rgb 逐字对应。
// billboard 球面假法线 n = normalize(x, y, sqrt(1 - clamp(x²+y²,0,1)))，
// 亮度 = ambient + strength·max(N·L,0)，再乘光色。默认乘子 (1,1,1)。
fn fog_lighting_rgb(uv: vec2<f32>) -> vec3<f32> {
    let r2 = clamp(dot(uv, uv), 0.0, 1.0);
    let nz = sqrt(1.0 - r2);
    let len = max(sqrt(dot(uv, uv) + nz * nz), 1e-4);
    let n = vec3<f32>(uv.x / len, uv.y / len, nz / len);
    let d = params.light.xyz;
    let dl = length(d);
    let ndl = select(dot(n, d) / max(dl, 1e-4), 0.0, dl <= 1e-4) ;
    let bright = params.light_tint.a + params.light.w * max(ndl, 0.0);
    return params.light_tint.rgb * bright;
}

// ---- B6 L2 阴影：3×3 PCF + 级联选择，采样引擎方向光阴影图 ----
// billboard 雾无真实法线：用朝上的假法线做深度偏移，避免自阴影斑。
fn fog_shadow_sample_level(level: i32, biased_world: vec3<f32>) -> f32 {
    let clip = fog_shadow.light_view_proj[level] * vec4<f32>(biased_world, 1.0);
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z > 1.0 {
        return 1.0;
    }
    let cmp_depth = ndc.z - fog_shadow.params.y;
    let texel = fog_shadow.params.x;
    var sum = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let offset = vec2<f32>(f32(x), f32(y)) * texel;
            sum = sum + textureSampleCompare(
                fog_shadow_map, fog_shadow_sampler, uv + offset, level, cmp_depth);
        }
    }
    return sum / 9.0;
}

fn fog_shadow_visibility(world_position: vec3<f32>) -> f32 {
    if fog_shadow.params.z < 0.5 { return 1.0; }
    let levels = i32(fog_shadow.params2.y);
    if levels <= 0 { return 1.0; }
    let cam_clip = params.view_projection * vec4<f32>(world_position, 1.0);
    if abs(cam_clip.w) < 1e-6 { return 1.0; }
    let cam_z = cam_clip.z / cam_clip.w;
    var level = -1;
    for (var i = 0; i < levels; i = i + 1) {
        if cam_z <= fog_shadow.split_ndc[i] { level = i; break; }
    }
    if level < 0 { return 1.0; }
    let biased = world_position + vec3<f32>(0.0, 1.0, 0.0) * fog_shadow.params.w;
    let visible = fog_shadow_sample_level(level, biased);
    return mix(1.0, visible, clamp(fog_shadow.params2.x, 0.0, 1.0));
}

// 与 particle_core::fog_shadow_alpha 逐字对应：visibility=1 → 1，全影 → 1-strength。
fn fog_shadow_alpha(visibility: f32, strength: f32) -> f32 {
    let s = clamp(strength, 0.0, 1.0);
    let v = clamp(visibility, 0.0, 1.0);
    return 1.0 + s * (v - 1.0);
}

// B12 emitter 密度预算 + 超叠抑制：与 particle_core::fog_density_alpha 逐字对应。
// density=1 / suppression=0 时逐位恒等（旧资产零迁移）。
fn fog_density_alpha(alpha: f32, density: f32, suppression: f32) -> f32 {
    let raw = clamp(alpha, 0.0, 1.0) * max(density, 0.0);
    let s = clamp(suppression, 0.0, 1.0);
    if s <= 0.0 {
        return clamp(raw, 0.0, 1.0);
    }
    return clamp(raw / (1.0 + s * raw), 0.0, 1.0);
}

// ---- B7b Gobo 投影：与 particle_core::fog_gobo_pattern / fog_gobo_rgb 逐字对应 ----
// 方向光正交投影的 level-0 uv（约 [0,1]），棋盘相邻格黑白交替。
fn fog_gobo_pattern(light_uv: vec2<f32>, scale: f32, scroll: vec2<f32>) -> f32 {
    let s = max(scale, 0.5);
    let u = light_uv.x * s + scroll.x;
    let v = light_uv.y * s + scroll.y;
    let fu = floor(u);
    let fv = floor(v);
    return f32((i32(fu) + i32(fv)) & 1);
}

// 图案遮罩混进雾 RGB：亮格 → 1，暗格 → 1-strength。只调亮度不改 alpha。
fn fog_gobo_rgb(pattern: f32, strength: f32) -> f32 {
    let s = clamp(strength, 0.0, 1.0);
    return 1.0 - s * (1.0 - clamp(pattern, 0.0, 1.0));
}

// 用方向光 level-0 矩阵把粒子世界位置投到光空间 uv。
// 阴影矩阵关闭时仍是有效正交投影（prepare_shadow 每帧写入），gobo 独立可用。
fn fog_gobo_light_uv(wp: vec3<f32>) -> vec2<f32> {
    let clip = fog_shadow.light_view_proj[0] * vec4<f32>(wp, 1.0);
    let ndc = clip.xyz / max(abs(clip.w), 1e-6);
    return vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
}

// B6 L3：粒子雾片采样场景雾体积，与 r3e_core::fog_volume_factor / shader.wgsl 同源。
fn fog_volume_one(raw0: vec4<f32>, raw1: vec4<f32>, raw2: vec4<f32>, wp: vec3<f32>) -> f32 {
    let shape = u32(raw0.w + 0.5);
    let density = raw2.w;
    if shape == 0u || density <= 0.0 { return 0.0; }
    let feather = clamp(raw1.w, 0.0, 1.0);
    var edge = 0.0;
    if shape == 1u {
        let d = abs(wp - raw0.xyz) / max(raw1.xyz, vec3<f32>(1e-4));
        edge = max(d.x, max(d.y, d.z));
    } else {
        edge = length(wp - raw0.xyz) / max(raw1.x, 1e-4);
    }
    let inner = max(1.0 - feather, 0.0);
    let t = clamp((edge - inner) / max(1.0 - inner, 1e-5), 0.0, 1.0);
    let fade = 1.0 - t * t * (3.0 - 2.0 * t);
    return clamp(density * fade, 0.0, 1.0);
}

// 返回 (散射色, 权重)：权重最大的体积决定粒子雾片在体积内的染色。
fn fog_volume_at(wp: vec3<f32>) -> vec4<f32> {
    let count = min(u32(fog_volume_uniform.count.x + 0.5), 4u);
    var best = 0.0;
    var tint = vec3<f32>(0.0);
    for (var i = 0u; i < count; i = i + 1u) {
        let b = i * 3u;
        let f = fog_volume_one(
            fog_volume_uniform.volumes[b],
            fog_volume_uniform.volumes[b + 1u],
            fog_volume_uniform.volumes[b + 2u],
            wp);
        if f > best {
            best = f;
            tint = fog_volume_uniform.volumes[b + 2u].rgb;
        }
    }
    return vec4<f32>(tint, best);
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
    } else if fog_mode == 8u {
        // NoiseCarved：径向软边 × 确定性值噪声侵蚀，噪声相位随 uv_scroll·time 翻涌。
        fog_shape = fog_soft_falloff(length(uv), params.material.y)
            * fog_noise_alpha(uv, params.fog4.z);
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

    // B3 呼吸脉动 + B4 受光：均只调制 RGB（alpha 由形状/渐变负责）。
    let pulse = fog_pulse_brightness(input.age, params.fog4.z);
    let lighting = fog_lighting_rgb(uv);
    // B7b Gobo：光空间棋盘投影只调制 RGB 亮度；strength=0 时恒 1（旧资产零迁移）。
    var gobo_rgb = 1.0;
    if params.gobo.x > 0.0 {
        let guv = fog_gobo_light_uv(input.world_position);
        gobo_rgb = fog_gobo_rgb(fog_gobo_pattern(guv, params.gobo.y, params.gobo.zw), params.gobo.x);
    }
    let rgb_base = input.color.rgb * params.tint.rgb * texel.rgb * params.material.x * pulse * lighting * gobo_rgb;
    // B6 L3：粒子雾片按世界位置采样场景雾体积，体积内向散射色靠拢并轻微削弱 alpha。
    let fog_volume = fog_volume_at(input.world_position);
    let rgb = mix(rgb_base, fog_volume.rgb, fog_volume.w * 0.85);
    let volume_alpha = 1.0 - 0.65 * fog_volume.w;
    // B6 L2 阴影：按粒子世界位置采样级联阴影图，只削弱 alpha（strength=0 时恒 1）。
    let shadow = fog_shadow_alpha(fog_shadow_visibility(input.world_position), params.fog4.w);
    let base_alpha = clamp(
        input.color.a * params.tint.a * texel.a * dissolve_alpha * soft_fade * fog_shape
            * distance_fade * shadow * volume_alpha,
        0.0,
        1.0,
    );
    // B12：emitter 密度预算 + 超叠抑制，作用在最终 additive 合成之前。
    let alpha = fog_density_alpha(base_alpha, params.density.x, params.density.y);
    return vec4<f32>(rgb, alpha);
}
