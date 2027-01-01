//! 状态哈希的节点扩展段（P0.5a 从 `state_hash.rs` 拆出，守住 800 行阈值）。
//!
//! 覆盖 C19 碰撞门类、C20 频道与 C11 基础属性；全部沿用「缺省不混」口径，
//! 保证旧场景金标不漂移。

use super::{mix_f32, mix_f32s, mix_str, mix_u64};
use r3e_core::{
    CharacterAttributes, CharacterSpec, FluidKind, FluidVolume, FogVolumeShape, Node, PhysicsDesc,
};

/// 节点碰撞门类段的域标签（仅显式声明 collision 时混入）。
const COLLISION_SEGMENT_TAG: u64 = 0x636f_6c6c;
/// 场景节点频道段的域标签（仅非缺省频道时混入）。
const CHANNEL_SEGMENT_TAG: u64 = 0x6368_6e6c;
/// 节点角色配置段的域标签（仅 Some 时混入）。
const CHARACTER_SEGMENT_TAG: u64 = 0x6368_6172;
/// 方向光频道段的域标签（仅非缺省频道时混入）。
const LIGHT_CHANNEL_SEGMENT_TAG: u64 = 0x6c68_636e;
/// 局部光频道段的域标签（仅非缺省频道时混入）。
const LOCAL_LIGHT_CHANNEL_SEGMENT_TAG: u64 = 0x6c6c_636e;
/// 环境介质体积段的域标签（仅 `fluids` 非空时混入）。
const FLUID_SEGMENT_TAG: u64 = 0x666c_7569;
/// 体积雾 / 烟雾段的域标签（仅 `volumetric_fog` 非中性时混入）。
const VOLUMETRIC_FOG_SEGMENT_TAG: u64 = 0x7666_6f67;

/// 体积雾 / 烟雾段（Phase 5 补覆盖）：程序噪声雾 + froxel + 光束散射 + B13 NS 烟雾
/// （含 Phase 5 风 / 粒子耦合字段）。`None` 或中性（全关）一个位都不混，旧场景金标不漂。
pub(super) fn mix_volumetric_fog_segment(
    h: &mut u64,
    fog: Option<&r3e_core::VolumetricFogSettings>,
) {
    let Some(f) = fog else {
        return;
    };
    if f.is_neutral() && f.beam.is_neutral() {
        return;
    }
    mix_u64(h, VOLUMETRIC_FOG_SEGMENT_TAG);
    mix_f32(h, f.density);
    mix_f32s(h, &f.scatter_color);
    mix_f32(h, f.noise_scale);
    mix_f32(h, f.time_scale);
    mix_f32(h, f.absorption);
    mix_f32(h, f.height_top);
    mix_f32(h, f.height_falloff);
    mix_f32(h, f.max_distance);
    mix_u64(h, f.steps as u64);
    // B7f froxel 粒子密度场
    let x = &f.froxel;
    mix_u64(h, x.enabled as u64);
    mix_u64(h, x.resolution as u64);
    mix_f32s(h, &x.bounds_min);
    mix_f32s(h, &x.bounds_max);
    mix_f32(h, x.strength);
    // B11 光束散射
    let b = &f.beam;
    mix_u64(h, b.enabled as u64);
    mix_f32s(h, &b.direction);
    mix_f32s(h, &b.light_color);
    mix_f32(h, b.intensity);
    mix_f32(h, b.anisotropy);
    mix_u64(h, b.shadow_steps as u64);
    mix_f32(h, b.shadow_length);
    // B13 3D NS 烟雾 + Phase 5 耦合字段
    let s = &f.fluid;
    mix_u64(h, s.enabled as u64);
    mix_u64(
        h,
        match s.source_mode {
            r3e_core::FluidSourceMode::Programmatic => 0,
            r3e_core::FluidSourceMode::Particles => 1,
        },
    );
    mix_u64(h, s.resolution as u64);
    mix_f32s(h, &s.bounds_min);
    mix_f32s(h, &s.bounds_max);
    mix_f32(h, s.dt);
    mix_f32(h, s.buoyancy);
    mix_f32(h, s.vorticity);
    mix_f32(h, s.dissipation);
    mix_u64(h, s.pressure_iterations as u64);
    mix_f32s(h, &s.emitter_center);
    mix_f32(h, s.emitter_radius);
    mix_f32(h, s.emitter_strength);
    mix_f32(h, s.density_scale);
    mix_f32(h, s.wind_coupling);
    mix_f32(h, s.particle_coupling);
    mix_f32(h, s.particle_emit_rate);
    mix_f32(h, s.particle_life);
    mix_f32(h, s.particle_size);
}

/// 环境介质体积段（Phase 1 受力参数 + Phase 2 频道/光学/声学）：仅非空时混入，
/// 空表一个位都不混，旧场景金标不漂。改任一字段都必须改变 `StateHash`。
pub(super) fn mix_fluids_segment(h: &mut u64, fluids: &[FluidVolume]) {
    if fluids.is_empty() {
        return;
    }
    mix_u64(h, FLUID_SEGMENT_TAG);
    mix_u64(h, fluids.len() as u64);
    for v in fluids {
        mix_str(h, &v.name);
        mix_u64(
            h,
            match v.kind {
                FluidKind::Wind => 0,
                FluidKind::Water => 1,
            },
        );
        mix_u64(
            h,
            match v.shape {
                FogVolumeShape::None => 0,
                FogVolumeShape::Box => 1,
                FogVolumeShape::Sphere => 2,
            },
        );
        mix_f32s(h, &v.center);
        mix_f32s(h, &v.extents);
        mix_f32(h, v.feather);
        mix_f32s(h, &v.velocity);
        mix_f32(h, v.density);
        mix_f32(h, v.drag);
        mix_f32(h, v.buoyancy);
        mix_f32(h, v.viscosity);
        // 频道（C20）：按列表内容混（含长度），改频道名或增减频道都会变哈希。
        mix_u64(h, v.channels.len() as u64);
        for c in &v.channels {
            mix_str(h, c);
        }
        let o = &v.optical;
        mix_f32s(h, &o.tint);
        mix_f32(h, o.extinction);
        mix_f32(h, o.underwater_fog);
        mix_f32(h, o.refraction);
        mix_f32(h, o.wave_height);
        mix_f32(h, o.wave_scale);
        mix_f32(h, o.foam);
        // Phase 4：高级视觉表现参数（焦散 / 光柱 / 色散 / 水花 / 湿边）。
        mix_f32(h, o.caustics);
        mix_f32(h, o.light_shafts);
        mix_f32(h, o.dispersion);
        mix_f32(h, o.spray);
        mix_f32(h, o.shoreline);
        let a = &v.acoustic;
        mix_f32(h, a.absorption_per_m);
        mix_f32(h, a.lowpass_hz);
        mix_f32(h, a.speed_of_sound);
        mix_f32(h, a.muffle);
        // Phase 3：模拟配置（模式 / 分辨率 / 阻尼 / 重力）。
        let sim = &v.simulation;
        mix_u64(
            h,
            match sim.mode {
                r3e_core::FluidSimMode::Analytic => 0,
                r3e_core::FluidSimMode::Grid => 1,
            },
        );
        mix_u64(h, sim.resolution as u64);
        mix_f32(h, sim.damping);
        mix_f32(h, sim.gravity);
        mix_f32(h, sim.wind_stress);
    }
}

pub(super) fn mix_node_tail(h: &mut u64, n: &Node) {
    // 语义标签：先混条数再逐条混，`["a","b"]` 与 `["ab"]` 不会撞车
    mix_u64(h, n.tags.len() as u64);
    for t in &n.tags {
        mix_str(h, t);
    }
    // 可交互半径：`None` 与 `Some(0.0)` 语义不同，用判别位区分
    match n.interact_radius {
        Some(r) => {
            mix_u64(h, 1);
            mix_f32(h, r);
        }
        None => mix_u64(h, 0),
    }
    // 频道（C20）：缺省 ["default"] 一个位都不混，旧场景金标不漂。
    if !r3e_core::is_default_channels(&n.channels) {
        mix_u64(h, CHANNEL_SEGMENT_TAG);
        mix_u64(h, n.channels.len() as u64);
        for c in &n.channels {
            mix_str(h, c);
        }
    }
    // 碰撞门类（C19）：仅显式声明时混入，旧场景（None）金标不漂。
    if let Some(c) = n.physics.as_ref().and_then(|p| p.collision) {
        mix_u64(h, COLLISION_SEGMENT_TAG);
        mix_str(h, c.as_str());
    }
    // 角色配置（含基础属性 C11=C）：仅 Some 时混入，旧场景（None）金标不漂。
    if let Some(spec) = &n.character {
        mix_u64(h, CHARACTER_SEGMENT_TAG);
        mix_character(h, spec);
    }
}

pub(super) fn mix_physics_collision(h: &mut u64, p: &PhysicsDesc) {
    // 碰撞门类（C19）：仅显式声明时混入，旧场景（None）金标不漂。
    if let Some(c) = p.collision {
        mix_u64(h, 1);
        mix_str(h, c.as_str());
    }
}

pub(super) fn mix_channels_value(h: &mut u64, v: &Vec<String>) {
    mix_u64(h, v.len() as u64);
    for c in v {
        mix_str(h, c);
    }
}

/// 灯光等非节点对象的可选频道段：缺省 `["default"]` 不混，旧金标不漂。
fn mix_optional_channels(h: &mut u64, channels: &[String], tag: u64) {
    if !r3e_core::is_default_channels(channels) {
        mix_u64(h, tag);
        mix_u64(h, channels.len() as u64);
        for c in channels {
            mix_str(h, c);
        }
    }
}

pub(super) fn mix_light_channels(h: &mut u64, channels: &[String]) {
    mix_optional_channels(h, channels, LIGHT_CHANNEL_SEGMENT_TAG);
}

pub(super) fn mix_local_light_channels(h: &mut u64, channels: &[String]) {
    mix_optional_channels(h, channels, LOCAL_LIGHT_CHANNEL_SEGMENT_TAG);
}

fn mix_character_attributes(h: &mut u64, a: &CharacterAttributes) {
    mix_f32(h, a.mass);
    mix_f32(h, a.strength);
    mix_u64(h, a.extra.len() as u64);
    // BTreeMap 迭代顺序即键字典序，天然稳定。
    for (k, v) in &a.extra {
        mix_str(h, k);
        mix_f32(h, *v);
    }
}

pub(super) fn mix_character(h: &mut u64, s: &CharacterSpec) {
    mix_f32(h, s.radius);
    mix_f32(h, s.height);
    mix_f32(h, s.slope_limit_deg);
    mix_f32(h, s.step_height);
    mix_f32(h, s.snap_distance);
    mix_f32(h, s.max_penetration);
    mix_u64(h, u64::from(!s.base_attributes.is_default()));
    if !s.base_attributes.is_default() {
        mix_character_attributes(h, &s.base_attributes);
    }
}
