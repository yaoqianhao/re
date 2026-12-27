//! 动作运动模板（P2 契约 §5）：`motion_*` 统一运动入口的脚本侧绑定。
//!
//! 只做「脚本参数 → 扁平 DTO 诉求」的搬运与形状校验；真实运动决策在
//! `r3e-action-motion`，装配 / 写回在 `r3e-runtime`。输出 Map 与 §5.2 对齐。

use super::motion_map::{output_map, state_map, stats_map};
use super::*;
use r3e_core::host::{
    CharacterAttributesDto, CollisionFilterDto, MotionCommandDto, MotionNotifyDto, MotionOutputDto,
    MotionRuleDto,
};

// ───────────────────────── 输入解析 ─────────────────────────

fn dyn_f64(d: &Dynamic) -> Option<f64> {
    if let Ok(v) = d.as_float() {
        return Some(v);
    }
    d.as_int().ok().map(|v| v as f64)
}

fn opt_f64(m: &Map, key: &str) -> Result<Option<f64>, String> {
    match m.get(key) {
        None => Ok(None),
        Some(d) if d.is_unit() => Ok(None),
        Some(d) => dyn_f64(d)
            .map(Some)
            .ok_or_else(|| format!("字段 `{key}` 需要数值")),
    }
}

fn get_f64(m: &Map, key: &str, default: f64) -> Result<f64, String> {
    Ok(opt_f64(m, key)?.unwrap_or(default))
}

fn get_bool(m: &Map, key: &str, default: bool) -> Result<bool, String> {
    match m.get(key) {
        None => Ok(default),
        Some(d) if d.is_unit() => Ok(default),
        Some(d) => d.as_bool().map_err(|_| format!("字段 `{key}` 需要布尔值")),
    }
}

fn get_str(m: &Map, key: &str) -> Result<Option<String>, String> {
    match m.get(key) {
        None => Ok(None),
        Some(d) if d.is_unit() => Ok(None),
        Some(d) => d
            .clone()
            .into_string()
            .map(Some)
            .map_err(|_| format!("字段 `{key}` 需要字符串")),
    }
}

/// 字符串数组（`Dynamic` 必须是 Array 且元素全为字符串）。
fn strings_of(d: &Dynamic, field: &str) -> Result<Vec<String>, String> {
    let arr = d
        .clone()
        .into_array()
        .map_err(|_| format!("字段 `{field}` 需要字符串数组"))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .into_string()
            .map_err(|_| format!("字段 `{field}` 的元素必须是字符串"))?;
        out.push(s);
    }
    Ok(out)
}

fn opt_strings(m: &Map, key: &str) -> Result<Option<Vec<String>>, String> {
    match m.get(key) {
        None => Ok(None),
        Some(d) if d.is_unit() => Ok(None),
        Some(d) => strings_of(d, key).map(Some),
    }
}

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

fn parse_notifies(m: &Map) -> Result<Vec<MotionNotifyDto>, String> {
    let Some(d) = m.get("notifies") else {
        return Ok(Vec::new());
    };
    if d.is_unit() {
        return Ok(Vec::new());
    }
    let arr = d
        .clone()
        .into_array()
        .map_err(|_| "字段 `notifies` 需要数组".to_string())?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let nm = item
            .clone()
            .try_cast::<Map>()
            .ok_or_else(|| "notifies 元素需要 map".to_string())?;
        let clip = nm
            .get("clip")
            .and_then(|v| v.clone().into_string().ok())
            .unwrap_or_default();
        let name = nm
            .get("name")
            .and_then(|v| v.clone().into_string().ok())
            .unwrap_or_default();
        let frame = nm.get("frame").and_then(|v| v.as_int().ok()).unwrap_or(-1);
        if clip.is_empty() || name.is_empty() || frame < 0 {
            return Err("notifies 元素需要 clip / name（非空）与 frame（>= 0）".to_string());
        }
        let payload = match nm.get("payload") {
            None => None,
            Some(p) if p.is_unit() => None,
            Some(p) => {
                if let Ok(s) = p.clone().into_string() {
                    Some(s)
                } else {
                    let v: serde_json::Value = rhai::serde::from_dynamic(p)
                        .map_err(|e| format!("notify payload 无法序列化: {e}"))?;
                    Some(
                        serde_json::to_string(&v)
                            .map_err(|e| format!("notify payload 无法序列化: {e}"))?,
                    )
                }
            }
        };
        out.push(MotionNotifyDto {
            clip,
            frame: frame as u32,
            name,
            payload,
        });
    }
    Ok(out)
}

fn parse_command(cmd: &Map) -> Result<MotionCommandDto, String> {
    let dt = opt_f64(cmd, "dt")?.ok_or_else(|| "缺少必填字段 `dt`".to_string())?;
    let wx = get_f64(cmd, "wish_x", 0.0)?;
    let wz = get_f64(cmd, "wish_z", 0.0)?;
    let tier = get_str(cmd, "tier")?.unwrap_or_else(|| "walk".to_string());
    let tier = match tier.trim().to_ascii_lowercase().as_str() {
        "walk" => "walk",
        "run" => "run",
        "sprint" => "sprint",
        "none" => "none",
        other => return Err(format!("未知 tier `{other}`（应为 walk/run/sprint/none）")),
    };
    let ex = get_f64(cmd, "external_x", 0.0)?;
    let ey = get_f64(cmd, "external_y", 0.0)?;
    let ez = get_f64(cmd, "external_z", 0.0)?;
    Ok(MotionCommandDto {
        wish_dir: [wx, 0.0, wz],
        tier: tier.to_string(),
        tier_speed: opt_f64(cmd, "tier_speed")?,
        jump: get_bool(cmd, "jump", false)?,
        action: get_str(cmd, "action")?,
        action_dir: [
            get_f64(cmd, "action_dir_x", 0.0)?,
            get_f64(cmd, "action_dir_z", 0.0)?,
        ],
        action_speed_scale: get_f64(cmd, "action_speed_scale", 1.0)?,
        cancel_action: get_bool(cmd, "cancel_action", false)?,
        face_target_deg: opt_f64(cmd, "face_target_deg")?,
        face_target_x: opt_f64(cmd, "face_target_x")?,
        face_target_z: opt_f64(cmd, "face_target_z")?,
        external_delta: [ex, ey, ez],
        notifies: parse_notifies(cmd)?,
        clip_base_speed: opt_f64(cmd, "clip_base_speed")?,
        channels: opt_strings(cmd, "channels")?,
        dt,
    })
}

const RULE_KEYS: [&str; 12] = [
    "pass_all",
    "collide_tags",
    "pass_tags",
    "sense_tags",
    "ignore_sensors",
    "channels",
    "velocity_on_block",
    "rotation",
    "ignore_attributes",
    "gravity_scale",
    "keep_action_progress_on_block",
    "overlap_resolve",
];

fn policy_opt(m: &Map, key: &str, allowed: &[&str]) -> Result<Option<String>, String> {
    match get_str(m, key)? {
        None => Ok(None),
        Some(v) => {
            let t = v.trim().to_ascii_lowercase();
            if allowed.contains(&t.as_str()) {
                Ok(Some(t))
            } else {
                Err(format!(
                    "字段 `{key}` 取值 `{v}` 非法（允许：{}）",
                    allowed.join("/")
                ))
            }
        }
    }
}

/// 解析 `motion_set_rule` 的 Map（§5.3 白名单；空 map 返回 `Ok(None)` = 清除覆盖）。
fn parse_rule(m: &Map) -> Result<Option<MotionRuleDto>, String> {
    if m.is_empty() {
        return Ok(None);
    }
    for key in m.keys() {
        if !RULE_KEYS.contains(&key.as_str()) {
            return Err(format!("未知字段 `{key}`（整条规则被拒绝）"));
        }
    }
    let mut rule = MotionRuleDto::default();
    let filter_keys = [
        "pass_all",
        "collide_tags",
        "pass_tags",
        "sense_tags",
        "ignore_sensors",
    ];
    if m.keys().any(|k| filter_keys.contains(&k.as_str())) {
        rule.filter = Some(CollisionFilterDto {
            pass_all: get_bool(m, "pass_all", false)?,
            collide_tags: opt_strings(m, "collide_tags")?.unwrap_or_default(),
            pass_tags: opt_strings(m, "pass_tags")?.unwrap_or_default(),
            sense_tags: opt_strings(m, "sense_tags")?.unwrap_or_default(),
            ignore_sensors: get_bool(m, "ignore_sensors", false)?,
        });
    }
    rule.channels = opt_strings(m, "channels")?;
    rule.velocity_on_block = policy_opt(m, "velocity_on_block", &["clip", "preserve", "zero"])?;
    rule.rotation = policy_opt(m, "rotation", &["off", "resolve", "preserve"])?;
    rule.ignore_attributes = match m.get("ignore_attributes") {
        None => None,
        Some(d) => Some(
            d.as_bool()
                .map_err(|_| "`ignore_attributes` 需要布尔值".to_string())?,
        ),
    };
    rule.gravity_scale = opt_f64(m, "gravity_scale")?;
    if let Some(g) = rule.gravity_scale {
        if !g.is_finite() || g < 0.0 {
            return Err("`gravity_scale` 需要有限且 >= 0".to_string());
        }
    }
    rule.keep_action_progress_on_block = match m.get("keep_action_progress_on_block") {
        None => None,
        Some(d) => Some(
            d.as_bool()
                .map_err(|_| "`keep_action_progress_on_block` 需要布尔值".to_string())?,
        ),
    };
    rule.overlap_resolve = policy_opt(
        m,
        "overlap_resolve",
        &[
            "depenetrate_then_allow_exit",
            "depenetrate_only",
            "allow_exit_only",
        ],
    )?;
    Ok(Some(rule))
}

// ───────────────────────── 注册 ─────────────────────────

pub(super) fn register(engine: &mut Engine, ctx: &ScriptContext) {
    // motion_create(name, template) -> bool
    let c = ctx.clone();
    engine.register_fn("motion_create", move |name: &str, template: &str| -> bool {
        if !c.action_motion.bind(name, template) {
            println!("[script] motion_create `{name}`: 绑定模板 `{template}` 失败（节点/模板不存在或模板非法）");
            return false;
        }
        true
    });

    // motion_remove(name) -> bool
    let c = ctx.clone();
    engine.register_fn("motion_remove", move |name: &str| -> bool {
        if !c.action_motion.unbind(name) {
            println!("[script] motion_remove `{name}`: 没有绑定");
            return false;
        }
        true
    });

    // motion_teleport(name, x, y, z, yaw_deg) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "motion_teleport",
        move |name: &str, x: f64, y: f64, z: f64, yaw_deg: f64| -> bool {
            if !c.action_motion.teleport(name, [x, y, z], yaw_deg) {
                println!("[script] motion_teleport `{name}`: 没有绑定");
                return false;
            }
            true
        },
    );

    // motion_step(name, cmd: Map) -> Map
    let c = ctx.clone();
    engine.register_fn("motion_step", move |name: &str, cmd: Map| -> Map {
        let parsed = match parse_command(&cmd) {
            Ok(v) => v,
            Err(e) => {
                println!("[script] motion_step `{name}`: 命令非法（{e}）");
                return output_map(&MotionOutputDto::default());
            }
        };
        output_map(&c.action_motion.step(name, &parsed))
    });

    // motion_action(name, action_id, dir_x, dir_z, speed_scale) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "motion_action",
        move |name: &str, action_id: &str, dir_x: f64, dir_z: f64, speed_scale: f64| -> bool {
            if !c
                .action_motion
                .request_action(name, action_id, [dir_x, dir_z], speed_scale)
            {
                println!("[script] motion_action `{name}`: 动作 `{action_id}` 不存在或没有绑定");
                return false;
            }
            true
        },
    );

    // motion_cancel_action(name) -> bool
    let c = ctx.clone();
    engine.register_fn("motion_cancel_action", move |name: &str| -> bool {
        if !c.action_motion.cancel_action(name) {
            println!("[script] motion_cancel_action `{name}`: 没有进行中的动作");
            return false;
        }
        true
    });

    // motion_push_external(name, dx, dy, dz) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "motion_push_external",
        move |name: &str, dx: f64, dy: f64, dz: f64| -> bool {
            if !c.action_motion.push_external(name, [dx, dy, dz]) {
                println!("[script] motion_push_external `{name}`: 没有绑定或位移非法");
                return false;
            }
            true
        },
    );

    // motion_set_attributes(name, mass, strength) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "motion_set_attributes",
        move |name: &str, mass: f64, strength: f64| -> bool {
            if !mass.is_finite() || mass <= 0.0 || !strength.is_finite() || strength <= 0.0 {
                println!("[script] motion_set_attributes `{name}`: mass/strength 需为有限正数");
                return false;
            }
            let attrs = CharacterAttributesDto {
                mass,
                strength,
                extra: Vec::new(),
            };
            if !c.action_motion.set_attributes(name, &attrs) {
                println!("[script] motion_set_attributes `{name}`: 没有绑定");
                return false;
            }
            true
        },
    );

    // motion_set_channels(name, channels: [String]) -> bool
    let c = ctx.clone();
    engine.register_fn(
        "motion_set_channels",
        move |name: &str, channels: Array| -> bool {
            let list = match array_strings(channels, "channels") {
                Ok(v) => v,
                Err(e) => {
                    println!("[script] motion_set_channels `{name}`: {e}");
                    return false;
                }
            };
            if !c.action_motion.set_channels(name, &list) {
                println!("[script] motion_set_channels `{name}`: 频道非法/超 64 个或没有绑定");
                return false;
            }
            true
        },
    );

    // motion_set_view_channels(name) -> bool（清空 = 跟随 active）
    let c = ctx.clone();
    engine.register_fn("motion_set_view_channels", move |name: &str| -> bool {
        if !c.action_motion.set_view_channels(name, None) {
            println!("[script] motion_set_view_channels `{name}`: 没有绑定");
            return false;
        }
        true
    });

    // motion_set_view_channels(name, channels: [String]) -> bool（空数组 = 跟随 active）
    let c = ctx.clone();
    engine.register_fn(
        "motion_set_view_channels",
        move |name: &str, channels: Array| -> bool {
            let list = match array_strings(channels, "view_channels") {
                Ok(v) => v,
                Err(e) => {
                    println!("[script] motion_set_view_channels `{name}`: {e}");
                    return false;
                }
            };
            let arg = if list.is_empty() { None } else { Some(list) };
            if !c.action_motion.set_view_channels(name, arg.as_deref()) {
                println!("[script] motion_set_view_channels `{name}`: 频道非法或没有绑定");
                return false;
            }
            true
        },
    );

    // motion_set_rule(name, rule: Map) -> bool（空 map = 清除覆盖）
    let c = ctx.clone();
    engine.register_fn("motion_set_rule", move |name: &str, rule: Map| -> bool {
        let parsed = match parse_rule(&rule) {
            Ok(v) => v,
            Err(e) => {
                println!("[script] motion_set_rule `{name}`: {e}");
                return false;
            }
        };
        if !c.action_motion.set_rule_override(name, parsed.as_ref()) {
            println!("[script] motion_set_rule `{name}`: 规则被拒绝（频道非法或没有绑定）");
            return false;
        }
        true
    });

    // motion_state(name) -> Map
    let c = ctx.clone();
    engine.register_fn("motion_state", move |name: &str| -> Map {
        match c.action_motion.state(name) {
            Some(s) => state_map(&s),
            None => output_map(&MotionOutputDto::default()),
        }
    });

    // motion_stats() -> Map
    let c = ctx.clone();
    engine.register_fn("motion_stats", move || -> Map {
        let st = c.action_motion.stats();
        let mode = c.action_motion.writeback_mode().as_str();
        stats_map(&st, mode)
    });
}
