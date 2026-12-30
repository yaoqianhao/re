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

struct Segment {
    start: vec4<f32>,
    end: vec4<f32>,
    emitter: u32,
    alive: u32,
    collision_count: u32,
    padding2: u32,
    velocity_age: vec4<f32>,
};

struct Params {
    segment_count: u32,
    pair_count: u32,
    seed: u32,
    dt: f32,
    emitter_count: u32,
    padding0: u32,
    padding1: u32,
    padding2: u32,
};

struct DispatchArgs {
    x: u32,
    y: u32,
    z: u32,
};

@group(0) @binding(0) var<storage, read> input_particles: array<Particle>;
@group(0) @binding(1) var<storage, read_write> output_particles: array<Particle>;
@group(0) @binding(2) var<storage, read_write> segments: array<Segment>;
@group(0) @binding(3) var<storage, read_write> alive_counts: array<atomic<u32>>;
@group(0) @binding(4) var<uniform> params: Params;
@group(0) @binding(5) var<storage, read_write> dispatch_args: DispatchArgs;

@compute @workgroup_size(1)
fn write_wormhole_dispatch() {
    let active_count = atomicLoad(&alive_counts[1]);
    dispatch_args = DispatchArgs((active_count + 127u) / 128u, 1u, 1u);
}

@compute @workgroup_size(128)
fn build_segments(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= params.segment_count {
        return;
    }
    let active_count = atomicLoad(&alive_counts[1]);
    if id.x >= active_count {
        segments[id.x] = Segment(vec4<f32>(0.0), vec4<f32>(0.0), 0u, 0u, 0u, 0u, vec4<f32>(0.0));
        return;
    }
    let particle = input_particles[id.x];
    segments[id.x] = Segment(
        vec4<f32>(particle.previous_position, 0.0),
        vec4<f32>(particle.position_age.xyz, 0.0),
        u32(particle.size_alive_emitter.z),
        1u,
        particle.collision_count,
        0u,
        vec4<f32>(particle.velocity_life.xyz, particle.position_age.w),
    );
}

@compute @workgroup_size(128)
fn apply_segments(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= params.segment_count {
        return;
    }
    var particle = input_particles[id.x];
    let segment = segments[id.x];
    particle.position_age = vec4<f32>(segment.end.xyz, particle.position_age.w);
    particle.velocity_life = vec4<f32>(segment.velocity_age.xyz, particle.velocity_life.w);
    particle.size_alive_emitter.y = f32(segment.alive);
    particle.collision_count = segment.collision_count;
    output_particles[id.x] = particle;
}

@compute @workgroup_size(128)
fn clear_counts(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x + 1u;
    if index <= params.emitter_count + 1u {
        atomicStore(&alive_counts[index], 0u);
    }
}
