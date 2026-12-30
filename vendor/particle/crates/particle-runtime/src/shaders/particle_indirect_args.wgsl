struct DrawIndirectArgs {
    vertex_count: u32,
    instance_count: u32,
    first_vertex: u32,
    first_instance: u32,
};

struct ScheduleParams {
    dt: f32,
    emitter_count: u32,
    total_capacity: u32,
    padding: u32,
};

struct DispatchIndirectArgs {
    x: u32,
    y: u32,
    z: u32,
};

@group(0) @binding(0)
var<storage, read_write> alive_counts: array<atomic<u32>>;
@group(0) @binding(1)
var<storage, read_write> draw_args: array<DrawIndirectArgs>;
@group(0) @binding(2)
var<uniform> params: ScheduleParams;
@group(0) @binding(3)
var<storage, read_write> update_dispatch: DispatchIndirectArgs;

@compute @workgroup_size(128)
fn write_draw_args(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let active_count = atomicLoad(&alive_counts[1]);
    if global_id.x == 0u {
        draw_args[0] = DrawIndirectArgs(6u, active_count, 0u, 0u);
        atomicStore(&alive_counts[0], active_count);
        update_dispatch = DispatchIndirectArgs((active_count + 127u) / 128u, 1u, 1u);
    }

    if global_id.x < params.emitter_count {
        let emitter_active_count = atomicLoad(&alive_counts[global_id.x + 2u]);
        draw_args[global_id.x + 1u] =
            DrawIndirectArgs(6u, emitter_active_count, 0u, 0u);
    }
}
