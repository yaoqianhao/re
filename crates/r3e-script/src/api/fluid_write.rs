//! Phase 6：介质脚本写入（体积基础字段 / 模拟配置 / 运行期增删）。
//!
//! 写入口收敛为 [`edit_volume`] 一处：克隆 → 应用部分更新 → `sanitized()` → 写回，
//! 解析 / 校验失败时整条命令拒绝且不改动场景（与 `fluid_set_smoke` 同口径）。
//! `fluid_add` / `fluid_remove` / `fluid_clear` 让脚本可以在运行期重建整份 `fluids[]`。

use super::fluid::{dyn_f32, opt_float, opt_vec3};
use super::*;
use r3e_core::{
    FluidAcoustic, FluidKind, FluidOptical, FluidSimMode, FluidSimulation, FluidVolume,
    FogVolumeShape,
};

/// 克隆 → 应用修改 → 收敛 → 写回；`f` 返回 `Err` 或下标越界时返回 `false` 且不落盘。
pub(super) fn edit_volume(
    ctx: &ScriptContext,
    idx: usize,
    f: impl FnOnce(&mut FluidVolume) -> Result<(), ()>,
) -> bool {
    ctx.write(|scene| {
        let Some(v) = scene.fluids.get_mut(idx) else {
            return false;
        };
        let mut next = v.clone();
        if f(&mut next).is_err() {
            return false;
        }
        *v = next.sanitized();
        true
    })
}

/// 介质光学部分更新（`fluid_set_optical` 与 `fluid_add.optical` 共用）。
pub(super) fn apply_optical(o: &mut FluidOptical, fields: &Map) -> Result<(), ()> {
    if let Some(t) = opt_vec3(fields, "tint")? {
        o.tint = t;
    }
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
        *slot = opt_float(fields, key)?;
    }
    let targets = [
        &mut o.extinction,
        &mut o.underwater_fog,
        &mut o.refraction,
        &mut o.wave_height,
        &mut o.wave_scale,
        &mut o.foam,
        &mut o.caustics,
        &mut o.light_shafts,
        &mut o.dispersion,
        &mut o.spray,
        &mut o.shoreline,
    ];
    for (target, value) in targets.into_iter().zip(scalars) {
        if let Some(x) = value {
            *target = x;
        }
    }
    Ok(())
}

/// 介质声学部分更新（`fluid_set_acoustic` 与 `fluid_add.acoustic` 共用）。
pub(super) fn apply_acoustic(a: &mut FluidAcoustic, fields: &Map) -> Result<(), ()> {
    let mut scalars = [None; 4];
    for (slot, key) in
        scalars
            .iter_mut()
            .zip(["absorptionPerM", "lowpassHz", "speedOfSound", "muffle"])
    {
        *slot = opt_float(fields, key)?;
    }
    let targets = [
        &mut a.absorption_per_m,
        &mut a.lowpass_hz,
        &mut a.speed_of_sound,
        &mut a.muffle,
    ];
    for (target, value) in targets.into_iter().zip(scalars) {
        if let Some(x) = value {
            *target = x;
        }
    }
    Ok(())
}

/// C20 频道表解析：空表回退 `["default"]`，`"*"` 归一为全频道，非法名 / 超限直接拒绝。
pub(super) fn parse_channels_list(channels: &Array) -> Result<Vec<String>, ()> {
    let mut names: Vec<String> = Vec::with_capacity(channels.len());
    for item in channels {
        let Ok(s) = item.clone().into_string() else {
            return Err(());
        };
        let trimmed = s.trim();
        if trimmed == r3e_core::ALL_CHANNEL_NAME {
            names = vec![trimmed.to_string()];
            break;
        }
        if !r3e_core::is_valid_channel_name(trimmed) {
            return Err(());
        }
        if !names.iter().any(|n| n == trimmed) {
            names.push(trimmed.to_string());
        }
    }
    let resolved = r3e_core::resolve_node_channels(Some(&names));
    if resolved.len() > r3e_core::MAX_CHANNELS {
        return Err(());
    }
    Ok(resolved)
}

fn parse_kind(fields: &Map) -> Result<Option<FluidKind>, ()> {
    match fields.get("kind") {
        None => Ok(None),
        Some(d) => {
            let s = d.clone().into_string().map_err(|_| ())?;
            FluidKind::parse(s.trim()).ok_or(()).map(Some)
        }
    }
}

fn parse_shape(fields: &Map) -> Result<Option<FogVolumeShape>, ()> {
    match fields.get("shape") {
        None => Ok(None),
        Some(d) => {
            let s = d.clone().into_string().map_err(|_| ())?;
            match s.trim().to_ascii_lowercase().as_str() {
                "none" => Ok(Some(FogVolumeShape::None)),
                "box" => Ok(Some(FogVolumeShape::Box)),
                "sphere" => Ok(Some(FogVolumeShape::Sphere)),
                _ => Err(()),
            }
        }
    }
}

fn apply_volume_fields(v: &mut FluidVolume, fields: &Map) -> Result<(), ()> {
    if let Some(d) = fields.get("name") {
        v.name = d.clone().into_string().map_err(|_| ())?.trim().to_string();
    }
    if let Some(k) = parse_kind(fields)? {
        v.kind = k;
    }
    if let Some(s) = parse_shape(fields)? {
        v.shape = s;
    }
    if let Some(c) = opt_vec3(fields, "center")? {
        v.center = c;
    }
    if let Some(e) = opt_vec3(fields, "extents")? {
        v.extents = e;
    }
    if let Some(vel) = opt_vec3(fields, "velocity")? {
        v.velocity = vel;
    }
    for (key, slot) in [
        ("feather", &mut v.feather),
        ("density", &mut v.density),
        ("drag", &mut v.drag),
        ("buoyancy", &mut v.buoyancy),
        ("viscosity", &mut v.viscosity),
    ] {
        if let Some(x) = opt_float(fields, key)? {
            *slot = x;
        }
    }
    Ok(())
}

fn apply_simulation_fields(s: &mut FluidSimulation, fields: &Map) -> Result<(), ()> {
    if let Some(d) = fields.get("mode") {
        let name = d.clone().into_string().map_err(|_| ())?;
        s.mode = FluidSimMode::parse(&name).ok_or(())?;
    }
    if let Some(d) = fields.get("resolution") {
        let v = dyn_f32(d).ok_or(())?;
        s.resolution = v.round().max(1.0) as u32;
    }
    for (key, slot) in [
        ("damping", &mut s.damping),
        ("gravity", &mut s.gravity),
        ("windStress", &mut s.wind_stress),
    ] {
        if let Some(x) = opt_float(fields, key)? {
            *slot = x;
        }
    }
    Ok(())
}

fn opt_nested_map(fields: &Map, key: &str) -> Result<Option<Map>, ()> {
    match fields.get(key) {
        None => Ok(None),
        Some(d) => d.clone().try_cast::<Map>().ok_or(()).map(Some),
    }
}

/// 注册 Phase 6 介质写入命令。
pub(super) fn register(engine: &mut Engine, ctx: &ScriptContext) {
    let c = ctx.clone();
    engine.register_fn("fluid_set_volume", move |index: i64, fields: Map| -> bool {
        let Ok(idx) = usize::try_from(index) else {
            return false;
        };
        edit_volume(&c, idx, |v| apply_volume_fields(v, &fields))
    });

    let c = ctx.clone();
    engine.register_fn(
        "fluid_set_simulation",
        move |index: i64, fields: Map| -> bool {
            let Ok(idx) = usize::try_from(index) else {
                return false;
            };
            edit_volume(&c, idx, |v| {
                apply_simulation_fields(&mut v.simulation, &fields)
            })
        },
    );

    let c = ctx.clone();
    engine.register_fn("fluid_add", move |fields: Map| -> i64 {
        let mut v = FluidVolume::default();
        if apply_volume_fields(&mut v, &fields).is_err() {
            return -1;
        }
        if let Some(d) = fields.get("channels") {
            let Ok(arr) = d.clone().into_array() else {
                return -1;
            };
            match parse_channels_list(&arr) {
                Ok(ch) => v.channels = ch,
                Err(()) => return -1,
            }
        }
        match opt_nested_map(&fields, "optical") {
            Ok(Some(map)) => {
                if apply_optical(&mut v.optical, &map).is_err() {
                    return -1;
                }
            }
            Ok(None) => {}
            Err(()) => return -1,
        }
        match opt_nested_map(&fields, "acoustic") {
            Ok(Some(map)) => {
                if apply_acoustic(&mut v.acoustic, &map).is_err() {
                    return -1;
                }
            }
            Ok(None) => {}
            Err(()) => return -1,
        }
        match opt_nested_map(&fields, "simulation") {
            Ok(Some(map)) => {
                if apply_simulation_fields(&mut v.simulation, &map).is_err() {
                    return -1;
                }
            }
            Ok(None) => {}
            Err(()) => return -1,
        }
        let v = v.sanitized();
        let mut index = -1_i64;
        c.write(|scene| {
            scene.fluids.push(v);
            index = (scene.fluids.len() - 1) as i64;
            true
        });
        index
    });

    let c = ctx.clone();
    engine.register_fn("fluid_remove", move |index: i64| -> bool {
        let Ok(idx) = usize::try_from(index) else {
            return false;
        };
        c.write(|scene| {
            if idx >= scene.fluids.len() {
                return false;
            }
            scene.fluids.remove(idx);
            true
        })
    });

    let c = ctx.clone();
    engine.register_fn("fluid_clear", move || -> i64 {
        c.write(|scene| {
            let removed = scene.fluids.len() as i64;
            scene.fluids.clear();
            removed
        })
    });
}
