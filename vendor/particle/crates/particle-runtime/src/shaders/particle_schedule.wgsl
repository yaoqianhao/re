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

struct EmitterState {
    fractional_spawn: f32,
    burst_fired: u32,
    spawn_counter: u32,
    rate_count: u32,
};

struct SpawnPlan {
    count: u32,
    offset: u32,
    seed_start: u32,
    padding: u32,
};

struct ScheduleParams {
    dt: f32,
    emitter_count: u32,
    total_capacity: u32,
    padding: u32,
};

@group(0) @binding(0)
var<storage, read> emitters: array<EmitterConfig>;
@group(0) @binding(1)
var<storage, read_write> states: array<EmitterState>;
@group(0) @binding(2)
var<storage, read_write> plans: array<SpawnPlan>;
@group(0) @binding(3)
var<uniform> params: ScheduleParams;
@group(0) @binding(4)
var<storage, read_write> alive_counts: array<atomic<u32>>;

@compute @workgroup_size(1)
fn schedule_emission() {
    var total_spawn_count = 0u;
    for (var index = 0u; index < params.emitter_count; index += 1u) {
        let emitter = emitters[index];
        var state = states[index];

        let exact_rate_count = max(emitter.rate, 0.0) * params.dt + state.fractional_spawn;
        let integral_rate_count = floor(exact_rate_count);
        state.fractional_spawn = exact_rate_count - integral_rate_count;
        let bounded_rate_count = u32(min(integral_rate_count, f32(emitter.emitter_capacity)));

        var burst_count = 0u;
        if emitter.burst_count > 0u && (emitter.padding0 != 0u || state.burst_fired == 0u) {
            burst_count = emitter.burst_count;
            state.burst_fired = 1u;
        }

        let active_particles = atomicLoad(&alive_counts[index + 2u]);
        let available =
            emitter.emitter_capacity - min(active_particles, emitter.emitter_capacity);
        let requested = min(
            f32(bounded_rate_count) + f32(burst_count),
            f32(emitter.emitter_capacity),
        );
        let count = min(u32(requested), available);
        state.rate_count = min(bounded_rate_count, count);
        var render_base = 0u;
        for (var previous = 0u; previous < index; previous += 1u) {
            render_base += emitters[previous].emitter_capacity;
        }
        plans[index] = SpawnPlan(count, total_spawn_count, state.spawn_counter, render_base);
        total_spawn_count += count;
        state.spawn_counter += count;
        states[index] = state;
    }
}
