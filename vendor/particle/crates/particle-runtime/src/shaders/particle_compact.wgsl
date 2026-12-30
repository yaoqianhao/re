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

@group(0) @binding(0)
var<storage, read> updated_particles: array<Particle>;
@group(0) @binding(1)
var<storage, read_write> compacted_particles: array<Particle>;
@group(0) @binding(2)
var<storage, read_write> alive_counts: array<atomic<u32>>;
@group(0) @binding(3)
var<uniform> params: SimParams;
@group(0) @binding(4)
var<storage, read> plans: array<SpawnPlan>;

struct SpawnPlan {
    count: u32,
    offset: u32,
    seed_start: u32,
    render_base: u32,
};

@compute @workgroup_size(128)
fn compact_particles(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let index = global_id.x;
    if index >= params.particle_count {
        return;
    }

    let particle = updated_particles[index];
    if particle.size_alive_emitter.y > 0.5 {
        let output_index = atomicAdd(&alive_counts[1], 1u);
        compacted_particles[output_index] = particle;
        let emitter_index = u32(particle.size_alive_emitter.z);
        if emitter_index < params.emitter_count {
            let emitter_particle_index = atomicAdd(&alive_counts[emitter_index + 2u], 1u);
            let render_indices_offset = params.emitter_count + 2u;
            let render_base = plans[emitter_index].render_base;
            atomicStore(
                &alive_counts[render_indices_offset + render_base + emitter_particle_index],
                output_index,
            );
        }
    }
}
