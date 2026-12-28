//! 攻击受击判定（Hitbox / Hurtbox）：`combat_*` 脚本侧绑定。
//!
//! 只做「脚本参数 → 扁平 DTO 诉求」的搬运与形状校验；判定核心在 `r3e-combat`，
//! 装配 / 快照收集 / 帧末自动结算在 `r3e-runtime` 的 `combat_host`。

use super::combat_map::{counters_map, events_array, state_map, stats_map, volumes_array};
use super::*;
use r3e_core::host::{CombatStateDto, HitCountersDto};

fn array_strings(arr: Array, field: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .into_string()
            .map_err(|_| format!("{field} 的元素必须是字符串"))?;
        out.push(s);
    }
    Ok(out)
}

pub(super) fn register(engine: &mut Engine, ctx: &ScriptContext) {
    // combat_create(actor, template) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "combat_create",
        move |actor: &str, template: &str| -> bool {
            if !c.combat.bind(actor, template) {
                println!(
                "[script] combat_create `{actor}`: 绑定模板 `{template}` 失败（模板不存在或非法）"
            );
                return false;
            }
            true
        },
    );

    // combat_channel(actor) -> bool（清除覆盖恢复继承）
    let c = ctx.clone();
    engine.register_fn("combat_channel", move |actor: &str| -> bool {
        if !c.combat.set_channels(actor, None) {
            println!("[script] combat_channel `{actor}`: 没有绑定");
            return false;
        }
        true
    });

    // combat_channel(actor, channels: [String]) -> bool（空数组 = 恢复继承）
    let c = ctx.clone();
    engine.register_fn(
        "combat_channel",
        move |actor: &str, channels: Array| -> bool {
            let list = match array_strings(channels, "channels") {
                Ok(v) => v,
                Err(e) => {
                    println!("[script] combat_channel `{actor}`: {e}");
                    return false;
                }
            };
            let arg = if list.is_empty() { None } else { Some(list) };
            if !c.combat.set_channels(actor, arg.as_deref()) {
                println!("[script] combat_channel `{actor}`: 频道非法或没有绑定");
                return false;
            }
            true
        },
    );

    // combat_hurtbox_channel(actor, id) -> bool（清除覆盖恢复继承）
    let c = ctx.clone();
    engine.register_fn(
        "combat_hurtbox_channel",
        move |actor: &str, hurtbox: &str| -> bool {
            if !c.combat.set_hurtbox_channels(actor, hurtbox, None) {
                println!(
                    "[script] combat_hurtbox_channel `{actor}`/{hurtbox}: 没有绑定或部位不存在"
                );
                return false;
            }
            true
        },
    );

    // combat_hurtbox_channel(actor, id, channels: [String]) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "combat_hurtbox_channel",
        move |actor: &str, hurtbox: &str, channels: Array| -> bool {
            let list = match array_strings(channels, "channels") {
                Ok(v) => v,
                Err(e) => {
                    println!("[script] combat_hurtbox_channel `{actor}`/{hurtbox}: {e}");
                    return false;
                }
            };
            let arg = if list.is_empty() { None } else { Some(list) };
            if !c
                .combat
                .set_hurtbox_channels(actor, hurtbox, arg.as_deref())
            {
                println!("[script] combat_hurtbox_channel `{actor}`/{hurtbox}: 频道非法或没有绑定");
                return false;
            }
            true
        },
    );

    // combat_hurtbox(actor, id, enabled) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "combat_hurtbox",
        move |actor: &str, hurtbox: &str, enabled: bool| -> bool {
            if !c.combat.set_hurtbox_enabled(actor, hurtbox, enabled) {
                println!("[script] combat_hurtbox `{actor}`/{hurtbox}: 没有绑定或部位不存在");
                return false;
            }
            true
        },
    );

    // combat_phase(actor) -> bool（清除阶段）
    let c = ctx.clone();
    engine.register_fn("combat_phase", move |actor: &str| -> bool {
        if !c.combat.set_phase(actor, None) {
            println!("[script] combat_phase `{actor}`: 没有绑定");
            return false;
        }
        true
    });

    // combat_phase(actor, phase) -> bool（空串 = 清除）
    let c = ctx.clone();
    engine.register_fn("combat_phase", move |actor: &str, phase: &str| -> bool {
        let arg = if phase.trim().is_empty() {
            None
        } else {
            Some(phase)
        };
        if !c.combat.set_phase(actor, arg) {
            println!("[script] combat_phase `{actor}`: 阶段非法或没有绑定");
            return false;
        }
        true
    });

    // combat_guard(actor, enabled) -> bool
    let c = ctx.clone();
    engine.register_fn("combat_guard", move |actor: &str, enabled: bool| -> bool {
        if !c.combat.set_guard(actor, enabled) {
            println!("[script] combat_guard `{actor}`: 没有绑定、无防御配置或处于硬直/破防中");
            return false;
        }
        true
    });

    // combat_invulnerable(actor, enabled, seconds) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "combat_invulnerable",
        move |actor: &str, enabled: bool, seconds: f64| -> bool {
            if !c.combat.set_invulnerable(actor, enabled, seconds) {
                println!("[script] combat_invulnerable `{actor}`: 参数非法或没有绑定");
                return false;
            }
            true
        },
    );

    // combat_activate(actor, hitbox) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "combat_activate",
        move |actor: &str, hitbox: &str| -> bool {
            if !c.combat.activate(actor, hitbox, None) {
                println!("[script] combat_activate `{actor}`/{hitbox}: 没有绑定或 hitbox 不存在");
                return false;
            }
            true
        },
    );

    // combat_activate(actor, hitbox, attack_id) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "combat_activate",
        move |actor: &str, hitbox: &str, attack_id: &str| -> bool {
            if !c.combat.activate(actor, hitbox, Some(attack_id)) {
                println!("[script] combat_activate `{actor}`/{hitbox}: 没有绑定或 hitbox 不存在");
                return false;
            }
            true
        },
    );

    // combat_deactivate(actor, hitbox) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "combat_deactivate",
        move |actor: &str, hitbox: &str| -> bool {
            if !c.combat.deactivate(actor, hitbox) {
                println!("[script] combat_deactivate `{actor}`/{hitbox}: 没有绑定或 hitbox 不存在");
                return false;
            }
            true
        },
    );

    // combat_reset_hits(actor) -> bool
    let c = ctx.clone();
    engine.register_fn("combat_reset_hits", move |actor: &str| -> bool {
        if !c.combat.reset_hits(actor) {
            println!("[script] combat_reset_hits `{actor}`: 没有绑定");
            return false;
        }
        true
    });

    // combat_reset_counters(actor) -> bool
    let c = ctx.clone();
    engine.register_fn("combat_reset_counters", move |actor: &str| -> bool {
        if !c.combat.reset_counters(actor) {
            println!("[script] combat_reset_counters `{actor}`: 没有绑定");
            return false;
        }
        true
    });

    // combat_resource(actor, id) -> f64（未绑定 / 未知返回 0）
    let c = ctx.clone();
    engine.register_fn("combat_resource", move |actor: &str, id: &str| -> f64 {
        c.combat.resource(actor, id)
    });

    // combat_set_resource(actor, id, value) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "combat_set_resource",
        move |actor: &str, id: &str, value: f64| -> bool {
            if !c.combat.set_resource(actor, id, value) {
                println!(
                    "[script] combat_set_resource `{actor}`/{id}: 参数非法、资源不存在或没有绑定"
                );
                return false;
            }
            true
        },
    );

    // combat_add_resource(actor, id, delta) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "combat_add_resource",
        move |actor: &str, id: &str, delta: f64| -> bool {
            if !c.combat.add_resource(actor, id, delta) {
                println!(
                    "[script] combat_add_resource `{actor}`/{id}: 参数非法、资源不存在或没有绑定"
                );
                return false;
            }
            true
        },
    );

    // combat_reset_resource(actor, id) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "combat_reset_resource",
        move |actor: &str, id: &str| -> bool {
            if !c.combat.reset_resource(actor, id) {
                println!("[script] combat_reset_resource `{actor}`/{id}: 资源不存在或没有绑定");
                return false;
            }
            true
        },
    );

    // combat_counters(actor) -> Map
    let c = ctx.clone();
    engine.register_fn("combat_counters", move |actor: &str| -> Map {
        match c.combat.counters(actor) {
            Some(counters) => counters_map(&counters),
            None => counters_map(&HitCountersDto::default()),
        }
    });

    // combat_resolve(dt) -> Array（显式同帧结算，重复调用按帧号去重）
    let c = ctx.clone();
    engine.register_fn("combat_resolve", move |dt: f64| -> Array {
        events_array(&c.combat.resolve_frame(dt))
    });

    // combat_events() -> Array
    let c = ctx.clone();
    engine.register_fn("combat_events", move || -> Array {
        events_array(&c.combat.events())
    });

    // combat_state(actor) -> Map
    let c = ctx.clone();
    engine.register_fn("combat_state", move |actor: &str| -> Map {
        match c.combat.state(actor) {
            Some(st) => state_map(&st),
            None => state_map(&CombatStateDto {
                actor: actor.to_string(),
                defense: "none".to_string(),
                ..CombatStateDto::default()
            }),
        }
    });

    // combat_stats() -> Map
    let c = ctx.clone();
    engine.register_fn("combat_stats", move || -> Map {
        stats_map(&c.combat.stats())
    });

    // combat_debug_boxes() -> Array（全部 actor）
    let c = ctx.clone();
    engine.register_fn("combat_debug_boxes", move || -> Array {
        volumes_array(&c.combat.debug_boxes(None))
    });

    // combat_debug_boxes(actor) -> Array
    let c = ctx.clone();
    engine.register_fn("combat_debug_boxes", move |actor: &str| -> Array {
        volumes_array(&c.combat.debug_boxes(Some(actor)))
    });
}
