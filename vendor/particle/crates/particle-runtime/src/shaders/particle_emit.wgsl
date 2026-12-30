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

struct EmitterConfig {
    source: vec4<f32>,
    source_extents: vec4<f32>,
    direction_speed: vec4<f32>,
    cone_life_emitter: vec4<f32>,
    rate: f32,
    burst_count: u32,
    emitter_capacity: u32,
    padding: u32,
    seed: vec4<u32>,
    color: vec4<f32>,
    initial_size: f32,
    force_offset: u32,
    force_count: u32,
    visual_offset: u32,
    max_collisions: u32,
    padding0: u32,
    padding1: u32,
    padding2: u32,
};

struct ForceConfig {
    kind: u32,
    padding0: u32,
    padding1: u32,
    padding2: u32,
    parameters_a: vec4<f32>,
    parameters_b: vec4<f32>,
    parameters_c: vec4<f32>,
    parameters_d: vec4<f32>,
    parameters_e: vec4<f32>,
};

struct VisualSample {
    color: vec4<f32>,
    size: f32,
    padding0: f32,
    padding1: f32,
    padding2: f32,
};

struct SpawnPlan {
    count: u32,
    offset: u32,
    seed_start: u32,
    render_base: u32,
};

struct EmitParams {
    emitter_count: u32,
    capacity: u32,
    spawn_capacity: u32,
    dt: f32,
};

struct BurstRecord {
    start: u32,
    count: u32,
    mode: u32,
    rays: u32,
    origin_radius: vec4<f32>,
    direction_inner: vec4<f32>,
    normal_angle: vec4<f32>,
    align_velocity: u32,
    padding0: u32,
    padding1: u32,
    padding2: u32,
};

struct EmitterState {
    fractional_spawn: f32,
    burst_fired: u32,
    spawn_counter: u32,
    rate_count: u32,
};

@group(0) @binding(0)
var<storage, read_write> particles: array<Particle>;
@group(0) @binding(1)
var<storage, read_write> alive_counts: array<atomic<u32>>;
@group(0) @binding(2)
var<storage, read> emitters: array<EmitterConfig>;
@group(0) @binding(3)
var<storage, read> plans: array<SpawnPlan>;
@group(0) @binding(4)
var<uniform> params: EmitParams;
@group(0) @binding(5)
var<storage, read> forces: array<ForceConfig>;
@group(0) @binding(6)
var<storage, read> visual_samples: array<VisualSample>;
@group(0) @binding(7)
var<storage, read> burst_records: array<BurstRecord>;
@group(0) @binding(8)
var<storage, read> states: array<EmitterState>;

fn layout_fraction(index: u32, count: u32, closed: bool) -> f32 {
    if count == 1u {
        return 0.5;
    }
    if closed {
        return f32(index) / f32(count);
    }
    return f32(index) / f32(count - 1u);
}

fn in_force_region(position: vec3<f32>, kind: u32, center_radius: vec4<f32>, extents: vec4<f32>) -> bool {
    let offset = position - center_radius.xyz;
    if kind == 1u { return dot(offset, offset) <= center_radius.w * center_radius.w; }
    if kind == 2u { return all(abs(offset) <= extents.xyz); }
    return true;
}

fn force_acceleration(position: vec3<f32>, age: f32, emitter: EmitterConfig) -> vec3<f32> {
    var acceleration = vec3<f32>(0.0);
    for (var index = 0u; index < emitter.force_count; index += 1u) {
        let force = forces[emitter.force_offset + index];
        if force.kind == 1u {
            if !in_force_region(position, force.padding0, force.parameters_b, force.parameters_c) {
                continue;
            }
            acceleration += force.parameters_a.xyz;
        } else if force.kind == 2u {
            let offset = force.parameters_a.xyz - position;
            let distance = length(offset);
            if distance > 0.000001 {
                let radius = max(force.parameters_b.x, 0.0);
                var attenuation = 1.0 / pow(max(distance, 1.0), 2.0);
                if radius > 0.0 {
                    if distance >= radius {
                        continue;
                    }
                    attenuation = pow(max(1.0 - distance / radius, 0.0), max(force.parameters_b.y, 0.0));
                }
                acceleration += offset / distance * force.parameters_a.w * attenuation;
            }
        } else if force.kind == 3u {
            if !in_force_region(position, force.padding0, force.parameters_d, force.parameters_e) {
                continue;
            }
            var axis = force.parameters_b.xyz;
            let axis_length = length(axis);
            if axis_length <= 0.000001 {
                axis = vec3<f32>(0.0, 1.0, 0.0);
            } else {
                axis /= axis_length;
            }
            let offset = position - force.parameters_a.xyz;
            let radial = offset - axis * dot(offset, axis);
            let distance = length(radial);
            let radius = max(force.parameters_b.w, 0.0);
            var attenuation = 1.0;
            if radius > 0.0 {
                if distance >= radius {
                    continue;
                }
                attenuation = max(1.0 - distance / radius, 0.0);
            }
            var radial_direction = vec3<f32>(0.0);
            if distance > 0.00000011920928955 { radial_direction = radial / distance; }
            acceleration += (cross(radial_direction, axis) * force.parameters_a.w
                - radial_direction * force.parameters_c.x + axis * force.parameters_c.y) * attenuation;
        } else if force.kind == 4u {
            let frequency = max(force.parameters_a.y, 0.0);
            let phase = age * force.parameters_a.z;
            let point = position * frequency;
            acceleration += vec3<f32>(
                sin(point.y + phase) - cos(point.z - phase),
                sin(point.z + phase) - cos(point.x - phase),
                sin(point.x + phase) - cos(point.y - phase),
            ) * force.parameters_a.x;
        } else if force.kind == 5u {
            let phase = age * force.parameters_b.z;
            let sin_phase = sin(phase);
            let cos_phase = cos(phase);
            let radius = abs(force.parameters_b.x);
            let pitch = force.parameters_b.y;
            let path_point = force.parameters_a.xyz + vec3<f32>(
                radius * cos_phase,
                pitch * phase,
                radius * sin_phase,
            );
            let tangent_value = vec3<f32>(
                -radius * sin_phase,
                pitch,
                radius * cos_phase,
            );
            let tangent_length = length(tangent_value);
            var tangent = vec3<f32>(0.0);
            if tangent_length > 0.000001 {
                tangent = tangent_value / tangent_length;
            }
            acceleration += (path_point - position) * force.parameters_a.w
                + tangent * force.parameters_b.w;
        }
    }
    return acceleration;
}

fn random01(seed: u32) -> f32 {
    var value = seed ^ 0x9E3779B9u;
    value = value ^ (value >> 16u);
    value = value * 0x85EBCA6Bu;
    value = value ^ (value >> 13u);
    value = value * 0xC2B2AE35u;
    value = value ^ (value >> 16u);
    return f32(value) / 4294967295.0;
}

fn velocity_modifiers(position: vec3<f32>, velocity: vec3<f32>, age: f32, dt: f32, particle_seed: u32, emitter: EmitterConfig) -> vec3<f32> {
    var result = velocity;
    for (var index = 0u; index < emitter.force_count; index += 1u) {
        let force = forces[emitter.force_offset + index];
        if force.kind != 6u && force.kind != 7u {
            continue;
        }
        if !in_force_region(position, force.padding0, force.parameters_b, force.parameters_c) {
            continue;
        }
        if force.kind == 7u {
            var axis = force.parameters_a.xyz;
            let axis_length = length(axis);
            if axis_length <= 0.000001 { axis = vec3<f32>(0.0, 1.0, 0.0); }
            else { axis /= axis_length; }
            let angle = force.parameters_a.w * dt;
            let c = cos(angle);
            result = result * c + cross(result, axis) * sin(angle) + axis * dot(result, axis) * (1.0 - c);
            continue;
        }
        if force.parameters_a.x <= 0.0 { continue; }
        let old_tick = floor(max(age - dt, 0.0) * force.parameters_a.x);
        let new_tick = floor(age * force.parameters_a.x);
        if new_tick > old_tick {
            let key = emitter.seed.x ^ particle_seed ^ (u32(new_tick) * 0x9E3779B9u) ^ (force.padding1 * 0xC2B2AE35u);
            let vertical = random01(key) * 2.0 - 1.0;
            let angle = random01(key + 0x85EBCA6Bu) * 6.28318530718;
            let horizontal = sqrt(max(0.0, 1.0 - vertical * vertical));
            result = vec3<f32>(horizontal * cos(angle), vertical, horizontal * sin(angle)) * force.parameters_a.y;
        }
    }
    return result;
}

fn sample_box_surface(extents: vec3<f32>, select: f32, u: f32, v: f32) -> vec3<f32> {
    let half = extents * 0.5;
    let face_areas = vec3<f32>(half.y * half.z, half.x * half.z, half.x * half.y);
    let total_area = 2.0 * (face_areas.x + face_areas.y + face_areas.z);
    if total_area <= 0.000001 {
        return vec3<f32>(0.0);
    }

    let sample_area = select * total_area;
    var axis = 0u;
    var side = -1.0;
    if sample_area < face_areas.x {
        axis = 0u;
        side = -1.0;
    } else if sample_area < face_areas.x * 2.0 {
        axis = 0u;
        side = 1.0;
    } else if sample_area < face_areas.x * 2.0 + face_areas.y {
        axis = 1u;
        side = -1.0;
    } else if sample_area < face_areas.x * 2.0 + face_areas.y * 2.0 {
        axis = 1u;
        side = 1.0;
    } else if sample_area < face_areas.x * 2.0 + face_areas.y * 2.0 + face_areas.z {
        axis = 2u;
        side = -1.0;
    } else {
        axis = 2u;
        side = 1.0;
    }

    let a = u * 2.0 - 1.0;
    let b = v * 2.0 - 1.0;
    if axis == 0u {
        return vec3<f32>(side * half.x, a * half.y, b * half.z);
    }
    if axis == 1u {
        return vec3<f32>(a * half.x, side * half.y, b * half.z);
    }
    return vec3<f32>(a * half.x, b * half.y, side * half.z);
}

@compute @workgroup_size(128)
fn emit_particles(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let spawn_index = global_id.x;
    if spawn_index >= params.spawn_capacity {
        return;
    }

    var emitter_index = 0u;
    var ordinal = 0u;
    var seed_start = 0u;
    var found = false;
    for (var index = 0u; index < params.emitter_count; index += 1u) {
        let plan = plans[index];
        if spawn_index >= plan.offset && spawn_index < plan.offset + plan.count {
            emitter_index = index;
            ordinal = spawn_index - plan.offset;
            seed_start = plan.seed_start;
            found = true;
            break;
        }
    }
    if !found {
        return;
    }

    let emitter = emitters[emitter_index];
    let life = emitter.cone_life_emitter.y;
    if params.dt >= life {
        return;
    }

    let seed = emitter.seed.x ^ (seed_start + ordinal);
    let random_a = random01(seed + 0x9E3779B9u);
    let random_b = random01(seed + 0x85EBCA6Bu);
    let random_c = random01(seed + 0xC2B2AE35u);
    let random_d = random01(seed + 0x27D4EB2Fu);
    let random_e = random01(seed + 0x165667B1u);

    var position = vec3<f32>(0.0);
    if emitter.source.x == 1.0 {
        let vertical = random_c * 2.0 - 1.0;
        let angle = random_d * 6.28318530718;
        let horizontal = sqrt(max(0.0, 1.0 - vertical * vertical));
        position = vec3<f32>(horizontal * cos(angle), vertical, horizontal * sin(angle))
            * emitter.source.y;
    } else if emitter.source.x == 2.0 {
        position = sample_box_surface(
            vec3<f32>(emitter.source.z, emitter.source.w, emitter.source_extents.x),
            random_c,
            random_d,
            random_e,
        );
    }

    let axis = normalize(emitter.direction_speed.xyz);
    let cone_angle = clamp(emitter.cone_life_emitter.x, 0.0, 3.14159265359);
    let cos_theta = 1.0 - random_a * (1.0 - cos(cone_angle));
    let sin_theta = sqrt(max(0.0, 1.0 - cos_theta * cos_theta));
    let reference = select(
        vec3<f32>(1.0, 0.0, 0.0),
        vec3<f32>(0.0, 1.0, 0.0),
        abs(axis.y) < 0.999,
    );
    let tangent = normalize(cross(axis, reference));
    let bitangent = normalize(cross(axis, tangent));
    let phi = random_b * 6.28318530718;
    var direction = normalize(
        axis * cos_theta + tangent * (sin_theta * cos(phi)) + bitangent * (sin_theta * sin(phi)),
    );
    let rate_count = states[emitter_index].rate_count;
    if ordinal >= rate_count && emitter.padding2 > 0u {
        let burst_ordinal = ordinal - rate_count;
        var left = emitter.padding1;
        var right = left + emitter.padding2;
        loop {
            if left >= right { break; }
            let middle = left + (right - left) / 2u;
            if burst_records[middle].start <= burst_ordinal {
                left = middle + 1u;
            } else {
                right = middle;
            }
        }
        if left > emitter.padding1 {
            let record = burst_records[left - 1u];
            let point = burst_ordinal - record.start;
            if point < record.count && record.mode != 0u {
                var radial = record.direction_inner.xyz;
                var distance = 0.0;
                if record.mode == 1u {
                    distance = record.origin_radius.w * layout_fraction(point, record.count, false);
                } else {
                    let closed = record.normal_angle.w == 6.283185307179586 && record.mode != 3u;
                    var ray = point;
                    var within = 0u;
                    var ray_points = 1u;
                    var rays = record.count;
                    if record.mode == 2u || record.mode == 4u {
                        rays = min(record.rays, record.count);
                        let base = record.count / rays;
                        let remainder = record.count % rays;
                        let larger = (base + 1u) * remainder;
                        if point < larger {
                            ray = point / (base + 1u);
                            within = point % (base + 1u);
                            ray_points = base + 1u;
                        } else {
                            let offset = point - larger;
                            ray = remainder + offset / base;
                            within = offset % base;
                            ray_points = base;
                        }
                    }
                    let angle = (layout_fraction(ray, rays, closed) - 0.5) * record.normal_angle.w;
                    radial = radial * cos(angle)
                        + cross(record.normal_angle.xyz, record.direction_inner.xyz) * sin(angle);
                    if record.mode == 3u {
                        distance = record.origin_radius.w;
                    } else if record.mode == 2u {
                        let t = (f32(within) + 0.5) / f32(ray_points);
                        let inner = record.direction_inner.w;
                        let outer = record.origin_radius.w;
                        distance = sqrt(inner * inner + (outer * outer - inner * inner) * t);
                    } else {
                        distance = mix(
                            record.direction_inner.w,
                            record.origin_radius.w,
                            layout_fraction(within, ray_points, false),
                        );
                    }
                }
                position = record.origin_radius.xyz + radial * distance;
                if record.align_velocity != 0u {
                    direction = radial;
                }
            }
        }
    }
    let speed = emitter.direction_speed.w;
    let particle_emitter_index = emitter.cone_life_emitter.z;

    var velocity = direction * speed;
    let age = params.dt;
    let particle_seed = (seed_start + ordinal) & 0x00ffffffu;
    velocity = velocity_modifiers(position, velocity, age, params.dt, particle_seed, emitter);
    let px = position.x;
    let py = position.y;
    velocity.y += emitter.source_extents.y * params.dt;
    velocity.x += sin(py * 2.1 + age * 3.7) * emitter.source_extents.w * params.dt;
    velocity.z += cos(px * 1.7 + age * 2.3) * emitter.source_extents.w * params.dt;
    velocity += force_acceleration(position, age, emitter) * params.dt;
    velocity *= exp(-emitter.source_extents.z * params.dt);
    var next_position = position + velocity * params.dt;
    let collision_plane = bitcast<f32>(emitter.seed.y);
    let restitution = bitcast<f32>(emitter.seed.w);
    var collision_count = 0u;
    if collision_plane > -3.0e38 && next_position.y <= collision_plane {
        next_position.y = collision_plane;
        if velocity.y < 0.0 {
            velocity.y *= -restitution;
            collision_count = 1u;
        }
    }
    if emitter.max_collisions != 0u && collision_count >= emitter.max_collisions {
        return;
    }

    var slot = atomicLoad(&alive_counts[1]);
    loop {
        if slot >= params.capacity {
            return;
        }
        let reservation = atomicCompareExchangeWeak(&alive_counts[1], slot, slot + 1u);
        if reservation.exchanged {
            break;
        }
        slot = reservation.old_value;
    }
    let emitter_slot = atomicAdd(&alive_counts[emitter.seed.z + 2u], 1u);
    let render_index = params.emitter_count + 2u + plans[emitter_index].render_base + emitter_slot;
    atomicStore(&alive_counts[render_index], slot);

    let collision_enabled = select(0.0, 1.0, collision_plane > -3.0e38);
    var emitted_particle = Particle(
        vec4<f32>(next_position, age),
        vec4<f32>(velocity, life),
        emitter.color,
        vec4<f32>(emitter.initial_size, 1.0, particle_emitter_index, 1.0),
        vec4<f32>(
            emitter.source_extents.y,
            emitter.source_extents.z,
            emitter.source_extents.w,
            f32(particle_seed),
        ),
        vec4<f32>(collision_plane, restitution, collision_enabled, 0.0),
        position,
        collision_count,
    );
    let visual_time = clamp(age / life, 0.0, 1.0) * 255.0;
    let visual_start = u32(floor(visual_time));
    let visual_end = min(visual_start + 1u, 255u);
    let visual_blend = visual_time - f32(visual_start);
    let visual_a = visual_samples[emitter.visual_offset + visual_start];
    let visual_b = visual_samples[emitter.visual_offset + visual_end];
    emitted_particle.color = mix(visual_a.color, visual_b.color, visual_blend);
    emitted_particle.size_alive_emitter.x = mix(visual_a.size, visual_b.size, visual_blend);
    particles[slot] = emitted_particle;
}
