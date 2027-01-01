//! 环境介质（风 / 水）脚本 API（Phase 1 + Phase 2）。
//!
//! 介质体积真源在场景 `fluids[]`：读取走 `doc.borrow()`，改流速 / 光学 / 声学 / 频道
//! 走唯一写入入口，与材质表 / 声学 API 同一套路；物理受力由 `r3e-physics` 在每帧
//! `step` 前施加，水面与光声耦合由 `r3e-render` / `r3e-audio` / `r3e-runtime` 消费。

use super::*;

fn vec3_array(v: [f32; 3]) -> Array {
    vec![
        Dynamic::from(v[0] as f64),
        Dynamic::from(v[1] as f64),
        Dynamic::from(v[2] as f64),
    ]
}

fn shape_str(shape: r3e_core::FogVolumeShape) -> &'static str {
    match shape {
        r3e_core::FogVolumeShape::None => "none",
        r3e_core::FogVolumeShape::Box => "box",
        r3e_core::FogVolumeShape::Sphere => "sphere",
    }
}

fn optical_map(o: &r3e_core::FluidOptical) -> Map {
    let mut out = Map::new();
    out.insert("tint".into(), Dynamic::from(vec3_array(o.tint)));
    out.insert("extinction".into(), Dynamic::from(o.extinction as f64));
    out.insert(
        "underwaterFog".into(),
        Dynamic::from(o.underwater_fog as f64),
    );
    out.insert("refraction".into(), Dynamic::from(o.refraction as f64));
    out.insert("waveHeight".into(), Dynamic::from(o.wave_height as f64));
    out.insert("waveScale".into(), Dynamic::from(o.wave_scale as f64));
    out.insert("foam".into(), Dynamic::from(o.foam as f64));
    out.insert("caustics".into(), Dynamic::from(o.caustics as f64));
    out.insert("lightShafts".into(), Dynamic::from(o.light_shafts as f64));
    out.insert("dispersion".into(), Dynamic::from(o.dispersion as f64));
    out.insert("spray".into(), Dynamic::from(o.spray as f64));
    out.insert("shoreline".into(), Dynamic::from(o.shoreline as f64));
    out
}

fn acoustic_map(a: &r3e_core::FluidAcoustic) -> Map {
    let mut out = Map::new();
    out.insert(
        "absorptionPerM".into(),
        Dynamic::from(a.absorption_per_m as f64),
    );
    out.insert("lowpassHz".into(), Dynamic::from(a.lowpass_hz as f64));
    out.insert(
        "speedOfSound".into(),
        Dynamic::from(a.speed_of_sound as f64),
    );
    out.insert("muffle".into(), Dynamic::from(a.muffle as f64));
    out
}

fn simulation_map(s: &r3e_core::FluidSimulation) -> Map {
    let mut out = Map::new();
    out.insert("mode".into(), Dynamic::from(s.mode.as_str()));
    out.insert("resolution".into(), Dynamic::from(s.resolution as i64));
    out.insert("damping".into(), Dynamic::from(s.damping as f64));
    out.insert("gravity".into(), Dynamic::from(s.gravity as f64));
    out.insert("windStress".into(), Dynamic::from(s.wind_stress as f64));
    out
}

/// Phase 5：烟雾配置 + 耦合字段映射（`fluid_smoke_info` / 演示 HUD 用）。
fn smoke_map(s: &r3e_core::FluidSmokeSettings) -> Map {
    let s = s.sanitized();
    let mut out = Map::new();
    out.insert("enabled".into(), Dynamic::from(s.enabled));
    out.insert(
        "sourceMode".into(),
        Dynamic::from(match s.source_mode {
            r3e_core::FluidSourceMode::Programmatic => "programmatic",
            r3e_core::FluidSourceMode::Particles => "particles",
        }),
    );
    out.insert("resolution".into(), Dynamic::from(s.resolution as i64));
    out.insert("boundsMin".into(), Dynamic::from(vec3_array(s.bounds_min)));
    out.insert("boundsMax".into(), Dynamic::from(vec3_array(s.bounds_max)));
    out.insert("dt".into(), Dynamic::from(s.dt as f64));
    out.insert("buoyancy".into(), Dynamic::from(s.buoyancy as f64));
    out.insert("vorticity".into(), Dynamic::from(s.vorticity as f64));
    out.insert("dissipation".into(), Dynamic::from(s.dissipation as f64));
    out.insert(
        "pressureIterations".into(),
        Dynamic::from(s.pressure_iterations as i64),
    );
    out.insert(
        "emitterCenter".into(),
        Dynamic::from(vec3_array(s.emitter_center)),
    );
    out.insert(
        "emitterRadius".into(),
        Dynamic::from(s.emitter_radius as f64),
    );
    out.insert(
        "emitterStrength".into(),
        Dynamic::from(s.emitter_strength as f64),
    );
    out.insert("densityScale".into(), Dynamic::from(s.density_scale as f64));
    out.insert("windCoupling".into(), Dynamic::from(s.wind_coupling as f64));
    out.insert(
        "particleCoupling".into(),
        Dynamic::from(s.particle_coupling as f64),
    );
    out.insert(
        "particleEmitRate".into(),
        Dynamic::from(s.particle_emit_rate as f64),
    );
    out.insert("particleLife".into(), Dynamic::from(s.particle_life as f64));
    out.insert("particleSize".into(), Dynamic::from(s.particle_size as f64));
    out
}

fn dyn_f32(d: &Dynamic) -> Option<f32> {
    if let Ok(v) = d.as_float() {
        return v.is_finite().then_some(v as f32);
    }
    d.as_int().ok().map(|v| v as f32)
}

fn opt_float(fields: &Map, key: &str) -> Result<Option<f32>, ()> {
    match fields.get(key) {
        None => Ok(None),
        Some(d) => dyn_f32(d).map(Some).ok_or(()),
    }
}

fn opt_vec3(fields: &Map, key: &str) -> Result<Option<[f32; 3]>, ()> {
    let Some(d) = fields.get(key) else {
        return Ok(None);
    };
    let arr = d.clone().into_array().map_err(|_| ())?;
    if arr.len() != 3 {
        return Err(());
    }
    let mut out = [0.0_f32; 3];
    for (i, item) in arr.iter().enumerate() {
        out[i] = dyn_f32(item).ok_or(())?;
    }
    Ok(Some(out))
}

/// 注册「环境介质」域的脚本函数。
pub(super) fn register(engine: &mut Engine, ctx: &ScriptContext) {
    let c = ctx.clone();
    engine.register_fn("fluid_count", move || -> i64 {
        c.doc.borrow().fluids.len() as i64
    });

    let c = ctx.clone();
    engine.register_fn(
        "fluid_sample_velocity",
        move |x: f64, y: f64, z: f64| -> Map {
            let mut out = Map::new();
            let pos = [x as f32, y as f32, z as f32];
            if !pos.iter().all(|v| v.is_finite()) {
                out.insert("found".into(), Dynamic::from(false));
                out.insert("x".into(), Dynamic::from(0.0_f64));
                out.insert("y".into(), Dynamic::from(0.0_f64));
                out.insert("z".into(), Dynamic::from(0.0_f64));
                out.insert("weight".into(), Dynamic::from(0.0_f64));
                out.insert("kind".into(), Dynamic::from("none"));
                out.insert("source".into(), Dynamic::from("none"));
                return out;
            }
            // Phase 3：优先采样网格求解场（水面高度 / 流速由求解器实时推进）。
            let simulated = {
                let fields = c.fluid_fields.borrow();
                fields.iter().find_map(|f| {
                    let surface = f.surface_y(pos[0], pos[2])?;
                    if pos[1] <= surface + 0.05 && pos[1] >= f.bottom_y {
                        f.velocity_at(pos[0], pos[2])
                            .map(|v| (v, surface, f.base_surface_y - f.bottom_y))
                    } else {
                        None
                    }
                })
            };
            if let Some((v, surface, depth)) = simulated {
                let sub = ((surface - pos[1]) / depth.max(1.0e-3)).clamp(0.0, 1.0);
                out.insert("found".into(), Dynamic::from(true));
                out.insert("x".into(), Dynamic::from(v[0] as f64));
                out.insert("y".into(), Dynamic::from(v[1] as f64));
                out.insert("z".into(), Dynamic::from(v[2] as f64));
                out.insert("weight".into(), Dynamic::from((0.25 + 0.75 * sub) as f64));
                out.insert("kind".into(), Dynamic::from("water"));
                out.insert("source".into(), Dynamic::from("grid"));
                return out;
            }
            let doc = c.doc.borrow();
            let sample = r3e_core::sample_fluid(&doc.fluids, pos);
            match sample {
                Some(s) => {
                    out.insert("found".into(), Dynamic::from(true));
                    out.insert("x".into(), Dynamic::from(s.velocity[0] as f64));
                    out.insert("y".into(), Dynamic::from(s.velocity[1] as f64));
                    out.insert("z".into(), Dynamic::from(s.velocity[2] as f64));
                    out.insert("weight".into(), Dynamic::from(s.weight as f64));
                    out.insert("kind".into(), Dynamic::from(s.kind.as_str()));
                    out.insert("source".into(), Dynamic::from("analytic"));
                }
                None => {
                    out.insert("found".into(), Dynamic::from(false));
                    out.insert("x".into(), Dynamic::from(0.0_f64));
                    out.insert("y".into(), Dynamic::from(0.0_f64));
                    out.insert("z".into(), Dynamic::from(0.0_f64));
                    out.insert("weight".into(), Dynamic::from(0.0_f64));
                    out.insert("kind".into(), Dynamic::from("none"));
                    out.insert("source".into(), Dynamic::from("none"));
                }
            }
            out
        },
    );

    let c = ctx.clone();
    engine.register_fn(
        "fluid_sample_optical",
        move |x: f64, y: f64, z: f64| -> Map {
            let mut out = Map::new();
            let pos = [x as f32, y as f32, z as f32];
            let doc = c.doc.borrow();
            let sample = if pos.iter().all(|v| v.is_finite()) {
                r3e_core::sample_fluid_optical(&doc.fluids, pos)
            } else {
                None
            };
            match sample {
                Some(s) => {
                    out.insert("found".into(), Dynamic::from(true));
                    out.insert("kind".into(), Dynamic::from(s.kind.as_str()));
                    out.insert("weight".into(), Dynamic::from(s.weight as f64));
                    out.extend(optical_map(&r3e_core::FluidOptical {
                        tint: s.tint,
                        extinction: s.extinction,
                        underwater_fog: s.underwater_fog,
                        refraction: s.refraction,
                        wave_height: s.wave_height,
                        wave_scale: s.wave_scale,
                        foam: s.foam,
                        ..r3e_core::FluidOptical::default()
                    }));
                }
                None => {
                    out.insert("found".into(), Dynamic::from(false));
                    out.insert("kind".into(), Dynamic::from("none"));
                    out.insert("weight".into(), Dynamic::from(0.0_f64));
                    out.extend(optical_map(&r3e_core::FluidOptical::default()));
                }
            }
            out
        },
    );

    let c = ctx.clone();
    engine.register_fn(
        "fluid_sample_acoustic",
        move |x: f64, y: f64, z: f64| -> Map {
            let mut out = Map::new();
            let pos = [x as f32, y as f32, z as f32];
            let doc = c.doc.borrow();
            let sample = if pos.iter().all(|v| v.is_finite()) {
                r3e_core::sample_fluid_acoustic(&doc.fluids, pos)
            } else {
                None
            };
            match sample {
                Some(s) => {
                    out.insert("found".into(), Dynamic::from(true));
                    out.insert("kind".into(), Dynamic::from(s.kind.as_str()));
                    out.insert("weight".into(), Dynamic::from(s.weight as f64));
                    out.extend(acoustic_map(&r3e_core::FluidAcoustic {
                        absorption_per_m: s.absorption_per_m,
                        lowpass_hz: s.lowpass_hz,
                        speed_of_sound: s.speed_of_sound,
                        muffle: s.muffle,
                    }));
                }
                None => {
                    out.insert("found".into(), Dynamic::from(false));
                    out.insert("kind".into(), Dynamic::from("none"));
                    out.insert("weight".into(), Dynamic::from(0.0_f64));
                    out.extend(acoustic_map(&r3e_core::FluidAcoustic::default()));
                }
            }
            out
        },
    );

    let c = ctx.clone();
    engine.register_fn(
        "fluid_is_underwater",
        move |x: f64, y: f64, z: f64| -> bool {
            let pos = [x as f32, y as f32, z as f32];
            if !pos.iter().all(|v| v.is_finite()) {
                return false;
            }
            let doc = c.doc.borrow();
            match r3e_core::sample_fluid_optical(&doc.fluids, pos) {
                Some(s) => s.kind == r3e_core::FluidKind::Water && s.weight > 0.5,
                None => false,
            }
        },
    );

    let c = ctx.clone();
    engine.register_fn("fluid_volume_info", move |index: i64| -> Map {
        let mut out = Map::new();
        let doc = c.doc.borrow();
        let volume = usize::try_from(index).ok().and_then(|i| doc.fluids.get(i));
        let Some(v) = volume else {
            out.insert("found".into(), Dynamic::from(false));
            return out;
        };
        out.insert("found".into(), Dynamic::from(true));
        out.insert("name".into(), Dynamic::from(v.name.clone()));
        out.insert("kind".into(), Dynamic::from(v.kind.as_str()));
        out.insert("shape".into(), Dynamic::from(shape_str(v.shape)));
        out.insert("center".into(), Dynamic::from(vec3_array(v.center)));
        out.insert("extents".into(), Dynamic::from(vec3_array(v.extents)));
        out.insert("velocity".into(), Dynamic::from(vec3_array(v.velocity)));
        out.insert("feather".into(), Dynamic::from(v.feather as f64));
        out.insert("density".into(), Dynamic::from(v.density as f64));
        out.insert("drag".into(), Dynamic::from(v.drag as f64));
        out.insert("buoyancy".into(), Dynamic::from(v.buoyancy as f64));
        out.insert("viscosity".into(), Dynamic::from(v.viscosity as f64));
        let channels: Array = v
            .channels
            .iter()
            .map(|name| Dynamic::from(name.clone()))
            .collect();
        out.insert("channels".into(), Dynamic::from(channels));
        out.insert("optical".into(), Dynamic::from(optical_map(&v.optical)));
        out.insert("acoustic".into(), Dynamic::from(acoustic_map(&v.acoustic)));
        out.insert(
            "simulation".into(),
            Dynamic::from(simulation_map(&v.simulation.sanitized())),
        );
        out
    });

    let c = ctx.clone();
    engine.register_fn("fluid_sim_info", move |index: i64| -> Map {
        let mut out = Map::new();
        let Ok(idx) = usize::try_from(index) else {
            out.insert("found".into(), Dynamic::from(false));
            return out;
        };
        let doc = c.doc.borrow();
        let Some(volume) = doc.fluids.get(idx) else {
            out.insert("found".into(), Dynamic::from(false));
            return out;
        };
        let sim = volume.simulation.sanitized();
        out.insert("found".into(), Dynamic::from(true));
        out.insert("name".into(), Dynamic::from(volume.name.clone()));
        out.insert("mode".into(), Dynamic::from(sim.mode.as_str()));
        out.insert("resolution".into(), Dynamic::from(sim.resolution as i64));
        out.insert("damping".into(), Dynamic::from(sim.damping as f64));
        out.insert("gravity".into(), Dynamic::from(sim.gravity as f64));
        out.insert("windStress".into(), Dynamic::from(sim.wind_stress as f64));
        out.insert(
            "gridCapable".into(),
            Dynamic::from(volume.uses_grid_solver()),
        );
        let fields = c.fluid_fields.borrow();
        match fields.iter().find(|f| f.volume_index == idx as u32) {
            Some(f) => {
                let st = f.stats();
                out.insert("active".into(), Dynamic::from(true));
                out.insert("cols".into(), Dynamic::from(f.cols as i64));
                out.insert("rows".into(), Dynamic::from(f.rows as i64));
                out.insert("cells".into(), Dynamic::from(f.cell_count() as i64));
                out.insert(
                    "baseSurfaceY".into(),
                    Dynamic::from(f.base_surface_y as f64),
                );
                out.insert("bottomY".into(), Dynamic::from(f.bottom_y as f64));
                out.insert("cellSizeX".into(), Dynamic::from(f.cell_size[0] as f64));
                out.insert("cellSizeZ".into(), Dynamic::from(f.cell_size[1] as f64));
                out.insert("minEta".into(), Dynamic::from(st.min_eta as f64));
                out.insert("maxEta".into(), Dynamic::from(st.max_eta as f64));
                out.insert("meanEta".into(), Dynamic::from(st.mean_eta as f64));
                out.insert("maxAbsEta".into(), Dynamic::from(st.max_abs_eta as f64));
                out.insert("maxSpeed".into(), Dynamic::from(st.max_speed as f64));
                out.insert(
                    "volumeOffset".into(),
                    Dynamic::from(f.volume_offset() as f64),
                );
            }
            None => {
                out.insert("active".into(), Dynamic::from(false));
                for key in [
                    "cols",
                    "rows",
                    "cells",
                    "baseSurfaceY",
                    "bottomY",
                    "cellSizeX",
                    "cellSizeZ",
                    "minEta",
                    "maxEta",
                    "meanEta",
                    "maxAbsEta",
                    "maxSpeed",
                    "volumeOffset",
                ] {
                    out.insert(key.into(), Dynamic::from(0.0_f64));
                }
            }
        }
        out
    });

    let c = ctx.clone();
    engine.register_fn(
        "fluid_set_velocity",
        move |index: i64, x: f64, y: f64, z: f64| -> bool {
            if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                return false;
            }
            let Ok(idx) = usize::try_from(index) else {
                return false;
            };
            c.write(|scene| {
                let Some(v) = scene.fluids.get_mut(idx) else {
                    return false;
                };
                v.velocity = [x as f32, y as f32, z as f32];
                *v = v.clone().sanitized();
                true
            })
        },
    );

    let c = ctx.clone();
    engine.register_fn(
        "fluid_set_optical",
        move |index: i64, fields: Map| -> bool {
            let Ok(idx) = usize::try_from(index) else {
                return false;
            };
            let tint = match opt_vec3(&fields, "tint") {
                Ok(v) => v,
                Err(()) => return false,
            };
            let mut scalars = [None; 11];
            for (slot, key) in scalars.iter_mut().zip([
                "extinction",
                "underwaterFog",
                "refraction",
                "waveHeight",
                "waveScale",
                "foam",
                "caustics",
                "lightShafts",
                "dispersion",
                "spray",
                "shoreline",
            ]) {
                *slot = match opt_float(&fields, key) {
                    Ok(v) => v,
                    Err(()) => return false,
                };
            }
            c.write(|scene| {
                let Some(v) = scene.fluids.get_mut(idx) else {
                    return false;
                };
                if let Some(t) = tint {
                    v.optical.tint = t;
                }
                if let Some(x) = scalars[0] {
                    v.optical.extinction = x;
                }
                if let Some(x) = scalars[1] {
                    v.optical.underwater_fog = x;
                }
                if let Some(x) = scalars[2] {
                    v.optical.refraction = x;
                }
                if let Some(x) = scalars[3] {
                    v.optical.wave_height = x;
                }
                if let Some(x) = scalars[4] {
                    v.optical.wave_scale = x;
                }
                if let Some(x) = scalars[5] {
                    v.optical.foam = x;
                }
                if let Some(x) = scalars[6] {
                    v.optical.caustics = x;
                }
                if let Some(x) = scalars[7] {
                    v.optical.light_shafts = x;
                }
                if let Some(x) = scalars[8] {
                    v.optical.dispersion = x;
                }
                if let Some(x) = scalars[9] {
                    v.optical.spray = x;
                }
                if let Some(x) = scalars[10] {
                    v.optical.shoreline = x;
                }
                *v = v.clone().sanitized();
                true
            })
        },
    );

    let c = ctx.clone();
    engine.register_fn(
        "fluid_set_acoustic",
        move |index: i64, fields: Map| -> bool {
            let Ok(idx) = usize::try_from(index) else {
                return false;
            };
            let mut scalars = [None; 4];
            for (slot, key) in
                scalars
                    .iter_mut()
                    .zip(["absorptionPerM", "lowpassHz", "speedOfSound", "muffle"])
            {
                *slot = match opt_float(&fields, key) {
                    Ok(v) => v,
                    Err(()) => return false,
                };
            }
            c.write(|scene| {
                let Some(v) = scene.fluids.get_mut(idx) else {
                    return false;
                };
                if let Some(x) = scalars[0] {
                    v.acoustic.absorption_per_m = x;
                }
                if let Some(x) = scalars[1] {
                    v.acoustic.lowpass_hz = x;
                }
                if let Some(x) = scalars[2] {
                    v.acoustic.speed_of_sound = x;
                }
                if let Some(x) = scalars[3] {
                    v.acoustic.muffle = x;
                }
                *v = v.clone().sanitized();
                true
            })
        },
    );

    let c = ctx.clone();
    engine.register_fn(
        "fluid_set_channels",
        move |index: i64, channels: Array| -> bool {
            let Ok(idx) = usize::try_from(index) else {
                return false;
            };
            // C20 口径：空表回退 ["default"]，"*" 归一为全频道，非法名直接拒绝。
            let mut names: Vec<String> = Vec::with_capacity(channels.len());
            for item in channels {
                let Ok(s) = item.clone().into_string() else {
                    return false;
                };
                let trimmed = s.trim();
                if trimmed == r3e_core::ALL_CHANNEL_NAME {
                    names = vec![trimmed.to_string()];
                    break;
                }
                if !r3e_core::is_valid_channel_name(trimmed) {
                    return false;
                }
                if !names.iter().any(|n| n == trimmed) {
                    names.push(trimmed.to_string());
                }
            }
            let resolved = r3e_core::resolve_node_channels(Some(&names));
            if resolved.len() > r3e_core::MAX_CHANNELS {
                return false;
            }
            c.write(|scene| {
                let Some(v) = scene.fluids.get_mut(idx) else {
                    return false;
                };
                v.channels = resolved;
                *v = v.clone().sanitized();
                true
            })
        },
    );

    // ---- Phase 5：流体粒子 ↔ 烟雾耦合 ----
    let c = ctx.clone();
    engine.register_fn("fluid_smoke_info", move || -> Map {
        let doc = c.doc.borrow();
        let fog = doc.volumetric_fog;
        let smoke = fog.map(|f| f.fluid).unwrap_or_default();
        let mut out = Map::new();
        out.insert("present".into(), Dynamic::from(fog.is_some()));
        out.insert("active".into(), Dynamic::from(!smoke.is_neutral()));
        out.extend(smoke_map(&smoke));
        // 运行时耦合场统计（app 每帧构建后写入共享槽；无耦合时为 0）。
        let st = *c.fluid_coupling.borrow();
        out.insert("couplingDim".into(), Dynamic::from(st.dim as i64));
        out.insert("couplingCells".into(), Dynamic::from(st.cells as i64));
        out.insert(
            "activeWindCells".into(),
            Dynamic::from(st.active_wind_cells as i64),
        );
        out.insert(
            "maxWindSpeed".into(),
            Dynamic::from(st.max_wind_speed as f64),
        );
        out.insert(
            "meanWindSpeed".into(),
            Dynamic::from(st.mean_wind_speed as f64),
        );
        out.insert(
            "particleDensity".into(),
            Dynamic::from(st.particle_density as f64),
        );
        out
    });

    let c = ctx.clone();
    engine.register_fn("fluid_set_smoke", move |fields: Map| -> bool {
        let enabled = match fields.get("enabled") {
            None => None,
            Some(d) => match d.as_bool() {
                Ok(v) => Some(v),
                Err(_) => return false,
            },
        };
        let source_mode = match fields.get("sourceMode") {
            None => None,
            Some(d) => match d.clone().into_string() {
                Ok(name) => {
                    let trimmed = name.trim().to_ascii_lowercase();
                    if trimmed == "programmatic" {
                        Some(r3e_core::FluidSourceMode::Programmatic)
                    } else if trimmed == "particles" {
                        Some(r3e_core::FluidSourceMode::Particles)
                    } else {
                        return false;
                    }
                }
                Err(_) => return false,
            },
        };
        let bounds_min = match opt_vec3(&fields, "boundsMin") {
            Ok(v) => v,
            Err(()) => return false,
        };
        let bounds_max = match opt_vec3(&fields, "boundsMax") {
            Ok(v) => v,
            Err(()) => return false,
        };
        let emitter_center = match opt_vec3(&fields, "emitterCenter") {
            Ok(v) => v,
            Err(()) => return false,
        };
        let mut scalars = [None; 14];
        for (slot, key) in scalars.iter_mut().zip([
            "resolution",
            "dt",
            "buoyancy",
            "vorticity",
            "dissipation",
            "pressureIterations",
            "emitterRadius",
            "emitterStrength",
            "densityScale",
            "windCoupling",
            "particleCoupling",
            "particleEmitRate",
            "particleLife",
            "particleSize",
        ]) {
            *slot = match opt_float(&fields, key) {
                Ok(v) => v,
                Err(()) => return false,
            };
        }
        c.write(|scene| {
            let fog = scene
                .volumetric_fog
                .get_or_insert_with(r3e_core::VolumetricFogSettings::default);
            let s = &mut fog.fluid;
            if let Some(v) = enabled {
                s.enabled = v;
            }
            if let Some(v) = source_mode {
                s.source_mode = v;
            }
            if let Some(v) = bounds_min {
                s.bounds_min = v;
            }
            if let Some(v) = bounds_max {
                s.bounds_max = v;
            }
            if let Some(v) = emitter_center {
                s.emitter_center = v;
            }
            if let Some(x) = scalars[0] {
                s.resolution = x.round().max(1.0) as u32;
            }
            if let Some(x) = scalars[1] {
                s.dt = x;
            }
            if let Some(x) = scalars[2] {
                s.buoyancy = x;
            }
            if let Some(x) = scalars[3] {
                s.vorticity = x;
            }
            if let Some(x) = scalars[4] {
                s.dissipation = x;
            }
            if let Some(x) = scalars[5] {
                s.pressure_iterations = x.round().max(1.0) as u32;
            }
            if let Some(x) = scalars[6] {
                s.emitter_radius = x;
            }
            if let Some(x) = scalars[7] {
                s.emitter_strength = x;
            }
            if let Some(x) = scalars[8] {
                s.density_scale = x;
            }
            if let Some(x) = scalars[9] {
                s.wind_coupling = x;
            }
            if let Some(x) = scalars[10] {
                s.particle_coupling = x;
            }
            if let Some(x) = scalars[11] {
                s.particle_emit_rate = x;
            }
            if let Some(x) = scalars[12] {
                s.particle_life = x;
            }
            if let Some(x) = scalars[13] {
                s.particle_size = x;
            }
            *s = s.sanitized();
            true
        })
    });
}
