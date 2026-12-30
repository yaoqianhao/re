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

struct Triangle {
    a: vec4<f32>,
    b: vec4<f32>,
    c: vec4<f32>,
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
    padding0: u32,
    padding1: u32,
};

@group(0) @binding(0) var<storage, read> segments: array<Segment>;
@group(0) @binding(1) var<storage, read> pairs: array<Pair>;
@group(0) @binding(2) var<storage, read> triangles: array<Triangle>;
@group(0) @binding(3) var<storage, read_write> candidates: array<Candidate>;
@group(0) @binding(4) var<uniform> params: Params;
@group(0) @binding(5) var<storage, read_write> states: array<PairState>;

fn endpoint_hit(endpoint: Endpoint, start: vec3<f32>, end: vec3<f32>) -> vec4<f32> {
    let origin = (endpoint.local_from_world * vec4<f32>(start, 1.0)).xyz;
    let delta = (endpoint.local_from_world * vec4<f32>(end, 1.0)).xyz - origin;
    let length2 = dot(delta, delta);
    if length2 <= 1.0e-12 {
        return vec4<f32>(0.0);
    }

    var best = 2.0;
    var local_normal = vec3<f32>(0.0);
    if endpoint.shape == 0u {
        let radius2 = endpoint.radius * endpoint.radius;
        if dot(origin, origin) <= radius2 {
            return vec4<f32>(0.0);
        }
        let b = dot(origin, delta);
        let discriminant = b * b - length2 * (dot(origin, origin) - radius2);
        if discriminant >= 0.0 {
            let t = (-b - sqrt(discriminant)) / length2;
            if t > 1.0e-6 && t <= 1.0 {
                best = t;
                local_normal = normalize(origin + delta * t);
            }
        }
    } else {
        for (var index = 0u; index < endpoint.triangle_count; index += 1u) {
            let triangle = triangles[endpoint.triangle_offset + index];
            let e1 = triangle.b.xyz - triangle.a.xyz;
            let e2 = triangle.c.xyz - triangle.a.xyz;
            let p = cross(delta, e2);
            let determinant = dot(e1, p);
            if abs(determinant) <= 1.1920929e-7 * length(e1) * length(e2) * length(delta) {
                continue;
            }
            let inv = 1.0 / determinant;
            let offset = origin - triangle.a.xyz;
            let u = dot(offset, p) * inv;
            if u < 0.0 || u > 1.0 {
                continue;
            }
            let q = cross(offset, e1);
            let v = dot(delta, q) * inv;
            let t = dot(e2, q) * inv;
            if v < 0.0 || u + v > 1.0 || t <= 1.0e-6 || t > 1.0 || t >= best {
                continue;
            }
            best = t;
            local_normal = normalize(cross(e1, e2));
        }
    }
    if best > 1.0 {
        return vec4<f32>(0.0);
    }
    var normal = normalize((transpose(endpoint.local_from_world) * vec4<f32>(local_normal, 0.0)).xyz);
    if dot(normal, end - start) > 0.0 {
        normal = -normal;
    }
    return vec4<f32>(normal, best);
}

@compute @workgroup_size(128)
fn detect_wormholes(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= params.segment_count {
        return;
    }
    let segment = segments[id.x];
    var candidate = Candidate(vec4<f32>(0.0, 0.0, 0.0, 2.0), 0u, 0u, 0u, 0u);
    if segment.alive == 0u {
        candidates[id.x] = candidate;
        return;
    }
    for (var index = 0u; index < params.pair_count; index += 1u) {
        let pair = pairs[index];
        if pair.emitter != segment.emitter || (pair.direction == 3u && pair.block == 0u) {
            continue;
        }
        if pair.direction != 1u {
            let hit = endpoint_hit(pair.a, segment.start.xyz, segment.end.xyz);
            if hit.w > 0.0 && hit.w < candidate.normal_t.w {
                candidate = Candidate(hit, index, 1u, 1u, 0u);
            }
        }
        if pair.direction != 0u {
            let hit = endpoint_hit(pair.b, segment.start.xyz, segment.end.xyz);
            if hit.w > 0.0 && hit.w < candidate.normal_t.w {
                candidate = Candidate(hit, index, 0u, 1u, 0u);
            }
        }
    }
    if candidate.hit != 0u && pairs[candidate.pair].direction != 3u {
        if candidate.from_a != 0u {
            candidate.rank = atomicAdd(&states[candidate.pair].count_a, 1u);
        } else {
            candidate.rank = atomicAdd(&states[candidate.pair].count_b, 1u);
        }
    }
    candidates[id.x] = candidate;
}
