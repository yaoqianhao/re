use super::{wgpu_backend::ResidentSimulator, GpuParticle, SpawnPlan};
use bytemuck::{Pod, Zeroable};
use particle_core::{
    validate_distortion_layers, DistortionLayer, DistortionSource, EffectAsset, EmitterTrack,
};
use wgpu::util::DeviceExt;

const MAX_PARTICLE_PIXEL_EVALUATIONS: u64 = 64_000_000;
const MAX_DISPLACEMENT_LOGICAL_PIXELS: f32 = 256.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    dimensions: [u32; 4],
    viewport: [f32; 4],
    view_right: [f32; 4],
    view_up: [f32; 4],
    region_strength: [f32; 4],
    shape: [f32; 4],
    edge_color: [f32; 4],
    control: [u32; 4],
}

/// Projection from effect-space positions to physical pixels in the background image.
pub struct DistortionView {
    pub center: [f32; 2],
    pub pixels_per_unit: f32,
    pub pixels_per_point: f32,
    pub right: [f32; 3],
    pub up: [f32; 3],
}

/// Offscreen compositor for RGBA8 backgrounds. It does not submit commands.
pub struct DistortionCompositor {
    pipeline: wgpu::ComputePipeline,
    empty_particles: wgpu::Buffer,
    empty_counts: wgpu::Buffer,
    empty_plans: wgpu::Buffer,
}

impl DistortionCompositor {
    pub fn new(device: &wgpu::Device) -> Result<Self, String> {
        let limits = device.limits();
        if limits.max_storage_buffers_per_shader_stage < 3
            || limits.max_storage_textures_per_shader_stage < 1
            || limits.max_compute_invocations_per_workgroup < 64
            || limits.max_compute_workgroup_size_x < 8
            || limits.max_compute_workgroup_size_y < 8
        {
            return Err("device does not support the distortion compute pipeline".into());
        }

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("particle-distortion"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../shaders/particle_distortion.wgsl").into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("particle-distortion"),
            layout: None,
            module: &shader,
            entry_point: Some("distort"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let empty = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            })
        };
        Ok(Self {
            pipeline,
            empty_particles: empty(
                "distortion-empty-particles",
                std::mem::size_of::<GpuParticle>() as u64,
            ),
            empty_counts: empty("distortion-empty-counts", 16),
            empty_plans: empty(
                "distortion-empty-plans",
                std::mem::size_of::<SpawnPlan>() as u64,
            ),
        })
    }

    /// Encode one layer; use distinct ping-pong textures for ordered composition.
    pub fn encode_layer(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        effect: &EffectAsset,
        layer: &DistortionLayer,
        elapsed: f32,
        view: &DistortionView,
        source: &wgpu::Texture,
        destination: &wgpu::Texture,
        simulator: Option<&ResidentSimulator>,
    ) -> Result<(), String> {
        if !layer.enabled {
            return Err("skip disabled distortion layers instead of encoding them".into());
        }
        validate_distortion_layers(std::slice::from_ref(layer), &effect.emitters)
            .map_err(|error| error.to_string())?;
        let envelope = layer.envelope(elapsed).map_err(str::to_owned)?;
        let extent = source.size();
        if source == destination
            || extent != destination.size()
            || extent.width == 0
            || extent.height == 0
            || extent.depth_or_array_layers != 1
            || source.dimension() != wgpu::TextureDimension::D2
            || destination.dimension() != wgpu::TextureDimension::D2
            || source.format() != wgpu::TextureFormat::Rgba8Unorm
            || destination.format() != wgpu::TextureFormat::Rgba8Unorm
            || source.sample_count() != 1
            || destination.sample_count() != 1
            || source.mip_level_count() != 1
            || destination.mip_level_count() != 1
            || !source
                .usage()
                .contains(wgpu::TextureUsages::TEXTURE_BINDING)
            || !destination
                .usage()
                .contains(wgpu::TextureUsages::STORAGE_BINDING)
        {
            return Err("distortion requires equally sized single-sample RGBA8 input and storage output textures".into());
        }
        if view
            .center
            .iter()
            .chain(&view.right)
            .chain(&view.up)
            .any(|x| !x.is_finite())
            || !view.pixels_per_unit.is_finite()
            || view.pixels_per_unit <= 0.0
            || !view.pixels_per_point.is_finite()
            || view.pixels_per_point <= 0.0
        {
            return Err("invalid distortion projection".into());
        }
        if view.center.iter().any(|value| value.abs() > 10_000_000.0)
            || !(layer.radius * view.pixels_per_unit).is_finite()
            || layer.radius * view.pixels_per_unit > 10_000_000.0
            || !(layer.strength * view.pixels_per_point).is_finite()
            || (layer.strength * view.pixels_per_point).abs() > 1_000_000.0
            || !(MAX_DISPLACEMENT_LOGICAL_PIXELS * view.pixels_per_point).is_finite()
            || MAX_DISPLACEMENT_LOGICAL_PIXELS * view.pixels_per_point > 1_000_000.0
        {
            return Err("distortion projection exceeds finite pixel limits".into());
        }
        let right = glam::Vec3::from_array(view.right);
        let up = glam::Vec3::from_array(view.up);
        if (right.length_squared() - 1.0).abs() > 0.001
            || (up.length_squared() - 1.0).abs() > 0.001
            || right.dot(up).abs() > 0.001
        {
            return Err("distortion projection axes must be orthonormal".into());
        }
        let limits = device.limits();
        if extent.width.div_ceil(8) > limits.max_compute_workgroups_per_dimension
            || extent.height.div_ceil(8) > limits.max_compute_workgroups_per_dimension
        {
            return Err("distortion target exceeds device dispatch limits".into());
        }
        let mut emitter_index = 0u32;
        let mut particle_budget = 0u32;
        let mut region = [0.0; 3];
        let (particles, counts, plans) = match &layer.source {
            DistortionSource::Region { center } => {
                region = *center;
                (&self.empty_particles, &self.empty_counts, &self.empty_plans)
            }
            DistortionSource::Particles { emitter_id } => {
                let index = effect
                    .emitters
                    .iter()
                    .position(|emitter| emitter.id == *emitter_id)
                    .ok_or("distortion particle emitter does not exist")?;
                let emitter = &effect.emitters[index];
                if emitter.track != EmitterTrack::Gpu {
                    return Err("wgpu distortion requires a GPU particle emitter".into());
                }
                let simulator =
                    simulator.ok_or("distortion requires resident GPU particle buffers")?;
                simulator.validate_distortion_topology(effect)?;
                let work = u64::from(extent.width)
                    .checked_mul(u64::from(extent.height))
                    .and_then(|pixels| pixels.checked_mul(u64::from(emitter.capacity)))
                    .ok_or("distortion particle-pixel budget overflow")?;
                if work > MAX_PARTICLE_PIXEL_EVALUATIONS {
                    return Err(format!("distortion particle-pixel budget exceeded ({work} > {MAX_PARTICLE_PIXEL_EVALUATIONS})"));
                }
                emitter_index = u32::try_from(index).map_err(|_| "too many distortion emitters")?;
                particle_budget = emitter.capacity;
                (
                    simulator.particle_buffer(),
                    simulator.count_buffer(),
                    simulator.plan_buffer(),
                )
            }
        };
        let emitter_count =
            u32::try_from(effect.emitters.len()).map_err(|_| "too many distortion emitters")?;
        let params = Params {
            dimensions: [extent.width, extent.height, emitter_index, emitter_count],
            viewport: [
                view.center[0],
                view.center[1],
                view.pixels_per_unit,
                layer.radius,
            ],
            view_right: [view.right[0], view.right[1], view.right[2], 0.0],
            view_up: [view.up[0], view.up[1], view.up[2], 0.0],
            region_strength: [
                region[0],
                region[1],
                region[2],
                layer.strength * view.pixels_per_point,
            ],
            shape: [
                layer.falloff,
                layer.edge_width,
                envelope,
                MAX_DISPLACEMENT_LOGICAL_PIXELS * view.pixels_per_point,
            ],
            edge_color: layer.edge_color,
            control: [
                u32::from(matches!(layer.source, DistortionSource::Particles { .. })),
                particle_budget,
                0,
                0,
            ],
        };
        let parameter_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("distortion-parameters"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let source_view = source.create_view(&wgpu::TextureViewDescriptor::default());
        let destination_view = destination.create_view(&wgpu::TextureViewDescriptor::default());
        let entries = [
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&source_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&destination_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: particles.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: counts.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: plans.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: parameter_buffer.as_entire_binding(),
            },
        ];
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("distortion-bindings"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("distortion-layer"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(extent.width.div_ceil(8), extent.height.div_ceil(8), 1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CpuParticleWorld;
    use particle_core::{DistortionSource, ModuleAsset, ModuleStage};

    fn image(device: &wgpu::Device) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("distortion-test-image"),
            size: wgpu::Extent3d {
                width: 64,
                height: 8,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    }

    fn read_image(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Vec<u8> {
        let size = 64 * 8 * 4;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("distortion-test-readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(8),
                },
            },
            texture.size(),
        );
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                sender.send(result).unwrap()
            });
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        receiver.recv().unwrap().unwrap();
        let result = readback.slice(..).get_mapped_range().unwrap().to_vec();
        readback.unmap();
        result
    }

    #[test]
    #[ignore = "requires a wgpu-capable GPU"]
    fn distortion_samples_background_and_resident_particles_in_layer_order() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("wgpu adapter");
        assert_eq!(adapter.get_info().backend, wgpu::Backend::Vulkan);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("wgpu device");
        let compositor = DistortionCompositor::new(&device).unwrap();
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 1;
        effect.emitters[0]
            .modules
            .retain(|module| module.id == "initialize_particle");
        effect.emitters[0].modules[0]
            .parameters
            .insert("speed".into(), 0.0);
        effect.emitters[0].modules.push(ModuleAsset {
            id: "spawn_burst".into(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: [("count".into(), 1.0)].into(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        let mut world = CpuParticleWorld::new(effect.seed);
        world.update_with_gpu_tracks(&effect, 0.0, &[]).unwrap();
        let mut simulator =
            ResidentSimulator::new(&device, &effect, &world.gpu_emitter_schedules).unwrap();
        let source = image(&device);
        let region_result = image(&device);
        let particle_result = image(&device);
        let two_particle_result = image(&device);
        let reverse_first = image(&device);
        let ordered = image(&device);
        let reversed = image(&device);
        let input: Vec<u8> = (0..8)
            .flat_map(|_| (0..64).flat_map(|x| [x * 4, 20, 40, 255]))
            .collect();
        queue.write_texture(
            source.as_image_copy(),
            &input,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(8),
            },
            source.size(),
        );
        let view = DistortionView {
            center: [24.0, 4.0],
            pixels_per_unit: 10.0,
            pixels_per_point: 1.0,
            right: [1.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
        };
        let region = DistortionLayer {
            source: DistortionSource::Region { center: [0.0; 3] },
            radius: 1.0,
            strength: 4.0,
            falloff: 1.0,
            ..DistortionLayer::default()
        };
        let particles = DistortionLayer {
            source: DistortionSource::Particles {
                emitter_id: effect.emitters[0].id.clone(),
            },
            ..region.clone()
        };
        let other = DistortionLayer {
            source: DistortionSource::Region {
                center: [0.5, 0.0, 0.0],
            },
            ..region.clone()
        };
        let mut double_effect = effect.clone();
        double_effect.emitters[0].capacity = 2;
        double_effect.emitters[0].modules[1]
            .parameters
            .insert("count".into(), 2.0);
        let mut double_world = CpuParticleWorld::new(double_effect.seed);
        double_world
            .update_with_gpu_tracks(&double_effect, 0.0, &[])
            .unwrap();
        let mut double_simulator =
            ResidentSimulator::new(&device, &double_effect, &double_world.gpu_emitter_schedules)
                .unwrap();
        let mut encoder = device.create_command_encoder(&Default::default());
        simulator
            .encode_step(
                &device,
                &mut encoder,
                &effect,
                &world.gpu_emitter_schedules,
                0.0,
            )
            .unwrap();
        double_simulator
            .encode_step(
                &device,
                &mut encoder,
                &double_effect,
                &double_world.gpu_emitter_schedules,
                0.0,
            )
            .unwrap();
        compositor
            .encode_layer(
                &device,
                &mut encoder,
                &effect,
                &region,
                0.0,
                &view,
                &source,
                &region_result,
                None,
            )
            .unwrap();
        compositor
            .encode_layer(
                &device,
                &mut encoder,
                &effect,
                &particles,
                0.0,
                &view,
                &source,
                &particle_result,
                Some(&simulator),
            )
            .unwrap();
        compositor
            .encode_layer(
                &device,
                &mut encoder,
                &double_effect,
                &particles,
                0.0,
                &view,
                &source,
                &two_particle_result,
                Some(&double_simulator),
            )
            .unwrap();
        compositor
            .encode_layer(
                &device,
                &mut encoder,
                &effect,
                &other,
                0.0,
                &view,
                &region_result,
                &ordered,
                None,
            )
            .unwrap();
        compositor
            .encode_layer(
                &device,
                &mut encoder,
                &effect,
                &other,
                0.0,
                &view,
                &source,
                &reverse_first,
                None,
            )
            .unwrap();
        compositor
            .encode_layer(
                &device,
                &mut encoder,
                &effect,
                &region,
                0.0,
                &view,
                &reverse_first,
                &reversed,
                None,
            )
            .unwrap();
        assert!(compositor
            .encode_layer(
                &device,
                &mut encoder,
                &effect,
                &region,
                0.0,
                &view,
                &source,
                &source,
                None
            )
            .is_err());
        assert!(compositor
            .encode_layer(
                &device,
                &mut encoder,
                &effect,
                &particles,
                0.0,
                &view,
                &source,
                &particle_result,
                None
            )
            .is_err());
        assert!(compositor
            .encode_layer(
                &device,
                &mut encoder,
                &double_effect,
                &particles,
                0.0,
                &view,
                &source,
                &particle_result,
                Some(&simulator)
            )
            .is_err());
        queue.submit([encoder.finish()]);
        let region_pixels = read_image(&device, &queue, &region_result);
        let particle_pixels = read_image(&device, &queue, &particle_result);
        assert_eq!(region_pixels, particle_pixels);
        assert_eq!(&region_pixels[..4], &input[..4]);
        let sample = (4 * 64 + 28) * 4;
        assert!(region_pixels[sample] > input[sample] + 8);
        let double_pixels = read_image(&device, &queue, &two_particle_result);
        assert!(double_pixels[sample] > region_pixels[sample] + 8);
        assert_ne!(
            read_image(&device, &queue, &ordered),
            read_image(&device, &queue, &reversed)
        );
    }
}
