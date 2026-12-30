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

struct DistortionParams {
    dimensions: vec4<u32>,
    viewport: vec4<f32>,
    view_right: vec4<f32>,
    view_up: vec4<f32>,
    region_strength: vec4<f32>,
    shape: vec4<f32>,
    edge_color: vec4<f32>,
    control: vec4<u32>,
};

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var destination: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(2) var<storage, read> particles: array<Particle>;
@group(0) @binding(3) var<storage, read> counts: array<u32>;
@group(0) @binding(4) var<storage, read> plans: array<SpawnPlan>;
@group(0) @binding(5) var<uniform> params: DistortionParams;

fn project(position: vec3<f32>) -> vec2<f32> {
    return params.viewport.xy + vec2<f32>(
        dot(position, params.view_right.xyz),
        -dot(position, params.view_up.xyz),
    ) * params.viewport.z;
}

fn contribution(pixel: vec2<f32>, center: vec2<f32>, radius: f32) -> vec3<f32> {
    if any(center != center) || any(abs(center) > vec2<f32>(10000000.0)) {
        return vec3<f32>(0.0);
    }
    let delta = pixel - center;
    let distance = length(delta);
    if radius <= 0.0 || distance >= radius {
        return vec3<f32>(0.0);
    }
    let normalized = distance / radius;
    var displacement = vec2<f32>(0.0);
    if distance > 0.00001 {
        displacement = delta / distance * params.region_strength.w
            * pow(1.0 - normalized, params.shape.x) * params.shape.z;
    }
    var edge = 0.0;
    if params.shape.y > 0.0 {
        edge = smoothstep(1.0 - params.shape.y, 1.0, normalized)
            * params.edge_color.a * params.shape.z;
    }
    return vec3<f32>(displacement, edge);
}

fn sample_bilinear(position: vec2<f32>) -> vec4<f32> {
    let max_coord = vec2<i32>(params.dimensions.xy) - vec2<i32>(1);
    let p = clamp(position, vec2<f32>(0.0), vec2<f32>(max_coord));
    let base = vec2<i32>(floor(p));
    let next = min(base + vec2<i32>(1), max_coord);
    let blend = fract(p);
    let a = mix(textureLoad(source, base, 0), textureLoad(source, vec2<i32>(next.x, base.y), 0), blend.x);
    let b = mix(textureLoad(source, vec2<i32>(base.x, next.y), 0), textureLoad(source, next, 0), blend.x);
    return mix(a, b, blend.y);
}

@compute @workgroup_size(8, 8)
fn distort(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= params.dimensions.x || id.y >= params.dimensions.y {
        return;
    }
    let pixel = vec2<f32>(id.xy);
    let radius = params.viewport.z * params.viewport.w;
    var field = vec3<f32>(0.0);
    if params.control.x == 0u {
        field = contribution(pixel, project(params.region_strength.xyz), radius);
    } else {
        let emitter_index = params.dimensions.z;
        let emitter_count = params.dimensions.w;
        let count = min(counts[emitter_index + 2u], params.control.y);
        let base = plans[emitter_index].render_base;
        for (var index = 0u; index < count; index += 1u) {
            let particle_index = counts[emitter_count + 2u + base + index];
            field += contribution(pixel, project(particles[particle_index].position_age.xyz), radius);
        }
    }
    let displacement_length = length(field.xy);
    if displacement_length > params.shape.w {
        field = vec3<f32>(field.xy * params.shape.w / displacement_length, field.z);
    }
    var color = sample_bilinear(pixel + field.xy);
    color = vec4<f32>(mix(color.rgb, params.edge_color.rgb, clamp(field.z, 0.0, 1.0)), color.a);
    textureStore(destination, vec2<i32>(id.xy), color);
}
