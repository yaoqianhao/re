struct Endpoint {
    world_from_local: mat4x4<f32>,
    local_from_world: mat4x4<f32>,
    radius: f32,
    triangle_offset: u32,
    triangle_count: u32,
    shape: u32,
};

struct Pair {
    a: Endpoint,
    b: Endpoint,
    emitter: u32,
    direction: u32,
    block: u32,
    budget: u32,
    velocity: u32,
    decay_mode: u32,
    decay: f32,
    restitution: f32,
    max_collisions: u32,
    padding0: u32,
    padding1: u32,
    padding2: u32,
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

struct Candidate {
    normal_t: vec4<f32>,
    pair: u32,
    from_a: u32,
    hit: u32,
    rank: u32,
};

struct PairState {
    count_a: atomic<u32>,
    count_b: atomic<u32>,
    a_to_b: atomic<u32>,
    b_to_a: atomic<u32>,
    paired: atomic<u32>,
    destroyed: atomic<u32>,
    padding0: u32,
    padding1: u32,
};

struct Params {
    segment_count: u32,
    pair_count: u32,
    seed: u32,
    dt: f32,
};

@group(0) @binding(0) var<storage, read_write> segments: array<Segment>;
@group(0) @binding(1) var<storage, read> pairs: array<Pair>;
@group(0) @binding(2) var<storage, read> candidates: array<Candidate>;
@group(0) @binding(3) var<storage, read_write> states: array<PairState>;
@group(0) @binding(4) var<uniform> params: Params;

fn random01(seed: u32) -> f32 {
    var value = seed ^ 0x9E3779B9u;
    value = value ^ (value >> 16u);
    value = value * 0x85EBCA6Bu;
    value = value ^ (value >> 13u);
    value = value * 0xC2B2AE35u;
    value = value ^ (value >> 16u);
    return f32(value) / 4294967295.0;
}

fn decay_velocity(velocity: vec3<f32>, pair: Pair) -> vec3<f32> {
    let speed = length(velocity);
    var factor = 1.0 - pair.decay;
    if pair.decay_mode == 1u {
        factor = 0.0;
        if speed > 0.0 {
            factor = max(speed - pair.decay, 0.0) / speed;
        }
    } else if pair.decay_mode == 2u {
        factor = 1.0 / (1.0 + pair.decay * speed);
    }
    return velocity * factor;
}

@compute @workgroup_size(128)
fn apply_wormholes(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= params.segment_count {
        return;
    }
    let hit = candidates[id.x];
    if hit.hit == 0u {
        return;
    }
    let pair = pairs[hit.pair];
    let count_a = atomicLoad(&states[hit.pair].count_a);
    let count_b = atomicLoad(&states[hit.pair].count_b);
    let paired = min(count_a, count_b);
    let allowance = min(pair.budget, max(count_a, count_b) - paired);
    var segment = segments[id.x];
    var velocity = segment.velocity_age.xyz;
    if pair.direction == 3u {
        segment.collision_count = min(segment.collision_count, 0xfffffffeu) + 1u;
        if pair.max_collisions != 0u && segment.collision_count >= pair.max_collisions {
            segment.alive = 0u;
            segments[id.x] = segment;
            return;
        }
        let impact = mix(segment.start.xyz, segment.end.xyz, hit.normal_t.w);
        segment.end = vec4<f32>(impact + hit.normal_t.xyz * 0.0001, segment.end.w);
        velocity = velocity - (1.0 + pair.restitution) * dot(velocity, hit.normal_t.xyz) * hit.normal_t.xyz;
        velocity = decay_velocity(velocity, pair);
    } else {
        if hit.rank >= paired + allowance {
            segment.alive = 0u;
            segments[id.x] = segment;
            return;
        }
        var source = pair.b;
        var destination = pair.a;
        if hit.from_a != 0u {
            source = pair.a;
            destination = pair.b;
        }
        var position = (destination.world_from_local * source.local_from_world * vec4<f32>(segment.end.xyz, 1.0)).xyz;
        if pair.velocity == 1u {
            let key = params.seed ^ (id.x * 0x9E3779B9u) ^ bitcast<u32>(segment.velocity_age.w);
            let y = random01(key) * 2.0 - 1.0;
            let angle = random01(key + 0x85EBCA6Bu) * 6.28318530718;
            let horizontal = sqrt(max(1.0 - y * y, 0.0));
            velocity = vec3<f32>(horizontal * cos(angle), y, horizontal * sin(angle)) * length(velocity);
        }
        velocity = decay_velocity(velocity, pair);
        if dot(velocity, velocity) > 0.0 {
            position += normalize(velocity) * 0.0001;
        }
        segment.end = vec4<f32>(position, segment.end.w);
    }
    segment.velocity_age = vec4<f32>(velocity, segment.velocity_age.w);
    segments[id.x] = segment;
}

@compute @workgroup_size(128)
fn count_pairs(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x < params.pair_count && pairs[id.x].direction != 3u {
        let count_a = atomicLoad(&states[id.x].count_a);
        let count_b = atomicLoad(&states[id.x].count_b);
        let paired = min(count_a, count_b);
        let allowance = min(pairs[id.x].budget, max(count_a, count_b) - paired);
        let accepted_a = min(count_a, paired + allowance);
        let accepted_b = min(count_b, paired + allowance);
        atomicStore(&states[id.x].paired, paired);
        atomicStore(&states[id.x].a_to_b, accepted_a);
        atomicStore(&states[id.x].b_to_a, accepted_b);
        atomicStore(&states[id.x].destroyed, (count_a - accepted_a) + (count_b - accepted_b));
    }
}
