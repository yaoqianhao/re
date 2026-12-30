//! 命中特效（H4）：`fx_*` 脚本侧绑定。
//!
//! 只做「脚本参数 → 扁平 DTO 诉求」的搬运；限流冷却、粒子/音频/震屏/手柄震动的
//! 真实现落在 `r3e-runtime` 的 `combat_fx`。自动命中表现由模板 `fx_profiles` 驱动，
//! 脚本侧只保留手动触发、开关与统计探针。

use super::*;
use r3e_core::host::CombatFxStatsDto;

fn fx_stats_map(s: &CombatFxStatsDto) -> Map {
    let mut m = Map::new();
    m.insert("enabled".into(), Dynamic::from(s.enabled));
    m.insert("vfx_enabled".into(), Dynamic::from(s.vfx_enabled));
    m.insert("sfx_enabled".into(), Dynamic::from(s.sfx_enabled));
    m.insert("shake_enabled".into(), Dynamic::from(s.shake_enabled));
    m.insert("rumble_enabled".into(), Dynamic::from(s.rumble_enabled));
    m.insert("cues".into(), Dynamic::from(s.cues as i64));
    m.insert("vfx_spawned".into(), Dynamic::from(s.vfx_spawned as i64));
    m.insert(
        "vfx_suppressed".into(),
        Dynamic::from(s.vfx_suppressed as i64),
    );
    m.insert("sfx_played".into(), Dynamic::from(s.sfx_played as i64));
    m.insert(
        "sfx_suppressed".into(),
        Dynamic::from(s.sfx_suppressed as i64),
    );
    m.insert(
        "shake_triggered".into(),
        Dynamic::from(s.shake_triggered as i64),
    );
    m.insert(
        "rumble_triggered".into(),
        Dynamic::from(s.rumble_triggered as i64),
    );
    m.insert(
        "manual_requests".into(),
        Dynamic::from(s.manual_requests as i64),
    );
    m.insert("rejected".into(), Dynamic::from(s.rejected as i64));
    m.insert(
        "active_particles".into(),
        Dynamic::from(s.active_particles as i64),
    );
    m.insert("audio_keys".into(), Dynamic::from(s.audio_keys as i64));
    m.insert("shake_active".into(), Dynamic::from(s.shake_active));
    m.insert("shake_trauma".into(), Dynamic::from(s.shake_trauma));
    m.insert(
        "shake_offset".into(),
        Dynamic::from(f64_array(&s.shake_offset)),
    );
    m.insert("last_trigger".into(), Dynamic::from(s.last_trigger.clone()));
    m.insert(
        "last_attacker".into(),
        Dynamic::from(s.last_attacker.clone()),
    );
    m.insert("last_target".into(), Dynamic::from(s.last_target.clone()));
    m.insert("last_point".into(), Dynamic::from(f64_array(&s.last_point)));
    m
}

pub(super) fn register(engine: &mut Engine, ctx: &ScriptContext) {
    // fx_shake(trauma) -> bool
    let c = ctx.clone();
    engine.register_fn("fx_shake", move |trauma: f64| -> bool {
        c.combat_fx.shake(trauma, 0.18, 28.0, 0.0)
    });

    // fx_shake(trauma, duration) -> bool
    let c = ctx.clone();
    engine.register_fn("fx_shake", move |trauma: f64, duration: f64| -> bool {
        c.combat_fx.shake(trauma, duration, 28.0, 0.0)
    });

    // fx_rumble(low, high, duration_ms) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "fx_rumble",
        move |low: f64, high: f64, duration_ms: i64| -> bool {
            if !(0..=i64::from(u32::MAX)).contains(&duration_ms) {
                println!("[script] fx_rumble: duration_ms 超出范围");
                return false;
            }
            c.combat_fx.rumble(low, high, duration_ms as u32)
        },
    );

    // fx_particle(effect, x, y, z) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "fx_particle",
        move |effect: &str, x: f64, y: f64, z: f64| -> bool {
            c.combat_fx.vfx(effect, [x, y, z], None, 1.0)
        },
    );

    // fx_particle_ex(effect, x, y, z, backend, scale) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "fx_particle_ex",
        move |effect: &str, x: f64, y: f64, z: f64, backend: &str, scale: f64| -> bool {
            let b = if backend.trim().is_empty() {
                None
            } else {
                Some(backend)
            };
            c.combat_fx.vfx(effect, [x, y, z], b, scale)
        },
    );

    // fx_particle_ex(effect, x, y, z, backend, scale, r, g, b, a) -> bool（颜色参数入口）
    let c = ctx.clone();
    engine.register_fn(
        "fx_particle_ex",
        move |effect: &str,
              x: f64,
              y: f64,
              z: f64,
              backend: &str,
              scale: f64,
              r: f64,
              g: f64,
              b: f64,
              a: f64|
              -> bool {
            let b_arg = if backend.trim().is_empty() {
                None
            } else {
                Some(backend)
            };
            c.combat_fx
                .vfx_tinted(effect, [x, y, z], b_arg, scale, Some([r, g, b, a]))
        },
    );

    // fx_sound(path, x, y, z) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "fx_sound",
        move |path: &str, x: f64, y: f64, z: f64| -> bool {
            c.combat_fx.sfx(path, [x, y, z], 1.0, 1.0, 30.0)
        },
    );

    // fx_sound_ex(path, x, y, z, volume, min_dist, max_dist) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "fx_sound_ex",
        move |path: &str,
              x: f64,
              y: f64,
              z: f64,
              volume: f64,
              min_dist: f64,
              max_dist: f64|
              -> bool { c.combat_fx.sfx(path, [x, y, z], volume, min_dist, max_dist) },
    );

    // fx_enabled() -> bool
    let c = ctx.clone();
    engine.register_fn("fx_enabled", move || -> bool { c.combat_fx.enabled() });

    // fx_set_enabled(on) -> bool
    let c = ctx.clone();
    engine.register_fn("fx_set_enabled", move |on: bool| -> bool {
        c.combat_fx.set_enabled(on)
    });

    // fx_set_channel(channel, on) -> bool
    let c = ctx.clone();
    engine.register_fn("fx_set_channel", move |channel: &str, on: bool| -> bool {
        if !c.combat_fx.set_channel(channel, on) {
            println!(
                "[script] fx_set_channel: 未知通道 `{channel}`（可选 vfx / sfx / shake / rumble）"
            );
            return false;
        }
        true
    });

    // fx_stats() -> Map
    let c = ctx.clone();
    engine.register_fn("fx_stats", move || -> Map {
        fx_stats_map(&c.combat_fx.stats())
    });

    // fx_clear() -> bool
    let c = ctx.clone();
    engine.register_fn("fx_clear", move || -> bool { c.combat_fx.clear() });
}
