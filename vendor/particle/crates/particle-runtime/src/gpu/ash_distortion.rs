use super::{
    create_compute_pipeline, ComputePipeline, GpuParticle, GpuParticleSimulator, ManagedBuffer,
    ManagedDescriptorPool, SpawnPlan, SpritePreviewView, VulkanBuffer,
};
use ash::{vk, Instance};
use bytemuck::{Pod, Zeroable};
use particle_core::{validate_distortion_layers, DistortionSource, EffectAsset, EmitterTrack};

const MAX_WORK: u64 = 64_000_000;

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

struct Image {
    device: ash::Device,
    image: vk::Image,
    memory: vk::DeviceMemory,
    view: vk::ImageView,
}

impl Image {
    fn new(
        device: &ash::Device,
        memory: &vk::PhysicalDeviceMemoryProperties,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk::Format::R8G8B8A8_UNORM)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(
                vk::ImageUsageFlags::TRANSFER_DST
                    | vk::ImageUsageFlags::TRANSFER_SRC
                    | vk::ImageUsageFlags::SAMPLED
                    | vk::ImageUsageFlags::STORAGE,
            )
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let image = unsafe { device.create_image(&info, None) }
            .map_err(|e| format!("Could not create distortion image: {e:?}"))?;
        let requirements = unsafe { device.get_image_memory_requirements(image) };
        let memory_type = (0..memory.memory_type_count)
            .find(|index| {
                requirements.memory_type_bits & (1 << index) != 0
                    && memory.memory_types[*index as usize]
                        .property_flags
                        .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
            })
            .or_else(|| {
                (0..memory.memory_type_count)
                    .find(|index| requirements.memory_type_bits & (1 << index) != 0)
            });
        let Some(memory_type) = memory_type else {
            unsafe { device.destroy_image(image, None) };
            return Err("No Vulkan memory type for distortion image".into());
        };
        let allocation = vk::MemoryAllocateInfo::default()
            .allocation_size(requirements.size)
            .memory_type_index(memory_type);
        let allocation = match unsafe { device.allocate_memory(&allocation, None) } {
            Ok(value) => value,
            Err(error) => {
                unsafe { device.destroy_image(image, None) };
                return Err(format!("Could not allocate distortion image: {error:?}"));
            }
        };
        if let Err(error) = unsafe { device.bind_image_memory(image, allocation, 0) } {
            unsafe {
                device.destroy_image(image, None);
                device.free_memory(allocation, None);
            }
            return Err(format!("Could not bind distortion image: {error:?}"));
        }
        let range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .level_count(1)
            .layer_count(1);
        let view_info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(vk::Format::R8G8B8A8_UNORM)
            .subresource_range(range);
        let view = match unsafe { device.create_image_view(&view_info, None) } {
            Ok(value) => value,
            Err(error) => {
                unsafe {
                    device.destroy_image(image, None);
                    device.free_memory(allocation, None);
                }
                return Err(format!("Could not create distortion image view: {error:?}"));
            }
        };
        Ok(Self {
            device: device.clone(),
            image,
            memory: allocation,
            view,
        })
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        unsafe {
            self.device.destroy_image_view(self.view, None);
            self.device.destroy_image(self.image, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

/// Resources must outlive the submission that uses them.
pub struct DistortionFrame {
    _pool: ManagedDescriptorPool,
    images: [Image; 3],
    staging: ManagedBuffer,
    _parameters: Vec<ManagedBuffer>,
    _empty: [ManagedBuffer; 3],
    sets: Vec<vk::DescriptorSet>,
    pub texture_set: vk::DescriptorSet,
    width: u32,
    height: u32,
    output: usize,
}

pub struct DistortionCompositor {
    device: ash::Device,
    memory: vk::PhysicalDeviceMemoryProperties,
    limits: vk::PhysicalDeviceLimits,
    pipeline: ComputePipeline,
    texture_layout: vk::DescriptorSetLayout,
    sampler: vk::Sampler,
}

impl DistortionCompositor {
    pub fn new(
        instance: &Instance,
        physical_device: vk::PhysicalDevice,
        device: ash::Device,
    ) -> Result<Self, String> {
        let properties = unsafe { instance.get_physical_device_properties(physical_device) };
        let format = unsafe {
            instance
                .get_physical_device_format_properties(physical_device, vk::Format::R8G8B8A8_UNORM)
        };
        if !format.optimal_tiling_features.contains(
            vk::FormatFeatureFlags::STORAGE_IMAGE
                | vk::FormatFeatureFlags::SAMPLED_IMAGE
                | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR,
        ) {
            return Err("Vulkan device does not support RGBA8 distortion images".into());
        }
        let types = [
            vk::DescriptorType::SAMPLED_IMAGE,
            vk::DescriptorType::STORAGE_IMAGE,
            vk::DescriptorType::STORAGE_BUFFER,
            vk::DescriptorType::STORAGE_BUFFER,
            vk::DescriptorType::STORAGE_BUFFER,
            vk::DescriptorType::UNIFORM_BUFFER,
        ];
        let pipeline = create_compute_pipeline(
            &device,
            include_str!("../shaders/particle_distortion.wgsl"),
            "distort",
            &types,
        )?;
        let binding = [vk::DescriptorSetLayoutBinding::default()
            .binding(0)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)];
        let layout = unsafe {
            device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&binding),
                None,
            )
        };
        let texture_layout = match layout {
            Ok(value) => value,
            Err(error) => {
                unsafe {
                    device.destroy_pipeline(pipeline.pipeline, None);
                    device.destroy_pipeline_layout(pipeline.layout, None);
                    device.destroy_descriptor_set_layout(pipeline.descriptor_layout, None);
                }
                return Err(format!(
                    "Could not create distortion texture layout: {error:?}"
                ));
            }
        };
        let sampler_info = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::LINEAR)
            .min_filter(vk::Filter::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE);
        let sampler = match unsafe { device.create_sampler(&sampler_info, None) } {
            Ok(value) => value,
            Err(error) => {
                unsafe {
                    device.destroy_descriptor_set_layout(texture_layout, None);
                    device.destroy_pipeline(pipeline.pipeline, None);
                    device.destroy_pipeline_layout(pipeline.layout, None);
                    device.destroy_descriptor_set_layout(pipeline.descriptor_layout, None);
                }
                return Err(format!("Could not create distortion sampler: {error:?}"));
            }
        };
        Ok(Self {
            memory: unsafe { instance.get_physical_device_memory_properties(physical_device) },
            limits: properties.limits,
            device,
            pipeline,
            texture_layout,
            sampler,
        })
    }

    pub fn prepare(
        &self,
        effect: &EffectAsset,
        elapsed: f32,
        view: SpritePreviewView,
        pixels_per_point: f32,
        width: u32,
        height: u32,
        background: &[u8],
        simulator: Option<&GpuParticleSimulator>,
    ) -> Result<DistortionFrame, String> {
        validate_distortion_layers(&effect.distortion_layers, &effect.emitters)
            .map_err(|error| error.to_string())?;
        let size = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|n| n.checked_mul(4))
            .ok_or("Distortion image size overflow")?;
        if width == 0
            || height == 0
            || size != background.len() as u64
            || width > self.limits.max_image_dimension2_d
            || height > self.limits.max_image_dimension2_d
            || width.div_ceil(8) > self.limits.max_compute_work_group_count[0]
            || height.div_ceil(8) > self.limits.max_compute_work_group_count[1]
        {
            return Err("Invalid or oversized distortion background".into());
        }
        if !pixels_per_point.is_finite()
            || pixels_per_point <= 0.0
            || !elapsed.is_finite()
            || elapsed < 0.0
            || !view.scale.is_finite()
            || view.scale <= 0.0
            || view
                .rect
                .iter()
                .chain(&view.center)
                .chain(&view.view_right)
                .chain(&view.view_up)
                .any(|x| !x.is_finite())
        {
            return Err("Invalid distortion projection".into());
        }
        let projection_center = [
            (view.center[0] - view.rect[0]) * pixels_per_point,
            (view.center[1] - view.rect[1]) * pixels_per_point,
        ];
        let scale = view.scale * pixels_per_point;
        let max_displacement = 256.0 * pixels_per_point;
        if projection_center
            .iter()
            .any(|value| !value.is_finite() || value.abs() > 10_000_000.0)
            || !scale.is_finite()
            || !max_displacement.is_finite()
            || max_displacement > 1_000_000.0
        {
            return Err("Distortion projection exceeds pixel limits".into());
        }
        let right = glam::Vec3::from_array(view.view_right);
        let up = glam::Vec3::from_array(view.view_up);
        if (right.length_squared() - 1.0).abs() > 0.001
            || (up.length_squared() - 1.0).abs() > 0.001
            || right.dot(up).abs() > 0.001
        {
            return Err("Distortion view axes must be orthonormal".into());
        }
        let count = u32::try_from(effect.emitters.len()).map_err(|_| "Too many emitters")?;
        let mut params = Vec::new();
        let mut particle_sources = Vec::new();
        for layer in &effect.distortion_layers {
            if !layer.enabled {
                continue;
            }
            let envelope = layer.envelope(elapsed).map_err(str::to_owned)?;
            if envelope == 0.0 {
                continue;
            }
            let radius = layer.radius * scale;
            let strength = layer.strength * pixels_per_point;
            if !radius.is_finite()
                || radius > 10_000_000.0
                || !strength.is_finite()
                || strength.abs() > 1_000_000.0
            {
                return Err("Distortion projection exceeds pixel limits".into());
            }
            let mut center = [0.0; 3];
            let mut emitter_index = 0;
            let mut capacity = 0;
            let particles = match &layer.source {
                DistortionSource::Region { center: position } => {
                    center = *position;
                    false
                }
                DistortionSource::Particles { emitter_id } => {
                    let index = effect
                        .emitters
                        .iter()
                        .position(|emitter| emitter.id == *emitter_id)
                        .ok_or("Missing distortion emitter")?;
                    let emitter = &effect.emitters[index];
                    if emitter.track != EmitterTrack::Gpu {
                        return Err("Distortion particle source must use GPU simulation".into());
                    }
                    let simulator =
                        simulator.ok_or("Distortion requires resident GPU particle buffers")?;
                    if simulator.device.handle() != self.device.handle() {
                        return Err(
                            "Distortion and particle simulation must use the same Vulkan device"
                                .into(),
                        );
                    }
                    if !simulator.resident_initialized {
                        continue;
                    }
                    if simulator.resident_topology.len() != effect.emitters.len()
                        || simulator
                            .resident_topology
                            .iter()
                            .zip(&effect.emitters)
                            .any(|((id, capacity, _), emitter)| {
                                *id != emitter.id || *capacity != emitter.capacity
                            })
                        || simulator.resident_topology[index].2 != EmitterTrack::Gpu
                    {
                        return Err("Distortion particle buffers do not match the current emitter topology; restart preview".into());
                    }
                    let work = u64::from(width)
                        .checked_mul(u64::from(height))
                        .and_then(|pixels| pixels.checked_mul(u64::from(emitter.capacity)))
                        .ok_or("Distortion particle-pixel budget overflow")?;
                    if work > MAX_WORK {
                        return Err(format!(
                            "Distortion particle-pixel budget exceeded ({work} > {MAX_WORK})"
                        ));
                    }
                    emitter_index = index as u32;
                    capacity = emitter.capacity;
                    true
                }
            };
            params.push(Params {
                dimensions: [width, height, emitter_index, count],
                viewport: [
                    projection_center[0],
                    projection_center[1],
                    scale,
                    layer.radius,
                ],
                view_right: [right.x, right.y, right.z, 0.0],
                view_up: [up.x, up.y, up.z, 0.0],
                region_strength: [center[0], center[1], center[2], strength],
                shape: [layer.falloff, layer.edge_width, envelope, max_displacement],
                edge_color: layer.edge_color,
                control: [u32::from(particles), capacity, 0, 0],
            });
            particle_sources.push(particles);
        }
        let layer_count = u32::try_from(params.len()).map_err(|_| "Too many distortion layers")?;
        let pool_sizes = [
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(layer_count.max(1)),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::STORAGE_IMAGE)
                .descriptor_count(layer_count.max(1)),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(
                    layer_count
                        .max(1)
                        .checked_mul(3)
                        .ok_or("Too many distortion layers")?,
                ),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(layer_count.max(1)),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(1),
        ];
        let pool_info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(
                layer_count
                    .checked_add(1)
                    .ok_or("Too many distortion layers")?,
            )
            .pool_sizes(&pool_sizes);
        let pool = ManagedDescriptorPool {
            device: self.device.clone(),
            pool: unsafe { self.device.create_descriptor_pool(&pool_info, None) }
                .map_err(|e| format!("Could not create distortion descriptor pool: {e:?}"))?,
        };
        let images = [
            Image::new(&self.device, &self.memory, width, height)?,
            Image::new(&self.device, &self.memory, width, height)?,
            Image::new(&self.device, &self.memory, width, height)?,
        ];
        let staging = ManagedBuffer::new(
            &self.device,
            &self.memory,
            background.len(),
            vk::BufferUsageFlags::TRANSFER_SRC,
        )?;
        staging.inner.write_bytes(&self.device, background)?;
        let empty = [
            ManagedBuffer::new(
                &self.device,
                &self.memory,
                std::mem::size_of::<GpuParticle>(),
                vk::BufferUsageFlags::STORAGE_BUFFER,
            )?,
            ManagedBuffer::new(
                &self.device,
                &self.memory,
                16,
                vk::BufferUsageFlags::STORAGE_BUFFER,
            )?,
            ManagedBuffer::new(
                &self.device,
                &self.memory,
                std::mem::size_of::<SpawnPlan>(),
                vk::BufferUsageFlags::STORAGE_BUFFER,
            )?,
        ];
        let mut sets = Vec::with_capacity(params.len());
        let mut parameters = Vec::with_capacity(params.len());
        let mut input = 0;
        for (index, param) in params.iter().enumerate() {
            let output = 1 + index % 2;
            let buffer = ManagedBuffer::new(
                &self.device,
                &self.memory,
                std::mem::size_of::<Params>(),
                vk::BufferUsageFlags::UNIFORM_BUFFER,
            )?;
            buffer
                .inner
                .write_bytes(&self.device, bytemuck::bytes_of(param))?;
            let layouts = [self.pipeline.descriptor_layout];
            let info = vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(pool.pool)
                .set_layouts(&layouts);
            let set = unsafe { self.device.allocate_descriptor_sets(&info) }
                .map_err(|e| format!("Could not allocate distortion descriptors: {e:?}"))?[0];
            let (particles, counts, plans): (&VulkanBuffer, &VulkanBuffer, &VulkanBuffer) =
                if particle_sources[index] {
                    let sim = simulator.expect("validated simulator");
                    (
                        &sim.buffers.compacted,
                        &sim.buffers.alive_counts,
                        &sim.buffers.spawn_plans,
                    )
                } else {
                    (&empty[0].inner, &empty[1].inner, &empty[2].inner)
                };
            let src_info = [vk::DescriptorImageInfo::default()
                .image_view(images[input].view)
                .image_layout(vk::ImageLayout::GENERAL)];
            let dst_info = [vk::DescriptorImageInfo::default()
                .image_view(images[output].view)
                .image_layout(vk::ImageLayout::GENERAL)];
            let buffer_infos = [particles, counts, plans, &buffer.inner].map(|b| {
                [vk::DescriptorBufferInfo::default()
                    .buffer(b.buffer)
                    .offset(0)
                    .range(b.size)]
            });
            let mut writes = vec![
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(0)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .image_info(&src_info),
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(1)
                    .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                    .image_info(&dst_info),
            ];
            for (i, info) in buffer_infos.iter().enumerate() {
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding((i + 2) as u32)
                        .descriptor_type(if i == 3 {
                            vk::DescriptorType::UNIFORM_BUFFER
                        } else {
                            vk::DescriptorType::STORAGE_BUFFER
                        })
                        .buffer_info(info),
                );
            }
            unsafe { self.device.update_descriptor_sets(&writes, &[]) };
            sets.push(set);
            parameters.push(buffer);
            input = output;
        }
        let layouts = [self.texture_layout];
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(pool.pool)
            .set_layouts(&layouts);
        let texture_set = unsafe { self.device.allocate_descriptor_sets(&info) }
            .map_err(|e| format!("Could not allocate distortion texture descriptor: {e:?}"))?[0];
        let texture_info = [vk::DescriptorImageInfo::default()
            .sampler(self.sampler)
            .image_view(images[input].view)
            .image_layout(vk::ImageLayout::GENERAL)];
        let writes = [vk::WriteDescriptorSet::default()
            .dst_set(texture_set)
            .dst_binding(0)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .image_info(&texture_info)];
        unsafe { self.device.update_descriptor_sets(&writes, &[]) };
        Ok(DistortionFrame {
            _pool: pool,
            images,
            staging,
            _parameters: parameters,
            _empty: empty,
            sets,
            texture_set,
            width,
            height,
            output: input,
        })
    }

    /// Record outside a render pass, before sampling the output texture.
    pub fn record(&self, command: vk::CommandBuffer, frame: &DistortionFrame) {
        let range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .level_count(1)
            .layer_count(1);
        let barriers: Vec<_> = frame
            .images
            .iter()
            .map(|image| {
                vk::ImageMemoryBarrier::default()
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::GENERAL)
                    .dst_access_mask(
                        vk::AccessFlags::TRANSFER_WRITE
                            | vk::AccessFlags::SHADER_WRITE
                            | vk::AccessFlags::SHADER_READ,
                    )
                    .image(image.image)
                    .subresource_range(range)
            })
            .collect();
        unsafe {
            self.device.cmd_pipeline_barrier(
                command,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::TRANSFER | vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &barriers,
            );
            let copy = [vk::BufferImageCopy::default()
                .image_subresource(
                    vk::ImageSubresourceLayers::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .layer_count(1),
                )
                .image_extent(vk::Extent3D {
                    width: frame.width,
                    height: frame.height,
                    depth: 1,
                })];
            self.device.cmd_copy_buffer_to_image(
                command,
                frame.staging.inner.buffer,
                frame.images[0].image,
                vk::ImageLayout::GENERAL,
                &copy,
            );
            let barrier = [vk::MemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE | vk::AccessFlags::SHADER_WRITE)
                .dst_access_mask(vk::AccessFlags::SHADER_READ)];
            self.device.cmd_pipeline_barrier(
                command,
                vk::PipelineStageFlags::TRANSFER | vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::DependencyFlags::empty(),
                &barrier,
                &[],
                &[],
            );
            self.device.cmd_bind_pipeline(
                command,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline.pipeline,
            );
            for set in &frame.sets {
                self.device.cmd_bind_descriptor_sets(
                    command,
                    vk::PipelineBindPoint::COMPUTE,
                    self.pipeline.layout,
                    0,
                    &[*set],
                    &[],
                );
                self.device.cmd_dispatch(
                    command,
                    frame.width.div_ceil(8),
                    frame.height.div_ceil(8),
                    1,
                );
                let barrier = [vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)];
                self.device.cmd_pipeline_barrier(
                    command,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &barrier,
                    &[],
                    &[],
                );
            }
            let barrier = [vk::ImageMemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE | vk::AccessFlags::SHADER_WRITE)
                .dst_access_mask(vk::AccessFlags::SHADER_READ)
                .old_layout(vk::ImageLayout::GENERAL)
                .new_layout(vk::ImageLayout::GENERAL)
                .image(frame.images[frame.output].image)
                .subresource_range(range)];
            self.device.cmd_pipeline_barrier(
                command,
                vk::PipelineStageFlags::TRANSFER | vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::PipelineStageFlags::FRAGMENT_SHADER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &barrier,
            );
        }
    }
}

impl Drop for DistortionCompositor {
    fn drop(&mut self) {
        unsafe {
            self.device.destroy_sampler(self.sampler, None);
            self.device
                .destroy_descriptor_set_layout(self.texture_layout, None);
            self.device.destroy_pipeline(self.pipeline.pipeline, None);
            self.device
                .destroy_pipeline_layout(self.pipeline.layout, None);
            self.device
                .destroy_descriptor_set_layout(self.pipeline.descriptor_layout, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use particle_core::DistortionLayer;

    #[test]
    #[ignore = "requires a Vulkan device"]
    fn vulkan_region_samples_background() {
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let instance = simulator.instance.as_ref().unwrap();
        let physical = unsafe { instance.enumerate_physical_devices().unwrap() }
            .into_iter()
            .find(|physical| {
                let properties = unsafe { instance.get_physical_device_properties(*physical) };
                let name = unsafe { std::ffi::CStr::from_ptr(properties.device_name.as_ptr()) }
                    .to_string_lossy();
                name == simulator.adapter_name
            })
            .unwrap();
        let compositor =
            DistortionCompositor::new(instance, physical, simulator.device.clone()).unwrap();
        let mut effect = EffectAsset::default();
        effect.distortion_layers = vec![DistortionLayer {
            source: DistortionSource::Region {
                center: [0.0, 0.0, 0.0],
            },
            radius: 2.0,
            strength: 8.0,
            ..Default::default()
        }];
        let view = SpritePreviewView {
            rect: [0.0, 0.0, 32.0, 32.0],
            center: [16.0, 16.0],
            scale: 8.0,
            view_right: [1.0, 0.0, 0.0],
            view_up: [0.0, 1.0, 0.0],
        };
        let background: Vec<u8> = (0..32 * 32)
            .flat_map(|i| [(i % 32 * 8) as u8, (i / 32 * 8) as u8, 0, 255])
            .collect();
        let frame = compositor
            .prepare(&effect, 0.0, view, 1.0, 32, 32, &background, None)
            .unwrap();
        let result = render_frame(&simulator, &compositor, &frame);
        let at = (16 * 32 + 22) * 4;
        assert!(
            result[at] > background[at],
            "distortion should sample the displaced background"
        );
        assert_eq!(&result[0..4], &background[0..4]);
        drop(frame);

        effect.emitters[0].track = EmitterTrack::Gpu;
        effect.emitters[0].capacity = 16;
        simulator
            .simulate_resident(
                &[crate::GpuEmitterSchedule {
                    emitter_index: 0,
                    rate: 0.0,
                    burst_count: 1,
                }],
                &effect,
                0.01,
            )
            .unwrap();
        let position = simulator
            .buffers
            .compacted
            .read_values::<GpuParticle>(&simulator.device, 1)
            .unwrap()[0]
            .position_age;
        effect.distortion_layers[0].source = DistortionSource::Region {
            center: [position[0], position[1], position[2]],
        };
        let region = compositor
            .prepare(&effect, 0.0, view, 1.0, 32, 32, &background, None)
            .unwrap();
        let region_pixels = render_frame(&simulator, &compositor, &region);
        drop(region);
        effect.distortion_layers[0].source = DistortionSource::Particles {
            emitter_id: effect.emitters[0].id.clone(),
        };
        let particles = compositor
            .prepare(
                &effect,
                0.0,
                view,
                1.0,
                32,
                32,
                &background,
                Some(&simulator),
            )
            .unwrap();
        let particle_pixels = render_frame(&simulator, &compositor, &particles);
        assert_eq!(
            region_pixels, particle_pixels,
            "one resident particle must match a region at its position"
        );
        drop(particles);

        simulator.reset();
        simulator
            .simulate_resident(
                &[crate::GpuEmitterSchedule {
                    emitter_index: 0,
                    rate: 0.0,
                    burst_count: 2,
                }],
                &effect,
                0.01,
            )
            .unwrap();
        let mut positions = simulator
            .buffers
            .compacted
            .read_values::<GpuParticle>(&simulator.device, 2)
            .unwrap();
        let counts = simulator
            .buffers
            .alive_counts
            .read_values::<u32>(&simulator.device, 5)
            .unwrap();
        assert_eq!(counts[2], 2, "resident emitter count: {counts:?}");
        positions[1].position_age = positions[0].position_age;
        simulator
            .buffers
            .compacted
            .write_bytes(&simulator.device, bytemuck::cast_slice(&positions))
            .unwrap();
        let particles = compositor
            .prepare(
                &effect,
                0.0,
                view,
                1.0,
                32,
                32,
                &background,
                Some(&simulator),
            )
            .unwrap();
        let two_particles = render_frame(&simulator, &compositor, &particles);
        drop(particles);
        effect.distortion_layers[0].source = DistortionSource::Region {
            center: [
                positions[0].position_age[0],
                positions[0].position_age[1],
                positions[0].position_age[2],
            ],
        };
        effect.distortion_layers[0].strength *= 2.0;
        let doubled_region = compositor
            .prepare(&effect, 0.0, view, 1.0, 32, 32, &background, None)
            .unwrap();
        let doubled = render_frame(&simulator, &compositor, &doubled_region);
        assert!(
            two_particles == doubled,
            "particle contributions must accumulate; differing bytes: {}",
            two_particles
                .iter()
                .zip(&doubled)
                .filter(|(a, b)| a != b)
                .count()
        );
        drop(doubled_region);
        effect.distortion_layers[0].source = DistortionSource::Particles {
            emitter_id: effect.emitters[0].id.clone(),
        };
        effect.distortion_layers[0].strength /= 2.0;

        let large_background = vec![0; 2001 * 2000 * 4];
        let at_limit = compositor
            .prepare(
                &effect,
                0.0,
                view,
                1.0,
                2000,
                2000,
                &large_background[..2000 * 2000 * 4],
                Some(&simulator),
            )
            .unwrap();
        drop(at_limit);
        assert!(compositor
            .prepare(
                &effect,
                0.0,
                view,
                1.0,
                2001,
                2000,
                &large_background,
                Some(&simulator)
            )
            .err()
            .unwrap()
            .contains("budget"));
        effect.emitters[0].capacity = 17;
        assert!(compositor
            .prepare(
                &effect,
                0.0,
                view,
                1.0,
                32,
                32,
                &background,
                Some(&simulator)
            )
            .err()
            .unwrap()
            .contains("topology"));
        effect.emitters[0].capacity = 16;
        effect.emitters[0].track = EmitterTrack::Cpu;
        assert!(compositor
            .prepare(
                &effect,
                0.0,
                view,
                1.0,
                32,
                32,
                &background,
                Some(&simulator)
            )
            .err()
            .unwrap()
            .contains("GPU"));

        effect.distortion_layers[0].source = DistortionSource::Region {
            center: [-0.5, 0.0, 0.0],
        };
        let mut second = effect.distortion_layers[0].clone();
        second.id = "second".into();
        second.source = DistortionSource::Region {
            center: [0.5, 0.0, 0.0],
        };
        second.strength = -8.0;
        effect.distortion_layers.push(second);
        let first = compositor
            .prepare(&effect, 0.0, view, 1.0, 32, 32, &background, None)
            .unwrap();
        let first_pixels = render_frame(&simulator, &compositor, &first);
        drop(first);
        effect.distortion_layers.swap(0, 1);
        let second = compositor
            .prepare(&effect, 0.0, view, 1.0, 32, 32, &background, None)
            .unwrap();
        assert_ne!(
            first_pixels,
            render_frame(&simulator, &compositor, &second),
            "layer order must affect the result"
        );
        drop(second);

        effect.distortion_layers.truncate(1);
        effect.distortion_layers[0].duration = Some(1.0);
        let expired = compositor
            .prepare(&effect, 1.0, view, 1.0, 32, 32, &background, None)
            .unwrap();
        assert_eq!(background, render_frame(&simulator, &compositor, &expired));
        drop(expired);

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("effects")
            .join("SpatialDistortion.ron");
        let example = particle_core::load_effect(&path).unwrap();
        let mut world = crate::CpuParticleWorld::new(example.seed);
        simulator.reset();
        for _ in 0..120 {
            world
                .update_with_gpu_tracks(&example, 1.0 / 60.0, &[])
                .unwrap();
            simulator
                .simulate_resident_with_burst_events(
                    &world.gpu_emitter_schedules,
                    &world.gpu_burst_events,
                    &example,
                    1.0 / 60.0,
                )
                .unwrap();
        }
        let counts = simulator
            .buffers
            .alive_counts
            .read_values::<u32>(&simulator.device, 3)
            .unwrap();
        assert!(
            counts[2] > 0,
            "example must emit GPU-resident particles: {counts:?}"
        );
    }

    fn render_frame(
        simulator: &GpuParticleSimulator,
        compositor: &DistortionCompositor,
        frame: &DistortionFrame,
    ) -> Vec<u8> {
        let readback = ManagedBuffer::new(
            &simulator.device,
            &simulator.memory_properties,
            (frame.width * frame.height * 4) as usize,
            vk::BufferUsageFlags::TRANSFER_DST,
        )
        .unwrap();
        let info = vk::CommandBufferAllocateInfo::default()
            .command_pool(simulator.command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let command = unsafe { simulator.device.allocate_command_buffers(&info).unwrap()[0] };
        unsafe {
            simulator
                .device
                .begin_command_buffer(command, &vk::CommandBufferBeginInfo::default())
                .unwrap();
            compositor.record(command, &frame);
            let barrier = [vk::ImageMemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::SHADER_WRITE | vk::AccessFlags::TRANSFER_WRITE)
                .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                .old_layout(vk::ImageLayout::GENERAL)
                .new_layout(vk::ImageLayout::GENERAL)
                .image(frame.images[frame.output].image)
                .subresource_range(
                    vk::ImageSubresourceRange::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .level_count(1)
                        .layer_count(1),
                )];
            simulator.device.cmd_pipeline_barrier(
                command,
                vk::PipelineStageFlags::COMPUTE_SHADER | vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &barrier,
            );
            let copy = [vk::BufferImageCopy::default()
                .image_subresource(
                    vk::ImageSubresourceLayers::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .layer_count(1),
                )
                .image_extent(vk::Extent3D {
                    width: frame.width,
                    height: frame.height,
                    depth: 1,
                })];
            simulator.device.cmd_copy_image_to_buffer(
                command,
                frame.images[frame.output].image,
                vk::ImageLayout::GENERAL,
                readback.inner.buffer,
                &copy,
            );
            simulator.device.end_command_buffer(command).unwrap();
            let commands = [command];
            simulator
                .device
                .queue_submit(
                    simulator.queue,
                    &[vk::SubmitInfo::default().command_buffers(&commands)],
                    vk::Fence::null(),
                )
                .unwrap();
            simulator.device.queue_wait_idle(simulator.queue).unwrap();
            simulator
                .device
                .free_command_buffers(simulator.command_pool, &commands);
        }
        readback
            .inner
            .read_bytes(&simulator.device, (frame.width * frame.height * 4) as usize)
            .unwrap()
    }
}
