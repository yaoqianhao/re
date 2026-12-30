use crate::{GpuBurstEvent, GpuEmitterSchedule, ObjMesh};
use ash::{vk, Entry};
use bytemuck::{Pod, Zeroable};
use particle_core::{
    EffectAsset, EmitterAsset, EmitterSourceKind, EmitterTrack, ForceRegionKind, ModuleStage,
    Particle, WormholeBlock, WormholeDecay, WormholeDirection, WormholeEndpoint, WormholeShape,
    WormholeVelocity,
};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::ptr;

pub mod ash_distortion;
#[cfg(feature = "wgpu-backend")]
pub mod wgpu_backend;
#[cfg(feature = "wgpu-backend")]
pub mod wgpu_distortion;

const WORKGROUP_SIZE: u32 = 128;
const VISUAL_SAMPLE_COUNT: usize = 256;
const GPU_STAGE_COUNT: usize = 5;
const GPU_STAGE_TIMESTAMP_COUNT: usize = GPU_STAGE_COUNT + 1;
pub const MAX_GPU_WORMHOLE_MESH_TESTS: u64 = 32_000_000;

pub fn gpu_wormhole_mesh_work(emitter: &EmitterAsset, meshes: &HashMap<String, ObjMesh>) -> u64 {
    let triangles = emitter
        .wormholes
        .iter()
        .filter(|pair| pair.enabled)
        .flat_map(|pair| [&pair.a, &pair.b])
        .filter(|endpoint| endpoint.shape == WormholeShape::Mesh)
        .filter_map(|endpoint| {
            endpoint
                .mesh_path
                .as_ref()
                .and_then(|path| meshes.get(path))
        })
        .fold(0_u64, |sum, mesh| {
            sum.saturating_add(mesh.triangles().len() as u64)
        });
    triangles.saturating_mul(u64::from(emitter.capacity))
}

fn validate_gpu_wormholes(
    effect: &EffectAsset,
    meshes: &HashMap<String, ObjMesh>,
    schedules: &[GpuEmitterSchedule],
) -> Result<(), String> {
    for emitter in effect
        .emitters
        .iter()
        .enumerate()
        .filter(|(index, emitter)| {
            emitter.track == EmitterTrack::Gpu
                && emitter.wormholes.iter().any(|pair| pair.enabled)
                && schedules
                    .iter()
                    .any(|schedule| schedule.emitter_index == *index)
        })
        .map(|(_, emitter)| emitter)
    {
        let work = gpu_wormhole_mesh_work(emitter, meshes);
        if work > MAX_GPU_WORMHOLE_MESH_TESTS {
            return Err(format!("GPU wormhole on emitter '{}' exceeds the mesh budget ({work} possible particle-triangle tests; limit {MAX_GPU_WORMHOLE_MESH_TESTS}); use CPU or a lower-poly mesh", emitter.name));
        }
        for pair in emitter.wormholes.iter().filter(|pair| pair.enabled) {
            pair.validate_response().map_err(|error| {
                format!(
                    "GPU wormhole '{}' on emitter '{}': {error}",
                    pair.id, emitter.name
                )
            })?;
            if !pair.rate.is_finite() || pair.rate < 0.0 {
                return Err(format!(
                    "GPU wormhole '{}' on emitter '{}' has an invalid rate",
                    pair.id, emitter.name
                ));
            }
            for (name, endpoint) in [("A", &pair.a), ("B", &pair.b)] {
                let scale = glam::Vec3::from_array(endpoint.scale);
                let rotation = glam::Vec3::from_array(endpoint.rotation_degrees)
                    * (std::f32::consts::PI / 180.0);
                if !scale.is_finite()
                    || scale.abs().min_element() < 0.00001
                    || !glam::Vec3::from_array(endpoint.position).is_finite()
                    || !rotation.is_finite()
                    || !endpoint.radius.is_finite()
                    || endpoint.radius <= 0.0
                {
                    return Err(format!(
                        "GPU wormhole '{}' on emitter '{}' endpoint {name} has an invalid transform or radius",
                        pair.id, emitter.name
                    ));
                }
                if endpoint.shape != WormholeShape::Mesh {
                    continue;
                }
                let path = endpoint
                    .mesh_path
                    .as_deref()
                    .filter(|path| !path.is_empty())
                    .ok_or_else(|| {
                        format!(
                        "GPU wormhole '{}' on emitter '{}' endpoint {name} has no OBJ asset path",
                        pair.id, emitter.name
                    )
                    })?;
                let mesh = meshes.get(path).ok_or_else(|| {
                    format!(
                        "GPU wormhole '{}' on emitter '{}' endpoint {name} references missing OBJ asset '{path}'",
                        pair.id, emitter.name
                    )
                })?;
                if mesh.vertices().iter().any(|vertex| !vertex.is_finite())
                    || !mesh.triangles().iter().any(|triangle| {
                        let [a, b, c] = triangle.map(|index| mesh.vertices()[index]);
                        (b - a).cross(c - a).length_squared() > 0.0
                    })
                {
                    return Err(format!(
                        "GPU wormhole '{}' on emitter '{}' endpoint {name} OBJ asset '{path}' has invalid vertices or no non-degenerate triangles",
                        pair.id, emitter.name
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Cumulative successful crossings, bidirectional pairs and rate-limit deaths.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GpuWormholeStats {
    pub a_to_b: u64,
    pub b_to_a: u64,
    pub paired: u64,
    pub destroyed: u64,
}

#[derive(Default)]
struct WormholeAccounting {
    fraction: f64,
    stats: GpuWormholeStats,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct WormholeEndpointGpu {
    world: [f32; 16],
    inverse: [f32; 16],
    radius: f32,
    triangle_offset: u32,
    triangle_count: u32,
    shape: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct WormholePairGpu {
    a: WormholeEndpointGpu,
    b: WormholeEndpointGpu,
    emitter: u32,
    direction: u32,
    block: u32,
    budget: u32,
    velocity: u32,
    decay_mode: u32,
    decay: f32,
    restitution: f32,
    max_collisions: u32,
    padding: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct WormholeTriangleGpu {
    a: [f32; 4],
    b: [f32; 4],
    c: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct WormholeStateGpu {
    count_a: u32,
    count_b: u32,
    a_to_b: u32,
    b_to_a: u32,
    paired: u32,
    destroyed: u32,
    padding: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuParticle {
    position_age: [f32; 4],
    velocity_life: [f32; 4],
    color: [f32; 4],
    size_alive_emitter: [f32; 4],
    // The fourth lane stores the particle's 24-bit random seed as an exact float.
    gravity_drag: [f32; 4],
    collision: [f32; 4],
    previous_position: [f32; 3],
    collision_count: u32,
}

impl GpuParticle {
    fn from_particle(particle: &Particle, effect: &EffectAsset) -> Self {
        let mut gravity = 0.0;
        let mut drag = 0.0;
        let mut turbulence = 0.0;
        let mut collision_plane = f32::NEG_INFINITY;
        let mut restitution = 0.35;
        let mut has_collision = false;
        if let Some(emitter) = effect.emitters.get(particle.emitter_index) {
            if emitter.track == EmitterTrack::Gpu {
                for module in emitter
                    .modules
                    .iter()
                    .filter(|module| module.enabled && module.stage == ModuleStage::ParticleUpdate)
                {
                    match module.id.as_str() {
                        "gravity" => {
                            gravity += module.parameters.get("amount").copied().unwrap_or(0.0);
                        }
                        "drag" => {
                            drag += module.parameters.get("amount").copied().unwrap_or(0.0);
                        }
                        "turbulence" => {
                            turbulence += module.parameters.get("strength").copied().unwrap_or(0.0);
                        }
                        "collision" => {
                            has_collision = true;
                            collision_plane = collision_plane
                                .max(module.parameters.get("plane_y").copied().unwrap_or(-1.8));
                            restitution = module
                                .parameters
                                .get("restitution")
                                .copied()
                                .unwrap_or(restitution);
                        }
                        _ => {}
                    }
                }
            }
        }

        Self {
            position_age: [
                particle.position.x,
                particle.position.y,
                particle.position.z,
                particle.age,
            ],
            velocity_life: [
                particle.velocity.x,
                particle.velocity.y,
                particle.velocity.z,
                particle.life,
            ],
            color: particle.color.to_array(),
            size_alive_emitter: [
                particle.size,
                if particle.alive { 1.0 } else { 0.0 },
                particle.emitter_index as f32,
                0.0,
            ],
            gravity_drag: [
                gravity,
                drag,
                turbulence,
                (particle.random_seed & 0x00ff_ffff) as f32,
            ],
            collision: [
                if has_collision {
                    collision_plane
                } else {
                    f32::NEG_INFINITY
                },
                restitution,
                if has_collision { 1.0 } else { 0.0 },
                0.0,
            ],
            previous_position: particle.position.to_array(),
            collision_count: particle.collision_count,
        }
    }

    fn into_particle(self) -> Particle {
        Particle {
            position: glam::Vec3::new(
                self.position_age[0],
                self.position_age[1],
                self.position_age[2],
            ),
            velocity: glam::Vec3::new(
                self.velocity_life[0],
                self.velocity_life[1],
                self.velocity_life[2],
            ),
            color: glam::Vec4::from_array(self.color),
            size: self.size_alive_emitter[0],
            age: self.position_age[3],
            life: self.velocity_life[3],
            alive: self.size_alive_emitter[1] > 0.5,
            emitter_index: self.size_alive_emitter[2] as usize,
            collision_count: self.collision_count,
            ribbon_group: 0,
            random_seed: self.gravity_drag[3] as u32,
        }
    }

    fn apply_life_visuals(mut self, effect: &EffectAsset) -> Particle {
        let Some(emitter) = effect.emitters.get(self.size_alive_emitter[2] as usize) else {
            return self.into_particle();
        };
        let mut color_curve = None;
        let mut color_gradient = None;
        let initial_color = emitter.initial_color;
        let initial_size = emitter.initial_size;
        let mut size_curve = None;
        let mut size_curve_is_absolute = false;
        for module in emitter
            .modules
            .iter()
            .filter(|module| module.enabled && module.stage == ModuleStage::ParticleUpdate)
        {
            match module.id.as_str() {
                "color_over_life" => {
                    color_curve = module.curve.as_deref();
                    color_gradient = module.color_gradient.as_deref();
                }
                "size_over_life" => {
                    size_curve = module.curve.as_deref();
                    size_curve_is_absolute = module.curve_is_absolute && module.curve.is_some();
                }
                _ => {}
            }
        }
        let t = (self.position_age[3] / self.velocity_life[3]).clamp(0.0, 1.0);
        let color = color_gradient
            .and_then(|id| effect.color_gradients.get(id))
            .map(|gradient| {
                let color = gradient.evaluate(t);
                if gradient.absolute_channels {
                    color
                } else {
                    std::array::from_fn(|channel| initial_color[channel] * color[channel])
                }
            })
            .unwrap_or_else(|| {
                let alpha = color_curve
                    .and_then(|id| effect.curves.get(id))
                    .map(|curve| curve.evaluate(t))
                    .unwrap_or(1.0 - t);
                [
                    initial_color[0],
                    initial_color[1] * ((0.35 * (1.0 - t) + 0.05) / 0.35),
                    initial_color[2] * (1.0 - t),
                    initial_color[3] * alpha,
                ]
            });
        let size_mix = size_curve
            .and_then(|id| effect.curves.get(id))
            .map(|curve| curve.evaluate(t))
            .unwrap_or(1.0 - t * 0.6);
        self.color = color;
        self.size_alive_emitter[0] = (if size_curve_is_absolute {
            size_mix
        } else {
            initial_size * size_mix
        })
        .max(0.001);
        self.into_particle()
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SimParams {
    dt: f32,
    particle_count: u32,
    emitter_count: u32,
    use_gpu_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuEmitterConfig {
    source: [f32; 4],
    source_extents: [f32; 4],
    direction_speed: [f32; 4],
    cone_life_emitter: [f32; 4],
    rate: f32,
    burst_count: u32,
    emitter_capacity: u32,
    is_active: u32,
    seed: [u32; 4],
    color: [f32; 4],
    initial_size: f32,
    force_offset: u32,
    force_count: u32,
    visual_offset: u32,
    max_collisions: u32,
    padding: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuForce {
    kind: u32,
    padding: [u32; 3],
    parameters_a: [f32; 4],
    parameters_b: [f32; 4],
    parameters_c: [f32; 4],
    parameters_d: [f32; 4],
    parameters_e: [f32; 4],
}

fn gpu_force_region(
    module: &particle_core::ModuleAsset,
    emitter: &str,
    scheduled: bool,
) -> Result<Option<(u32, [f32; 4], [f32; 4])>, String> {
    let Some(region) = module.force_region.as_ref() else {
        return Ok(Some((0, [0.0; 4], [0.0; 4])));
    };
    region
        .validate()
        .map_err(|reason| format!("invalid force region on emitter '{emitter}': {reason}"))?;
    let kind = match region.kind {
        ForceRegionKind::Global => 0,
        ForceRegionKind::Sphere => 1,
        ForceRegionKind::Box => 2,
        ForceRegionKind::Mesh if !scheduled => return Ok(None),
        ForceRegionKind::Mesh => {
            return Err(format!(
                "GPU force mesh region is not implemented for emitter '{emitter}'"
            ))
        }
    };
    Ok(Some((
        kind,
        [
            region.position[0],
            region.position[1],
            region.position[2],
            region.radius,
        ],
        [
            region.half_extents[0],
            region.half_extents[1],
            region.half_extents[2],
            0.0,
        ],
    )))
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuVisualSample {
    color: [f32; 4],
    size: f32,
    padding: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GpuBurstRecord {
    start: u32,
    count: u32,
    mode: u32,
    rays: u32,
    origin_radius: [f32; 4],
    direction_inner: [f32; 4],
    normal_angle: [f32; 4],
    align_velocity: u32,
    padding: [u32; 3],
}

fn build_burst_records(
    effect: &EffectAsset,
    schedules: &[GpuEmitterSchedule],
    events: Option<&[GpuBurstEvent]>,
    configs: &mut [GpuEmitterConfig],
) -> Result<Vec<GpuBurstRecord>, String> {
    let mut records = Vec::new();
    let mut by_emitter = vec![Vec::new(); effect.emitters.len()];
    let mut scheduled = vec![false; effect.emitters.len()];
    for schedule in schedules {
        scheduled[schedule.emitter_index] = true;
    }
    if let Some(events) = events {
        for event in events {
            let emitter = effect.emitters.get(event.emitter_index).ok_or_else(|| {
                format!(
                    "GPU burst event references missing emitter {}",
                    event.emitter_index
                )
            })?;
            if !scheduled[event.emitter_index]
                || !emitter
                    .modules
                    .get(event.module_index)
                    .is_some_and(|module| {
                        module.enabled
                            && module.id == "spawn_burst"
                            && module.stage == ModuleStage::EmitterUpdate
                    })
                || event.count == 0
            {
                return Err(format!(
                    "invalid GPU burst event for emitter '{}'",
                    emitter.name
                ));
            }
            by_emitter[event.emitter_index].push(event);
        }
    }
    for schedule in schedules {
        let emitter = &effect.emitters[schedule.emitter_index];
        let has_layout = emitter.modules.iter().any(|module| {
            module.enabled
                && module.id == "spawn_burst"
                && module
                    .parameters
                    .get("layout_mode")
                    .is_some_and(|mode| *mode != 0.0)
        });
        if !has_layout {
            continue;
        }
        events.ok_or_else(|| {
            format!(
                "GPU burst layouts on emitter '{}' require per-event schedules",
                emitter.name
            )
        })?;
        let offset = u32::try_from(records.len()).map_err(|_| "too many GPU burst events")?;
        let mut total = 0u32;
        for event in &by_emitter[schedule.emitter_index] {
            let module = &emitter.modules[event.module_index];
            let start = total;
            total = total
                .checked_add(event.count)
                .ok_or("GPU burst event count overflow")?;
            if start >= emitter.capacity {
                continue;
            }
            let mut record = GpuBurstRecord {
                start,
                count: event.count,
                ..GpuBurstRecord::zeroed()
            };
            if let Some(layout) = particle_core::BurstLayout::from_module(module, &emitter.name)
                .map_err(|error| error.to_string())?
            {
                record.mode = match layout.kind {
                    particle_core::BurstLayoutKind::Line => 1,
                    particle_core::BurstLayoutKind::Fan => 2,
                    particle_core::BurstLayoutKind::Arc => 3,
                    particle_core::BurstLayoutKind::Rays => 4,
                };
                record.rays = layout.rays;
                record.origin_radius = layout.origin.extend(layout.radius).to_array();
                record.direction_inner = layout.direction.extend(layout.inner_radius).to_array();
                record.normal_angle = layout
                    .normal
                    .extend(layout.angle_degrees.to_radians())
                    .to_array();
                record.align_velocity = u32::from(layout.align_velocity);
            }
            records.push(record);
        }
        if total != schedule.burst_count {
            return Err(format!(
                "GPU burst event count does not match schedule for emitter '{}'",
                emitter.name
            ));
        }
        let config = &mut configs[schedule.emitter_index];
        config.padding[1] = offset;
        config.padding[2] =
            u32::try_from(records.len()).map_err(|_| "too many GPU burst events")? - offset;
    }
    Ok(records)
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct EmitterState {
    fractional_spawn: f32,
    burst_fired: u32,
    spawn_counter: u32,
    rate_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SpawnPlan {
    count: u32,
    offset: u32,
    seed_start: u32,
    render_base: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ScheduleParams {
    dt: f32,
    emitter_count: u32,
    total_capacity: u32,
    padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct EmitParams {
    emitter_count: u32,
    capacity: u32,
    spawn_capacity: u32,
    dt: f32,
}

/// 视深分桶排序的相机参数（阶段 2 Sprite 透明排序首版）。
/// `view_z_row` 是相机 view 矩阵第 3 行：`view_z = dot(pos, row.xyz) + row.w`，
/// 右手系相机空间 -Z 朝前，视深 = `-view_z`。
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct SortViewParams {
    pub view_z_row: [f32; 4],
    pub znear: f32,
    pub zfar: f32,
    pub emitter_index: u32,
    pub render_base: u32,
    pub padding: u32,
    // WGSL uniform 布局把 vec4 之后的结构体尺寸对齐到 16 的倍数（48 字节）。
    pub padding2: [u32; 3],
}

/// 排序用的相机信息：引擎在 encode 时传入，模拟层据此重排 render 索引数组。
#[derive(Clone, Copy, Debug)]
pub struct SortCamera {
    /// view 矩阵第 3 行（z 行）。
    pub view_z_row: [f32; 4],
    pub znear: f32,
    pub zfar: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct DrawIndirectArgs {
    pub vertex_count: u32,
    pub instance_count: u32,
    pub first_vertex: u32,
    pub first_instance: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct SpritePreviewView {
    pub rect: [f32; 4],
    pub center: [f32; 2],
    pub scale: f32,
    pub view_right: [f32; 3],
    pub view_up: [f32; 3],
}

/// Fragment-stage fog/lighting parameters for a sprite renderer draw.
///
/// Mirrors the engine's `gpu_particle.wgsl::DrawParams` fog fields so the editor's
/// GPU preview renders the same L1/L2 fog effects as the engine. `Default` is a
/// perfect "legacy neutral" draw (no fog, no lighting, identity density/dissolve),
/// keeping old previews byte-identical.
#[derive(Clone, Copy, Debug)]
pub struct SpriteFogParams {
    /// x = FogMode index (0 none, 1 soft, 2 linear, 3 directional, 4 anisotropic,
    ///     5 ring, 6 height, 7 conical, 8 noise-carved); yz = fog_axis; w = fog_exponent.
    pub fog: [f32; 4],
    /// x = fog_aspect, y = fog_inner_radius, zw = uv_scroll (drives noise churn).
    pub fog2: [f32; 4],
    /// x = fog_bottom, y = fog_top, z = fog_feather, w = fog_cone_angle(deg).
    pub fog3: [f32; 4],
    /// x = fog_noise_scale, y = fog_noise_strength, z = time, w = fog_shadow_strength.
    pub fog4: [f32; 4],
    /// x = pulse_amplitude, y = pulse_frequency, z = pulse_speed, w = unused.
    pub anim: [f32; 4],
    /// xyz = light_dir (billboard local), w = light_strength (0 = off).
    pub light: [f32; 4],
    /// rgb = light_color, a = light_ambient.
    pub light_tint: [f32; 4],
    /// x = gobo_strength (0 = off), y = gobo_scale, zw = gobo_scroll.
    pub gobo: [f32; 4],
    /// x = fog_density, y = fog_overlap_suppression, z = dissolve_amount, w = dissolve_edge.
    pub density_dissolve: [f32; 4],
    /// Soft-mode falloff distance; forwarded to the shader's renderer.y slot.
    pub soft_distance: f32,
}

impl Default for SpriteFogParams {
    fn default() -> Self {
        Self {
            fog: [0.0; 4],
            fog2: [0.0; 4],
            fog3: [0.0; 4],
            fog4: [0.0; 4],
            anim: [0.0; 4],
            light: [0.0; 4],
            light_tint: [1.0, 1.0, 1.0, 1.0], // white light, ambient 1 → neutral
            gobo: [0.0; 4],
            // density = 1 (identity multiplier), suppression = 0, dissolve = 0.
            density_dissolve: [1.0, 0.0, 0.0, 0.0],
            soft_distance: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SpriteRendererDraw {
    pub emitter_index: u32,
    pub size_multiplier: f32,
    /// Material tint multiplied per channel with a clamped emissive intensity,
    /// matching the editor CPU preview color; the alpha channel is untouched.
    pub tint: [f32; 4],
    /// Fragment-stage fog/lighting parameters. Default = neutral (legacy look).
    pub fog: SpriteFogParams,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SpritePushConstants {
    screen: [f32; 4],
    center_scale: [f32; 4],
    view_right: [f32; 4],
    view_up: [f32; 4],
    renderer: [f32; 4],
    tint: [f32; 4],
    indices: [u32; 4],
    // Fragment-stage fog params appended; default-zero = legacy neutral.
    fog: [f32; 4],
    fog2: [f32; 4],
    fog3: [f32; 4],
    fog4: [f32; 4],
    anim: [f32; 4],
    light: [f32; 4],
    light_tint: [f32; 4],
    gobo: [f32; 4],
    density_dissolve: [f32; 4],
}

struct SpriteRenderPipeline {
    render_pass: vk::RenderPass,
    pipeline: vk::Pipeline,
    layout: vk::PipelineLayout,
    descriptor_layout: vk::DescriptorSetLayout,
    descriptor_pool: vk::DescriptorPool,
    descriptor_set: vk::DescriptorSet,
}

struct GpuTimestampQuery {
    pool: vk::QueryPool,
    valid_bits: u32,
    period_ns: f32,
    pending_count: Option<usize>,
    discard_pending: bool,
}

/// Converts timestamps from a queue with `timestamp_valid_bits` in 1..=64 to milliseconds.
pub fn timestamp_elapsed_ms(start: u64, end: u64, valid_bits: u32, period_ns: f32) -> f64 {
    assert!((1..=64).contains(&valid_bits));
    let mask = u64::MAX >> (64 - valid_bits);
    let ticks = end.wrapping_sub(start) & mask;
    ticks as f64 * f64::from(period_ns) / 1_000_000.0
}

struct VulkanBuffer {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    size: vk::DeviceSize,
}

impl VulkanBuffer {
    fn create(
        device: &ash::Device,
        memory_properties: &vk::PhysicalDeviceMemoryProperties,
        size: vk::DeviceSize,
        usage: vk::BufferUsageFlags,
    ) -> Result<Self, String> {
        let size = size.max(16);
        let create_info = vk::BufferCreateInfo::default()
            .size(size)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let buffer = unsafe { device.create_buffer(&create_info, None) }
            .map_err(|error| format!("Could not create Vulkan buffer: {error:?}"))?;
        let requirements = unsafe { device.get_buffer_memory_requirements(buffer) };
        let memory_type = (0..memory_properties.memory_type_count)
            .find(|index| {
                requirements.memory_type_bits & (1 << index) != 0
                    && memory_properties.memory_types[*index as usize]
                        .property_flags
                        .contains(
                            vk::MemoryPropertyFlags::HOST_VISIBLE
                                | vk::MemoryPropertyFlags::HOST_COHERENT,
                        )
            })
            .ok_or_else(|| {
                unsafe { device.destroy_buffer(buffer, None) };
                "No coherent host-visible Vulkan memory type is available".to_owned()
            })?;
        let allocate_info = vk::MemoryAllocateInfo::default()
            .allocation_size(requirements.size)
            .memory_type_index(memory_type);
        let memory = match unsafe { device.allocate_memory(&allocate_info, None) } {
            Ok(memory) => memory,
            Err(error) => {
                unsafe { device.destroy_buffer(buffer, None) };
                return Err(format!(
                    "Could not allocate Vulkan buffer memory: {error:?}"
                ));
            }
        };
        if let Err(error) = unsafe { device.bind_buffer_memory(buffer, memory, 0) } {
            unsafe {
                device.free_memory(memory, None);
                device.destroy_buffer(buffer, None);
            }
            return Err(format!("Could not bind Vulkan buffer memory: {error:?}"));
        }
        Ok(Self {
            buffer,
            memory,
            size,
        })
    }

    fn write_bytes(&self, device: &ash::Device, bytes: &[u8]) -> Result<(), String> {
        self.write_bytes_at(device, 0, bytes)
    }

    fn write_bytes_at(
        &self,
        device: &ash::Device,
        offset: u64,
        bytes: &[u8],
    ) -> Result<(), String> {
        if offset.saturating_add(bytes.len() as u64) > self.size {
            return Err(format!(
                "Vulkan buffer write at byte {offset} of {} bytes exceeds its {}-byte allocation",
                bytes.len(),
                self.size
            ));
        }
        if bytes.is_empty() {
            return Ok(());
        }
        let mapped =
            unsafe { device.map_memory(self.memory, 0, self.size, vk::MemoryMapFlags::empty()) }
                .map_err(|error| format!("Could not map Vulkan buffer for writing: {error:?}"))?;
        unsafe {
            ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                mapped.cast::<u8>().add(offset as usize),
                bytes.len(),
            );
            device.unmap_memory(self.memory);
        }
        Ok(())
    }

    fn read_bytes(&self, device: &ash::Device, byte_count: usize) -> Result<Vec<u8>, String> {
        if byte_count as u64 > self.size {
            return Err(format!(
                "Vulkan buffer read of {byte_count} bytes exceeds its {}-byte allocation",
                self.size
            ));
        }
        if byte_count == 0 {
            return Ok(Vec::new());
        }
        let mapped = unsafe {
            device.map_memory(
                self.memory,
                0,
                byte_count as u64,
                vk::MemoryMapFlags::empty(),
            )
        }
        .map_err(|error| format!("Could not map Vulkan buffer for reading: {error:?}"))?;
        let mut bytes = vec![0; byte_count];
        unsafe {
            ptr::copy_nonoverlapping(mapped.cast::<u8>(), bytes.as_mut_ptr(), byte_count);
            device.unmap_memory(self.memory);
        }
        Ok(bytes)
    }

    fn read_values<T: Pod + Zeroable>(
        &self,
        device: &ash::Device,
        count: usize,
    ) -> Result<Vec<T>, String> {
        let bytes = self.read_bytes(device, count.saturating_mul(std::mem::size_of::<T>()))?;
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut values = vec![T::zeroed(); count];
        bytemuck::cast_slice_mut(&mut values).copy_from_slice(&bytes);
        Ok(values)
    }

    fn destroy(&self, device: &ash::Device) {
        unsafe {
            device.destroy_buffer(self.buffer, None);
            device.free_memory(self.memory, None);
        }
    }
}

struct ManagedBuffer {
    device: ash::Device,
    inner: VulkanBuffer,
}

struct ManagedDescriptorPool {
    device: ash::Device,
    pool: vk::DescriptorPool,
}

impl Drop for ManagedDescriptorPool {
    fn drop(&mut self) {
        unsafe { self.device.destroy_descriptor_pool(self.pool, None) };
    }
}

impl ManagedBuffer {
    fn new(
        device: &ash::Device,
        memory: &vk::PhysicalDeviceMemoryProperties,
        size: usize,
        usage: vk::BufferUsageFlags,
    ) -> Result<Self, String> {
        Ok(Self {
            device: device.clone(),
            inner: VulkanBuffer::create(device, memory, size as u64, usage)?,
        })
    }
}

impl Drop for ManagedBuffer {
    fn drop(&mut self) {
        self.inner.destroy(&self.device);
    }
}

struct WormholeBuffers {
    segments: ManagedBuffer,
    pairs: ManagedBuffer,
    triangles: ManagedBuffer,
    candidates: ManagedBuffer,
    states: ManagedBuffer,
    params: ManagedBuffer,
    compact_params: ManagedBuffer,
    accounting: Vec<(String, f64)>,
}

#[derive(Clone)]
struct ComputePipeline {
    pipeline: vk::Pipeline,
    layout: vk::PipelineLayout,
    descriptor_layout: vk::DescriptorSetLayout,
    descriptor_types: Vec<vk::DescriptorType>,
}

struct WormholePipelines {
    device: ash::Device,
    dispatch: ComputePipeline,
    build: ComputePipeline,
    detect: ComputePipeline,
    count: ComputePipeline,
    apply: ComputePipeline,
    finish: ComputePipeline,
    clear: ComputePipeline,
}

impl WormholePipelines {
    fn new(device: &ash::Device) -> Result<Self, String> {
        let types = [
            vk::DescriptorType::STORAGE_BUFFER,
            vk::DescriptorType::STORAGE_BUFFER,
            vk::DescriptorType::STORAGE_BUFFER,
            vk::DescriptorType::STORAGE_BUFFER,
            vk::DescriptorType::UNIFORM_BUFFER,
        ];
        let mut extended_types = types.to_vec();
        extended_types.push(vk::DescriptorType::STORAGE_BUFFER);
        let bridge = include_str!("shaders/particle_wormhole_bridge.wgsl");
        let sources = [
            (bridge, "write_wormhole_dispatch", true),
            (bridge, "build_segments", true),
            (
                include_str!("shaders/particle_wormhole_detect.wgsl"),
                "detect_wormholes",
                true,
            ),
            (
                include_str!("shaders/particle_wormhole_apply.wgsl"),
                "count_pairs",
                false,
            ),
            (
                include_str!("shaders/particle_wormhole_apply.wgsl"),
                "apply_wormholes",
                false,
            ),
            (bridge, "apply_segments", true),
            (bridge, "clear_counts", true),
        ];
        let mut pipelines = Vec::new();
        for (source, entry, extended) in sources {
            let descriptor_types = if extended {
                &extended_types[..]
            } else {
                &types[..]
            };
            match create_compute_pipeline(device, source, entry, descriptor_types) {
                Ok(pipeline) => pipelines.push(pipeline),
                Err(error) => {
                    for pipeline in pipelines {
                        unsafe {
                            device.destroy_pipeline(pipeline.pipeline, None);
                            device.destroy_pipeline_layout(pipeline.layout, None);
                            device.destroy_descriptor_set_layout(pipeline.descriptor_layout, None);
                        }
                    }
                    return Err(error);
                }
            }
        }
        let mut pipelines = pipelines.into_iter();
        Ok(Self {
            device: device.clone(),
            dispatch: pipelines.next().unwrap(),
            build: pipelines.next().unwrap(),
            detect: pipelines.next().unwrap(),
            count: pipelines.next().unwrap(),
            apply: pipelines.next().unwrap(),
            finish: pipelines.next().unwrap(),
            clear: pipelines.next().unwrap(),
        })
    }
}

impl Drop for WormholePipelines {
    fn drop(&mut self) {
        for pipeline in [
            &self.dispatch,
            &self.build,
            &self.detect,
            &self.count,
            &self.apply,
            &self.finish,
            &self.clear,
        ] {
            unsafe {
                self.device.destroy_pipeline(pipeline.pipeline, None);
                self.device.destroy_pipeline_layout(pipeline.layout, None);
                self.device
                    .destroy_descriptor_set_layout(pipeline.descriptor_layout, None);
            }
        }
    }
}

struct ParticleBuffers {
    input: VulkanBuffer,
    updated: VulkanBuffer,
    compacted: VulkanBuffer,
    emitter_configs: VulkanBuffer,
    emitter_states: VulkanBuffer,
    spawn_plans: VulkanBuffer,
    params: VulkanBuffer,
    schedule_params: VulkanBuffer,
    emit_params: VulkanBuffer,
    alive_counts: VulkanBuffer,
    draw_args: VulkanBuffer,
    update_dispatch_args: VulkanBuffer,
    forces: VulkanBuffer,
    visual_samples: VulkanBuffer,
    empty_burst_records: VulkanBuffer,
}

impl ParticleBuffers {
    fn create(
        device: &ash::Device,
        memory_properties: &vk::PhysicalDeviceMemoryProperties,
        particle_capacity: usize,
        emitter_capacity: usize,
        force_capacity: usize,
    ) -> Result<Self, String> {
        let storage = vk::BufferUsageFlags::STORAGE_BUFFER
            | vk::BufferUsageFlags::TRANSFER_SRC
            | vk::BufferUsageFlags::TRANSFER_DST;
        let uniform = vk::BufferUsageFlags::UNIFORM_BUFFER
            | vk::BufferUsageFlags::TRANSFER_SRC
            | vk::BufferUsageFlags::TRANSFER_DST;
        let particle_bytes = (particle_capacity.max(1) * std::mem::size_of::<GpuParticle>()) as u64;
        let count_words = particle_capacity
            .saturating_add(emitter_capacity)
            .saturating_add(2)
            .max(4);
        let draw_args_bytes =
            (emitter_capacity.max(1) + 1) * std::mem::size_of::<DrawIndirectArgs>();

        Ok(Self {
            input: VulkanBuffer::create(device, memory_properties, particle_bytes, storage)?,
            updated: VulkanBuffer::create(device, memory_properties, particle_bytes, storage)?,
            compacted: VulkanBuffer::create(device, memory_properties, particle_bytes, storage)?,
            emitter_configs: VulkanBuffer::create(
                device,
                memory_properties,
                (emitter_capacity.max(1) * std::mem::size_of::<GpuEmitterConfig>()) as u64,
                storage,
            )?,
            emitter_states: VulkanBuffer::create(
                device,
                memory_properties,
                (emitter_capacity.max(1) * std::mem::size_of::<EmitterState>()) as u64,
                storage,
            )?,
            spawn_plans: VulkanBuffer::create(
                device,
                memory_properties,
                (emitter_capacity.max(1) * std::mem::size_of::<SpawnPlan>()) as u64,
                storage,
            )?,
            params: VulkanBuffer::create(
                device,
                memory_properties,
                std::mem::size_of::<SimParams>() as u64,
                uniform,
            )?,
            schedule_params: VulkanBuffer::create(
                device,
                memory_properties,
                std::mem::size_of::<ScheduleParams>() as u64,
                uniform,
            )?,
            emit_params: VulkanBuffer::create(
                device,
                memory_properties,
                std::mem::size_of::<EmitParams>() as u64,
                uniform,
            )?,
            alive_counts: VulkanBuffer::create(
                device,
                memory_properties,
                (count_words * std::mem::size_of::<u32>()) as u64,
                storage,
            )?,
            draw_args: VulkanBuffer::create(
                device,
                memory_properties,
                draw_args_bytes as u64,
                storage | vk::BufferUsageFlags::INDIRECT_BUFFER,
            )?,
            update_dispatch_args: VulkanBuffer::create(
                device,
                memory_properties,
                std::mem::size_of::<vk::DispatchIndirectCommand>() as u64,
                storage | vk::BufferUsageFlags::INDIRECT_BUFFER,
            )?,
            forces: VulkanBuffer::create(
                device,
                memory_properties,
                (force_capacity.max(1) * std::mem::size_of::<GpuForce>()) as u64,
                storage,
            )?,
            visual_samples: VulkanBuffer::create(
                device,
                memory_properties,
                (emitter_capacity.max(1)
                    * VISUAL_SAMPLE_COUNT
                    * std::mem::size_of::<GpuVisualSample>()) as u64,
                storage,
            )?,
            empty_burst_records: VulkanBuffer::create(
                device,
                memory_properties,
                std::mem::size_of::<GpuBurstRecord>() as u64,
                storage,
            )?,
        })
    }

    fn destroy(&self, device: &ash::Device) {
        self.input.destroy(device);
        self.updated.destroy(device);
        self.compacted.destroy(device);
        self.emitter_configs.destroy(device);
        self.emitter_states.destroy(device);
        self.spawn_plans.destroy(device);
        self.params.destroy(device);
        self.schedule_params.destroy(device);
        self.emit_params.destroy(device);
        self.alive_counts.destroy(device);
        self.draw_args.destroy(device);
        self.update_dispatch_args.destroy(device);
        self.forces.destroy(device);
        self.visual_samples.destroy(device);
        self.empty_burst_records.destroy(device);
    }
}

pub struct GpuParticleSimulator {
    _entry: Option<Entry>,
    instance: Option<ash::Instance>,
    device: ash::Device,
    owns_device: bool,
    queue: vk::Queue,
    command_pool: vk::CommandPool,
    memory_properties: vk::PhysicalDeviceMemoryProperties,
    max_storage_buffer_range: u64,
    update_pipeline: ComputePipeline,
    schedule_pipeline: ComputePipeline,
    emit_pipeline: ComputePipeline,
    compact_pipeline: ComputePipeline,
    finalize_pipeline: ComputePipeline,
    wormhole_pipelines: Option<WormholePipelines>,
    buffers: ParticleBuffers,
    capacity: usize,
    emitter_capacity: usize,
    force_capacity: usize,
    emitter_count: usize,
    adapter_name: String,
    last_draw_args: DrawIndirectArgs,
    last_spawn_count: usize,
    emitter_state_cache: Vec<EmitterState>,
    resident_initialized: bool,
    resident_topology: Vec<(String, u32, EmitterTrack)>,
    sprite_pipeline: Option<SpriteRenderPipeline>,
    timestamp_query: Option<GpuTimestampQuery>,
    last_gpu_simulation_ms: Option<f64>,
    gpu_stage_profiling_enabled: bool,
    last_gpu_stage_times_ms: Option<[f64; GPU_STAGE_COUNT]>,
    wormhole_meshes: HashMap<String, ObjMesh>,
    wormhole_accounting: HashMap<String, WormholeAccounting>,
}

impl GpuParticleSimulator {
    pub fn new_vulkan() -> Result<Self, String> {
        let entry = unsafe { Entry::load() }
            .map_err(|error| format!("Could not load Vulkan loader: {error}"))?;
        let app_name = CString::new("particle-runtime").expect("static string");
        let app_info = vk::ApplicationInfo::default()
            .application_name(&app_name)
            .engine_name(&app_name)
            .api_version(vk::API_VERSION_1_1);
        let instance_info = vk::InstanceCreateInfo::default().application_info(&app_info);
        let instance = unsafe { entry.create_instance(&instance_info, None) }
            .map_err(|error| format!("Could not create Vulkan instance: {error:?}"))?;
        let physical_devices = unsafe { instance.enumerate_physical_devices() }
            .map_err(|error| format!("Could not enumerate Vulkan devices: {error:?}"))?;
        if physical_devices.is_empty() {
            unsafe { instance.destroy_instance(None) };
            return Err("No Vulkan physical device is available".to_owned());
        }

        let mut selected = None;
        for physical_device in physical_devices {
            let properties = unsafe { instance.get_physical_device_properties(physical_device) };
            if properties.limits.max_per_stage_descriptor_storage_buffers < 8
                || properties.limits.max_descriptor_set_storage_buffers < 8
            {
                continue;
            }
            let queue_families =
                unsafe { instance.get_physical_device_queue_family_properties(physical_device) };
            if let Some((queue_family_index, _)) =
                queue_families.iter().enumerate().find(|(_, family)| {
                    family
                        .queue_flags
                        .contains(vk::QueueFlags::COMPUTE | vk::QueueFlags::GRAPHICS)
                })
            {
                let score = match properties.device_type {
                    vk::PhysicalDeviceType::DISCRETE_GPU => 3,
                    vk::PhysicalDeviceType::INTEGRATED_GPU => 2,
                    vk::PhysicalDeviceType::CPU => 1,
                    _ => 0,
                };
                if selected
                    .as_ref()
                    .is_none_or(|(best_score, _, _, _)| score > *best_score)
                {
                    let name = unsafe {
                        CStr::from_ptr(properties.device_name.as_ptr())
                            .to_string_lossy()
                            .into_owned()
                    };
                    selected = Some((score, physical_device, queue_family_index as u32, name));
                }
            }
        }
        let Some((_, physical_device, queue_family_index, adapter_name)) = selected else {
            unsafe { instance.destroy_instance(None) };
            return Err(
                "No Vulkan compute queue with eight storage-buffer bindings is available"
                    .to_owned(),
            );
        };
        let priorities = [1.0_f32];
        let queue_info = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(queue_family_index)
            .queue_priorities(&priorities)];
        let device_info = vk::DeviceCreateInfo::default().queue_create_infos(&queue_info);
        let device = match unsafe { instance.create_device(physical_device, &device_info, None) } {
            Ok(device) => device,
            Err(error) => {
                unsafe { instance.destroy_instance(None) };
                return Err(format!("Could not create Vulkan device: {error:?}"));
            }
        };
        let queue = unsafe { device.get_device_queue(queue_family_index, 0) };
        let memory_properties =
            unsafe { instance.get_physical_device_memory_properties(physical_device) };
        let properties = unsafe { instance.get_physical_device_properties(physical_device) };
        if properties.limits.max_per_stage_descriptor_storage_buffers < 8
            || properties.limits.max_descriptor_set_storage_buffers < 8
        {
            return Err(
                "Vulkan particle compute requires eight storage-buffer bindings".to_owned(),
            );
        }
        let queue_families =
            unsafe { instance.get_physical_device_queue_family_properties(physical_device) };
        let timestamp_bits = queue_families[queue_family_index as usize].timestamp_valid_bits;
        Self::from_device(
            Some((entry, instance)),
            device,
            queue,
            queue_family_index,
            memory_properties,
            properties.limits.max_storage_buffer_range as u64,
            adapter_name,
            true,
            timestamp_bits,
            properties.limits.timestamp_period,
        )
    }

    pub fn new_vulkan_on_device(
        instance: &ash::Instance,
        physical_device: vk::PhysicalDevice,
        device: ash::Device,
        queue: vk::Queue,
        queue_family_index: u32,
    ) -> Result<Self, String> {
        let properties = unsafe { instance.get_physical_device_properties(physical_device) };
        let adapter_name = unsafe {
            CStr::from_ptr(properties.device_name.as_ptr())
                .to_string_lossy()
                .into_owned()
        };
        let memory_properties =
            unsafe { instance.get_physical_device_memory_properties(physical_device) };
        let queue_families =
            unsafe { instance.get_physical_device_queue_family_properties(physical_device) };
        let timestamp_bits = queue_families
            .get(queue_family_index as usize)
            .ok_or_else(|| format!("Invalid Vulkan queue family index: {queue_family_index}"))?
            .timestamp_valid_bits;
        Self::from_device(
            None,
            device,
            queue,
            queue_family_index,
            memory_properties,
            properties.limits.max_storage_buffer_range as u64,
            adapter_name,
            false,
            timestamp_bits,
            properties.limits.timestamp_period,
        )
    }

    fn from_device(
        owner: Option<(Entry, ash::Instance)>,
        device: ash::Device,
        queue: vk::Queue,
        queue_family_index: u32,
        memory_properties: vk::PhysicalDeviceMemoryProperties,
        max_storage_buffer_range: u64,
        adapter_name: String,
        owns_device: bool,
        timestamp_bits: u32,
        timestamp_period_ns: f32,
    ) -> Result<Self, String> {
        let pool_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(queue_family_index)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        let command_pool = match unsafe { device.create_command_pool(&pool_info, None) } {
            Ok(pool) => pool,
            Err(error) => {
                if owns_device {
                    unsafe {
                        device.destroy_device(None);
                    }
                }
                return Err(format!("Could not create Vulkan command pool: {error:?}"));
            }
        };
        let update_pipeline = create_compute_pipeline(
            &device,
            include_str!("shaders/particle_update.wgsl"),
            "update_particles",
            &[
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::UNIFORM_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
            ],
        )?;
        let schedule_pipeline = create_compute_pipeline(
            &device,
            include_str!("shaders/particle_schedule.wgsl"),
            "schedule_emission",
            &[
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::UNIFORM_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
            ],
        )?;
        let emit_pipeline = create_compute_pipeline(
            &device,
            include_str!("shaders/particle_emit.wgsl"),
            "emit_particles",
            &[
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::UNIFORM_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
            ],
        )?;
        let compact_pipeline = create_compute_pipeline(
            &device,
            include_str!("shaders/particle_compact.wgsl"),
            "compact_particles",
            &[
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::UNIFORM_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
            ],
        )?;
        let finalize_pipeline = create_compute_pipeline(
            &device,
            include_str!("shaders/particle_indirect_args.wgsl"),
            "write_draw_args",
            &[
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::UNIFORM_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
            ],
        )?;
        let buffers = ParticleBuffers::create(&device, &memory_properties, 1, 1, 1)?;
        let (entry, instance) = owner
            .map(|(entry, instance)| (Some(entry), Some(instance)))
            .unwrap_or((None, None));
        let mut simulator = Self {
            _entry: entry,
            instance,
            device,
            owns_device,
            queue,
            command_pool,
            memory_properties,
            max_storage_buffer_range,
            update_pipeline,
            schedule_pipeline,
            emit_pipeline,
            compact_pipeline,
            finalize_pipeline,
            wormhole_pipelines: None,
            buffers,
            capacity: 1,
            emitter_capacity: 1,
            force_capacity: 1,
            emitter_count: 0,
            adapter_name,
            last_draw_args: DrawIndirectArgs::default(),
            last_spawn_count: 0,
            emitter_state_cache: vec![EmitterState::zeroed()],
            resident_initialized: false,
            resident_topology: Vec::new(),
            sprite_pipeline: None,
            timestamp_query: None,
            last_gpu_simulation_ms: None,
            gpu_stage_profiling_enabled: false,
            last_gpu_stage_times_ms: None,
            wormhole_meshes: HashMap::new(),
            wormhole_accounting: HashMap::new(),
        };
        if timestamp_bits > 0 {
            let query_info = vk::QueryPoolCreateInfo::default()
                .query_type(vk::QueryType::TIMESTAMP)
                .query_count(GPU_STAGE_TIMESTAMP_COUNT as u32);
            let pool = unsafe { simulator.device.create_query_pool(&query_info, None) }.map_err(
                |error| format!("Could not create Vulkan timestamp query pool: {error:?}"),
            )?;
            simulator.timestamp_query = Some(GpuTimestampQuery {
                pool,
                valid_bits: timestamp_bits,
                period_ns: timestamp_period_ns,
                pending_count: None,
                discard_pending: false,
            });
        }
        Ok(simulator)
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// Replaces OBJ assets keyed by the exact asset paths in wormhole endpoints.
    /// Active mesh endpoints with missing or invalid assets cause simulation to fail.
    pub fn set_wormhole_meshes(&mut self, meshes: HashMap<String, ObjMesh>) {
        self.wormhole_meshes = meshes;
    }

    /// Returns cumulative accepted A→B/B→A, paired and destroyed counts by pair id.
    /// Values persist while pairs are disabled and are cleared by `reset`.
    /// GPU compaction and atomic ranking may reorder particles, so quota winners
    /// and random seeds can differ from CPU particle-index order.
    pub fn wormhole_stats(&self) -> HashMap<String, GpuWormholeStats> {
        self.wormhole_accounting
            .iter()
            .map(|(id, state)| (id.clone(), state.stats))
            .collect()
    }

    fn prepare_wormholes(
        &self,
        effect: &EffectAsset,
        schedules: &[GpuEmitterSchedule],
        dt: f32,
    ) -> Result<Option<WormholeBuffers>, String> {
        let mut pairs = Vec::new();
        let mut triangles = Vec::new();
        let mut accounting = Vec::new();
        let mut ids = std::collections::HashSet::new();
        let endpoint = |asset: &WormholeEndpoint,
                        triangles: &mut Vec<WormholeTriangleGpu>|
         -> Result<WormholeEndpointGpu, String> {
            let rotation =
                glam::Vec3::from_array(asset.rotation_degrees) * (std::f32::consts::PI / 180.0);
            let transform = glam::Mat4::from_scale_rotation_translation(
                glam::Vec3::from_array(asset.scale),
                glam::Quat::from_euler(glam::EulerRot::XYZ, rotation.x, rotation.y, rotation.z),
                glam::Vec3::from_array(asset.position),
            );
            let start = u32::try_from(triangles.len())
                .map_err(|_| "Too many GPU wormhole mesh triangles".to_owned())?;
            if asset.shape == WormholeShape::Mesh {
                let path = asset
                    .mesh_path
                    .as_deref()
                    .ok_or("Missing wormhole mesh path")?;
                let mesh = self
                    .wormhole_meshes
                    .get(path)
                    .ok_or_else(|| format!("Missing wormhole OBJ asset '{path}'"))?;
                for indices in mesh.triangles() {
                    let [a, b, c] =
                        indices.map(|index| mesh.vertices()[index].extend(0.0).to_array());
                    triangles.push(WormholeTriangleGpu { a, b, c });
                }
            }
            let end = u32::try_from(triangles.len())
                .map_err(|_| "Too many GPU wormhole mesh triangles".to_owned())?;
            Ok(WormholeEndpointGpu {
                world: transform.to_cols_array(),
                inverse: transform.inverse().to_cols_array(),
                radius: asset.radius,
                triangle_offset: start,
                triangle_count: end - start,
                shape: u32::from(asset.shape == WormholeShape::Mesh),
            })
        };
        for (emitter_index, emitter) in effect.emitters.iter().enumerate() {
            if emitter.track != EmitterTrack::Gpu
                || !emitter.wormholes.iter().any(|pair| pair.enabled)
                || !schedules
                    .iter()
                    .any(|schedule| schedule.emitter_index == emitter_index)
            {
                continue;
            }
            for pair in emitter.wormholes.iter().filter(|pair| pair.enabled) {
                if !ids.insert(pair.id.clone()) {
                    return Err(format!("Duplicate active GPU wormhole id '{}'", pair.id));
                }
                let previous = self
                    .wormhole_accounting
                    .get(&pair.id)
                    .map_or(0.0, |state| state.fraction);
                // Quotas use CPU-equivalent f64 arithmetic; particle decisions remain on GPU.
                let accumulated = if pair.direction == WormholeDirection::Block {
                    previous
                } else {
                    previous + f64::from(pair.rate) * f64::from(dt)
                };
                let whole = accumulated.floor();
                let fraction = if pair.direction == WormholeDirection::Block {
                    previous
                } else {
                    accumulated - whole
                };
                let budget = whole.min(self.capacity as f64) as u32;
                let a = endpoint(&pair.a, &mut triangles)?;
                let b = endpoint(&pair.b, &mut triangles)?;
                pairs.push(WormholePairGpu {
                    a,
                    b,
                    emitter: emitter_index as u32,
                    direction: match pair.direction {
                        WormholeDirection::AToB => 0,
                        WormholeDirection::BToA => 1,
                        WormholeDirection::Both => 2,
                        WormholeDirection::Block => 3,
                    },
                    block: u32::from(pair.block == WormholeBlock::Reflect),
                    budget,
                    velocity: u32::from(pair.velocity == WormholeVelocity::Random),
                    decay_mode: match pair.decay_mode {
                        WormholeDecay::Proportional => 0,
                        WormholeDecay::Fixed => 1,
                        WormholeDecay::SpeedDependent => 2,
                    },
                    decay: pair.decay,
                    restitution: pair.restitution,
                    max_collisions: emitter.max_collisions,
                    padding: [0; 3],
                });
                accounting.push((pair.id.clone(), fraction));
            }
        }
        if pairs.is_empty() {
            return Ok(None);
        }
        if pairs.len() > 65_535 {
            return Err("Too many active GPU wormhole pairs for one Vulkan dispatch".to_owned());
        }
        let sizes = [
            ("segments", self.capacity.saturating_mul(64)),
            (
                "pairs",
                pairs
                    .len()
                    .saturating_mul(std::mem::size_of::<WormholePairGpu>()),
            ),
            (
                "triangles",
                triangles
                    .len()
                    .max(1)
                    .saturating_mul(std::mem::size_of::<WormholeTriangleGpu>()),
            ),
            ("candidates", self.capacity.saturating_mul(32)),
            (
                "states",
                pairs
                    .len()
                    .saturating_mul(std::mem::size_of::<WormholeStateGpu>()),
            ),
        ];
        for (name, size) in sizes {
            if size as u64 > self.max_storage_buffer_range {
                return Err(format!(
                    "GPU wormhole {name} buffer exceeds Vulkan storage-buffer limit"
                ));
            }
        }
        let storage = vk::BufferUsageFlags::STORAGE_BUFFER;
        let uniform = vk::BufferUsageFlags::UNIFORM_BUFFER;
        let alloc =
            |size, usage| ManagedBuffer::new(&self.device, &self.memory_properties, size, usage);
        let buffers = WormholeBuffers {
            segments: alloc(self.capacity * 64, storage)?,
            pairs: alloc(
                pairs.len() * std::mem::size_of::<WormholePairGpu>(),
                storage,
            )?,
            triangles: alloc(
                triangles.len().max(1) * std::mem::size_of::<WormholeTriangleGpu>(),
                storage,
            )?,
            candidates: alloc(self.capacity * 32, storage)?,
            states: alloc(
                pairs.len() * std::mem::size_of::<WormholeStateGpu>(),
                storage,
            )?,
            params: alloc(32, uniform)?,
            compact_params: alloc(std::mem::size_of::<SimParams>(), uniform)?,
            accounting,
        };
        buffers
            .pairs
            .inner
            .write_bytes(&self.device, bytemuck::cast_slice(&pairs))?;
        buffers
            .triangles
            .inner
            .write_bytes(&self.device, bytemuck::cast_slice(&triangles))?;
        buffers.states.inner.write_bytes(
            &self.device,
            bytemuck::cast_slice(&vec![WormholeStateGpu::zeroed(); pairs.len()]),
        )?;
        buffers.params.inner.write_bytes(
            &self.device,
            bytemuck::cast_slice(&[
                self.capacity as u32,
                pairs.len() as u32,
                effect.seed as u32,
                dt.to_bits(),
                effect.emitters.len() as u32,
                0,
                0,
                0,
            ]),
        )?;
        buffers.compact_params.inner.write_bytes(
            &self.device,
            bytemuck::bytes_of(&SimParams {
                dt,
                particle_count: self.capacity as u32,
                emitter_count: effect.emitters.len() as u32,
                use_gpu_count: 0,
            }),
        )?;
        Ok(Some(buffers))
    }

    pub fn last_draw_args(&self) -> DrawIndirectArgs {
        self.last_draw_args
    }

    pub fn last_spawn_count(&self) -> usize {
        self.last_spawn_count
    }

    pub fn supports_gpu_timestamps(&self) -> bool {
        self.timestamp_query.is_some()
    }

    pub fn last_gpu_simulation_ms(&self) -> Option<f64> {
        self.last_gpu_simulation_ms
    }

    pub fn gpu_stage_profiling_enabled(&self) -> bool {
        self.gpu_stage_profiling_enabled
    }

    pub fn set_gpu_stage_profiling_enabled(&mut self, enabled: bool) {
        self.gpu_stage_profiling_enabled = enabled;
        self.last_gpu_stage_times_ms = None;
        if let Some(query) = &mut self.timestamp_query {
            query.discard_pending = query.pending_count.is_some();
        }
    }

    pub fn last_gpu_stage_times_ms(&self) -> Option<[f64; GPU_STAGE_COUNT]> {
        self.last_gpu_stage_times_ms
    }

    pub fn poll_gpu_timings(&mut self) -> Result<(), String> {
        self.poll_gpu_timing_sample().map(|_| ())
    }

    /// Consumes a completed sample once. Pending, unavailable, or discarded queries return `None`.
    /// Calling `poll_gpu_timings` or simulating also consumes any completed query.
    pub fn poll_gpu_timing_sample(
        &mut self,
    ) -> Result<Option<(f64, Option<[f64; GPU_STAGE_COUNT]>)>, String> {
        let Some(query) = &mut self.timestamp_query else {
            return Ok(None);
        };
        let Some(count) = query.pending_count else {
            return Ok(None);
        };
        let mut timestamps = [0_u64; GPU_STAGE_TIMESTAMP_COUNT];
        match unsafe {
            self.device.get_query_pool_results(
                query.pool,
                0,
                &mut timestamps[..count],
                vk::QueryResultFlags::TYPE_64,
            )
        } {
            Ok(()) => {}
            Err(vk::Result::NOT_READY) => return Ok(None),
            Err(error) => {
                return Err(format!(
                    "Could not read Vulkan simulation timestamps: {error:?}"
                ));
            }
        }
        query.pending_count = None;
        if query.discard_pending {
            query.discard_pending = false;
            return Ok(None);
        }
        let total_ms = timestamp_elapsed_ms(
            timestamps[0],
            timestamps[count - 1],
            query.valid_bits,
            query.period_ns,
        );
        self.last_gpu_simulation_ms = Some(total_ms);
        self.last_gpu_stage_times_ms = if count == GPU_STAGE_TIMESTAMP_COUNT {
            Some(std::array::from_fn(|index| {
                timestamp_elapsed_ms(
                    timestamps[index],
                    timestamps[index + 1],
                    query.valid_bits,
                    query.period_ns,
                )
            }))
        } else {
            None
        };
        Ok(Some((total_ms, self.last_gpu_stage_times_ms)))
    }

    pub fn record_sprite_draws(
        &mut self,
        command_buffer: vk::CommandBuffer,
        render_pass: vk::RenderPass,
        framebuffer_extent: vk::Extent2D,
        pixels_per_point: f32,
        view: SpritePreviewView,
        draws: &[SpriteRendererDraw],
    ) -> Result<(), String> {
        if !self.resident_initialized || draws.is_empty() {
            return Ok(());
        }
        self.ensure_sprite_pipeline(render_pass)?;
        let pipeline = self
            .sprite_pipeline
            .as_ref()
            .expect("sprite pipeline was initialized");
        let buffers = [
            &self.buffers.compacted,
            &self.buffers.alive_counts,
            &self.buffers.spawn_plans,
        ];
        let infos: Vec<_> = buffers
            .iter()
            .map(|buffer| {
                vk::DescriptorBufferInfo::default()
                    .buffer(buffer.buffer)
                    .offset(0)
                    .range(buffer.size)
            })
            .collect();
        let writes: Vec<_> = infos
            .iter()
            .enumerate()
            .map(|(binding, info)| {
                vk::WriteDescriptorSet::default()
                    .dst_set(pipeline.descriptor_set)
                    .dst_binding(binding as u32)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(std::slice::from_ref(info))
            })
            .collect();
        unsafe { self.device.update_descriptor_sets(&writes, &[]) };

        let scale = pixels_per_point.max(f32::EPSILON);
        let x1 = (view.rect[0] * scale).floor().max(0.0) as u32;
        let y1 = (view.rect[1] * scale).floor().max(0.0) as u32;
        let x2 = ((view.rect[0] + view.rect[2]) * scale)
            .ceil()
            .min(framebuffer_extent.width as f32) as u32;
        let y2 = ((view.rect[1] + view.rect[3]) * scale)
            .ceil()
            .min(framebuffer_extent.height as f32) as u32;
        if x2 <= x1 || y2 <= y1 {
            return Ok(());
        }
        let scissor = vk::Rect2D {
            offset: vk::Offset2D {
                x: x1 as i32,
                y: y1 as i32,
            },
            extent: vk::Extent2D {
                width: x2 - x1,
                height: y2 - y1,
            },
        };
        let viewport = vk::Viewport {
            x: 0.0,
            y: 0.0,
            width: framebuffer_extent.width as f32,
            height: framebuffer_extent.height as f32,
            min_depth: 0.0,
            max_depth: 1.0,
        };
        unsafe {
            self.device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                pipeline.pipeline,
            );
            self.device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                pipeline.layout,
                0,
                &[pipeline.descriptor_set],
                &[],
            );
            self.device.cmd_set_viewport(command_buffer, 0, &[viewport]);
            self.device.cmd_set_scissor(command_buffer, 0, &[scissor]);
        }
        let center_x = view.center[0] * scale;
        let center_y = view.center[1] * scale;
        let max_radius = view.rect[2].min(view.rect[3]) * scale * 0.5;
        for draw in draws {
            if draw.emitter_index as usize >= self.emitter_count {
                continue;
            }
            let push = SpritePushConstants {
                screen: [
                    framebuffer_extent.width as f32,
                    framebuffer_extent.height as f32,
                    0.0,
                    0.0,
                ],
                center_scale: [center_x, center_y, view.scale * scale, max_radius.max(1.0)],
                view_right: [
                    view.view_right[0],
                    view.view_right[1],
                    view.view_right[2],
                    0.0,
                ],
                view_up: [view.view_up[0], view.view_up[1], view.view_up[2], 0.0],
                renderer: [
                    draw.size_multiplier,
                    draw.fog.soft_distance.max(0.01),
                    0.0,
                    0.0,
                ],
                tint: draw.tint,
                indices: [draw.emitter_index, (self.emitter_count + 2) as u32, 0, 0],
                fog: draw.fog.fog,
                fog2: draw.fog.fog2,
                fog3: draw.fog.fog3,
                fog4: draw.fog.fog4,
                anim: draw.fog.anim,
                light: draw.fog.light,
                light_tint: draw.fog.light_tint,
                gobo: draw.fog.gobo,
                density_dissolve: draw.fog.density_dissolve,
            };
            let args_offset =
                (draw.emitter_index as u64 + 1) * std::mem::size_of::<DrawIndirectArgs>() as u64;
            unsafe {
                self.device.cmd_push_constants(
                    command_buffer,
                    pipeline.layout,
                    vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                    0,
                    bytemuck::bytes_of(&push),
                );
                self.device.cmd_draw_indirect(
                    command_buffer,
                    self.buffers.draw_args.buffer,
                    args_offset,
                    1,
                    std::mem::size_of::<DrawIndirectArgs>() as u32,
                );
            }
        }
        Ok(())
    }

    fn ensure_sprite_pipeline(&mut self, render_pass: vk::RenderPass) -> Result<(), String> {
        if self
            .sprite_pipeline
            .as_ref()
            .is_some_and(|pipeline| pipeline.render_pass == render_pass)
        {
            return Ok(());
        }
        if let Some(pipeline) = self.sprite_pipeline.take() {
            unsafe {
                self.device.destroy_pipeline(pipeline.pipeline, None);
                self.device.destroy_pipeline_layout(pipeline.layout, None);
                self.device
                    .destroy_descriptor_pool(pipeline.descriptor_pool, None);
                self.device
                    .destroy_descriptor_set_layout(pipeline.descriptor_layout, None);
            }
        }
        self.sprite_pipeline = Some(create_sprite_render_pipeline(&self.device, render_pass)?);
        Ok(())
    }

    pub fn reset_emission_state(&mut self) {
        self.emitter_state_cache.fill(EmitterState::zeroed());
        let _ = self.buffers.emitter_states.write_bytes(
            &self.device,
            bytemuck::cast_slice(&self.emitter_state_cache),
        );
    }

    pub fn reset(&mut self) {
        self.wormhole_accounting.clear();
        self.reset_emission_state();
        self.last_draw_args = DrawIndirectArgs::default();
        self.last_spawn_count = 0;
        self.last_gpu_simulation_ms = None;
        self.last_gpu_stage_times_ms = None;
        if let Some(query) = &mut self.timestamp_query {
            query.discard_pending = query.pending_count.is_some();
        }
        self.resident_initialized = false;
        self.resident_topology.clear();
        let counts = vec![0_u32; self.capacity + self.emitter_capacity + 2];
        let args = vec![DrawIndirectArgs::default(); self.emitter_capacity + 1];
        let _ = self
            .buffers
            .alive_counts
            .write_bytes(&self.device, bytemuck::cast_slice(&counts));
        let _ = self
            .buffers
            .draw_args
            .write_bytes(&self.device, bytemuck::cast_slice(&args));
    }

    pub fn simulate(
        &mut self,
        particles: &[Particle],
        schedules: &[GpuEmitterSchedule],
        effect: &EffectAsset,
        dt: f32,
    ) -> Result<Vec<Particle>, String> {
        self.simulate_internal(particles, schedules, None, effect, dt, false)
    }

    /// Simulates with the per-update events produced by `CpuParticleWorld`.
    pub fn simulate_with_burst_events(
        &mut self,
        particles: &[Particle],
        schedules: &[GpuEmitterSchedule],
        events: &[GpuBurstEvent],
        effect: &EffectAsset,
        dt: f32,
    ) -> Result<Vec<Particle>, String> {
        self.simulate_internal(particles, schedules, Some(events), effect, dt, false)
    }

    pub fn simulate_resident(
        &mut self,
        schedules: &[GpuEmitterSchedule],
        effect: &EffectAsset,
        dt: f32,
    ) -> Result<(), String> {
        self.simulate_internal(&[], schedules, None, effect, dt, true)?;
        Ok(())
    }

    /// Simulates resident particles with the per-update events produced by `CpuParticleWorld`.
    pub fn simulate_resident_with_burst_events(
        &mut self,
        schedules: &[GpuEmitterSchedule],
        events: &[GpuBurstEvent],
        effect: &EffectAsset,
        dt: f32,
    ) -> Result<(), String> {
        self.simulate_internal(&[], schedules, Some(events), effect, dt, true)?;
        Ok(())
    }

    fn simulate_internal(
        &mut self,
        particles: &[Particle],
        schedules: &[GpuEmitterSchedule],
        events: Option<&[GpuBurstEvent]>,
        effect: &EffectAsset,
        dt: f32,
        resident: bool,
    ) -> Result<Vec<Particle>, String> {
        if !dt.is_finite() || dt < 0.0 {
            return Err(format!("Invalid GPU simulation delta time: {dt}"));
        }
        if let Some(emitter) = effect.emitters.iter().find(|emitter| {
            emitter
                .spline
                .as_ref()
                .is_some_and(|settings| settings.enabled)
        }) {
            return Err(format!(
                "spline on emitter '{}' is editor-preview only",
                emitter.name
            ));
        }
        if let Some(emitter) = effect.emitters.iter().find(|emitter| {
            emitter
                .mesh_reconstruction
                .as_ref()
                .is_some_and(|settings| settings.enabled)
        }) {
            return Err(format!(
                "mesh reconstruction on emitter '{}' is editor-preview only",
                emitter.name
            ));
        }
        if particles.iter().any(|particle| particle.ribbon_group != 0) {
            return Err("GPU particle bridge does not preserve ribbon groups".to_owned());
        }
        if let Some(emitter) = effect
            .emitters
            .iter()
            .enumerate()
            .find(|(index, emitter)| {
                emitter.track == EmitterTrack::Gpu
                    && emitter.obstacles.iter().any(|obstacle| obstacle.enabled)
                    && schedules
                        .iter()
                        .any(|schedule| schedule.emitter_index == *index)
            })
            .map(|(_, emitter)| emitter)
        {
            return Err(format!(
                "GPU obstacle simulation is not implemented for emitter '{}'",
                emitter.name
            ));
        }
        if let Some(emitter) = effect
            .emitters
            .iter()
            .enumerate()
            .find(|(index, emitter)| {
                emitter.track == EmitterTrack::Gpu
                    && emitter.max_frame_contacts != particle_core::DEFAULT_MAX_FRAME_CONTACTS
                    && emitter.max_frame_contacts != particle_core::UNLIMITED_FRAME_CONTACTS
                    && schedules
                        .iter()
                        .any(|schedule| schedule.emitter_index == *index)
            })
            .map(|(_, emitter)| emitter)
        {
            return Err(format!(
                "GPU custom frame contact limits are not implemented for emitter '{}'",
                emitter.name
            ));
        }
        validate_gpu_wormholes(effect, &self.wormhole_meshes, schedules)?;
        self.poll_gpu_timings()?;
        let (mut emitter_configs, force_configs) = Self::build_emitter_configs(schedules, effect)?;
        let burst_records = build_burst_records(effect, schedules, events, &mut emitter_configs)?;
        let burst_bytes = burst_records
            .len()
            .max(1)
            .checked_mul(std::mem::size_of::<GpuBurstRecord>())
            .ok_or("GPU burst record buffer size overflow")?;
        if burst_bytes as u64 > self.max_storage_buffer_range {
            return Err("GPU burst record buffer exceeds Vulkan storage-buffer limit".to_owned());
        }
        let burst_buffer = if burst_records.is_empty() {
            None
        } else {
            let buffer = ManagedBuffer::new(
                &self.device,
                &self.memory_properties,
                burst_bytes,
                vk::BufferUsageFlags::STORAGE_BUFFER,
            )?;
            buffer
                .inner
                .write_bytes(&self.device, bytemuck::cast_slice(&burst_records))?;
            Some(buffer)
        };
        let visual_samples = Self::build_visual_samples(effect);
        let configured_capacity = emitter_configs.iter().fold(0_usize, |capacity, config| {
            capacity.saturating_add(config.emitter_capacity as usize)
        });
        self.ensure_capacities(
            emitter_configs.len().max(1),
            configured_capacity.max(particles.len()),
            force_configs.len().max(1),
        )?;
        let wormhole_buffers = self.prepare_wormholes(effect, schedules, dt)?;
        if wormhole_buffers.is_some() && self.wormhole_pipelines.is_none() {
            self.wormhole_pipelines = Some(WormholePipelines::new(&self.device)?);
        }
        self.last_spawn_count = 0;
        if !resident {
            self.resident_initialized = false;
        }
        self.emitter_count = emitter_configs.len();

        let mut plans = vec![SpawnPlan::zeroed(); self.emitter_capacity];
        let mut render_base = 0u32;
        for (plan, config) in plans.iter_mut().zip(&emitter_configs) {
            plan.render_base = render_base;
            render_base = render_base.saturating_add(config.emitter_capacity);
        }
        let mut configs = vec![GpuEmitterConfig::zeroed(); self.emitter_capacity];
        configs[..emitter_configs.len()].copy_from_slice(&emitter_configs);
        let mut states = vec![EmitterState::zeroed(); self.emitter_capacity];
        let copy_state_count = self.emitter_state_cache.len().min(states.len());
        states[..copy_state_count].copy_from_slice(&self.emitter_state_cache[..copy_state_count]);

        let gpu_particles: Vec<_> = particles
            .iter()
            .map(|particle| GpuParticle::from_particle(particle, effect))
            .collect();
        let update_count = if resident {
            if self.resident_initialized {
                self.capacity
            } else {
                0
            }
        } else {
            gpu_particles.len()
        };
        let count_words = self.capacity + self.emitter_capacity + 2;

        if !resident {
            self.buffers
                .input
                .write_bytes(&self.device, bytemuck::cast_slice(&gpu_particles))?;
        }
        self.buffers
            .emitter_configs
            .write_bytes(&self.device, bytemuck::cast_slice(&configs))?;
        let mut forces = vec![GpuForce::zeroed(); self.force_capacity];
        forces[..force_configs.len()].copy_from_slice(&force_configs);
        self.buffers
            .forces
            .write_bytes(&self.device, bytemuck::cast_slice(&forces))?;
        let visual_capacity = self.emitter_capacity * VISUAL_SAMPLE_COUNT;
        let mut visuals = vec![GpuVisualSample::zeroed(); visual_capacity];
        visuals[..visual_samples.len()].copy_from_slice(&visual_samples);
        self.buffers
            .visual_samples
            .write_bytes(&self.device, bytemuck::cast_slice(&visuals))?;
        if !resident || !self.resident_initialized {
            self.buffers
                .emitter_states
                .write_bytes(&self.device, bytemuck::cast_slice(&states))?;
        }
        self.buffers
            .spawn_plans
            .write_bytes(&self.device, bytemuck::cast_slice(&plans))?;
        self.buffers.params.write_bytes(
            &self.device,
            bytemuck::bytes_of(&SimParams {
                dt,
                particle_count: if resident {
                    self.capacity.min(u32::MAX as usize) as u32
                } else {
                    update_count.min(u32::MAX as usize) as u32
                },
                emitter_count: emitter_configs.len() as u32,
                use_gpu_count: u32::from(resident),
            }),
        )?;
        self.buffers.schedule_params.write_bytes(
            &self.device,
            bytemuck::bytes_of(&ScheduleParams {
                dt,
                emitter_count: emitter_configs.len() as u32,
                total_capacity: self.capacity as u32,
                padding: 0,
            }),
        )?;
        self.buffers.emit_params.write_bytes(
            &self.device,
            bytemuck::bytes_of(&EmitParams {
                emitter_count: emitter_configs.len() as u32,
                capacity: self.capacity as u32,
                spawn_capacity: configured_capacity.min(u32::MAX as usize) as u32,
                dt,
            }),
        )?;
        if resident && self.resident_initialized {
            self.buffers.alive_counts.write_bytes_at(
                &self.device,
                std::mem::size_of::<u32>() as u64,
                bytemuck::cast_slice(&vec![0_u32; count_words - 1]),
            )?;
        } else {
            self.buffers.alive_counts.write_bytes(
                &self.device,
                bytemuck::cast_slice(&vec![0_u32; count_words]),
            )?;
        }
        if !resident {
            self.buffers.draw_args.write_bytes(
                &self.device,
                bytemuck::cast_slice(&vec![
                    DrawIndirectArgs::default();
                    self.emitter_capacity + 1
                ]),
            )?;
        }

        if resident && self.resident_initialized {
            std::mem::swap(&mut self.buffers.input, &mut self.buffers.compacted);
        }

        let owned_descriptor_pool = ManagedDescriptorPool {
            device: self.device.clone(),
            pool: self.create_descriptor_pool()?,
        };
        let descriptor_pool = owned_descriptor_pool.pool;
        let update_set = self.create_descriptor_set(
            descriptor_pool,
            &self.update_pipeline,
            &[
                &self.buffers.input,
                &self.buffers.updated,
                &self.buffers.params,
                &self.buffers.alive_counts,
                &self.buffers.emitter_configs,
                &self.buffers.forces,
                &self.buffers.visual_samples,
            ],
        )?;
        let compact_set = self.create_descriptor_set(
            descriptor_pool,
            &self.compact_pipeline,
            &[
                &self.buffers.updated,
                &self.buffers.compacted,
                &self.buffers.alive_counts,
                &self.buffers.params,
                &self.buffers.spawn_plans,
            ],
        )?;
        let schedule_set = self.create_descriptor_set(
            descriptor_pool,
            &self.schedule_pipeline,
            &[
                &self.buffers.emitter_configs,
                &self.buffers.emitter_states,
                &self.buffers.spawn_plans,
                &self.buffers.schedule_params,
                &self.buffers.alive_counts,
            ],
        )?;
        let emit_set = self.create_descriptor_set(
            descriptor_pool,
            &self.emit_pipeline,
            &[
                &self.buffers.compacted,
                &self.buffers.alive_counts,
                &self.buffers.emitter_configs,
                &self.buffers.spawn_plans,
                &self.buffers.emit_params,
                &self.buffers.forces,
                &self.buffers.visual_samples,
                burst_buffer
                    .as_ref()
                    .map_or(&self.buffers.empty_burst_records, |buffer| &buffer.inner),
                &self.buffers.emitter_states,
            ],
        )?;
        let finalize_set = self.create_descriptor_set(
            descriptor_pool,
            &self.finalize_pipeline,
            &[
                &self.buffers.alive_counts,
                &self.buffers.draw_args,
                &self.buffers.schedule_params,
                &self.buffers.update_dispatch_args,
            ],
        )?;
        let wormhole_sets = if let Some(wormholes) = &wormhole_buffers {
            let pipelines = self
                .wormhole_pipelines
                .as_ref()
                .expect("wormhole pipelines");
            let bridge_buffers = [
                &self.buffers.compacted,
                &self.buffers.updated,
                &wormholes.segments.inner,
                &self.buffers.alive_counts,
                &wormholes.params.inner,
                &self.buffers.update_dispatch_args,
            ];
            let dispatch =
                self.create_descriptor_set(descriptor_pool, &pipelines.dispatch, &bridge_buffers)?;
            let build =
                self.create_descriptor_set(descriptor_pool, &pipelines.build, &bridge_buffers)?;
            let detect = self.create_descriptor_set(
                descriptor_pool,
                &pipelines.detect,
                &[
                    &wormholes.segments.inner,
                    &wormholes.pairs.inner,
                    &wormholes.triangles.inner,
                    &wormholes.candidates.inner,
                    &wormholes.params.inner,
                    &wormholes.states.inner,
                ],
            )?;
            let count = self.create_descriptor_set(
                descriptor_pool,
                &pipelines.count,
                &[
                    &wormholes.segments.inner,
                    &wormholes.pairs.inner,
                    &wormholes.candidates.inner,
                    &wormholes.states.inner,
                    &wormholes.params.inner,
                ],
            )?;
            let apply = self.create_descriptor_set(
                descriptor_pool,
                &pipelines.apply,
                &[
                    &wormholes.segments.inner,
                    &wormholes.pairs.inner,
                    &wormholes.candidates.inner,
                    &wormholes.states.inner,
                    &wormholes.params.inner,
                ],
            )?;
            let finish =
                self.create_descriptor_set(descriptor_pool, &pipelines.finish, &bridge_buffers)?;
            let clear =
                self.create_descriptor_set(descriptor_pool, &pipelines.clear, &bridge_buffers)?;
            let compact = self.create_descriptor_set(
                descriptor_pool,
                &self.compact_pipeline,
                &[
                    &self.buffers.updated,
                    &self.buffers.compacted,
                    &self.buffers.alive_counts,
                    &wormholes.compact_params.inner,
                    &self.buffers.spawn_plans,
                ],
            )?;
            Some((
                dispatch, build, detect, count, apply, finish, clear, compact,
            ))
        } else {
            None
        };

        let allocate_info = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let command_buffer = unsafe { self.device.allocate_command_buffers(&allocate_info) }
            .map_err(|error| format!("Could not allocate Vulkan command buffer: {error:?}"))?[0];
        let begin_info = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        let timestamp_count = self.timestamp_query.as_ref().and_then(|query| {
            query
                .pending_count
                .is_none()
                .then_some(if self.gpu_stage_profiling_enabled {
                    GPU_STAGE_TIMESTAMP_COUNT
                } else {
                    2
                })
        });
        unsafe {
            self.device
                .begin_command_buffer(command_buffer, &begin_info)
                .map_err(|error| format!("Could not begin Vulkan command buffer: {error:?}"))?;
            self.device.cmd_pipeline_barrier(
                command_buffer,
                vk::PipelineStageFlags::HOST,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::HOST_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)],
                &[],
                &[],
            );
            if resident && self.resident_initialized {
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::COMPUTE_SHADER | vk::PipelineStageFlags::DRAW_INDIRECT,
                    vk::DependencyFlags::empty(),
                    &[vk::MemoryBarrier::default()
                        .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                        .dst_access_mask(
                            vk::AccessFlags::SHADER_READ
                                | vk::AccessFlags::SHADER_WRITE
                                | vk::AccessFlags::INDIRECT_COMMAND_READ,
                        )],
                    &[],
                    &[],
                );
            }
            if let (Some(query), Some(count)) = (&self.timestamp_query, timestamp_count) {
                self.device
                    .cmd_reset_query_pool(command_buffer, query.pool, 0, count as u32);
                self.device.cmd_write_timestamp(
                    command_buffer,
                    vk::PipelineStageFlags::TOP_OF_PIPE,
                    query.pool,
                    0,
                );
            }
            if update_count > 0 {
                if resident {
                    self.dispatch_indirect(command_buffer, &self.update_pipeline, update_set);
                } else {
                    self.dispatch(
                        command_buffer,
                        &self.update_pipeline,
                        update_set,
                        update_count.div_ceil(WORKGROUP_SIZE as usize) as u32,
                    );
                }
            }
            self.compute_barrier(command_buffer);
            self.write_stage_timestamp(command_buffer, 1, timestamp_count);
            if update_count > 0 {
                if resident {
                    self.dispatch_indirect(command_buffer, &self.compact_pipeline, compact_set);
                } else {
                    self.dispatch(
                        command_buffer,
                        &self.compact_pipeline,
                        compact_set,
                        update_count.div_ceil(WORKGROUP_SIZE as usize) as u32,
                    );
                }
            }
            self.compute_barrier(command_buffer);
            self.write_stage_timestamp(command_buffer, 2, timestamp_count);
            if !emitter_configs.is_empty() {
                self.dispatch(command_buffer, &self.schedule_pipeline, schedule_set, 1);
            }
            self.compute_barrier(command_buffer);
            self.write_stage_timestamp(command_buffer, 3, timestamp_count);
            if configured_capacity > 0 {
                self.dispatch(
                    command_buffer,
                    &self.emit_pipeline,
                    emit_set,
                    configured_capacity.div_ceil(WORKGROUP_SIZE as usize) as u32,
                );
            }
            self.compute_barrier(command_buffer);
            if let Some((dispatch, build, detect, count, apply, finish, clear, compact)) =
                wormhole_sets
            {
                let pipelines = self
                    .wormhole_pipelines
                    .as_ref()
                    .expect("wormhole pipelines");
                let wormholes = wormhole_buffers.as_ref().expect("wormhole descriptor sets");
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::DRAW_INDIRECT,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[vk::MemoryBarrier::default()
                        .src_access_mask(vk::AccessFlags::INDIRECT_COMMAND_READ)
                        .dst_access_mask(vk::AccessFlags::SHADER_WRITE)],
                    &[],
                    &[],
                );
                self.dispatch(command_buffer, &pipelines.dispatch, dispatch, 1);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::COMPUTE_SHADER | vk::PipelineStageFlags::DRAW_INDIRECT,
                    vk::DependencyFlags::empty(),
                    &[vk::MemoryBarrier::default()
                        .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                        .dst_access_mask(
                            vk::AccessFlags::SHADER_READ
                                | vk::AccessFlags::SHADER_WRITE
                                | vk::AccessFlags::INDIRECT_COMMAND_READ,
                        )],
                    &[],
                    &[],
                );
                self.dispatch_indirect(command_buffer, &pipelines.build, build);
                self.compute_barrier(command_buffer);
                self.dispatch_indirect(command_buffer, &pipelines.detect, detect);
                self.compute_barrier(command_buffer);
                self.dispatch(
                    command_buffer,
                    &pipelines.count,
                    count,
                    wormholes.accounting.len().div_ceil(WORKGROUP_SIZE as usize) as u32,
                );
                self.compute_barrier(command_buffer);
                self.dispatch_indirect(command_buffer, &pipelines.apply, apply);
                self.compute_barrier(command_buffer);
                self.dispatch_indirect(command_buffer, &pipelines.finish, finish);
                self.compute_barrier(command_buffer);
                self.dispatch(
                    command_buffer,
                    &pipelines.clear,
                    clear,
                    (emitter_configs.len() + 1).div_ceil(WORKGROUP_SIZE as usize) as u32,
                );
                self.compute_barrier(command_buffer);
                self.dispatch_indirect(command_buffer, &self.compact_pipeline, compact);
                self.compute_barrier(command_buffer);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::DRAW_INDIRECT,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[vk::MemoryBarrier::default()
                        .src_access_mask(vk::AccessFlags::INDIRECT_COMMAND_READ)
                        .dst_access_mask(vk::AccessFlags::SHADER_WRITE)],
                    &[],
                    &[],
                );
            }
            self.write_stage_timestamp(command_buffer, 4, timestamp_count);
            self.dispatch(
                command_buffer,
                &self.finalize_pipeline,
                finalize_set,
                emitter_configs
                    .len()
                    .max(1)
                    .div_ceil(WORKGROUP_SIZE as usize) as u32,
            );
            let mut destination_stages = if resident {
                vk::PipelineStageFlags::DRAW_INDIRECT | vk::PipelineStageFlags::VERTEX_SHADER
            } else {
                vk::PipelineStageFlags::HOST
            };
            let mut destination_access = if resident {
                vk::AccessFlags::INDIRECT_COMMAND_READ | vk::AccessFlags::SHADER_READ
            } else {
                vk::AccessFlags::HOST_READ
            };
            if wormhole_buffers.is_some() {
                destination_stages |= vk::PipelineStageFlags::HOST;
                destination_access |= vk::AccessFlags::HOST_READ;
            }
            self.device.cmd_pipeline_barrier(
                command_buffer,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                destination_stages,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(destination_access)],
                &[],
                &[],
            );
            if let (Some(query), Some(count)) = (&self.timestamp_query, timestamp_count) {
                self.device.cmd_write_timestamp(
                    command_buffer,
                    vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                    query.pool,
                    (count - 1) as u32,
                );
            }
            self.device
                .end_command_buffer(command_buffer)
                .map_err(|error| format!("Could not end Vulkan command buffer: {error:?}"))?;
            let command_buffers = [command_buffer];
            let submit_info = [vk::SubmitInfo::default().command_buffers(&command_buffers)];
            self.device
                .queue_submit(self.queue, &submit_info, vk::Fence::null())
                .map_err(|error| format!("Could not submit Vulkan compute work: {error:?}"))?;
            self.device
                .queue_wait_idle(self.queue)
                .map_err(|error| format!("Vulkan compute execution failed: {error:?}"))?;
            self.device
                .free_command_buffers(self.command_pool, &[command_buffer]);
        }

        if let (Some(query), Some(count)) = (&mut self.timestamp_query, timestamp_count) {
            query.pending_count = Some(count);
            query.discard_pending = false;
        }
        if let Some(wormholes) = &wormhole_buffers {
            let results = wormholes
                .states
                .inner
                .read_values::<WormholeStateGpu>(&self.device, wormholes.accounting.len())?;
            for ((id, fraction), counts) in wormholes.accounting.iter().zip(results) {
                let state = self.wormhole_accounting.entry(id.clone()).or_default();
                state.fraction = *fraction;
                state.stats.a_to_b = state.stats.a_to_b.saturating_add(u64::from(counts.a_to_b));
                state.stats.b_to_a = state.stats.b_to_a.saturating_add(u64::from(counts.b_to_a));
                state.stats.paired = state.stats.paired.saturating_add(u64::from(counts.paired));
                state.stats.destroyed = state
                    .stats
                    .destroyed
                    .saturating_add(u64::from(counts.destroyed));
            }
        }

        if resident {
            self.resident_initialized = true;
            self.resident_topology = effect
                .emitters
                .iter()
                .map(|emitter| (emitter.id.clone(), emitter.capacity, emitter.track))
                .collect();
            self.last_spawn_count = 0;
            Ok(Vec::new())
        } else {
            let counts = self
                .buffers
                .alive_counts
                .read_values::<u32>(&self.device, count_words)?;
            let active_count = (counts.get(1).copied().unwrap_or(0) as usize).min(self.capacity);
            let output = self
                .buffers
                .compacted
                .read_values::<GpuParticle>(&self.device, active_count)?;
            self.last_draw_args = self
                .buffers
                .draw_args
                .read_values::<DrawIndirectArgs>(&self.device, 1)?[0];
            self.emitter_state_cache = self
                .buffers
                .emitter_states
                .read_values::<EmitterState>(&self.device, self.emitter_capacity)?;
            self.last_spawn_count = output
                .iter()
                .filter(|particle| particle.size_alive_emitter[3] > 0.5)
                .count();
            Ok(output
                .into_iter()
                .map(|particle| particle.apply_life_visuals(effect))
                .collect())
        }
    }

    fn build_emitter_configs(
        schedules: &[GpuEmitterSchedule],
        effect: &EffectAsset,
    ) -> Result<(Vec<GpuEmitterConfig>, Vec<GpuForce>), String> {
        let mut schedule_by_emitter = vec![None; effect.emitters.len()];
        for schedule in schedules {
            let emitter = effect.emitters.get(schedule.emitter_index).ok_or_else(|| {
                format!(
                    "GPU schedule references missing emitter {}",
                    schedule.emitter_index
                )
            })?;
            if emitter.track != EmitterTrack::Gpu {
                return Err(format!(
                    "GPU schedule references CPU emitter '{}'",
                    emitter.name
                ));
            }
            if emitter.beam_groups.iter().any(|group| group.enabled) {
                return Err(format!(
                    "GPU Beam is not implemented for emitter '{}'",
                    emitter.name
                ));
            }
            particle_core::validate_burst_config(emitter).map_err(|error| error.to_string())?;
            if !schedule.rate.is_finite() || schedule.rate < 0.0 {
                return Err(format!(
                    "GPU emitter '{}' has invalid spawn rate {}",
                    emitter.name, schedule.rate
                ));
            }
            if emitter.source.is_mesh() || emitter.source.kind == EmitterSourceKind::Mesh {
                return Err(format!(
                    "GPU emission does not yet support mesh source on emitter '{}'",
                    emitter.name
                ));
            }
            if emitter.modules.iter().any(|module| {
                module.enabled
                    && module.stage == ModuleStage::ParticleSpawn
                    && module.id == "line_spawn"
            }) {
                return Err(format!(
                    "GPU line_spawn is not implemented for emitter '{}'",
                    emitter.name
                ));
            }
            if emitter
                .renderers
                .iter()
                .any(|renderer| renderer.enabled && renderer.kind == "ribbon")
            {
                return Err(format!(
                    "GPU ribbon rendering and grouping are not implemented for emitter '{}'",
                    emitter.name
                ));
            }
            if schedule_by_emitter[schedule.emitter_index]
                .replace(schedule)
                .is_some()
            {
                return Err(format!(
                    "GPU schedule contains duplicate emitter index {}",
                    schedule.emitter_index
                ));
            }
        }

        let mut configs = Vec::with_capacity(effect.emitters.len());
        let mut force_configs = Vec::new();
        for (emitter_index, emitter) in effect.emitters.iter().enumerate() {
            let schedule = schedule_by_emitter[emitter_index];
            let force_offset = force_configs.len();
            let (source_kind, source_radius) = match emitter.source.kind {
                EmitterSourceKind::Point => (0.0, 0.0),
                EmitterSourceKind::Sphere => (1.0, emitter.source.radius.max(0.0)),
                EmitterSourceKind::Box => (2.0, 0.0),
                EmitterSourceKind::Mesh => (0.0, 0.0),
                // 方案 C：emit_from_trail 需 CPU 侧注入快照，GPU 轨道无此输入；
                // load 期 validate_effect 已拒绝 GPU+Trail，这里仅防御性兜底。
                EmitterSourceKind::Trail => (0.0, 0.0),
            };
            let mut speed = 3.0;
            let mut life = 2.0;
            let mut axis = glam::Vec3::Y;
            let mut cone_angle = 90.0_f32.to_radians();
            let mut gravity = 0.0;
            let mut drag = 0.0;
            let mut turbulence = 0.0;
            let mut collision_plane = f32::NEG_INFINITY;
            let mut restitution = 0.35;
            for (module_index, module) in emitter
                .modules
                .iter()
                .enumerate()
                .filter(|(_, module)| module.enabled)
            {
                match (module.stage, module.id.as_str()) {
                    (ModuleStage::ParticleSpawn, "initialize_particle") => {
                        speed = module.parameters.get("speed").copied().unwrap_or(speed);
                        life = module.parameters.get("life").copied().unwrap_or(life);
                        axis = glam::Vec3::new(
                            module.parameters.get("direction_x").copied().unwrap_or(0.0),
                            module.parameters.get("direction_y").copied().unwrap_or(1.0),
                            module.parameters.get("direction_z").copied().unwrap_or(0.0),
                        );
                        cone_angle = module
                            .parameters
                            .get("cone_angle")
                            .copied()
                            .unwrap_or(90.0)
                            .to_radians();
                    }
                    (ModuleStage::ParticleUpdate, "gravity") => {
                        gravity += module.parameters.get("amount").copied().unwrap_or(0.0);
                    }
                    (ModuleStage::ParticleUpdate, "drag") => {
                        drag += module.parameters.get("amount").copied().unwrap_or(0.0);
                    }
                    (ModuleStage::ParticleUpdate, "turbulence") => {
                        turbulence += module.parameters.get("strength").copied().unwrap_or(0.0);
                    }
                    (
                        ModuleStage::ParticleUpdate,
                        "directional_force" | "chaos_force" | "magnetic_field",
                    ) => {
                        particle_core::validate_force_parameters(module, &emitter.name)
                            .map_err(|error| error.to_string())?;
                        let Some((kind, region_position, region_extents)) =
                            gpu_force_region(module, &emitter.name, schedule.is_some())?
                        else {
                            continue;
                        };
                        let (force_kind, parameters_a) = match module.id.as_str() {
                            "directional_force" => (
                                1,
                                [
                                    module.parameters.get("x").copied().unwrap_or(0.0),
                                    module.parameters.get("y").copied().unwrap_or(0.0),
                                    module.parameters.get("z").copied().unwrap_or(0.0),
                                    0.0,
                                ],
                            ),
                            "chaos_force" => (
                                6,
                                [
                                    module.parameters.get("frequency").copied().unwrap_or(1.0),
                                    module.parameters.get("speed").copied().unwrap_or(3.0),
                                    0.0,
                                    0.0,
                                ],
                            ),
                            _ => (
                                7,
                                [
                                    module.parameters.get("direction_x").copied().unwrap_or(0.0),
                                    module.parameters.get("direction_y").copied().unwrap_or(1.0),
                                    module.parameters.get("direction_z").copied().unwrap_or(0.0),
                                    module.parameters.get("strength").copied().unwrap_or(1.0),
                                ],
                            ),
                        };
                        force_configs.push(GpuForce {
                            kind: force_kind,
                            padding: [kind, module_index as u32, 0],
                            parameters_a,
                            parameters_b: region_position,
                            parameters_c: region_extents,
                            parameters_d: [0.0; 4],
                            parameters_e: [0.0; 4],
                        });
                    }
                    (ModuleStage::ParticleUpdate, "attractor" | "repulsor") => {
                        force_configs.push(GpuForce {
                            kind: 2,
                            padding: [0; 3],
                            parameters_a: [
                                module.parameters.get("center_x").copied().unwrap_or(0.0),
                                module.parameters.get("center_y").copied().unwrap_or(0.0),
                                module.parameters.get("center_z").copied().unwrap_or(0.0),
                                module.parameters.get("strength").copied().unwrap_or(1.0)
                                    * if module.id == "repulsor" { -1.0 } else { 1.0 },
                            ],
                            parameters_b: [
                                module.parameters.get("radius").copied().unwrap_or(0.0),
                                module.parameters.get("falloff").copied().unwrap_or(1.0),
                                0.0,
                                0.0,
                            ],
                            parameters_c: [0.0; 4],
                            parameters_d: [0.0; 4],
                            parameters_e: [0.0; 4],
                        });
                    }
                    (ModuleStage::ParticleUpdate, "vortex") => {
                        particle_core::validate_force_parameters(module, &emitter.name)
                            .map_err(|error| error.to_string())?;
                        let Some((kind, region_position, region_extents)) =
                            gpu_force_region(module, &emitter.name, schedule.is_some())?
                        else {
                            continue;
                        };
                        force_configs.push(GpuForce {
                            kind: 3,
                            padding: [kind, 0, 0],
                            parameters_a: [
                                module.parameters.get("center_x").copied().unwrap_or(0.0),
                                module.parameters.get("center_y").copied().unwrap_or(0.0),
                                module.parameters.get("center_z").copied().unwrap_or(0.0),
                                module.parameters.get("strength").copied().unwrap_or(0.8),
                            ],
                            parameters_b: [
                                module.parameters.get("axis_x").copied().unwrap_or(0.0),
                                module.parameters.get("axis_y").copied().unwrap_or(1.0),
                                module.parameters.get("axis_z").copied().unwrap_or(0.0),
                                module.parameters.get("radius").copied().unwrap_or(0.0),
                            ],
                            parameters_c: [
                                module
                                    .parameters
                                    .get("radial_strength")
                                    .copied()
                                    .unwrap_or(0.0),
                                module
                                    .parameters
                                    .get("axial_strength")
                                    .copied()
                                    .unwrap_or(0.0),
                                0.0,
                                0.0,
                            ],
                            parameters_d: region_position,
                            parameters_e: region_extents,
                        });
                    }
                    (ModuleStage::ParticleUpdate, "vector_field") => {
                        force_configs.push(GpuForce {
                            kind: 4,
                            padding: [0; 3],
                            parameters_a: [
                                module.parameters.get("strength").copied().unwrap_or(1.0),
                                module.parameters.get("frequency").copied().unwrap_or(1.0),
                                module.parameters.get("time_scale").copied().unwrap_or(1.0),
                                0.0,
                            ],
                            parameters_b: [0.0; 4],
                            parameters_c: [0.0; 4],
                            parameters_d: [0.0; 4],
                            parameters_e: [0.0; 4],
                        });
                    }
                    (ModuleStage::ParticleUpdate, "curve_guidance") => {
                        force_configs.push(GpuForce {
                            kind: 5,
                            padding: [0; 3],
                            parameters_a: [
                                module.parameters.get("center_x").copied().unwrap_or(0.0),
                                module.parameters.get("center_y").copied().unwrap_or(0.0),
                                module.parameters.get("center_z").copied().unwrap_or(0.0),
                                module.parameters.get("strength").copied().unwrap_or(2.0),
                            ],
                            parameters_b: [
                                module.parameters.get("radius").copied().unwrap_or(1.0),
                                module.parameters.get("pitch").copied().unwrap_or(0.5),
                                module.parameters.get("frequency").copied().unwrap_or(1.0),
                                module
                                    .parameters
                                    .get("forward_speed")
                                    .copied()
                                    .unwrap_or(1.0),
                            ],
                            parameters_c: [0.0; 4],
                            parameters_d: [0.0; 4],
                            parameters_e: [0.0; 4],
                        });
                    }
                    (ModuleStage::ParticleUpdate, "collision") => {
                        collision_plane = collision_plane
                            .max(module.parameters.get("plane_y").copied().unwrap_or(-1.8));
                        restitution = module
                            .parameters
                            .get("restitution")
                            .copied()
                            .unwrap_or(restitution);
                    }
                    _ => {}
                }
            }
            if axis.length_squared() <= f32::EPSILON {
                axis = glam::Vec3::Y;
            } else {
                axis = axis.normalize();
            }
            configs.push(GpuEmitterConfig {
                source: [
                    source_kind,
                    source_radius,
                    emitter.source.box_extents[0].abs(),
                    emitter.source.box_extents[1].abs(),
                ],
                source_extents: [
                    emitter.source.box_extents[2].abs(),
                    gravity,
                    drag,
                    turbulence,
                ],
                direction_speed: [axis.x, axis.y, axis.z, speed],
                cone_life_emitter: [cone_angle, life, emitter_index as f32, 0.0],
                rate: schedule.map(|schedule| schedule.rate).unwrap_or(0.0),
                burst_count: schedule.map(|schedule| schedule.burst_count).unwrap_or(0),
                emitter_capacity: schedule.map(|_| emitter.capacity).unwrap_or(0),
                is_active: u32::from(schedule.is_some()),
                seed: [
                    effect.seed as u32 ^ (emitter_index as u32).wrapping_mul(0x85EB_CA6B),
                    collision_plane.to_bits(),
                    emitter_index as u32,
                    restitution.to_bits(),
                ],
                color: emitter.initial_color,
                initial_size: emitter.initial_size,
                force_offset: force_offset as u32,
                force_count: (force_configs.len() - force_offset) as u32,
                visual_offset: (emitter_index * VISUAL_SAMPLE_COUNT) as u32,
                max_collisions: emitter.max_collisions,
                padding: [
                    u32::from(emitter.modules.iter().any(|module| {
                        module.enabled
                            && module.stage == ModuleStage::EmitterUpdate
                            && module.id == "spawn_burst"
                            && particle_core::BurstSettings::is_extended(module)
                    })),
                    0,
                    0,
                ],
            });
        }
        Ok((configs, force_configs))
    }

    fn build_visual_samples(effect: &EffectAsset) -> Vec<GpuVisualSample> {
        let mut samples = Vec::with_capacity(effect.emitters.len() * VISUAL_SAMPLE_COUNT);
        for (emitter_index, emitter) in effect.emitters.iter().enumerate() {
            for sample_index in 0..VISUAL_SAMPLE_COUNT {
                let normalized_age =
                    sample_index as f32 / (VISUAL_SAMPLE_COUNT.saturating_sub(1)) as f32;
                let particle = GpuParticle {
                    position_age: [0.0, 0.0, 0.0, normalized_age],
                    velocity_life: [0.0, 0.0, 0.0, 1.0],
                    color: emitter.initial_color,
                    size_alive_emitter: [emitter.initial_size, 1.0, emitter_index as f32, 0.0],
                    gravity_drag: [0.0; 4],
                    collision: [0.0; 4],
                    previous_position: [0.0; 3],
                    collision_count: 0,
                }
                .apply_life_visuals(effect);
                samples.push(GpuVisualSample {
                    color: particle.color.to_array(),
                    size: particle.size,
                    padding: [0.0; 3],
                });
            }
        }
        samples
    }

    fn ensure_capacities(
        &mut self,
        emitter_count: usize,
        particle_count: usize,
        force_count: usize,
    ) -> Result<(), String> {
        let new_particle_capacity = if particle_count > self.capacity {
            particle_count
                .checked_next_power_of_two()
                .ok_or_else(|| format!("GPU particle capacity overflows usize: {particle_count}"))?
        } else {
            self.capacity
        };
        let new_emitter_capacity = if emitter_count > self.emitter_capacity {
            emitter_count
                .checked_next_power_of_two()
                .ok_or_else(|| format!("GPU emitter capacity overflows usize: {emitter_count}"))?
        } else {
            self.emitter_capacity
        };
        let new_force_capacity = if force_count > self.force_capacity {
            force_count
                .checked_next_power_of_two()
                .ok_or_else(|| format!("GPU force capacity overflows usize: {force_count}"))?
        } else {
            self.force_capacity
        };
        let particle_bytes =
            new_particle_capacity.saturating_mul(std::mem::size_of::<GpuParticle>()) as u64;
        let emitter_bytes =
            new_emitter_capacity.saturating_mul(std::mem::size_of::<GpuEmitterConfig>()) as u64;
        let state_bytes =
            new_emitter_capacity.saturating_mul(std::mem::size_of::<EmitterState>()) as u64;
        let plan_bytes =
            new_emitter_capacity.saturating_mul(std::mem::size_of::<SpawnPlan>()) as u64;
        let counter_bytes = new_particle_capacity
            .saturating_add(new_emitter_capacity)
            .saturating_add(2)
            .saturating_mul(std::mem::size_of::<u32>()) as u64;
        let force_bytes = new_force_capacity.saturating_mul(std::mem::size_of::<GpuForce>()) as u64;
        let visual_bytes = new_emitter_capacity
            .saturating_mul(VISUAL_SAMPLE_COUNT)
            .saturating_mul(std::mem::size_of::<GpuVisualSample>())
            as u64;
        for (name, bytes) in [
            ("particle", particle_bytes),
            ("emitter config", emitter_bytes),
            ("emitter state", state_bytes),
            ("spawn plan", plan_bytes),
            ("counter/index", counter_bytes),
            ("force config", force_bytes),
            ("visual sample", visual_bytes),
        ] {
            if bytes > self.max_storage_buffer_range {
                return Err(format!(
                    "GPU {name} buffer needs {bytes} bytes, above Vulkan's storage-buffer limit of {} bytes",
                    self.max_storage_buffer_range
                ));
            }
        }
        if new_particle_capacity == self.capacity
            && new_emitter_capacity == self.emitter_capacity
            && new_force_capacity == self.force_capacity
        {
            return Ok(());
        }
        unsafe {
            self.device
                .device_wait_idle()
                .map_err(|error| format!("Could not wait for Vulkan device: {error:?}"))?;
        }
        let buffers = ParticleBuffers::create(
            &self.device,
            &self.memory_properties,
            new_particle_capacity,
            new_emitter_capacity,
            new_force_capacity,
        )?;
        if self.resident_initialized {
            if let Err(error) = self.copy_resident_state(&self.buffers, &buffers, self.capacity) {
                buffers.destroy(&self.device);
                return Err(error);
            }
        }
        let mut states = vec![EmitterState::zeroed(); new_emitter_capacity];
        let copy_count = states.len().min(self.emitter_state_cache.len());
        states[..copy_count].copy_from_slice(&self.emitter_state_cache[..copy_count]);
        buffers
            .emitter_states
            .write_bytes(&self.device, bytemuck::cast_slice(&states))?;
        self.buffers.destroy(&self.device);
        self.buffers = buffers;
        self.capacity = new_particle_capacity;
        self.emitter_capacity = new_emitter_capacity;
        self.force_capacity = new_force_capacity;
        self.emitter_state_cache = states;
        Ok(())
    }

    fn copy_resident_state(
        &self,
        source: &ParticleBuffers,
        destination: &ParticleBuffers,
        particle_capacity: usize,
    ) -> Result<(), String> {
        let allocate_info = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let command_buffer = unsafe { self.device.allocate_command_buffers(&allocate_info) }
            .map_err(|error| {
                format!("Could not allocate Vulkan resize command buffer: {error:?}")
            })?[0];
        let begin_info = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        if let Err(error) = unsafe {
            self.device
                .begin_command_buffer(command_buffer, &begin_info)
        } {
            unsafe {
                self.device
                    .free_command_buffers(self.command_pool, &[command_buffer]);
            }
            return Err(format!(
                "Could not begin Vulkan resize command buffer: {error:?}"
            ));
        }
        let particle_copy = [vk::BufferCopy::default()
            .size(particle_capacity as u64 * std::mem::size_of::<GpuParticle>() as u64)];
        let count_copy = [vk::BufferCopy::default().size(std::mem::size_of::<u32>() as u64)];
        let dispatch_copy = [vk::BufferCopy::default()
            .size(std::mem::size_of::<vk::DispatchIndirectCommand>() as u64)];
        unsafe {
            self.device.cmd_copy_buffer(
                command_buffer,
                source.compacted.buffer,
                destination.compacted.buffer,
                &particle_copy,
            );
            self.device.cmd_copy_buffer(
                command_buffer,
                source.alive_counts.buffer,
                destination.alive_counts.buffer,
                &count_copy,
            );
            self.device.cmd_copy_buffer(
                command_buffer,
                source.update_dispatch_args.buffer,
                destination.update_dispatch_args.buffer,
                &dispatch_copy,
            );
            self.device.cmd_pipeline_barrier(
                command_buffer,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::COMPUTE_SHADER
                    | vk::PipelineStageFlags::TRANSFER
                    | vk::PipelineStageFlags::DRAW_INDIRECT,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(
                        vk::AccessFlags::SHADER_READ
                            | vk::AccessFlags::SHADER_WRITE
                            | vk::AccessFlags::TRANSFER_READ
                            | vk::AccessFlags::INDIRECT_COMMAND_READ,
                    )],
                &[],
                &[],
            );
        }
        if let Err(error) = unsafe { self.device.end_command_buffer(command_buffer) } {
            unsafe {
                self.device
                    .free_command_buffers(self.command_pool, &[command_buffer]);
            }
            return Err(format!(
                "Could not end Vulkan resize command buffer: {error:?}"
            ));
        }
        let command_buffers = [command_buffer];
        let submit_info = [vk::SubmitInfo::default().command_buffers(&command_buffers)];
        if let Err(error) = unsafe {
            self.device
                .queue_submit(self.queue, &submit_info, vk::Fence::null())
        } {
            unsafe {
                self.device
                    .free_command_buffers(self.command_pool, &[command_buffer]);
            }
            return Err(format!("Could not submit Vulkan resize copies: {error:?}"));
        }
        let wait_result = unsafe { self.device.queue_wait_idle(self.queue) };
        unsafe {
            self.device
                .free_command_buffers(self.command_pool, &[command_buffer]);
        }
        wait_result.map_err(|error| format!("Vulkan buffer resize copy failed: {error:?}"))?;
        Ok(())
    }

    fn create_descriptor_pool(&self) -> Result<vk::DescriptorPool, String> {
        let sizes = [
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(64),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(16),
        ];
        let info = vk::DescriptorPoolCreateInfo::default()
            .pool_sizes(&sizes)
            .max_sets(13);
        unsafe { self.device.create_descriptor_pool(&info, None) }
            .map_err(|error| format!("Could not create Vulkan descriptor pool: {error:?}"))
    }

    fn create_descriptor_set(
        &self,
        pool: vk::DescriptorPool,
        pipeline: &ComputePipeline,
        buffers: &[&VulkanBuffer],
    ) -> Result<vk::DescriptorSet, String> {
        let layouts = [pipeline.descriptor_layout];
        let allocate_info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(pool)
            .set_layouts(&layouts);
        let set = unsafe { self.device.allocate_descriptor_sets(&allocate_info) }
            .map_err(|error| format!("Could not allocate Vulkan descriptor set: {error:?}"))?[0];
        let infos: Vec<_> = buffers
            .iter()
            .map(|buffer| {
                vk::DescriptorBufferInfo::default()
                    .buffer(buffer.buffer)
                    .offset(0)
                    .range(buffer.size)
            })
            .collect();
        let writes: Vec<_> = infos
            .iter()
            .enumerate()
            .map(|(binding, info)| {
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(binding as u32)
                    .descriptor_type(pipeline.descriptor_types[binding])
                    .buffer_info(std::slice::from_ref(info))
            })
            .collect();
        unsafe { self.device.update_descriptor_sets(&writes, &[]) };
        Ok(set)
    }

    fn dispatch(
        &self,
        command_buffer: vk::CommandBuffer,
        pipeline: &ComputePipeline,
        descriptor_set: vk::DescriptorSet,
        workgroups: u32,
    ) {
        unsafe {
            self.device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::COMPUTE,
                pipeline.pipeline,
            );
            self.device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::COMPUTE,
                pipeline.layout,
                0,
                &[descriptor_set],
                &[],
            );
            self.device.cmd_dispatch(command_buffer, workgroups, 1, 1);
        }
    }

    fn write_stage_timestamp(
        &self,
        command_buffer: vk::CommandBuffer,
        index: u32,
        timestamp_count: Option<usize>,
    ) {
        if timestamp_count == Some(GPU_STAGE_TIMESTAMP_COUNT) {
            if let Some(query) = &self.timestamp_query {
                unsafe {
                    self.device.cmd_write_timestamp(
                        command_buffer,
                        vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                        query.pool,
                        index,
                    );
                }
            }
        }
    }

    fn dispatch_indirect(
        &self,
        command_buffer: vk::CommandBuffer,
        pipeline: &ComputePipeline,
        descriptor_set: vk::DescriptorSet,
    ) {
        unsafe {
            self.device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::COMPUTE,
                pipeline.pipeline,
            );
            self.device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::COMPUTE,
                pipeline.layout,
                0,
                &[descriptor_set],
                &[],
            );
            self.device.cmd_dispatch_indirect(
                command_buffer,
                self.buffers.update_dispatch_args.buffer,
                0,
            );
        }
    }

    fn compute_barrier(&self, command_buffer: vk::CommandBuffer) {
        unsafe {
            self.device.cmd_pipeline_barrier(
                command_buffer,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)],
                &[],
                &[],
            );
        }
    }
}

impl Drop for GpuParticleSimulator {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            if let Some(query) = self.timestamp_query.take() {
                self.device.destroy_query_pool(query.pool, None);
            }
            if let Some(pipeline) = self.sprite_pipeline.take() {
                self.device.destroy_pipeline(pipeline.pipeline, None);
                self.device.destroy_pipeline_layout(pipeline.layout, None);
                self.device
                    .destroy_descriptor_pool(pipeline.descriptor_pool, None);
                self.device
                    .destroy_descriptor_set_layout(pipeline.descriptor_layout, None);
            }
            drop(self.wormhole_pipelines.take());
            self.buffers.destroy(&self.device);
            for pipeline in [
                self.update_pipeline.clone(),
                self.schedule_pipeline.clone(),
                self.emit_pipeline.clone(),
                self.compact_pipeline.clone(),
                self.finalize_pipeline.clone(),
            ] {
                self.device.destroy_pipeline(pipeline.pipeline, None);
                self.device.destroy_pipeline_layout(pipeline.layout, None);
                self.device
                    .destroy_descriptor_set_layout(pipeline.descriptor_layout, None);
            }
            self.device.destroy_command_pool(self.command_pool, None);
            if self.owns_device {
                self.device.destroy_device(None);
            }
            if let Some(instance) = self.instance.take() {
                instance.destroy_instance(None);
            }
        }
    }
}

fn create_compute_pipeline(
    device: &ash::Device,
    source: &str,
    entry_point: &str,
    descriptor_types: &[vk::DescriptorType],
) -> Result<ComputePipeline, String> {
    let module = naga::front::wgsl::parse_str(source)
        .map_err(|error| format!("Could not parse WGSL compute shader: {error}"))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|error| format!("WGSL compute shader validation failed: {error}"))?;
    let pipeline_options = naga::back::spv::PipelineOptions {
        shader_stage: naga::ShaderStage::Compute,
        entry_point: entry_point.to_owned(),
    };
    let spirv = naga::back::spv::write_vec(
        &module,
        &info,
        &naga::back::spv::Options::default(),
        Some(&pipeline_options),
    )
    .map_err(|error| format!("Could not compile WGSL to SPIR-V: {error}"))?;
    let descriptor_bindings: Vec<_> = descriptor_types
        .iter()
        .enumerate()
        .map(|(binding, descriptor_type)| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(binding as u32)
                .descriptor_type(*descriptor_type)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
        })
        .collect();
    let descriptor_info =
        vk::DescriptorSetLayoutCreateInfo::default().bindings(&descriptor_bindings);
    let descriptor_layout = unsafe { device.create_descriptor_set_layout(&descriptor_info, None) }
        .map_err(|error| format!("Could not create Vulkan descriptor layout: {error:?}"))?;
    let set_layouts = [descriptor_layout];
    let layout_info = vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts);
    let layout = match unsafe { device.create_pipeline_layout(&layout_info, None) } {
        Ok(layout) => layout,
        Err(error) => {
            unsafe { device.destroy_descriptor_set_layout(descriptor_layout, None) };
            return Err(format!(
                "Could not create Vulkan pipeline layout: {error:?}"
            ));
        }
    };
    let shader_info = vk::ShaderModuleCreateInfo::default().code(&spirv);
    let shader = match unsafe { device.create_shader_module(&shader_info, None) } {
        Ok(shader) => shader,
        Err(error) => {
            unsafe {
                device.destroy_pipeline_layout(layout, None);
                device.destroy_descriptor_set_layout(descriptor_layout, None);
            }
            return Err(format!("Could not create Vulkan shader module: {error:?}"));
        }
    };
    let entry = CString::new(entry_point).expect("shader entry point has no nul byte");
    let stage = vk::PipelineShaderStageCreateInfo::default()
        .stage(vk::ShaderStageFlags::COMPUTE)
        .module(shader)
        .name(&entry);
    let pipeline_info = vk::ComputePipelineCreateInfo::default()
        .stage(stage)
        .layout(layout);
    let pipeline = unsafe {
        device.create_compute_pipelines(vk::PipelineCache::null(), &[pipeline_info], None)
    };
    unsafe { device.destroy_shader_module(shader, None) };
    let pipeline = match pipeline {
        Ok(pipelines) => pipelines[0],
        Err((_, error)) => {
            unsafe {
                device.destroy_pipeline_layout(layout, None);
                device.destroy_descriptor_set_layout(descriptor_layout, None);
            }
            return Err(format!(
                "Could not create Vulkan compute pipeline: {error:?}"
            ));
        }
    };
    Ok(ComputePipeline {
        pipeline,
        layout,
        descriptor_layout,
        descriptor_types: descriptor_types.to_vec(),
    })
}

fn compile_wgsl_stage(
    source: &str,
    entry_point: &str,
    shader_stage: naga::ShaderStage,
) -> Result<Vec<u32>, String> {
    let module = naga::front::wgsl::parse_str(source)
        .map_err(|error| format!("Could not parse WGSL sprite shader: {error}"))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|error| format!("WGSL sprite shader validation failed: {error}"))?;
    let pipeline_options = naga::back::spv::PipelineOptions {
        shader_stage,
        entry_point: entry_point.to_owned(),
    };
    naga::back::spv::write_vec(
        &module,
        &info,
        &naga::back::spv::Options::default(),
        Some(&pipeline_options),
    )
    .map_err(|error| format!("Could not compile WGSL sprite shader to SPIR-V: {error}"))
}

fn create_sprite_render_pipeline(
    device: &ash::Device,
    render_pass: vk::RenderPass,
) -> Result<SpriteRenderPipeline, String> {
    let vertex_spirv = compile_wgsl_stage(
        include_str!("shaders/particle_sprite.wgsl"),
        "vs_main",
        naga::ShaderStage::Vertex,
    )?;
    let fragment_spirv = compile_wgsl_stage(
        include_str!("shaders/particle_sprite.wgsl"),
        "fs_main",
        naga::ShaderStage::Fragment,
    )?;
    let vertex_info = vk::ShaderModuleCreateInfo::default().code(&vertex_spirv);
    let vertex_shader = unsafe { device.create_shader_module(&vertex_info, None) }
        .map_err(|error| format!("Could not create sprite vertex shader: {error:?}"))?;
    let fragment_info = vk::ShaderModuleCreateInfo::default().code(&fragment_spirv);
    let fragment_shader = match unsafe { device.create_shader_module(&fragment_info, None) } {
        Ok(shader) => shader,
        Err(error) => {
            unsafe { device.destroy_shader_module(vertex_shader, None) };
            return Err(format!(
                "Could not create sprite fragment shader: {error:?}"
            ));
        }
    };

    let bindings: Vec<_> = (0..3)
        .map(|binding| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(binding)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::VERTEX)
        })
        .collect();
    let descriptor_layout_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
    let descriptor_layout =
        match unsafe { device.create_descriptor_set_layout(&descriptor_layout_info, None) } {
            Ok(layout) => layout,
            Err(error) => {
                unsafe {
                    device.destroy_shader_module(vertex_shader, None);
                    device.destroy_shader_module(fragment_shader, None);
                }
                return Err(format!(
                    "Could not create sprite descriptor layout: {error:?}"
                ));
            }
        };
    let pool_sizes = [vk::DescriptorPoolSize::default()
        .ty(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(3)];
    let pool_info = vk::DescriptorPoolCreateInfo::default()
        .pool_sizes(&pool_sizes)
        .max_sets(1);
    let descriptor_pool = match unsafe { device.create_descriptor_pool(&pool_info, None) } {
        Ok(pool) => pool,
        Err(error) => {
            unsafe {
                device.destroy_descriptor_set_layout(descriptor_layout, None);
                device.destroy_shader_module(vertex_shader, None);
                device.destroy_shader_module(fragment_shader, None);
            }
            return Err(format!(
                "Could not create sprite descriptor pool: {error:?}"
            ));
        }
    };
    let layouts = [descriptor_layout];
    let allocate_info = vk::DescriptorSetAllocateInfo::default()
        .descriptor_pool(descriptor_pool)
        .set_layouts(&layouts);
    let descriptor_set = match unsafe { device.allocate_descriptor_sets(&allocate_info) } {
        Ok(sets) => sets[0],
        Err(error) => {
            unsafe {
                device.destroy_descriptor_pool(descriptor_pool, None);
                device.destroy_descriptor_set_layout(descriptor_layout, None);
                device.destroy_shader_module(vertex_shader, None);
                device.destroy_shader_module(fragment_shader, None);
            }
            return Err(format!(
                "Could not allocate sprite descriptor set: {error:?}"
            ));
        }
    };
    let push_ranges = [vk::PushConstantRange::default()
        .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
        .offset(0)
        .size(std::mem::size_of::<SpritePushConstants>() as u32)];
    let set_layouts = [descriptor_layout];
    let layout_info = vk::PipelineLayoutCreateInfo::default()
        .set_layouts(&set_layouts)
        .push_constant_ranges(&push_ranges);
    let layout = match unsafe { device.create_pipeline_layout(&layout_info, None) } {
        Ok(layout) => layout,
        Err(error) => {
            unsafe {
                device.destroy_descriptor_pool(descriptor_pool, None);
                device.destroy_descriptor_set_layout(descriptor_layout, None);
                device.destroy_shader_module(vertex_shader, None);
                device.destroy_shader_module(fragment_shader, None);
            }
            return Err(format!(
                "Could not create sprite pipeline layout: {error:?}"
            ));
        }
    };

    let vertex_entry = CString::new("vs_main").expect("static entry point");
    let fragment_entry = CString::new("fs_main").expect("static entry point");
    let stages = [
        vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::VERTEX)
            .module(vertex_shader)
            .name(&vertex_entry),
        vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::FRAGMENT)
            .module(fragment_shader)
            .name(&fragment_entry),
    ];
    let vertex_input = vk::PipelineVertexInputStateCreateInfo::default();
    let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
        .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
    let viewport_state = vk::PipelineViewportStateCreateInfo::default()
        .viewport_count(1)
        .scissor_count(1);
    let rasterization = vk::PipelineRasterizationStateCreateInfo::default()
        .polygon_mode(vk::PolygonMode::FILL)
        .cull_mode(vk::CullModeFlags::NONE)
        .front_face(vk::FrontFace::COUNTER_CLOCKWISE)
        .line_width(1.0);
    let multisample = vk::PipelineMultisampleStateCreateInfo::default()
        .rasterization_samples(vk::SampleCountFlags::TYPE_1);
    let color_attachments = [vk::PipelineColorBlendAttachmentState::default()
        .blend_enable(true)
        .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
        .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
        .color_blend_op(vk::BlendOp::ADD)
        .src_alpha_blend_factor(vk::BlendFactor::ONE)
        .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
        .alpha_blend_op(vk::BlendOp::ADD)
        .color_write_mask(vk::ColorComponentFlags::RGBA)];
    let color_blend =
        vk::PipelineColorBlendStateCreateInfo::default().attachments(&color_attachments);
    let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
    let dynamic_state =
        vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
    let pipeline_info = [vk::GraphicsPipelineCreateInfo::default()
        .stages(&stages)
        .vertex_input_state(&vertex_input)
        .input_assembly_state(&input_assembly)
        .viewport_state(&viewport_state)
        .rasterization_state(&rasterization)
        .multisample_state(&multisample)
        .color_blend_state(&color_blend)
        .dynamic_state(&dynamic_state)
        .layout(layout)
        .render_pass(render_pass)
        .subpass(0)];
    let pipeline = unsafe {
        device.create_graphics_pipelines(vk::PipelineCache::null(), &pipeline_info, None)
    };
    unsafe {
        device.destroy_shader_module(vertex_shader, None);
        device.destroy_shader_module(fragment_shader, None);
    }
    let pipeline = match pipeline {
        Ok(pipelines) => pipelines[0],
        Err((_, error)) => {
            unsafe {
                device.destroy_pipeline_layout(layout, None);
                device.destroy_descriptor_pool(descriptor_pool, None);
                device.destroy_descriptor_set_layout(descriptor_layout, None);
            }
            return Err(format!(
                "Could not create sprite graphics pipeline: {error:?}"
            ));
        }
    };
    Ok(SpriteRenderPipeline {
        render_pass,
        pipeline,
        layout,
        descriptor_layout,
        descriptor_pool,
        descriptor_set,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use particle_core::{EmitterAsset, EmitterSource, WormholePair};

    pub(super) fn burst_layout_effect() -> EffectAsset {
        let mut effect = EffectAsset::default();
        let emitter = &mut effect.emitters[0];
        emitter.capacity = 128;
        emitter
            .modules
            .retain(|module| module.id == "spawn_rate" || module.id == "initialize_particle");
        emitter.modules[0].parameters.insert("rate".into(), 10.0);
        emitter.modules[1].parameters.insert("speed".into(), 2.0);
        emitter.modules[1]
            .parameters
            .insert("cone_angle".into(), 0.0);
        for mode in 1..=4 {
            emitter.modules.push(particle_core::ModuleAsset {
                id: "spawn_burst".into(),
                enabled: true,
                stage: ModuleStage::EmitterUpdate,
                parameters: [
                    ("count".into(), 5.0),
                    ("repeat_count".into(), 2.0),
                    ("interval".into(), 0.1),
                    ("layout_mode".into(), mode as f32),
                    ("layout_origin_x".into(), mode as f32 * 5.0),
                    ("layout_radius".into(), 2.0),
                    ("layout_inner_radius".into(), 0.5),
                    ("layout_angle".into(), 180.0),
                    ("layout_rays".into(), 2.0),
                    ("layout_align_velocity".into(), 1.0),
                ]
                .into(),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            });
        }
        emitter.modules.push(particle_core::ModuleAsset {
            id: "spawn_burst".into(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: [
                ("count".into(), 3.0),
                ("repeat_count".into(), 2.0),
                ("interval".into(), 0.1),
            ]
            .into(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        effect
    }

    pub(super) fn assert_matching_layout_particles(expected: &[Particle], actual: &[Particle]) {
        assert_eq!(expected.len(), actual.len());
        let mut unmatched: Vec<_> = actual.iter().collect();
        for cpu in expected {
            let index = unmatched
                .iter()
                .position(|gpu| {
                    cpu.emitter_index == gpu.emitter_index
                        && (cpu.position - gpu.position).length() < 0.0001
                        && (cpu.velocity - gpu.velocity).length() < 0.0001
                })
                .unwrap_or_else(|| {
                    panic!(
                        "no GPU match for position {:?}, velocity {:?}",
                        cpu.position, cpu.velocity
                    )
                });
            unmatched.swap_remove(index);
        }
    }

    #[test]
    fn burst_layout_gpu_requires_consistent_event_schedules() {
        let effect = burst_layout_effect();
        let mut world = crate::CpuParticleWorld::new(effect.seed);
        world.update_with_gpu_tracks(&effect, 0.1, &[]).unwrap();
        let schedules = &world.gpu_emitter_schedules;
        let (mut configs, _) =
            GpuParticleSimulator::build_emitter_configs(schedules, &effect).unwrap();
        assert!(build_burst_records(&effect, schedules, None, &mut configs).is_err());
        let mut events = world.gpu_burst_events.clone();
        events[0].count += 1;
        assert!(
            build_burst_records(&effect, schedules, Some(&events), &mut configs)
                .unwrap_err()
                .contains("does not match")
        );
        events[0].module_index = usize::MAX;
        assert!(
            build_burst_records(&effect, schedules, Some(&events), &mut configs)
                .unwrap_err()
                .contains("invalid GPU burst event")
        );
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn ash_burst_layouts_match_cpu_for_multiple_events_and_rate() {
        for (capacity, angle) in [(128, 180.0), (19, 180.0), (128, 360.0)] {
            let mut effect = burst_layout_effect();
            effect.emitters[0].capacity = capacity;
            for module in effect.emitters[0]
                .modules
                .iter_mut()
                .filter(|module| module.id == "spawn_burst")
            {
                module.parameters.insert("layout_angle".into(), angle);
            }
            let mut cpu = crate::CpuParticleWorld::new(effect.seed);
            let mut scheduling = crate::CpuParticleWorld::new(effect.seed);
            cpu.update(&effect, 0.1).unwrap();
            scheduling
                .update_with_gpu_tracks(&effect, 0.1, &[])
                .unwrap();
            assert_eq!(scheduling.gpu_burst_events.len(), 10);
            let mut gpu = GpuParticleSimulator::new_vulkan().unwrap();
            assert!(gpu
                .simulate(&[], &scheduling.gpu_emitter_schedules, &effect, 0.1)
                .unwrap_err()
                .contains("per-event"));
            let particles = gpu
                .simulate_with_burst_events(
                    &[],
                    &scheduling.gpu_emitter_schedules,
                    &scheduling.gpu_burst_events,
                    &effect,
                    0.1,
                )
                .unwrap();
            assert_matching_layout_particles(&cpu.particles, &particles);

            let mut resident = GpuParticleSimulator::new_vulkan().unwrap();
            let mut cpu = crate::CpuParticleWorld::new(effect.seed);
            let mut scheduling = crate::CpuParticleWorld::new(effect.seed);
            for dt in [0.0, 0.1, 0.8, 0.2] {
                cpu.update(&effect, dt).unwrap();
                scheduling.update_with_gpu_tracks(&effect, dt, &[]).unwrap();
                resident
                    .simulate_resident_with_burst_events(
                        &scheduling.gpu_emitter_schedules,
                        &scheduling.gpu_burst_events,
                        &effect,
                        dt,
                    )
                    .unwrap();
                let count = resident
                    .buffers
                    .draw_args
                    .read_values::<DrawIndirectArgs>(&resident.device, 1)
                    .unwrap()[0]
                    .instance_count as usize;
                let particles: Vec<_> = resident
                    .buffers
                    .compacted
                    .read_values::<GpuParticle>(&resident.device, count)
                    .unwrap()
                    .into_iter()
                    .map(GpuParticle::into_particle)
                    .collect();
                assert_matching_layout_particles(&cpu.particles, &particles);
            }
        }
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn ash_burst_layout_sample_matches_cpu_for_multiple_emitters() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("effects")
            .join("BurstLayouts.ron");
        let effect = particle_core::load_effect(&path).unwrap();
        let mut cpu = crate::CpuParticleWorld::new(effect.seed);
        let mut scheduling = crate::CpuParticleWorld::new(effect.seed);
        cpu.update(&effect, 0.0).unwrap();
        scheduling
            .update_with_gpu_tracks(&effect, 0.0, &[])
            .unwrap();
        let mut gpu = GpuParticleSimulator::new_vulkan().unwrap();
        let particles = gpu
            .simulate_with_burst_events(
                &[],
                &scheduling.gpu_emitter_schedules,
                &scheduling.gpu_burst_events,
                &effect,
                0.0,
            )
            .unwrap();
        assert_matching_layout_particles(&cpu.particles, &particles);
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn enabled_obstacles_are_rejected_before_gpu_update_until_supported() {
        let mut effect = EffectAsset::default();
        effect.emitters[0]
            .obstacles
            .push(particle_core::ObstacleAsset::default());
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        };
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let error = simulator
            .simulate_resident(&[schedule], &effect, 0.1)
            .unwrap_err();
        assert!(error.contains("GPU obstacle simulation is not implemented"));
        effect.emitters[0].obstacles[0].enabled = false;
        simulator
            .simulate_resident(&[schedule], &effect, 0.1)
            .unwrap();
        effect.emitters[0].max_collisions = particle_core::UNLIMITED_COLLISIONS;
        effect.emitters[0].max_frame_contacts = particle_core::UNLIMITED_FRAME_CONTACTS;
        simulator
            .simulate_resident(&[schedule], &effect, 0.1)
            .unwrap();
        effect.emitters[0].max_collisions = 4;
        simulator
            .simulate_resident(&[schedule], &effect, 0.1)
            .unwrap();
        effect.emitters[0].max_collisions = particle_core::DEFAULT_MAX_COLLISIONS;
        effect.emitters[0].max_frame_contacts = 16;
        let error = simulator
            .simulate_resident(&[schedule], &effect, 0.1)
            .unwrap_err();
        assert!(error.contains("custom frame contact limits are not implemented"));
    }

    #[test]
    fn gpu_rejects_scheduled_force_meshes() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules.push(particle_core::ModuleAsset {
            id: "directional_force".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: Default::default(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: Some(particle_core::ForceRegion {
                kind: ForceRegionKind::Mesh,
                mesh_path: Some("volume.obj".into()),
                ..Default::default()
            }),
        });
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        };
        for id in [
            "directional_force",
            "chaos_force",
            "vortex",
            "magnetic_field",
        ] {
            effect.emitters[0].modules.last_mut().unwrap().id = id.into();
            assert!(
                GpuParticleSimulator::build_emitter_configs(&[schedule], &effect)
                    .err()
                    .unwrap()
                    .contains("mesh region")
            );
            assert!(GpuParticleSimulator::build_emitter_configs(&[], &effect).is_ok());
            #[cfg(feature = "wgpu-backend")]
            assert!(wgpu_backend::validate_effect(&effect)
                .unwrap_err()
                .contains("mesh region"));
        }
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_vortex_and_magnetic_fields_match_cpu() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 8;
        effect.emitters[0].modules.clear();
        let particle = Particle {
            position: glam::Vec3::X,
            velocity: glam::Vec3::new(1.0, 0.5, 0.0),
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        };
        let mut gpu = GpuParticleSimulator::new_vulkan().unwrap();
        for id in ["vortex", "magnetic_field"] {
            let parameters: std::collections::BTreeMap<String, f32> = if id == "vortex" {
                [
                    ("strength".into(), 2.0),
                    ("radial_strength".into(), 1.0),
                    ("axial_strength".into(), 0.5),
                    ("radius".into(), 4.0),
                ]
                .into()
            } else {
                [("strength".into(), -2.0)].into()
            };
            for region in [
                None,
                Some(particle_core::ForceRegion {
                    kind: ForceRegionKind::Sphere,
                    radius: 2.0,
                    ..Default::default()
                }),
                Some(particle_core::ForceRegion {
                    kind: ForceRegionKind::Sphere,
                    position: [10.0, 0.0, 0.0],
                    radius: 2.0,
                    ..Default::default()
                }),
                Some(particle_core::ForceRegion {
                    kind: ForceRegionKind::Box,
                    half_extents: [2.0; 3],
                    ..Default::default()
                }),
                Some(particle_core::ForceRegion {
                    kind: ForceRegionKind::Box,
                    position: [10.0, 0.0, 0.0],
                    half_extents: [2.0; 3],
                    ..Default::default()
                }),
            ] {
                effect.emitters[0].modules = vec![particle_core::ModuleAsset {
                    id: id.into(),
                    enabled: true,
                    stage: ModuleStage::ParticleUpdate,
                    parameters: parameters.clone(),
                    curve: None,
                    color_gradient: None,
                    curve_is_absolute: false,
                    force_region: region,
                }];
                for position in [glam::Vec3::ZERO, glam::Vec3::X] {
                    let current = Particle {
                        position,
                        ..particle
                    };
                    let mut cpu = crate::CpuParticleWorld::new(effect.seed);
                    cpu.particles.push(current);
                    cpu.update(&effect, 0.2).unwrap();
                    let output = gpu.simulate(&[current], &[schedule], &effect, 0.2).unwrap();
                    assert!((cpu.particles[0].velocity - output[0].velocity).length() < 1.0e-4);
                    assert!((cpu.particles[0].position - output[0].position).length() < 1.0e-4);
                }
            }
        }
        let chaos = particle_core::ModuleAsset {
            id: "chaos_force".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: [("frequency".into(), 5.0), ("speed".into(), 3.0)].into(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        };
        effect.emitters[0].modules[0].force_region = None;
        effect.emitters[0].modules.push(chaos);
        for _ in 0..2 {
            let mut cpu = crate::CpuParticleWorld::new(effect.seed);
            cpu.particles.push(particle);
            cpu.update(&effect, 0.2).unwrap();
            let output = gpu
                .simulate(&[particle], &[schedule], &effect, 0.2)
                .unwrap();
            assert!((cpu.particles[0].velocity - output[0].velocity).length() < 1.0e-4);
            effect.emitters[0].modules.swap(0, 1);
        }
        effect.emitters[0].modules.pop();
        effect.emitters[0].modules[0].force_region = None;
        effect.emitters[0].modules.extend([
            particle_core::ModuleAsset {
                id: "initialize_particle".into(),
                enabled: true,
                stage: ModuleStage::ParticleSpawn,
                parameters: [
                    ("speed".into(), 2.0),
                    ("life".into(), 3.0),
                    ("direction_x".into(), 1.0),
                    ("direction_y".into(), 0.0),
                    ("cone_angle".into(), 0.0),
                ]
                .into(),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            particle_core::ModuleAsset {
                id: "spawn_burst".into(),
                enabled: true,
                stage: ModuleStage::EmitterUpdate,
                parameters: [("count".into(), 1.0)].into(),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
        ]);
        for id in ["vortex", "magnetic_field"] {
            effect.emitters[0].modules[0].id = id.into();
            effect.emitters[0].modules[0].parameters =
                [("strength".into(), 2.0), ("axial_strength".into(), 0.5)].into();
            let mut cpu = crate::CpuParticleWorld::new(effect.seed);
            cpu.update(&effect, 0.2).unwrap();
            let mut gpu = GpuParticleSimulator::new_vulkan().unwrap();
            let born = gpu
                .simulate(
                    &[],
                    &[GpuEmitterSchedule {
                        burst_count: 1,
                        ..schedule
                    }],
                    &effect,
                    0.2,
                )
                .unwrap();
            assert_eq!(born.len(), 1);
            assert!((cpu.particles[0].velocity - born[0].velocity).length() < 1.0e-4);
        }
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_chaos_force_matches_cpu_for_births_and_updates() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 8;
        effect.emitters[0].modules = vec![
            particle_core::ModuleAsset {
                id: "chaos_force".into(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: [("frequency".into(), 2.0), ("speed".into(), 4.0)].into(),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            particle_core::ModuleAsset {
                id: "initialize_particle".into(),
                enabled: true,
                stage: ModuleStage::ParticleSpawn,
                parameters: [("speed".into(), 0.0), ("life".into(), 3.0)].into(),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
        ];
        let particle = Particle {
            position: glam::Vec3::ZERO,
            velocity: glam::Vec3::ZERO,
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 42,
        };
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        };
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        for (region, expected_speed) in [
            (None, 4.0),
            (
                Some(particle_core::ForceRegion {
                    kind: ForceRegionKind::Sphere,
                    radius: 1.0,
                    ..Default::default()
                }),
                4.0,
            ),
            (
                Some(particle_core::ForceRegion {
                    kind: ForceRegionKind::Sphere,
                    position: [3.0, 0.0, 0.0],
                    radius: 1.0,
                    ..Default::default()
                }),
                0.0,
            ),
            (
                Some(particle_core::ForceRegion {
                    kind: ForceRegionKind::Box,
                    half_extents: [1.0; 3],
                    ..Default::default()
                }),
                4.0,
            ),
            (
                Some(particle_core::ForceRegion {
                    kind: ForceRegionKind::Box,
                    position: [3.0, 0.0, 0.0],
                    half_extents: [1.0; 3],
                    ..Default::default()
                }),
                0.0,
            ),
        ] {
            effect.emitters[0].modules[0].force_region = region;
            let mut cpu = crate::CpuParticleWorld::new(effect.seed);
            cpu.particles.push(particle);
            cpu.update(&effect, 0.5).unwrap();
            let gpu = simulator
                .simulate(&[particle], &[schedule], &effect, 0.5)
                .unwrap();
            assert!((cpu.particles[0].velocity.length() - expected_speed).abs() < 1.0e-5);
            assert!((cpu.particles[0].velocity - gpu[0].velocity).length() < 1.0e-4);
            assert_eq!(gpu[0].random_seed, 42);
        }

        effect.emitters[0].modules[0].force_region = None;
        effect.emitters[0].modules.push(particle_core::ModuleAsset {
            id: "spawn_burst".into(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: [("count".into(), 1.0)].into(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        let mut cpu = crate::CpuParticleWorld::new(effect.seed);
        cpu.update(&effect, 0.5).unwrap();
        let mut gpu_simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let birth_schedule = GpuEmitterSchedule {
            burst_count: 1,
            ..schedule
        };
        let gpu = gpu_simulator
            .simulate(&[], &[birth_schedule], &effect, 0.5)
            .unwrap();
        assert_eq!(gpu.len(), 1);
        assert!((cpu.particles[0].velocity - gpu[0].velocity).length() < 1.0e-4);
        assert_eq!(cpu.particles[0].random_seed, gpu[0].random_seed);
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_directional_force_regions_match_cpu() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 8;
        effect.emitters[0].modules = vec![
            particle_core::ModuleAsset {
                id: "directional_force".into(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: [("x".into(), 2.0)].into(),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            particle_core::ModuleAsset {
                id: "initialize_particle".into(),
                enabled: true,
                stage: ModuleStage::ParticleSpawn,
                parameters: [("speed".into(), 0.0), ("life".into(), 3.0)].into(),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
        ];
        let particle = Particle {
            position: glam::Vec3::ZERO,
            velocity: glam::Vec3::ZERO,
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        };
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        for kind in [ForceRegionKind::Sphere, ForceRegionKind::Box] {
            for (center, expected) in [(0.0, 0.2), (1.0, 0.2), (2.0, 0.0)] {
                effect.emitters[0].modules[0].force_region = Some(particle_core::ForceRegion {
                    kind,
                    position: [center, 0.0, 0.0],
                    radius: 1.0,
                    half_extents: [1.0; 3],
                    ..Default::default()
                });
                let mut cpu = crate::CpuParticleWorld::new(effect.seed);
                cpu.particles.push(particle);
                cpu.update(&effect, 0.1).unwrap();
                let gpu = simulator
                    .simulate(&[particle], &[schedule], &effect, 0.1)
                    .unwrap();
                assert!((cpu.particles[0].velocity.x - expected).abs() < 1.0e-5);
                assert!((gpu[0].velocity.x - expected).abs() < 1.0e-5);

                let mut birth_simulator = GpuParticleSimulator::new_vulkan().unwrap();
                let birth_schedule = GpuEmitterSchedule {
                    burst_count: 1,
                    ..schedule
                };
                let born = birth_simulator
                    .simulate(&[], &[birth_schedule], &effect, 0.1)
                    .unwrap();
                assert_eq!(born.len(), 1);
                assert!((born[0].velocity.x - expected).abs() < 1.0e-5);
            }
        }
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_wormhole_decay_and_restitution_match_cpu() {
        let cases = [
            (
                WormholeDecay::Proportional,
                0.25,
                WormholeVelocity::Preserve,
            ),
            (WormholeDecay::Proportional, 1.0, WormholeVelocity::Random),
            (WormholeDecay::Fixed, 2.0, WormholeVelocity::Random),
            (WormholeDecay::Fixed, 100.0, WormholeVelocity::Preserve),
            (
                WormholeDecay::SpeedDependent,
                0.1,
                WormholeVelocity::Preserve,
            ),
        ];
        let particle = Particle {
            position: glam::Vec3::new(-4.0, 0.0, 0.0),
            velocity: glam::Vec3::new(15.0, 2.0, 0.0),
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        };
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        for (mode, decay, velocity) in cases {
            let mut effect = EffectAsset::default();
            effect.emitters[0].capacity = 4;
            effect.emitters[0].modules.clear();
            effect.emitters[0].wormholes.push(WormholePair {
                direction: WormholeDirection::AToB,
                decay_mode: mode,
                decay,
                velocity,
                rate: 100.0,
                ..WormholePair::default()
            });
            let mut cpu = crate::CpuParticleWorld::new(effect.seed);
            cpu.particles.push(particle);
            cpu.update(&effect, 0.1).unwrap();
            let gpu = simulator
                .simulate(&[particle], &[schedule], &effect, 0.1)
                .unwrap();
            assert!((cpu.particles[0].velocity - gpu[0].velocity).length() < 0.0001);
            assert!((cpu.particles[0].position - gpu[0].position).length() < 0.0001);
            assert_eq!(cpu.particles[0].collision_count, 0);
            assert_eq!(gpu[0].collision_count, 0);
        }
        for (restitution, decay_mode, decay) in [
            (0.0, WormholeDecay::Proportional, 0.0),
            (0.5, WormholeDecay::Proportional, 0.5),
            (1.0, WormholeDecay::Fixed, 2.0),
            (0.5, WormholeDecay::SpeedDependent, 0.1),
            (1.0, WormholeDecay::Fixed, 100.0),
        ] {
            let mut effect = EffectAsset::default();
            effect.emitters[0].capacity = 4;
            effect.emitters[0].modules.clear();
            effect.emitters[0].wormholes.push(WormholePair {
                direction: WormholeDirection::Block,
                restitution,
                decay_mode,
                decay,
                ..WormholePair::default()
            });
            let mut cpu = crate::CpuParticleWorld::new(effect.seed);
            cpu.particles.push(particle);
            cpu.update(&effect, 0.1).unwrap();
            let gpu = simulator
                .simulate(&[particle], &[schedule], &effect, 0.1)
                .unwrap();
            assert!((cpu.particles[0].velocity - gpu[0].velocity).length() < 0.0001);
            assert!((cpu.particles[0].position - gpu[0].position).length() < 0.0001);
            assert_eq!(cpu.particles[0].collision_count, 1);
            assert_eq!(gpu[0].collision_count, 1);
        }
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_collision_count_survives_bridge_and_plane_reflection() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 4;
        effect.emitters[0].max_collisions = particle_core::UNLIMITED_COLLISIONS;
        effect.emitters[0].modules = vec![particle_core::ModuleAsset {
            id: "collision".to_owned(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: std::collections::BTreeMap::from([("plane_y".to_owned(), 0.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        }];
        effect.emitters[0].wormholes.push(WormholePair {
            direction: WormholeDirection::Block,
            ..WormholePair::default()
        });
        let particle = Particle {
            position: glam::Vec3::new(0.0, 0.01, 0.0),
            velocity: -glam::Vec3::Y,
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0x1234_5678,
            ribbon_group: 0,
            random_seed: 0,
        };
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        };
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let result = simulator
            .simulate(&[particle], &[schedule], &effect, 0.1)
            .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].collision_count, 0x1234_5679);
        let saturated = Particle {
            collision_count: u32::MAX,
            ..particle
        };
        let result = simulator
            .simulate(&[saturated], &[schedule], &effect, 0.1)
            .unwrap();
        assert_eq!(result[0].collision_count, u32::MAX);
        effect.emitters[0].max_collisions = u32::MAX;
        let near_limit = Particle {
            collision_count: u32::MAX - 1,
            ..particle
        };
        let result = simulator
            .simulate(&[near_limit], &[schedule], &effect, 0.1)
            .unwrap();
        assert!(result.is_empty());
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_birth_frame_collision_count_survives_resize() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 1;
        effect.emitters[0].modules = vec![
            particle_core::ModuleAsset {
                id: "initialize_particle".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleSpawn,
                parameters: std::collections::BTreeMap::from([
                    ("speed".to_owned(), 1.0),
                    ("life".to_owned(), 10.0),
                    ("direction_y".to_owned(), -1.0),
                    ("cone_angle".to_owned(), 0.0),
                ]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            particle_core::ModuleAsset {
                id: "collision".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: std::collections::BTreeMap::from([("plane_y".to_owned(), 0.1)]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
        ];
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let mut schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 1,
        };
        simulator
            .simulate_resident(&[schedule], &effect, 0.1)
            .unwrap();
        let first = simulator
            .buffers
            .compacted
            .read_values::<GpuParticle>(&simulator.device, 1)
            .unwrap()[0];
        assert_eq!(first.collision_count, 1);
        effect.emitters[0].capacity = 4;
        schedule.burst_count = 0;
        simulator
            .simulate_resident(&[schedule], &effect, 0.1)
            .unwrap();
        let after_resize = simulator
            .buffers
            .compacted
            .read_values::<GpuParticle>(&simulator.device, 1)
            .unwrap()[0];
        assert_eq!(after_resize.collision_count, 1);
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_lifetime_limit_removes_plane_hits_and_counts_surviving_births() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 2;
        effect.emitters[0].max_collisions = 1;
        effect.emitters[0].modules = vec![
            particle_core::ModuleAsset {
                id: "initialize_particle".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleSpawn,
                parameters: std::collections::BTreeMap::from([
                    ("speed".to_owned(), 1.0),
                    ("life".to_owned(), 10.0),
                    ("direction_y".to_owned(), -1.0),
                    ("cone_angle".to_owned(), 0.0),
                ]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            particle_core::ModuleAsset {
                id: "collision".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: std::collections::BTreeMap::from([("plane_y".to_owned(), 0.1)]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
        ];
        let mut other = effect.emitters[0].clone();
        other.id = "unlimited-emitter".to_owned();
        other.max_collisions = particle_core::UNLIMITED_COLLISIONS;
        effect.emitters.push(other);
        let existing = Particle {
            position: glam::Vec3::new(0.0, 0.11, 0.0),
            velocity: -glam::Vec3::Y,
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let schedules = [
            GpuEmitterSchedule {
                emitter_index: 0,
                rate: 0.0,
                burst_count: 1,
            },
            GpuEmitterSchedule {
                emitter_index: 1,
                rate: 0.0,
                burst_count: 1,
            },
        ];
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let result = simulator
            .simulate(&[existing], &schedules, &effect, 0.1)
            .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].emitter_index, 1);
        assert_eq!(result[0].collision_count, 1);
        assert_eq!(simulator.last_spawn_count(), 1);
        assert_eq!(simulator.last_draw_args().instance_count, 1);
        let counts = simulator
            .buffers
            .alive_counts
            .read_values::<u32>(
                &simulator.device,
                simulator.capacity + simulator.emitter_capacity + 2,
            )
            .unwrap();
        assert_eq!(&counts[1..4], &[1, 0, 1]);
        let second_emitter_base = 2 + effect.emitters.len() + effect.emitters[0].capacity as usize;
        assert_eq!(counts[second_emitter_base], 0);
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_lifetime_limit_counts_block_but_not_teleport() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 4;
        effect.emitters[0].max_collisions = 2;
        effect.emitters[0].modules.clear();
        effect.emitters[0].wormholes.push(WormholePair {
            direction: WormholeDirection::Block,
            ..WormholePair::default()
        });
        let particle = Particle {
            position: glam::Vec3::new(-4.0, 0.0, 0.0),
            velocity: glam::Vec3::X * 15.0,
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 1,
            ribbon_group: 0,
            random_seed: 0,
        };
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        };
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let result = simulator
            .simulate(&[particle], &[schedule], &effect, 0.1)
            .unwrap();
        assert!(result.is_empty());
        assert_eq!(simulator.last_draw_args().instance_count, 0);

        effect.emitters[0].wormholes[0].direction = WormholeDirection::AToB;
        let result = simulator
            .simulate(&[particle], &[schedule], &effect, 0.1)
            .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].collision_count, 1);
        assert!(result[0].position.x > 0.0);
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_render_indices_remain_correct_for_births_and_existing_emitters() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 4;
        effect.emitters[0].modules.clear();
        let mut other = effect.emitters[0].clone();
        other.id = "second-emitter".to_owned();
        effect.emitters.push(other);
        let particle = |emitter_index| Particle {
            position: glam::Vec3::ZERO,
            velocity: glam::Vec3::ZERO,
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let mut schedules = [
            GpuEmitterSchedule {
                emitter_index: 0,
                rate: 0.0,
                burst_count: 1,
            },
            GpuEmitterSchedule {
                emitter_index: 1,
                rate: 0.0,
                burst_count: 1,
            },
        ];
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let mut particles = vec![particle(0), particle(1)];
        for frame in 0..2 {
            particles = simulator
                .simulate(&particles, &schedules, &effect, 0.1)
                .unwrap();
            assert_eq!(particles.len(), 4);
            assert_eq!(simulator.last_spawn_count(), if frame == 0 { 2 } else { 0 });
            let counts = simulator
                .buffers
                .alive_counts
                .read_values::<u32>(
                    &simulator.device,
                    simulator.capacity + simulator.emitter_capacity + 2,
                )
                .unwrap();
            for emitter_index in 0..2 {
                let count = counts[emitter_index + 2] as usize;
                assert_eq!(count, 2);
                let base = 2 + effect.emitters.len() + emitter_index * 4;
                for index in &counts[base..base + count] {
                    assert_eq!(particles[*index as usize].emitter_index, emitter_index);
                }
            }
            for schedule in &mut schedules {
                schedule.burst_count = 0;
            }
        }
    }

    #[test]
    fn gpu_emission_rejects_line_spawn_instead_of_emitting_at_origin() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("effects")
            .join("ElectricArc.ron");
        let mut effect = particle_core::load_effect(&path).unwrap();
        effect.emitters[0].track = EmitterTrack::Gpu;
        let schedules = [GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 17,
        }];
        let error = match GpuParticleSimulator::build_emitter_configs(&schedules, &effect) {
            Ok(_) => panic!("GPU line_spawn must be rejected"),
            Err(error) => error,
        };
        assert!(error.contains("GPU line_spawn"));
    }

    #[test]
    fn gpu_emission_rejects_ribbon_instead_of_losing_groups() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].track = EmitterTrack::Gpu;
        effect.emitters[0].renderers[0].kind = "ribbon".to_owned();
        let schedules = [GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        }];
        let error = match GpuParticleSimulator::build_emitter_configs(&schedules, &effect) {
            Ok(_) => panic!("GPU ribbon must be rejected"),
            Err(error) => error,
        };
        assert!(error.contains("GPU ribbon"));
    }

    #[test]
    fn gpu_emission_rejects_beam_instead_of_ignoring_it() {
        let mut effect = EffectAsset::default();
        effect.emitters[0]
            .beam_groups
            .push(particle_core::BeamGroup::default());
        let schedules = [GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        }];
        let error = match GpuParticleSimulator::build_emitter_configs(&schedules, &effect) {
            Ok(_) => panic!("GPU Beam must be rejected"),
            Err(error) => error,
        };
        assert!(error.contains("GPU Beam"));
    }

    #[test]
    fn burst_schedule_shader_compiles() {
        compile_wgsl_stage(
            include_str!("shaders/particle_schedule.wgsl"),
            "schedule_emission",
            naga::ShaderStage::Compute,
        )
        .unwrap();
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_configured_bursts_fire_on_multiple_frames() {
        let mut effect = EffectAsset::default();
        let emitter = &mut effect.emitters[0];
        emitter
            .modules
            .retain(|module| module.id == "initialize_particle");
        emitter.modules.push(particle_core::ModuleAsset {
            id: "spawn_burst".to_owned(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: std::collections::BTreeMap::from([
                ("count".to_owned(), 2.0),
                ("delay".to_owned(), 0.1),
                ("interval".to_owned(), 0.2),
                ("repeat_count".to_owned(), 2.0),
            ]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        let mut world = crate::CpuParticleWorld::new(effect.seed);
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let mut particles = Vec::new();
        for (dt, expected) in [(0.05, 0), (0.1, 2), (0.2, 4), (0.2, 4)] {
            world.update_with_gpu_tracks(&effect, dt, &[]).unwrap();
            particles = simulator
                .simulate(&particles, &world.gpu_emitter_schedules, &effect, dt)
                .unwrap();
            assert_eq!(particles.len(), expected);
        }
    }

    fn validate_wormhole_support(
        effect: &EffectAsset,
        meshes: &HashMap<String, ObjMesh>,
    ) -> Result<(), String> {
        super::validate_gpu_wormholes(
            effect,
            meshes,
            &[GpuEmitterSchedule {
                emitter_index: 0,
                rate: 0.0,
                burst_count: 0,
            }],
        )
    }

    #[test]
    fn wormhole_detection_shader_compiles() {
        compile_wgsl_stage(
            include_str!("shaders/particle_wormhole_detect.wgsl"),
            "detect_wormholes",
            naga::ShaderStage::Compute,
        )
        .unwrap();
        compile_wgsl_stage(
            include_str!("shaders/particle_wormhole_apply.wgsl"),
            "apply_wormholes",
            naga::ShaderStage::Compute,
        )
        .unwrap();
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn wormhole_detection_shader_finds_sphere_and_transformed_mesh_crossings() {
        #[repr(C)]
        #[derive(Clone, Copy, Pod, Zeroable)]
        struct Endpoint {
            world: [f32; 16],
            inverse: [f32; 16],
            radius: f32,
            triangle_offset: u32,
            triangle_count: u32,
            shape: u32,
        }
        #[repr(C)]
        #[derive(Clone, Copy, Pod, Zeroable)]
        struct Pair {
            a: Endpoint,
            b: Endpoint,
            emitter: u32,
            direction: u32,
            block: u32,
            budget: u32,
            velocity: u32,
            padding: [u32; 3],
            limit_padding: [u32; 4],
        }
        #[repr(C)]
        #[derive(Clone, Copy, Pod, Zeroable)]
        struct Triangle {
            a: [f32; 4],
            b: [f32; 4],
            c: [f32; 4],
        }
        #[repr(C)]
        #[derive(Clone, Copy, Pod, Zeroable)]
        struct Segment {
            start: [f32; 4],
            end: [f32; 4],
            emitter: u32,
            padding: [u32; 3],
            velocity_age: [f32; 4],
        }
        #[repr(C)]
        #[derive(Clone, Copy, Pod, Zeroable)]
        struct Candidate {
            normal_t: [f32; 4],
            pair: u32,
            from_a: u32,
            hit: u32,
            padding: u32,
        }
        #[repr(C)]
        #[derive(Clone, Copy, Pod, Zeroable)]
        struct PairState {
            count_a: u32,
            count_b: u32,
            a_to_b: u32,
            b_to_a: u32,
            paired: u32,
            destroyed: u32,
            padding: [u32; 2],
        }
        let endpoint = |transform: glam::Mat4, shape: u32| Endpoint {
            world: transform.to_cols_array(),
            inverse: transform.inverse().to_cols_array(),
            radius: 1.0,
            triangle_offset: 0,
            triangle_count: shape,
            shape,
        };
        let sphere = |x| {
            endpoint(
                glam::Mat4::from_translation(glam::Vec3::new(x, 0.0, 0.0)),
                0,
            )
        };
        let mesh = endpoint(
            glam::Mat4::from_scale_rotation_translation(
                glam::Vec3::new(2.0, 3.0, 1.0),
                glam::Quat::from_euler(glam::EulerRot::XYZ, 0.0, std::f32::consts::FRAC_PI_2, 0.0),
                glam::Vec3::X,
            ),
            1,
        );
        let mut pairs = [
            Pair {
                a: sphere(-2.0),
                b: sphere(2.0),
                emitter: 0,
                direction: 2,
                block: 1,
                budget: 1,
                velocity: 0,
                padding: [0; 3],
                limit_padding: [0; 4],
            },
            Pair {
                a: mesh,
                b: sphere(20.0),
                emitter: 1,
                direction: 0,
                block: 1,
                budget: 1,
                velocity: 0,
                padding: [0; 3],
                limit_padding: [0; 4],
            },
            Pair {
                a: sphere(0.0),
                b: sphere(0.0),
                emitter: 2,
                direction: 2,
                block: 1,
                budget: 1,
                velocity: 0,
                padding: [0; 3],
                limit_padding: [0; 4],
            },
            Pair {
                a: sphere(0.0),
                b: sphere(10.0),
                emitter: 3,
                direction: 3,
                block: 1,
                budget: 0,
                velocity: 0,
                padding: [0, 0, 1.0_f32.to_bits()],
                limit_padding: [0; 4],
            },
            Pair {
                a: sphere(0.0),
                b: sphere(10.0),
                emitter: 4,
                direction: 0,
                block: 1,
                budget: 1,
                velocity: 1,
                padding: [0; 3],
                limit_padding: [0; 4],
            },
            Pair {
                a: sphere(10.0),
                b: sphere(0.0),
                emitter: 5,
                direction: 1,
                block: 1,
                budget: 0,
                velocity: 0,
                padding: [0; 3],
                limit_padding: [0; 4],
            },
            Pair {
                a: sphere(0.0),
                b: sphere(10.0),
                emitter: 6,
                direction: 3,
                block: 0,
                budget: 0,
                velocity: 0,
                padding: [0; 3],
                limit_padding: [0; 4],
            },
            Pair {
                a: sphere(0.0),
                b: sphere(0.0),
                emitter: 2,
                direction: 2,
                block: 1,
                budget: 1,
                velocity: 0,
                padding: [0; 3],
                limit_padding: [0; 4],
            },
        ];
        let triangle = Triangle {
            a: [-0.00001, -0.00001, 0.0, 0.0],
            b: [0.00001, -0.00001, 0.0, 0.0],
            c: [0.0, 0.00001, 0.0, 0.0],
        };
        let segment = |start: [f32; 4], end: [f32; 4], emitter| Segment {
            start,
            end,
            emitter,
            padding: [1, 0, 0],
            velocity_age: [end[0] - start[0], end[1] - start[1], end[2] - start[2], 0.1],
        };
        let segments = [
            segment([-4.0, 0.0, 0.0, 0.0], [-2.5, 0.0, 0.0, 0.0], 0),
            segment([4.0, 0.0, 0.0, 0.0], [2.5, 0.0, 0.0, 0.0], 0),
            segment([-2.0, 0.0, 0.0, 0.0], [-4.0, 0.0, 0.0, 0.0], 0),
            segment([3.0, 0.0, 0.0, 0.0], [-1.0, 0.0, 0.0, 0.0], 1),
            segment([-1.0, 0.0, 0.0, 0.0], [3.0, 0.0, 0.0, 0.0], 1),
            segment([-2.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0], 2),
            segment([-2.0, 0.0, 0.0, 0.0], [0.5, 0.0, 0.0, 0.0], 3),
            segment([-2.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0], 4),
            segment([-2.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0], 5),
            segment([-2.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0], 6),
        ];
        let simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let device = &simulator.device;
        let pipeline = create_compute_pipeline(
            device,
            include_str!("shaders/particle_wormhole_detect.wgsl"),
            "detect_wormholes",
            &[
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::UNIFORM_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
            ],
        )
        .unwrap();
        let count_pipeline = create_compute_pipeline(
            device,
            include_str!("shaders/particle_wormhole_apply.wgsl"),
            "count_pairs",
            &[
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::UNIFORM_BUFFER,
            ],
        )
        .unwrap();
        let apply_pipeline = create_compute_pipeline(
            device,
            include_str!("shaders/particle_wormhole_apply.wgsl"),
            "apply_wormholes",
            &[
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::STORAGE_BUFFER,
                vk::DescriptorType::UNIFORM_BUFFER,
            ],
        )
        .unwrap();
        let storage = vk::BufferUsageFlags::STORAGE_BUFFER;
        let create = |size, usage| {
            VulkanBuffer::create(device, &simulator.memory_properties, size, usage).unwrap()
        };
        let input = create(std::mem::size_of_val(&segments) as u64, storage);
        let config = create(std::mem::size_of_val(&pairs) as u64, storage);
        let geometry = create(std::mem::size_of::<Triangle>() as u64, storage);
        let output = create(
            (segments.len() * std::mem::size_of::<Candidate>()) as u64,
            storage,
        );
        let params = create(16, vk::BufferUsageFlags::UNIFORM_BUFFER);
        let states = create(
            (pairs.len() * std::mem::size_of::<PairState>()) as u64,
            storage,
        );
        states
            .write_bytes(
                device,
                bytemuck::cast_slice(&vec![PairState::zeroed(); pairs.len()]),
            )
            .unwrap();
        input
            .write_bytes(device, bytemuck::cast_slice(&segments))
            .unwrap();
        config
            .write_bytes(device, bytemuck::cast_slice(&pairs))
            .unwrap();
        geometry
            .write_bytes(device, bytemuck::bytes_of(&triangle))
            .unwrap();
        params
            .write_bytes(
                device,
                bytemuck::cast_slice(&[
                    segments.len() as u32,
                    pairs.len() as u32,
                    0,
                    0.1_f32.to_bits(),
                ]),
            )
            .unwrap();
        let pool = simulator.create_descriptor_pool().unwrap();
        let apply_set = simulator
            .create_descriptor_set(
                pool,
                &apply_pipeline,
                &[&input, &config, &output, &states, &params],
            )
            .unwrap();
        let count_set = simulator
            .create_descriptor_set(
                pool,
                &count_pipeline,
                &[&input, &config, &output, &states, &params],
            )
            .unwrap();
        let set = simulator
            .create_descriptor_set(
                pool,
                &pipeline,
                &[&input, &config, &geometry, &output, &params, &states],
            )
            .unwrap();
        let info = vk::CommandBufferAllocateInfo::default()
            .command_pool(simulator.command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let command = unsafe { device.allocate_command_buffers(&info).unwrap()[0] };
        unsafe {
            device
                .begin_command_buffer(command, &vk::CommandBufferBeginInfo::default())
                .unwrap();
            simulator.dispatch(command, &pipeline, set, 1);
            simulator.compute_barrier(command);
            simulator.dispatch(command, &count_pipeline, count_set, 1);
            simulator.compute_barrier(command);
            simulator.dispatch(command, &apply_pipeline, apply_set, 1);
            device.cmd_pipeline_barrier(
                command,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::HOST_READ)],
                &[],
                &[],
            );
            device.end_command_buffer(command).unwrap();
            device
                .queue_submit(
                    simulator.queue,
                    &[vk::SubmitInfo::default().command_buffers(&[command])],
                    vk::Fence::null(),
                )
                .unwrap();
            device.queue_wait_idle(simulator.queue).unwrap();
        }
        let hits = output
            .read_values::<Candidate>(device, segments.len())
            .unwrap();
        assert_eq!((hits[0].hit, hits[0].pair, hits[0].from_a), (1, 0, 1));
        assert!((hits[0].normal_t[3] - 2.0 / 3.0).abs() < 0.00001);
        assert_eq!((hits[1].hit, hits[1].from_a), (1, 0));
        assert_eq!(hits[2].hit, 0);
        assert_eq!((hits[3].hit, hits[4].hit), (1, 1));
        assert!((hits[3].normal_t[3] - 0.5).abs() < 0.00001);
        assert!(hits[3].normal_t[0] > 0.999 && hits[4].normal_t[0] < -0.999);
        assert_eq!((hits[5].hit, hits[5].pair, hits[5].from_a), (1, 2, 1));
        let resolved = input
            .read_values::<Segment>(device, segments.len())
            .unwrap();
        let counts = states
            .read_values::<PairState>(device, pairs.len())
            .unwrap();
        assert_eq!(
            (
                counts[0].a_to_b,
                counts[0].b_to_a,
                counts[0].paired,
                counts[0].destroyed
            ),
            (1, 1, 1, 0)
        );
        let pair_asset = WormholePair {
            rate: 10.0,
            decay: 0.0,
            ..WormholePair::default()
        };
        let mut effect = EffectAsset::default();
        effect.emitters[0].wormholes.push(pair_asset.clone());
        let mut cpu_particles: Vec<_> = segments[..3]
            .iter()
            .map(|segment| Particle {
                position: glam::Vec3::from_array(segment.end[..3].try_into().unwrap()),
                velocity: glam::Vec3::from_array(segment.velocity_age[..3].try_into().unwrap()),
                color: glam::Vec4::ONE,
                size: 1.0,
                age: segment.velocity_age[3],
                life: 3.0,
                alive: true,
                emitter_index: 0,
                collision_count: 0,
                ribbon_group: 0,
                random_seed: 0,
            })
            .collect();
        let previous: Vec<_> = segments[..3]
            .iter()
            .map(|segment| glam::Vec3::from_array(segment.start[..3].try_into().unwrap()))
            .collect();
        let mut cpu_states = HashMap::new();
        crate::wormhole::apply(
            &effect,
            &mut cpu_particles,
            &previous,
            &HashMap::new(),
            &mut cpu_states,
            0.1,
            false,
            0,
        )
        .unwrap();
        let cpu_stats = cpu_states[&pair_asset.id].stats;
        assert_eq!(
            (
                cpu_stats.a_to_b,
                cpu_stats.b_to_a,
                cpu_stats.paired,
                cpu_stats.destroyed
            ),
            (
                counts[0].a_to_b as u64,
                counts[0].b_to_a as u64,
                counts[0].paired as u64,
                counts[0].destroyed as u64
            )
        );
        for (cpu, gpu) in cpu_particles.iter().zip(&resolved) {
            let gpu_position = glam::Vec3::from_array(gpu.end[..3].try_into().unwrap());
            let gpu_velocity = glam::Vec3::from_array(gpu.velocity_age[..3].try_into().unwrap());
            assert!((cpu.position - gpu_position).length() < 0.00001);
            assert!((cpu.velocity - gpu_velocity).length() < 0.00001);
            assert_eq!(cpu.alive, gpu.padding[0] != 0);
        }
        assert!((resolved[0].end[0] - 1.5001).abs() < 0.00001);
        assert!((resolved[1].end[0] + 1.5001).abs() < 0.00001);
        assert_eq!((counts[1].a_to_b, counts[1].destroyed), (1, 1));
        assert_eq!(resolved[3].padding[0] + resolved[4].padding[0], 1);
        assert_eq!(counts[2].a_to_b, 1);
        assert!((resolved[6].end[0] + 1.0001).abs() < 0.00001);
        assert!((resolved[6].velocity_age[0] + 2.5).abs() < 0.00001);
        let random_velocity = glam::Vec3::from_array([
            resolved[7].velocity_age[0],
            resolved[7].velocity_age[1],
            resolved[7].velocity_age[2],
        ]);
        assert!((random_velocity.length() - 2.0).abs() < 0.00001);
        assert_eq!((counts[5].b_to_a, counts[5].destroyed), (0, 1));
        assert_eq!(hits[9].hit, 0);
        for iteration in 0..3 {
            if iteration == 2 {
                pairs[5].budget = 1;
                config
                    .write_bytes(device, bytemuck::cast_slice(&pairs))
                    .unwrap();
            }
            input
                .write_bytes(device, bytemuck::cast_slice(&segments))
                .unwrap();
            states
                .write_bytes(
                    device,
                    bytemuck::cast_slice(&vec![PairState::zeroed(); pairs.len()]),
                )
                .unwrap();
            unsafe {
                device
                    .queue_submit(
                        simulator.queue,
                        &[vk::SubmitInfo::default().command_buffers(&[command])],
                        vk::Fence::null(),
                    )
                    .unwrap();
                device.queue_wait_idle(simulator.queue).unwrap();
            }
        }
        let counts = states
            .read_values::<PairState>(device, pairs.len())
            .unwrap();
        assert_eq!((counts[5].b_to_a, counts[5].destroyed), (1, 0));
        unsafe {
            device.free_command_buffers(simulator.command_pool, &[command]);
            device.destroy_descriptor_pool(pool, None);
            device.destroy_pipeline(pipeline.pipeline, None);
            device.destroy_pipeline_layout(pipeline.layout, None);
            device.destroy_descriptor_set_layout(pipeline.descriptor_layout, None);
            device.destroy_pipeline(apply_pipeline.pipeline, None);
            device.destroy_pipeline_layout(apply_pipeline.layout, None);
            device.destroy_descriptor_set_layout(apply_pipeline.descriptor_layout, None);
            device.destroy_pipeline(count_pipeline.pipeline, None);
            device.destroy_pipeline_layout(count_pipeline.layout, None);
            device.destroy_descriptor_set_layout(count_pipeline.descriptor_layout, None);
        }
        for buffer in [&input, &config, &geometry, &output, &params, &states] {
            buffer.destroy(device);
        }
    }

    #[test]
    fn enabled_gpu_wormholes_validate_mesh_paths() {
        let mut effect = EffectAsset::default();
        let mut pair = WormholePair::default();
        pair.id = "gate".to_owned();
        pair.a.shape = WormholeShape::Mesh;
        effect.emitters[0].wormholes.push(pair);
        let mut meshes = HashMap::new();
        assert!(validate_wormhole_support(&effect, &meshes)
            .unwrap_err()
            .contains("has no OBJ asset path"));

        effect.emitters[0].wormholes[0].a.mesh_path = Some("gate.obj".to_owned());
        assert!(validate_wormhole_support(&effect, &meshes)
            .unwrap_err()
            .contains("missing OBJ asset 'gate.obj'"));
        meshes.insert(
            "gate.obj".to_owned(),
            ObjMesh::from_obj_str("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap(),
        );
        assert!(validate_wormhole_support(&effect, &meshes).is_ok());
        effect.emitters[0].wormholes[0].enabled = false;
        assert!(validate_wormhole_support(&effect, &HashMap::new()).is_ok());
        effect.emitters[0].wormholes[0].enabled = true;
        effect.emitters[0].track = EmitterTrack::Cpu;
        assert!(validate_wormhole_support(&effect, &HashMap::new()).is_ok());
    }

    #[test]
    fn gpu_wormhole_validation_checks_cpu_geometry_constraints() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].wormholes.push(WormholePair::default());
        let pair = &mut effect.emitters[0].wormholes[0];
        pair.rate = f32::NAN;
        assert!(validate_wormhole_support(&effect, &HashMap::new())
            .unwrap_err()
            .contains("invalid rate"));
        let pair = &mut effect.emitters[0].wormholes[0];
        pair.rate = 1.0;
        pair.b.scale[0] = 0.0;
        assert!(validate_wormhole_support(&effect, &HashMap::new())
            .unwrap_err()
            .contains("endpoint B has an invalid transform"));
        let pair = &mut effect.emitters[0].wormholes[0];
        pair.b.scale[0] = 1.0;
        pair.b.shape = WormholeShape::Mesh;
        pair.b.mesh_path = Some("empty.obj".to_owned());
        let meshes = HashMap::from([(
            "empty.obj".to_owned(),
            ObjMesh::from_obj_str("v 0 0 0\n").unwrap(),
        )]);
        assert!(validate_wormhole_support(&effect, &meshes)
            .unwrap_err()
            .contains("no non-degenerate triangles"));
        let meshes = HashMap::from([(
            "empty.obj".to_owned(),
            ObjMesh::from_obj_str("v 0 0 0\nv 1 0 0\nv 2 0 0\nf 1 2 3\n").unwrap(),
        )]);
        assert!(validate_wormhole_support(&effect, &meshes)
            .unwrap_err()
            .contains("invalid vertices or no non-degenerate triangles"));
        assert!(ObjMesh::from_obj_str("v NaN 0 0\n").is_err());
    }

    #[test]
    fn gpu_wormhole_mesh_budget_is_checked_before_submission() {
        let contents = format!("v 0 0 0\nv 1 0 0\nv 0 1 0\n{}", "f 1 2 3\n".repeat(320));
        let meshes =
            HashMap::from([("gate.obj".into(), ObjMesh::from_obj_str(&contents).unwrap())]);
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 100_000;
        let mut pair = WormholePair::default();
        pair.a.shape = WormholeShape::Mesh;
        pair.a.mesh_path = Some("gate.obj".into());
        effect.emitters[0].wormholes.push(pair);
        assert_eq!(
            gpu_wormhole_mesh_work(&effect.emitters[0], &meshes),
            32_000_000
        );
        assert!(validate_wormhole_support(&effect, &meshes).is_ok());
        effect.emitters[0].capacity += 1;
        assert!(validate_wormhole_support(&effect, &meshes)
            .unwrap_err()
            .contains("exceeds the mesh budget"));
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn rejected_wormholes_do_not_reset_resident_particles() {
        let mut effect = EffectAsset::default();
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 1,
        };
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        simulator
            .simulate_resident(&[schedule], &effect, 0.01)
            .unwrap();
        let before = simulator
            .buffers
            .alive_counts
            .read_values::<u32>(&simulator.device, 2)
            .unwrap()[1];
        assert_eq!(before, 1);
        let mut pair = WormholePair::default();
        pair.a.shape = WormholeShape::Mesh;
        pair.a.mesh_path = Some("missing.obj".into());
        effect.emitters[0].wormholes.push(pair);
        assert!(simulator.simulate(&[], &[schedule], &effect, 0.01).is_err());
        assert!(simulator.resident_initialized);
        effect.emitters[0].wormholes.clear();
        simulator
            .simulate_resident(
                &[GpuEmitterSchedule {
                    emitter_index: 0,
                    rate: 0.0,
                    burst_count: 0,
                }],
                &effect,
                0.01,
            )
            .unwrap();
        let after = simulator
            .buffers
            .alive_counts
            .read_values::<u32>(&simulator.device, 2)
            .unwrap()[1];
        assert_eq!(after, before);
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_wormholes_rebuild_particles_and_draw_counts() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 8;
        effect.emitters[0].modules.clear();
        let pair = WormholePair {
            rate: 10.0,
            ..WormholePair::default()
        };
        effect.emitters[0].wormholes.push(pair.clone());
        let particle = |position, velocity| Particle {
            position,
            velocity,
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let particles = [
            particle(glam::Vec3::new(-4.0, 0.0, 0.0), glam::Vec3::X * 15.0),
            particle(glam::Vec3::new(-4.0, 0.1, 0.0), glam::Vec3::X * 15.0),
            particle(glam::Vec3::new(-4.0, -0.1, 0.0), glam::Vec3::X * 15.0),
            particle(glam::Vec3::new(4.0, 0.0, 0.0), -glam::Vec3::X * 15.0),
        ];
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        };
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let result = simulator
            .simulate(&particles, &[schedule], &effect, 0.1)
            .unwrap();
        assert_eq!(result.len(), 3);
        assert_eq!(simulator.last_draw_args().instance_count, 3);
        assert_eq!(
            simulator.wormhole_stats()[&pair.id],
            GpuWormholeStats {
                a_to_b: 2,
                b_to_a: 1,
                paired: 1,
                destroyed: 1,
            }
        );
        assert_eq!(
            result
                .iter()
                .filter(|particle| particle.position.x > 0.0)
                .count(),
            2
        );
        assert_eq!(
            result
                .iter()
                .filter(|particle| particle.position.x < 0.0)
                .count(),
            1
        );
        let counts = simulator
            .buffers
            .alive_counts
            .read_values::<u32>(
                &simulator.device,
                simulator.capacity + simulator.emitter_capacity + 2,
            )
            .unwrap();
        assert_eq!(counts[2], 3);
        for &index in &counts[3..6] {
            assert!((index as usize) < result.len());
        }
        simulator.reset();
        assert!(simulator.wormhole_stats().is_empty());
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_wormhole_parallel_quota_handles_100k_and_sparse_frames() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 100_000;
        effect.emitters[0].modules.clear();
        let pair = WormholePair {
            rate: 0.0,
            ..WormholePair::default()
        };
        effect.emitters[0].wormholes.push(pair.clone());
        let particle = |position, velocity| Particle {
            position,
            velocity,
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let from_a = particle(glam::Vec3::new(-4.0, 0.0, 0.0), glam::Vec3::X * 15.0);
        let from_b = particle(glam::Vec3::new(4.0, 0.0, 0.0), -glam::Vec3::X * 15.0);
        let mut particles = vec![from_a; 60_000];
        particles.extend(std::iter::repeat(from_b).take(40_000));
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        };
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        simulator.set_gpu_stage_profiling_enabled(true);
        simulator.simulate(&[], &[schedule], &effect, 0.1).unwrap();
        let start = std::time::Instant::now();
        let output = simulator
            .simulate(&particles, &[schedule], &effect, 0.1)
            .unwrap();
        let full_elapsed = start.elapsed();
        simulator.poll_gpu_timings().unwrap();
        let full_stages = simulator.last_gpu_stage_times_ms();
        assert_eq!(output.len(), 80_000);
        assert_eq!(
            simulator.wormhole_stats()[&pair.id],
            GpuWormholeStats {
                a_to_b: 40_000,
                b_to_a: 40_000,
                paired: 40_000,
                destroyed: 20_000,
            }
        );
        let start = std::time::Instant::now();
        let output = simulator
            .simulate(&[from_a, from_b], &[schedule], &effect, 0.1)
            .unwrap();
        let sparse_elapsed = start.elapsed();
        simulator.poll_gpu_timings().unwrap();
        let sparse_stages = simulator.last_gpu_stage_times_ms();
        assert_eq!(output.len(), 2);
        assert_eq!(
            simulator.wormhole_stats()[&pair.id],
            GpuWormholeStats {
                a_to_b: 40_001,
                b_to_a: 40_001,
                paired: 40_001,
                destroyed: 20_000,
            }
        );
        let dispatch = simulator
            .buffers
            .update_dispatch_args
            .read_values::<u32>(&simulator.device, 3)
            .unwrap();
        assert_eq!(dispatch, [1, 1, 1]);
        eprintln!(
            "{}: 100k active: {full_elapsed:?}, GPU stages {full_stages:?}; 2 active with 100k configured: {sparse_elapsed:?}, GPU stages {sparse_stages:?} (synchronous simulation incl. transfers)",
            simulator.adapter_name()
        );
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_wormhole_empty_frames_preserve_indirect_dispatch() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 256;
        effect.emitters[0]
            .modules
            .retain(|module| module.id == "initialize_particle");
        let init = &mut effect.emitters[0].modules[0];
        init.parameters.insert("direction_x".into(), 1.0);
        init.parameters.insert("direction_y".into(), 0.0);
        init.parameters.insert("speed".into(), 20.0);
        init.parameters.insert("cone_angle".into(), 0.0);
        let mut pair = WormholePair::default();
        pair.a.position = [2.0, 0.0, 0.0];
        pair.a.radius = 0.5;
        pair.rate = 0.0;
        effect.emitters[0].wormholes.push(pair.clone());
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let schedule = |burst_count| GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count,
        };
        effect.emitters[0].wormholes[0].enabled = false;
        simulator
            .simulate_resident(&[schedule(0)], &effect, 0.1)
            .unwrap();
        assert!(simulator.wormhole_pipelines.is_none());
        effect.emitters[0].wormholes[0].enabled = true;
        simulator
            .simulate_resident(&[schedule(0)], &effect, 0.1)
            .unwrap();
        assert_eq!(
            simulator
                .buffers
                .update_dispatch_args
                .read_values::<u32>(&simulator.device, 3)
                .unwrap(),
            [0, 1, 1]
        );
        simulator
            .simulate_resident(&[schedule(1)], &effect, 0.1)
            .unwrap();
        assert_eq!(simulator.wormhole_stats()[&pair.id].destroyed, 1);
        assert_eq!(
            simulator
                .buffers
                .draw_args
                .read_values::<DrawIndirectArgs>(&simulator.device, 1)
                .unwrap()[0]
                .instance_count,
            0
        );
        effect.emitters[0].wormholes[0].enabled = false;
        simulator.reset_emission_state();
        simulator
            .simulate_resident(&[schedule(1)], &effect, 0.1)
            .unwrap();
        assert_eq!(
            simulator
                .buffers
                .draw_args
                .read_values::<DrawIndirectArgs>(&simulator.device, 1)
                .unwrap()[0]
                .instance_count,
            1
        );
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_wormhole_parallel_counts_multiple_pairs_independently() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 512;
        effect.emitters[0].modules.clear();
        let first = WormholePair {
            rate: 0.0,
            ..WormholePair::default()
        };
        let mut second = WormholePair {
            rate: 0.0,
            ..WormholePair::default()
        };
        second.a.position = [-20.0, 0.0, 0.0];
        second.b.position = [20.0, 0.0, 0.0];
        effect.emitters[0].wormholes = vec![first.clone(), second.clone()];
        let particle = |x, velocity| Particle {
            position: glam::Vec3::new(x, 0.0, 0.0),
            velocity: glam::Vec3::X * velocity,
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let mut particles = Vec::new();
        particles.extend(std::iter::repeat(particle(-4.0, 15.0)).take(150));
        particles.extend(std::iter::repeat(particle(4.0, -15.0)).take(50));
        particles.extend(std::iter::repeat(particle(-22.0, 15.0)).take(100));
        particles.extend(std::iter::repeat(particle(22.0, -15.0)).take(200));
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        };
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let output = simulator
            .simulate(&particles, &[schedule], &effect, 0.1)
            .unwrap();
        assert_eq!(output.len(), 300);
        assert_eq!(
            simulator.wormhole_stats()[&first.id],
            GpuWormholeStats {
                a_to_b: 50,
                b_to_a: 50,
                paired: 50,
                destroyed: 100,
            }
        );
        assert_eq!(
            simulator.wormhole_stats()[&second.id],
            GpuWormholeStats {
                a_to_b: 100,
                b_to_a: 100,
                paired: 100,
                destroyed: 100,
            }
        );
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_wormhole_spawn_count_excludes_destroyed_existing_particles() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 4;
        effect.emitters[0]
            .modules
            .retain(|module| module.id == "initialize_particle");
        let init = &mut effect.emitters[0].modules[0];
        init.parameters.insert("direction_x".into(), 1.0);
        init.parameters.insert("direction_y".into(), 0.0);
        init.parameters.insert("speed".into(), 2.0);
        init.parameters.insert("cone_angle".into(), 0.0);
        let pair = WormholePair {
            rate: 0.0,
            ..WormholePair::default()
        };
        effect.emitters[0].wormholes.push(pair);
        let particle = Particle {
            position: glam::Vec3::new(-4.0, 0.0, 0.0),
            velocity: glam::Vec3::X * 15.0,
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let output = simulator
            .simulate(
                &[particle],
                &[GpuEmitterSchedule {
                    emitter_index: 0,
                    rate: 0.0,
                    burst_count: 1,
                }],
                &effect,
                0.1,
            )
            .unwrap();
        assert_eq!(output.len(), 1);
        assert_eq!(simulator.last_spawn_count(), 1);
        assert!((output[0].position.x - 0.2).abs() < 0.0001);
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_wormhole_handles_birth_frame_in_resident_simulation() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 4;
        effect.emitters[0]
            .modules
            .retain(|module| module.id == "initialize_particle");
        let init = &mut effect.emitters[0].modules[0];
        init.parameters.insert("direction_x".into(), 1.0);
        init.parameters.insert("direction_y".into(), 0.0);
        init.parameters.insert("direction_z".into(), 0.0);
        init.parameters.insert("speed".into(), 20.0);
        init.parameters.insert("cone_angle".into(), 0.0);
        let mut pair = WormholePair::default();
        pair.a.position = [2.0, 0.0, 0.0];
        pair.a.radius = 0.5;
        pair.b.position = [10.0, 0.0, 0.0];
        pair.direction = WormholeDirection::Both;
        pair.rate = 100.0;
        effect.emitters[0].wormholes.push(pair.clone());
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        simulator
            .simulate_resident(
                &[GpuEmitterSchedule {
                    emitter_index: 0,
                    rate: 0.0,
                    burst_count: 1,
                }],
                &effect,
                0.1,
            )
            .unwrap();
        let particles = simulator
            .buffers
            .compacted
            .read_values::<GpuParticle>(&simulator.device, 1)
            .unwrap();
        assert!((particles[0].position_age[0] - 10.0001).abs() < 0.0001);
        assert_eq!(simulator.wormhole_stats()[&pair.id].a_to_b, 1);
        let args = simulator
            .buffers
            .draw_args
            .read_values::<DrawIndirectArgs>(&simulator.device, 2)
            .unwrap();
        assert_eq!((args[0].instance_count, args[1].instance_count), (1, 1));
        effect.emitters[0].capacity = 8;
        simulator
            .simulate_resident(
                &[GpuEmitterSchedule {
                    emitter_index: 0,
                    rate: 0.0,
                    burst_count: 0,
                }],
                &effect,
                0.1,
            )
            .unwrap();
        let particles = simulator
            .buffers
            .compacted
            .read_values::<GpuParticle>(&simulator.device, 1)
            .unwrap();
        assert!((particles[0].position_age[0] - 11.8001).abs() < 0.0001);
        assert_eq!(simulator.wormhole_stats()[&pair.id].a_to_b, 1);
        assert_eq!(simulator.wormhole_stats()[&pair.id].b_to_a, 0);
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_wormhole_transformed_mesh_and_block_reflection() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 4;
        effect.emitters[0].modules.clear();
        let mut pair = WormholePair::default();
        pair.a.shape = WormholeShape::Mesh;
        pair.a.mesh_path = Some("plane.obj".into());
        pair.a.position = [1.0, 0.0, 0.0];
        pair.a.rotation_degrees = [0.0, 90.0, 0.0];
        pair.a.scale = [2.0, 3.0, 1.0];
        pair.b.shape = WormholeShape::Mesh;
        pair.b.mesh_path = Some("plane.obj".into());
        pair.b.position = [10.0, 0.0, 0.0];
        pair.b.rotation_degrees = [0.0, 0.0, 90.0];
        pair.b.scale = [1.0, 2.0, 1.0];
        pair.direction = WormholeDirection::AToB;
        pair.rate = 100.0;
        effect.emitters[0].wormholes.push(pair.clone());
        let mesh = ObjMesh::from_obj_str("v -1 -1 0\nv 1 -1 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        simulator.set_wormhole_meshes(HashMap::from([("plane.obj".into(), mesh)]));
        let particle = Particle {
            position: glam::Vec3::new(3.0, 0.0, 0.0),
            velocity: glam::Vec3::new(-40.0, 0.0, 0.0),
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        };
        let result = simulator
            .simulate(&[particle], &[schedule], &effect, 0.1)
            .unwrap();
        assert_eq!(result.len(), 1);
        assert!((result[0].position - glam::Vec3::new(9.9999, 0.0, -2.0)).length() < 0.0001);
        assert_eq!(result[0].velocity, particle.velocity * 0.9);
        effect.emitters[0].wormholes[0].direction = WormholeDirection::BToA;
        let reverse = Particle {
            position: glam::Vec3::new(10.0, 0.0, 1.0),
            velocity: -glam::Vec3::Z * 20.0,
            ..particle
        };
        let result = simulator
            .simulate(&[reverse], &[schedule], &effect, 0.1)
            .unwrap();
        assert!(result[0].position.length() < 0.0002);
        assert_eq!(simulator.wormhole_stats()[&pair.id].b_to_a, 1);
        effect.emitters[0].wormholes[0].direction = WormholeDirection::Block;
        let result = simulator
            .simulate(&[particle], &[schedule], &effect, 0.1)
            .unwrap();
        assert!((result[0].position.x - 1.0001).abs() < 0.0001);
        assert!((result[0].velocity.x - 36.0).abs() < 0.0001);
        assert_eq!(simulator.wormhole_stats()[&pair.id].a_to_b, 1);
        effect.emitters[0].wormholes[0].block = WormholeBlock::PassThrough;
        let result = simulator
            .simulate(&[particle], &[schedule], &effect, 0.1)
            .unwrap();
        assert!((result[0].position.x + 1.0).abs() < 0.0001);
        assert_eq!(result[0].velocity, particle.velocity);
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_wormhole_fraction_and_inactive_emitters() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 4;
        effect.emitters[0].modules.clear();
        let mut pair = WormholePair::default();
        pair.a.position = [0.0; 3];
        pair.b.position = [10.0, 0.0, 0.0];
        pair.direction = WormholeDirection::AToB;
        pair.rate = 2.5;
        effect.emitters[0].wormholes.push(pair.clone());
        let mut other = EmitterAsset::default();
        other.track = EmitterTrack::Cpu;
        other.wormholes.push(WormholePair::default());
        other.wormholes[0].a.shape = WormholeShape::Mesh;
        other.wormholes[0].a.mesh_path = Some("missing.obj".into());
        effect.emitters.push(other.clone());
        other.track = EmitterTrack::Gpu;
        effect.emitters.push(other);
        let particle = Particle {
            position: glam::Vec3::new(-2.0, 0.0, 0.0),
            velocity: glam::Vec3::X * 20.0,
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        };
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        for frame in 0..4 {
            let output = simulator
                .simulate(&[particle], &[schedule], &effect, 0.1)
                .unwrap();
            assert_eq!(output.len(), usize::from(frame == 3));
        }
        assert_eq!(
            simulator.wormhole_stats()[&pair.id],
            GpuWormholeStats {
                a_to_b: 1,
                b_to_a: 0,
                paired: 0,
                destroyed: 3,
            }
        );
        effect.emitters[0].wormholes[0].enabled = false;
        let output = simulator
            .simulate(&[particle], &[schedule], &effect, 0.1)
            .unwrap();
        assert_eq!(output.len(), 1);
        assert!(output[0].position.x.abs() < 0.00001);
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_wormhole_selects_earliest_pair_and_tie_prefers_a() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 4;
        effect.emitters[0].modules.clear();
        let mut far = WormholePair::default();
        far.a.position = [0.0, 0.0, 0.0];
        far.b.position = [10.0, 0.0, 0.0];
        far.rate = 100.0;
        let mut near = WormholePair::default();
        near.a.position = [-2.0, 0.0, 0.0];
        near.b.position = [20.0, 0.0, 0.0];
        near.rate = 100.0;
        effect.emitters[0].wormholes = vec![far.clone(), near.clone()];
        let particle = Particle {
            position: glam::Vec3::new(-5.0, 0.0, 0.0),
            velocity: glam::Vec3::X * 60.0,
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let schedule = GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 0,
        };
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let result = simulator
            .simulate(&[particle], &[schedule], &effect, 0.1)
            .unwrap();
        assert!((result[0].position.x - 23.0001).abs() < 0.0001);
        assert_eq!(simulator.wormhole_stats()[&far.id].a_to_b, 0);
        assert_eq!(simulator.wormhole_stats()[&near.id].a_to_b, 1);
        effect.emitters[0].wormholes[0].b.position = far.a.position;
        effect.emitters[0].wormholes[1].a.position = far.a.position;
        simulator.reset();
        let result = simulator
            .simulate(&[particle], &[schedule], &effect, 0.1)
            .unwrap();
        assert!((result[0].position.x - 1.0001).abs() < 0.0001);
        assert_eq!(simulator.wormhole_stats()[&far.id].a_to_b, 1);
        assert_eq!(simulator.wormhole_stats()[&far.id].b_to_a, 0);
        assert_eq!(simulator.wormhole_stats()[&near.id].a_to_b, 0);
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_wormhole_random_velocity_matches_cpu_for_one_particle() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 4;
        effect.emitters[0].modules.clear();
        let mut pair = WormholePair::default();
        pair.velocity = WormholeVelocity::Random;
        pair.direction = WormholeDirection::AToB;
        pair.rate = 100.0;
        effect.emitters[0].wormholes.push(pair);
        let particle = Particle {
            position: glam::Vec3::new(-4.0, 0.0, 0.0),
            velocity: glam::Vec3::X * 15.0,
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let mut expected = [Particle {
            position: particle.position + particle.velocity * 0.1,
            age: 0.1,
            ..particle
        }];
        crate::wormhole::apply(
            &effect,
            &mut expected,
            &[particle.position],
            &HashMap::new(),
            &mut HashMap::new(),
            0.1,
            false,
            effect.seed,
        )
        .unwrap();
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let result = simulator
            .simulate(
                &[particle],
                &[GpuEmitterSchedule {
                    emitter_index: 0,
                    rate: 0.0,
                    burst_count: 0,
                }],
                &effect,
                0.1,
            )
            .unwrap();
        assert!((result[0].velocity - expected[0].velocity).length() < 0.0001);
        assert!((result[0].position - expected[0].position).length() < 0.0001);
        assert!((result[0].velocity.length() - 13.5).abs() < 0.0001);
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn vulkan_wormhole_rebuilds_multi_emitter_render_indices() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 2;
        effect.emitters[0].modules.clear();
        let mut pair = WormholePair::default();
        pair.a.position = [0.0; 3];
        pair.b.position = [10.0, 0.0, 0.0];
        pair.direction = WormholeDirection::AToB;
        pair.rate = 100.0;
        effect.emitters[0].wormholes.push(pair);
        let mut other = EmitterAsset::default();
        other.capacity = 2;
        other.modules.clear();
        effect.emitters.push(other);
        let particle = Particle {
            position: glam::Vec3::new(-2.0, 0.0, 0.0),
            velocity: glam::Vec3::X * 20.0,
            color: glam::Vec4::ONE,
            size: 1.0,
            age: 0.0,
            life: 3.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let schedules = [
            GpuEmitterSchedule {
                emitter_index: 0,
                rate: 0.0,
                burst_count: 0,
            },
            GpuEmitterSchedule {
                emitter_index: 1,
                rate: 0.0,
                burst_count: 0,
            },
        ];
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let output = simulator
            .simulate(
                &[
                    particle,
                    Particle {
                        emitter_index: 1,
                        ..particle
                    },
                ],
                &schedules,
                &effect,
                0.1,
            )
            .unwrap();
        let counts = simulator
            .buffers
            .alive_counts
            .read_values::<u32>(
                &simulator.device,
                simulator.capacity + simulator.emitter_capacity + 2,
            )
            .unwrap();
        let args = simulator
            .buffers
            .draw_args
            .read_values::<DrawIndirectArgs>(&simulator.device, 3)
            .unwrap();
        assert_eq!((args[1].instance_count, args[2].instance_count), (1, 1));
        assert_eq!(output[counts[4] as usize].emitter_index, 0);
        assert_eq!(output[counts[6] as usize].emitter_index, 1);
        assert!(output[counts[4] as usize].position.x > 9.0);
        assert!(output[counts[6] as usize].position.x.abs() < 0.0001);
    }

    #[test]
    fn timestamp_duration_handles_counter_wrap() {
        assert_eq!(timestamp_elapsed_ms(250, 5, 8, 1_000_000.0), 11.0);
        assert_eq!(timestamp_elapsed_ms(u64::MAX - 2, 1, 64, 500_000.0), 2.0);
    }

    #[test]
    fn gpu_particle_layout_matches_shader_storage_layout() {
        assert_eq!(std::mem::size_of::<GpuParticle>(), 112);
        assert_eq!(std::mem::size_of::<SimParams>(), 16);
        assert_eq!(std::mem::size_of::<GpuEmitterConfig>(), 144);
        assert_eq!(std::mem::size_of::<GpuForce>(), 96);
        assert_eq!(std::mem::size_of::<GpuVisualSample>(), 32);
        // 7 基础 vec4 + 9 雾 vec4 = 16 vec4 = 256 字节；
        // naga immediate slot 位掩码上限 64 标量，恰好用满（不可再加 vec4）。
        assert_eq!(std::mem::size_of::<SpritePushConstants>(), 256);
    }

    #[test]
    fn sprite_shader_compiles_to_spirv() {
        let shader = include_str!("shaders/particle_sprite.wgsl");
        compile_wgsl_stage(shader, "vs_main", naga::ShaderStage::Vertex).unwrap();
        compile_wgsl_stage(shader, "fs_main", naga::ShaderStage::Fragment).unwrap();
    }

    #[test]
    fn sprite_shader_carries_all_engine_fog_formulas() {
        // E1 契约：编辑器 GPU sprite shader 必须与引擎 gpu_particle.wgsl 同源。
        // 缺任一片段则说明预览会退化成"只有圆形 alpha"的示意图。
        let shader = include_str!("shaders/particle_sprite.wgsl");
        for token in [
            "fn fog_soft_falloff",
            "fn fog_height_band",
            "fn fog_noise_alpha",
            "fn fog_pulse_brightness",
            "fn fog_lighting_rgb",
            "fn fog_density_alpha",
            "fn fog_gobo_pattern",
            "fn fog_gobo_rgb",
            "let fog_mode = u32(draw.fog.x + 0.5)",
            "if fog_mode == 2u",
            "if fog_mode == 8u",
            "let alpha = fog_density_alpha",
        ] {
            assert!(
                shader.contains(token),
                "sprite shader 缺少雾契约片段: {token}"
            );
        }
    }

    #[test]
    fn sprite_fog_params_default_is_legacy_neutral() {
        // 缺省（旧 draw）必须是恒等：无雾模式、密度 1、抑制 0、无溶解、无脉动。
        let f = SpriteFogParams::default();
        assert_eq!(f.fog[0], 0.0, "缺省雾模式必须为 None");
        assert_eq!(
            f.density_dissolve[0], 1.0,
            "密度必须恒等（否则 alpha 归零）"
        );
        assert_eq!(f.density_dissolve[1], 0.0, "超叠抑制必须关闭");
        assert_eq!(f.density_dissolve[2], 0.0, "dissolve 必须关闭");
        assert_eq!(f.light_tint, [1.0, 1.0, 1.0, 1.0], "受光必须恒等");
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn ash_creates_the_indirect_sprite_graphics_pipeline() {
        let simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let attachments = [vk::AttachmentDescription::default()
            .format(vk::Format::R8G8B8A8_UNORM)
            .samples(vk::SampleCountFlags::TYPE_1)
            .load_op(vk::AttachmentLoadOp::DONT_CARE)
            .store_op(vk::AttachmentStoreOp::STORE)
            .initial_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .final_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)];
        let color_refs = [vk::AttachmentReference::default()
            .attachment(0)
            .layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)];
        let subpasses = [vk::SubpassDescription::default()
            .pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS)
            .color_attachments(&color_refs)];
        let render_pass_info = vk::RenderPassCreateInfo::default()
            .attachments(&attachments)
            .subpasses(&subpasses);
        let render_pass = unsafe {
            simulator
                .device
                .create_render_pass(&render_pass_info, None)
                .unwrap()
        };
        let pipeline = create_sprite_render_pipeline(&simulator.device, render_pass).unwrap();
        unsafe {
            simulator.device.destroy_pipeline(pipeline.pipeline, None);
            simulator
                .device
                .destroy_pipeline_layout(pipeline.layout, None);
            simulator
                .device
                .destroy_descriptor_pool(pipeline.descriptor_pool, None);
            simulator
                .device
                .destroy_descriptor_set_layout(pipeline.descriptor_layout, None);
            simulator.device.destroy_render_pass(render_pass, None);
        }
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn ash_resident_simulation_keeps_indirect_sprite_data_on_gpu() {
        let effect = EffectAsset::default();
        let schedule = [GpuEmitterSchedule {
            emitter_index: 0,
            rate: 100.0,
            burst_count: 0,
        }];
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();

        simulator
            .simulate_resident(&schedule, &effect, 0.1)
            .unwrap();
        assert!(simulator.last_gpu_simulation_ms().is_none());
        let sample = simulator.poll_gpu_timing_sample().unwrap();
        if simulator.supports_gpu_timestamps() {
            let (elapsed, stages) = sample.unwrap();
            assert!(elapsed.is_finite() && elapsed >= 0.0);
            assert!(stages.is_none());
            assert_eq!(simulator.last_gpu_simulation_ms(), Some(elapsed));
        } else {
            assert!(sample.is_none());
            assert!(simulator.last_gpu_simulation_ms().is_none());
        }
        assert!(simulator.poll_gpu_timing_sample().unwrap().is_none());
        let first_args = simulator
            .buffers
            .draw_args
            .read_values::<DrawIndirectArgs>(&simulator.device, 2)
            .unwrap();
        assert_eq!(first_args[1].vertex_count, 6);
        assert_eq!(first_args[1].instance_count, 10);
        let first_particle = simulator
            .buffers
            .compacted
            .read_values::<GpuParticle>(&simulator.device, 1)
            .unwrap()[0];
        assert!((first_particle.color[3] - 0.95).abs() < 0.01);

        simulator
            .simulate_resident(&schedule, &effect, 0.1)
            .unwrap();
        let second_args = simulator
            .buffers
            .draw_args
            .read_values::<DrawIndirectArgs>(&simulator.device, 2)
            .unwrap();
        assert_eq!(second_args[1].instance_count, 20);
        assert!(simulator.last_gpu_stage_times_ms().is_none());
        simulator.set_gpu_stage_profiling_enabled(true);
        simulator
            .simulate_resident(&schedule, &effect, 0.1)
            .unwrap();
        assert!(simulator.last_gpu_stage_times_ms().is_none());
        let sample = simulator.poll_gpu_timing_sample().unwrap();
        if simulator.supports_gpu_timestamps() {
            let (total, times) = sample.unwrap();
            let times = times.unwrap();
            assert!(times.iter().all(|time| time.is_finite() && *time >= 0.0));
            assert_eq!(simulator.last_gpu_simulation_ms(), Some(total));
            assert_eq!(simulator.last_gpu_stage_times_ms(), Some(times));
            assert!((times.iter().sum::<f64>() - total).abs() < 0.000001);
        } else {
            assert!(sample.is_none());
            assert!(simulator.last_gpu_stage_times_ms().is_none());
        }
        assert!(simulator.poll_gpu_timing_sample().unwrap().is_none());
        simulator
            .simulate_resident(&schedule, &effect, 0.1)
            .unwrap();
        simulator.reset();
        assert!(simulator.poll_gpu_timing_sample().unwrap().is_none());
        assert!(simulator.last_gpu_simulation_ms().is_none());
        assert!(simulator.last_gpu_stage_times_ms().is_none());
        simulator
            .simulate_resident(&schedule, &effect, 0.1)
            .unwrap();
        simulator.poll_gpu_timings().unwrap();
        if simulator.supports_gpu_timestamps() {
            assert!(simulator.last_gpu_stage_times_ms().is_some());
        }
        simulator
            .simulate_resident(&schedule, &effect, 0.1)
            .unwrap();
        simulator.set_gpu_stage_profiling_enabled(false);
        assert!(simulator.poll_gpu_timing_sample().unwrap().is_none());
        assert!(simulator.last_gpu_stage_times_ms().is_none());
        simulator
            .simulate_resident(&schedule, &effect, 0.1)
            .unwrap();
        assert!(simulator.last_gpu_stage_times_ms().is_none());
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn ash_resident_particles_survive_resize_and_leave_cpu_fallback() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 2;
        let schedule = [GpuEmitterSchedule {
            emitter_index: 0,
            rate: 10.0,
            burst_count: 0,
        }];
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();

        simulator
            .simulate_resident(&schedule, &effect, 0.1)
            .unwrap();
        assert_eq!(
            simulator
                .buffers
                .draw_args
                .read_values::<DrawIndirectArgs>(&simulator.device, 2)
                .unwrap()[1]
                .instance_count,
            1
        );

        effect.emitters[0].capacity = 4;
        simulator
            .simulate_resident(&schedule, &effect, 0.1)
            .unwrap();
        assert_eq!(
            simulator
                .buffers
                .draw_args
                .read_values::<DrawIndirectArgs>(&simulator.device, 2)
                .unwrap()[1]
                .instance_count,
            2
        );

        effect.emitters[0].track = EmitterTrack::Cpu;
        simulator.simulate_resident(&[], &effect, 0.1).unwrap();
        assert_eq!(
            simulator
                .buffers
                .draw_args
                .read_values::<DrawIndirectArgs>(&simulator.device, 2)
                .unwrap()[1]
                .instance_count,
            0
        );
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn ash_resident_dispatch_tracks_live_particles_through_resize_and_empty_frames() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 256;
        let mut schedule = [GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 129,
        }];
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        simulator
            .simulate_resident(&schedule, &effect, 0.1)
            .unwrap();
        let dispatch = simulator
            .buffers
            .update_dispatch_args
            .read_values::<u32>(&simulator.device, 3)
            .unwrap();
        assert_eq!(dispatch, [2, 1, 1]);

        effect.emitters[0].capacity = 512;
        schedule[0].burst_count = 0;
        simulator
            .simulate_resident(&schedule, &effect, 0.1)
            .unwrap();
        let particles = simulator
            .buffers
            .compacted
            .read_values::<GpuParticle>(&simulator.device, 129)
            .unwrap();
        assert!(particles
            .iter()
            .all(|particle| (particle.position_age[3] - 0.2).abs() < 0.001));

        effect.emitters[0].track = EmitterTrack::Cpu;
        simulator.simulate_resident(&[], &effect, 0.1).unwrap();
        let dispatch = simulator
            .buffers
            .update_dispatch_args
            .read_values::<u32>(&simulator.device, 3)
            .unwrap();
        assert_eq!(dispatch, [0, 1, 1]);
        simulator.simulate_resident(&[], &effect, 0.1).unwrap();
        let args = simulator
            .buffers
            .draw_args
            .read_values::<DrawIndirectArgs>(&simulator.device, 2)
            .unwrap();
        assert_eq!(args[1].instance_count, 0);

        effect.emitters[0].track = EmitterTrack::Gpu;
        schedule[0].rate = 10.0;
        simulator
            .simulate_resident(&schedule, &effect, 0.1)
            .unwrap();
        let dispatch = simulator
            .buffers
            .update_dispatch_args
            .read_values::<u32>(&simulator.device, 3)
            .unwrap();
        assert_eq!(dispatch, [1, 1, 1]);
        simulator
            .simulate_resident(&schedule, &effect, 0.1)
            .unwrap();
        let args = simulator
            .buffers
            .draw_args
            .read_values::<DrawIndirectArgs>(&simulator.device, 2)
            .unwrap();
        assert_eq!(args[1].instance_count, 2);
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn ash_compute_updates_particles_and_emits_on_gpu() {
        let effect = EffectAsset::default();
        let particle = Particle {
            position: glam::Vec3::ZERO,
            velocity: glam::Vec3::X,
            color: glam::Vec4::ONE,
            size: 0.08,
            age: 0.0,
            life: 2.0,
            alive: true,
            emitter_index: 0,
            collision_count: 0,
            ribbon_group: 0,
            random_seed: 0,
        };
        let expired_particle = Particle {
            position: glam::Vec3::new(5.0, 0.0, 0.0),
            life: 0.05,
            ..particle
        };
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let updated = simulator
            .simulate(
                &[particle, expired_particle],
                &[GpuEmitterSchedule {
                    emitter_index: 0,
                    rate: 0.0,
                    burst_count: 2,
                }],
                &effect,
                0.1,
            )
            .unwrap();

        assert_eq!(updated.len(), 3);
        assert!(updated
            .iter()
            .all(|particle| (particle.position.x - 5.0).abs() > 0.1));
        let moved = updated
            .iter()
            .find(|particle| (particle.position.x - 0.1).abs() < 0.001)
            .unwrap();
        assert!((moved.age - 0.1).abs() < 0.001);
        assert_eq!(simulator.last_spawn_count(), 2);
        assert_eq!(simulator.last_draw_args().instance_count, 3);
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn ash_compute_matches_cpu_spawn_and_update_results() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].initial_color = [0.2, 0.6, 0.9, 1.0];
        effect.emitters[0].initial_size = 0.12;
        effect.emitters[0].modules.extend([
            particle_core::ModuleAsset {
                id: "directional_force".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: std::collections::BTreeMap::from([
                    ("x".to_owned(), 0.3),
                    ("y".to_owned(), 0.15),
                    ("z".to_owned(), -0.2),
                ]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            particle_core::ModuleAsset {
                id: "attractor".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: std::collections::BTreeMap::from([
                    ("center_x".to_owned(), 0.5),
                    ("center_y".to_owned(), 0.1),
                    ("center_z".to_owned(), -0.5),
                    ("strength".to_owned(), 0.4),
                ]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            particle_core::ModuleAsset {
                id: "attractor".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: std::collections::BTreeMap::from([
                    ("center_x".to_owned(), -0.75),
                    ("center_y".to_owned(), 0.25),
                    ("center_z".to_owned(), 0.5),
                    ("strength".to_owned(), -1.5),
                    ("radius".to_owned(), 4.0),
                    ("falloff".to_owned(), 2.0),
                ]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            particle_core::ModuleAsset {
                id: "vortex".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: std::collections::BTreeMap::from([
                    ("center_x".to_owned(), -0.2),
                    ("center_y".to_owned(), 0.0),
                    ("center_z".to_owned(), 0.3),
                    ("axis_y".to_owned(), 1.0),
                    ("strength".to_owned(), 0.2),
                ]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            particle_core::ModuleAsset {
                id: "vector_field".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: std::collections::BTreeMap::from([
                    ("strength".to_owned(), 0.15),
                    ("frequency".to_owned(), 0.7),
                    ("time_scale".to_owned(), 0.5),
                ]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
            particle_core::ModuleAsset {
                id: "curve_guidance".to_owned(),
                enabled: true,
                stage: ModuleStage::ParticleUpdate,
                parameters: std::collections::BTreeMap::from([
                    ("center_x".to_owned(), 0.0),
                    ("center_y".to_owned(), 0.0),
                    ("center_z".to_owned(), 0.0),
                    ("strength".to_owned(), 0.2),
                    ("radius".to_owned(), 0.5),
                    ("pitch".to_owned(), 0.3),
                    ("frequency".to_owned(), 0.7),
                    ("forward_speed".to_owned(), 0.4),
                ]),
                curve: None,
                color_gradient: None,
                curve_is_absolute: false,
                force_region: None,
            },
        ]);
        effect.color_gradients.insert(
            "gpu_test_gradient".to_owned(),
            particle_core::ColorGradientAsset {
                points: Vec::new(),
                red: Some(particle_core::CurveAsset {
                    points: vec![
                        particle_core::CurvePoint::new(0.0, 1.0),
                        particle_core::CurvePoint::new(1.0, 0.3),
                    ],
                }),
                green: Some(particle_core::CurveAsset {
                    points: vec![
                        particle_core::CurvePoint::new(0.0, 1.0),
                        particle_core::CurvePoint::new(1.0, 0.5),
                    ],
                }),
                blue: Some(particle_core::CurveAsset {
                    points: vec![
                        particle_core::CurvePoint::new(0.0, 1.0),
                        particle_core::CurvePoint::new(1.0, 0.8),
                    ],
                }),
                alpha: Some(particle_core::CurveAsset {
                    points: vec![
                        particle_core::CurvePoint::new(0.0, 1.0),
                        particle_core::CurvePoint::new(1.0, 0.0),
                    ],
                }),
                absolute_channels: true,
            },
        );
        effect.emitters[0].modules.push(particle_core::ModuleAsset {
            id: "color_over_life".to_owned(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: std::collections::BTreeMap::new(),
            curve: None,
            color_gradient: Some("gpu_test_gradient".to_owned()),
            curve_is_absolute: false,
            force_region: None,
        });
        effect.curves.insert(
            "gpu_test_size".to_owned(),
            particle_core::CurveAsset {
                points: vec![
                    particle_core::CurvePoint::new(0.0, 0.12),
                    particle_core::CurvePoint::new(1.0, 0.06),
                ],
            },
        );
        effect.emitters[0].modules.push(particle_core::ModuleAsset {
            id: "size_over_life".to_owned(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: std::collections::BTreeMap::new(),
            curve: Some("gpu_test_size".to_owned()),
            color_gradient: None,
            curve_is_absolute: true,
            force_region: None,
        });
        for (id, key, value) in [
            ("drag", "amount", 0.15),
            ("turbulence", "strength", 0.2),
            ("vortex", "strength", 0.1),
            ("collision", "plane_y", 0.25),
            ("collision", "restitution", 0.35),
        ] {
            if let Some(module) = effect.emitters[0]
                .modules
                .iter_mut()
                .find(|module| module.id == id)
            {
                module.parameters.insert(key.to_owned(), value);
            } else {
                effect.emitters[0].modules.push(particle_core::ModuleAsset {
                    id: id.to_owned(),
                    enabled: true,
                    stage: ModuleStage::ParticleUpdate,
                    parameters: std::collections::BTreeMap::from([(key.to_owned(), value)]),
                    curve: None,
                    color_gradient: None,
                    curve_is_absolute: false,
                    force_region: None,
                });
            }
        }
        let mut second_emitter = EmitterAsset::default();
        for module in &mut second_emitter.modules {
            match module.id.as_str() {
                "spawn_rate" => {
                    module.parameters.insert("rate".to_owned(), 70.0);
                }
                "initialize_particle" => {
                    module.parameters.insert("direction_x".to_owned(), 1.0);
                    module.parameters.insert("direction_y".to_owned(), 0.0);
                    module.parameters.insert("cone_angle".to_owned(), 10.0);
                }
                _ => {}
            }
        }
        effect.emitters.push(second_emitter);
        let mut cpu_world = crate::CpuParticleWorld::new(effect.seed);
        let mut gpu_world = crate::CpuParticleWorld::new(effect.seed);
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let mut gpu_particles = Vec::new();
        for _ in 0..3 {
            cpu_world.update(&effect, 0.1).unwrap();
            gpu_world.update_with_gpu_tracks(&effect, 0.1, &[]).unwrap();
            gpu_particles = simulator
                .simulate(
                    &gpu_particles,
                    &gpu_world.gpu_emitter_schedules,
                    &effect,
                    0.1,
                )
                .unwrap();

            let mut cpu_particles = cpu_world.particles.clone();
            cpu_particles.sort_by(particle_order);
            gpu_particles.sort_by(particle_order);
            assert_eq!(gpu_particles.len(), cpu_particles.len());
            for (index, (cpu, gpu)) in cpu_particles.iter().zip(&gpu_particles).enumerate() {
                assert!(
                    (cpu.position - gpu.position).length() < 0.0001,
                    "particle {index} position differs: CPU {:?}, GPU {:?}",
                    cpu.position,
                    gpu.position
                );
                assert!(
                    (cpu.velocity - gpu.velocity).length() < 0.0001,
                    "particle {index} velocity differs: CPU {:?}, GPU {:?}",
                    cpu.velocity,
                    gpu.velocity
                );
                assert!((cpu.age - gpu.age).abs() < 0.0001);
                assert!((cpu.life - gpu.life).abs() < 0.0001);
                assert!((cpu.size - gpu.size).abs() < 0.0001);
                assert!((cpu.color - gpu.color).length() < 0.0001);
                assert_eq!(cpu.emitter_index, gpu.emitter_index);
            }
        }
    }

    fn particle_order(left: &Particle, right: &Particle) -> std::cmp::Ordering {
        left.emitter_index
            .cmp(&right.emitter_index)
            .then_with(|| left.age.total_cmp(&right.age))
            .then_with(|| left.position.x.total_cmp(&right.position.x))
            .then_with(|| left.position.y.total_cmp(&right.position.y))
            .then_with(|| left.position.z.total_cmp(&right.position.z))
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn ash_compute_keeps_surface_emission_shapes() {
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let schedule = [GpuEmitterSchedule {
            emitter_index: 0,
            rate: 1.0,
            burst_count: 0,
        }];
        let mut sphere_effect = EffectAsset::default();
        sphere_effect.emitters[0].source = EmitterSource {
            kind: EmitterSourceKind::Sphere,
            radius: 2.0,
            ..EmitterSource::default()
        };
        let sphere = simulator
            .simulate(&[], &schedule, &sphere_effect, 1.0)
            .unwrap();
        assert_eq!(sphere.len(), 1);
        let sphere_spawn_position = sphere[0].position - sphere[0].velocity;
        assert!((sphere_spawn_position.length() - 2.0).abs() < 0.001);

        simulator.reset_emission_state();
        let mut box_effect = EffectAsset::default();
        box_effect.emitters[0].source = EmitterSource {
            kind: EmitterSourceKind::Box,
            box_extents: [2.0, 4.0, 6.0],
            ..EmitterSource::default()
        };
        let box_particle = simulator
            .simulate(&[], &schedule, &box_effect, 1.0)
            .unwrap()
            .remove(0);
        let position = box_particle.position - box_particle.velocity;
        assert!(
            (position.x.abs() - 1.0).abs() < 0.001
                || (position.y.abs() - 2.0).abs() < 0.001
                || (position.z.abs() - 3.0).abs() < 0.001
        );
    }

    #[test]
    #[ignore = "requires a Vulkan-capable GPU"]
    fn ash_compute_preserves_fractional_spawn_and_burst_state() {
        let effect = EffectAsset::default();
        let mut simulator = GpuParticleSimulator::new_vulkan().unwrap();
        let schedule = [GpuEmitterSchedule {
            emitter_index: 0,
            rate: 5.0,
            burst_count: 0,
        }];
        assert!(simulator
            .simulate(&[], &schedule, &effect, 0.1)
            .unwrap()
            .is_empty());
        assert_eq!(
            simulator
                .simulate(&[], &schedule, &effect, 0.1)
                .unwrap()
                .len(),
            1
        );

        simulator.reset_emission_state();
        let burst = [GpuEmitterSchedule {
            emitter_index: 0,
            rate: 0.0,
            burst_count: 4,
        }];
        assert_eq!(
            simulator.simulate(&[], &burst, &effect, 0.1).unwrap().len(),
            4
        );
        assert_eq!(
            simulator.simulate(&[], &burst, &effect, 0.1).unwrap().len(),
            0
        );
    }
}
