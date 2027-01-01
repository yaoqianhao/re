//! 环境介质（风 / 水）脚本 API（Phase 1）。
//!
//! 介质体积真源在场景 `fluids[]`：读取走 `doc.borrow()`，改流速走唯一写入入口，
//! 与材质表 / 声学 API 同一套路；物理受力由 `r3e-physics` 在每帧 `step` 前施加。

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
            let doc = c.doc.borrow();
            let sample = if pos.iter().all(|v| v.is_finite()) {
                r3e_core::sample_fluid(&doc.fluids, pos)
            } else {
                None
            };
            match sample {
                Some(s) => {
                    out.insert("found".into(), Dynamic::from(true));
                    out.insert("x".into(), Dynamic::from(s.velocity[0] as f64));
                    out.insert("y".into(), Dynamic::from(s.velocity[1] as f64));
                    out.insert("z".into(), Dynamic::from(s.velocity[2] as f64));
                    out.insert("weight".into(), Dynamic::from(s.weight as f64));
                    out.insert("kind".into(), Dynamic::from(s.kind.as_str()));
                }
                None => {
                    out.insert("found".into(), Dynamic::from(false));
                    out.insert("x".into(), Dynamic::from(0.0_f64));
                    out.insert("y".into(), Dynamic::from(0.0_f64));
                    out.insert("z".into(), Dynamic::from(0.0_f64));
                    out.insert("weight".into(), Dynamic::from(0.0_f64));
                    out.insert("kind".into(), Dynamic::from("none"));
                }
            }
            out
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
        // Phase 2：光学 / 声学参数（键名与场景 JSON 的 camelCase 一致）。
        let mut optical = Map::new();
        optical.insert("tint".into(), Dynamic::from(vec3_array(v.optical.tint)));
        optical.insert(
            "extinction".into(),
            Dynamic::from(v.optical.extinction as f64),
        );
        optical.insert(
            "underwaterFog".into(),
            Dynamic::from(v.optical.underwater_fog as f64),
        );
        optical.insert(
            "refraction".into(),
            Dynamic::from(v.optical.refraction as f64),
        );
        optical.insert(
            "waveHeight".into(),
            Dynamic::from(v.optical.wave_height as f64),
        );
        optical.insert(
            "waveScale".into(),
            Dynamic::from(v.optical.wave_scale as f64),
        );
        optical.insert("foam".into(), Dynamic::from(v.optical.foam as f64));
        out.insert("optical".into(), Dynamic::from(optical));
        let mut acoustic = Map::new();
        acoustic.insert(
            "absorptionPerM".into(),
            Dynamic::from(v.acoustic.absorption_per_m as f64),
        );
        acoustic.insert(
            "lowpassHz".into(),
            Dynamic::from(v.acoustic.lowpass_hz as f64),
        );
        acoustic.insert(
            "speedOfSound".into(),
            Dynamic::from(v.acoustic.speed_of_sound as f64),
        );
        acoustic.insert("muffle".into(), Dynamic::from(v.acoustic.muffle as f64));
        out.insert("acoustic".into(), Dynamic::from(acoustic));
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
}
