fn main() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    for a in adapters {
        let i = a.get_info();
        let l = a.limits();
        println!("--- {} ({:?} {:?})", i.name, i.backend, i.device_type);
        println!(
            "  max_sampled_textures_per_shader_stage = {}",
            l.max_sampled_textures_per_shader_stage
        );
        println!(
            "  max_samplers_per_shader_stage         = {}",
            l.max_samplers_per_shader_stage
        );
        println!(
            "  max_uniform_buffers_per_shader_stage  = {}",
            l.max_uniform_buffers_per_shader_stage
        );
        println!(
            "  max_storage_buffers_per_shader_stage  = {}",
            l.max_storage_buffers_per_shader_stage
        );
        println!(
            "  max_bind_groups                       = {}",
            l.max_bind_groups
        );
        println!(
            "  max_texture_dimension_2d              = {}",
            l.max_texture_dimension_2d
        );

        println!(
            "  max_texture_array_layers              = {}",
            l.max_texture_array_layers
        );
        println!(
            "  max_binding_array_elements_per_shader_stage = {}",
            l.max_binding_array_elements_per_shader_stage
        );
    }
}
