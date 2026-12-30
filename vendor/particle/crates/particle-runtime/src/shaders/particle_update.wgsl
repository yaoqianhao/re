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

struct SimParams {
    dt: f32,
    particle_count: u32,
    emitter_count: u32,
    use_gpu_count: u32,
};

struct EmitterConfig {
    source: vec4<f32>,
    source_extents: vec4<f32>,
    direction_speed: vec4<f32>,
    cone_life_emitter: vec4<f32>,
    rate: f32,
    burst_count: u32,
    emitter_capacity: u32,
    is_active: u32,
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

@group(0) @binding(0)
var<storage, read> input_particles: array<Particle>;
@group(0) @binding(1)
var<storage, read_write> output_particles: array<Particle>;
@group(0) @binding(2)
var<uniform> params: SimParams;
@group(0) @binding(3)
var<storage, read_write> alive_counts: array<atomic<u32>>;
@group(0) @binding(4)
var<storage, read> emitters: array<EmitterConfig>;
@group(0) @binding(5)
var<storage, read> forces: array<ForceConfig>;
@group(0) @binding(6)
var<storage, read> visual_samples: array<VisualSample>;

fn random01(seed: u32) -> f32 {
    var value = seed ^ 0x9E3779B9u;
    value = value ^ (value >> 16u);
    value = value * 0x85EBCA6Bu;
    value = value ^ (value >> 13u);
    value = value * 0xC2B2AE35u;
    value = value ^ (value >> 16u);
    return f32(value) / 4294967295.0;
}

fn in_force_region(position: vec3<f32>, kind: u32, center_radius: vec4<f32>, extents: vec4<f32>) -> bool {
    let offset = position - center_radius.xyz;
    if kind == 1u { return dot(offset, offset) <= center_radius.w * center_radius.w; }
    if kind == 2u { return all(abs(offset) <= extents.xyz); }
    return true;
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

@compute @workgroup_size(128)
fn update_particles(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let index = global_id.x;
    let active_count = select(
        params.particle_count,
        atomicLoad(&alive_counts[0]),
        params.use_gpu_count > 0u,
    );
    if index >= params.particle_count {
        return;
    }
    if index >= active_count {
        var dead_particle = input_particles[index];
        dead_particle.size_alive_emitter.y = 0.0;
        output_particles[index] = dead_particle;
        return;
    }

    var particle = input_particles[index];
    particle.previous_position = particle.position_age.xyz;
    particle.size_alive_emitter.w = 0.0;
    let emitter_index = u32(particle.size_alive_emitter.z);
    if particle.size_alive_emitter.y > 0.5
        && (emitter_index >= params.emitter_count || emitters[emitter_index].is_active == 0u) {
        particle.size_alive_emitter.y = 0.0;
    }
    if particle.size_alive_emitter.y > 0.5 {
        let age = particle.position_age.w + params.dt;
        if age >= particle.velocity_life.w {
            particle.position_age = vec4<f32>(particle.position_age.xyz, age);
            particle.size_alive_emitter = vec4<f32>(
                particle.size_alive_emitter.x,
                0.0,
                particle.size_alive_emitter.z,
                particle.size_alive_emitter.w,
            );
        } else {
            let px = particle.position_age.x;
            let py = particle.position_age.y;
            let pz = particle.position_age.z;
            var reset_velocity = particle.velocity_life.xyz;
            if emitter_index < params.emitter_count {
                reset_velocity = velocity_modifiers(particle.position_age.xyz, reset_velocity, age, params.dt, u32(particle.gravity_drag.w), emitters[emitter_index]);
            }
            var vx = reset_velocity.x;
            var vy = reset_velocity.y + particle.gravity_drag.x * params.dt;
            var vz = reset_velocity.z;
            vx += sin(py * 2.1 + age * 3.7) * particle.gravity_drag.z * params.dt;
            vz += cos(px * 1.7 + age * 2.3) * particle.gravity_drag.z * params.dt;
            if emitter_index < params.emitter_count {
                let acceleration = force_acceleration(
                    particle.position_age.xyz,
                    age,
                    emitters[emitter_index],
                );
                vx += acceleration.x * params.dt;
                vy += acceleration.y * params.dt;
                vz += acceleration.z * params.dt;
            }
            let drag_factor = exp(-particle.gravity_drag.y * params.dt);
            vx *= drag_factor;
            vy *= drag_factor;
            vz *= drag_factor;
            var next_x = px + vx * params.dt;
            var next_y = py + vy * params.dt;
            var next_z = pz + vz * params.dt;
            if particle.collision.z > 0.5 && next_y <= particle.collision.x {
                next_y = particle.collision.x;
                if vy < 0.0 {
                    vy *= -particle.collision.y;
                    particle.collision_count = min(particle.collision_count, 0xfffffffeu) + 1u;
                    if emitter_index < params.emitter_count {
                        let limit = emitters[emitter_index].max_collisions;
                        if limit != 0u && particle.collision_count >= limit {
                            particle.size_alive_emitter.y = 0.0;
                        }
                    }
                }
            }
            let velocity = vec3<f32>(vx, vy, vz);
            particle.velocity_life = vec4<f32>(velocity, particle.velocity_life.w);
            particle.position_age = vec4<f32>(next_x, next_y, next_z, age);
        }
    }
    if particle.size_alive_emitter.y > 0.5 {
        if emitter_index < params.emitter_count {
            let visual_time = clamp(
                particle.position_age.w / particle.velocity_life.w,
                0.0,
                1.0,
            ) * 255.0;
            let visual_start = u32(floor(visual_time));
            let visual_end = min(visual_start + 1u, 255u);
            let visual_blend = visual_time - f32(visual_start);
            let visual_offset = emitters[emitter_index].visual_offset;
            let visual_a = visual_samples[visual_offset + visual_start];
            let visual_b = visual_samples[visual_offset + visual_end];
            particle.color = mix(visual_a.color, visual_b.color, visual_blend);
            particle.size_alive_emitter.x = mix(visual_a.size, visual_b.size, visual_blend);
        }
    }
    output_particles[index] = particle;
}
