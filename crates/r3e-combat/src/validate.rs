//! 模板校验：加载期一次性失败，报出字段路径与原因。

use std::fmt;

use r3e_core::{is_valid_channel_name, ALL_CHANNEL_NAME};

use crate::schema::*;
use crate::shape::CombatShape;

/// 校验/解析错误（带字段路径）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CombatError {
    pub path: String,
    pub message: String,
}

impl CombatError {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for CombatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

impl std::error::Error for CombatError {}

type VResult = Result<(), CombatError>;

fn err(path: impl Into<String>, msg: impl Into<String>) -> CombatError {
    CombatError::new(path, msg)
}

fn check_finite(v: f32, path: &str) -> VResult {
    if !v.is_finite() {
        return Err(err(path, "必须为有限数值"));
    }
    Ok(())
}

fn check_range(v: f32, lo: f32, hi: f32, path: &str) -> VResult {
    check_finite(v, path)?;
    if v < lo || v > hi {
        return Err(err(path, format!("超出范围 [{lo}, {hi}]：{v}")));
    }
    Ok(())
}

fn check_id(id: &str, path: &str) -> VResult {
    if id.trim().is_empty() || id.chars().count() > 64 {
        return Err(err(path, "id 不能为空且长度不超过 64"));
    }
    Ok(())
}

fn check_token(s: &str, max_chars: usize, path: &str) -> VResult {
    if s.trim().is_empty() || s.chars().count() > max_chars {
        return Err(err(path, format!("不能为空且长度不超过 {max_chars} 字符")));
    }
    if s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(err(path, "不能包含空白或控制字符"));
    }
    Ok(())
}

fn check_tags(tags: &[String], path: &str) -> VResult {
    if tags.len() > 16 {
        return Err(err(path, "标签数量不得超过 16"));
    }
    for (i, t) in tags.iter().enumerate() {
        check_token(t, 32, &format!("{path}[{i}]"))?;
        if tags[..i].contains(t) {
            return Err(err(format!("{path}[{i}]"), "标签重复"));
        }
    }
    Ok(())
}

fn check_channels(channels: &[String], path: &str) -> VResult {
    if channels.len() > 16 {
        return Err(err(path, "频道条目不得超过 16"));
    }
    for (i, name) in channels.iter().enumerate() {
        let name = name.trim();
        if name == ALL_CHANNEL_NAME {
            continue;
        }
        if !is_valid_channel_name(name) {
            return Err(err(format!("{path}[{i}]"), "非法频道名"));
        }
    }
    Ok(())
}

fn check_attach(attach: &str, path: &str) -> VResult {
    if attach == "root" {
        return Ok(());
    }
    let rest = attach
        .strip_prefix("bone:")
        .or_else(|| attach.strip_prefix("socket:"));
    match rest {
        Some(name) if !name.is_empty() && name.chars().count() <= 128 => {
            if name.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err(err(path, "attach 名字不能含空白/控制字符"));
            }
            Ok(())
        }
        _ => Err(err(
            path,
            "attach 必须是 root、bone:<name> 或 socket:<name>",
        )),
    }
}

fn check_offset(offset: [f32; 3], path: &str) -> VResult {
    for (i, v) in offset.iter().enumerate() {
        check_finite(*v, &format!("{path}[{i}]"))?;
        if v.abs() > 20.0 {
            return Err(err(format!("{path}[{i}]"), "局部偏移绝对值不得超过 20"));
        }
    }
    Ok(())
}

fn check_rotation(rot: [f32; 3], path: &str) -> VResult {
    for (i, v) in rot.iter().enumerate() {
        check_finite(*v, &format!("{path}[{i}]"))?;
    }
    Ok(())
}

fn check_multiplier(v: f32, path: &str) -> VResult {
    check_range(v, 0.0, 8.0, path)
}

fn check_key_map(
    map: &std::collections::BTreeMap<String, f32>,
    max_entries: usize,
    path: &str,
) -> VResult {
    if map.len() > max_entries {
        return Err(err(path, format!("条目不得超过 {max_entries}")));
    }
    for (k, v) in map {
        check_token(k, 32, &format!("{path}.{k}.key"))?;
        check_multiplier(*v, &format!("{path}.{k}"))?;
    }
    Ok(())
}

fn check_response_values(resp: &ResponseDef, path: &str) -> VResult {
    check_range(resp.hitstun, 0.0, 60.0, &format!("{path}.hitstun"))?;
    check_range(resp.blockstun, 0.0, 60.0, &format!("{path}.blockstun"))?;
    check_range(resp.hitstop, 0.0, 2.0, &format!("{path}.hitstop"))?;
    check_range(
        resp.block_hitstop,
        0.0,
        2.0,
        &format!("{path}.block_hitstop"),
    )?;
    check_range(
        resp.knockback_speed,
        0.0,
        100.0,
        &format!("{path}.knockback_speed"),
    )?;
    check_range(resp.guard_damage, 0.0, 1e6, &format!("{path}.guard_damage"))?;
    check_range(resp.chip_ratio, 0.0, 1.0, &format!("{path}.chip_ratio"))?;
    if resp.hitstop_scope != "target" && resp.hitstop_scope != "both" {
        return Err(err(
            format!("{path}.hitstop_scope"),
            "必须是 target 或 both",
        ));
    }
    Ok(())
}

fn check_response_override(o: &ResponseOverride, path: &str) -> VResult {
    let mut merged = ResponseDef::default();
    o.apply_to(&mut merged);
    check_response_values(&merged, path)
}

fn check_scale_table(t: &[f32], path: &str) -> VResult {
    if t.is_empty() || t.len() > 64 {
        return Err(err(path, "连段修正表长度必须在 1..=64"));
    }
    for (i, v) in t.iter().enumerate() {
        check_range(*v, 0.0, 2.0, &format!("{path}[{i}]"))?;
    }
    Ok(())
}

fn check_phase(phase: &Option<String>, declared: &[String], path: &str) -> VResult {
    let Some(name) = phase else {
        return Ok(());
    };
    if name.trim().is_empty() || name.chars().count() > 32 {
        return Err(err(path, "phase 不能为空且长度不超过 32"));
    }
    if name.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(err(path, "phase 不能包含空白或控制字符"));
    }
    if !declared.is_empty() && !declared.iter().any(|p| p == name) {
        return Err(err(path, format!("phase \"{name}\" 未在 phases 中声明")));
    }
    Ok(())
}

/// 校验整份模板。
pub fn validate_spec(spec: &CombatSpec) -> VResult {
    if spec.schema_version != 1 {
        return Err(err("schema_version", "必须为 1"));
    }
    check_id(&spec.id, "id")?;
    if spec.phases.len() > 16 {
        return Err(err("phases", "阶段数不得超过 16"));
    }
    for (i, p) in spec.phases.iter().enumerate() {
        if p.trim().is_empty() || p.chars().count() > 32 {
            return Err(err(format!("phases[{i}]"), "阶段名不能为空且长度不超过 32"));
        }
        if p.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(err(format!("phases[{i}]"), "阶段名不能含空白/控制字符"));
        }
        if spec.phases[..i].contains(p) {
            return Err(err(format!("phases[{i}]"), "阶段名重复"));
        }
    }
    check_key_map(&spec.affinities, 32, "affinities")?;
    check_range(spec.combo_window_sec, 0.0, 60.0, "combo_window_sec")?;
    check_scale_table(
        &spec.combo_scaling.damage_scales,
        "combo_scaling.damage_scales",
    )?;
    check_scale_table(
        &spec.combo_scaling.hitstun_scales,
        "combo_scaling.hitstun_scales",
    )?;
    check_scale_table(
        &spec.combo_scaling.blockstun_scales,
        "combo_scaling.blockstun_scales",
    )?;
    check_scale_table(
        &spec.combo_scaling.guard_damage_scales,
        "combo_scaling.guard_damage_scales",
    )?;
    check_response_values(&spec.response, "response")?;

    if spec.resources.len() > 16 {
        return Err(err("resources", "资源数不得超过 16"));
    }
    for (i, r) in spec.resources.iter().enumerate() {
        let base = format!("resources[{i}]");
        check_id(&r.id, &format!("{base}.id"))?;
        if spec.resources[..i].iter().any(|o| o.id == r.id) {
            return Err(err(format!("{base}.id"), "资源 id 重复"));
        }
        check_finite(r.max, &format!("{base}.max"))?;
        if r.max <= 0.0 || r.max > 1e9 {
            return Err(err(format!("{base}.max"), "max 必须 > 0 且 <= 1e9"));
        }
        check_finite(r.min, &format!("{base}.min"))?;
        if r.min >= r.max {
            return Err(err(format!("{base}.min"), "min 必须小于 max"));
        }
        if let Some(init) = r.initial {
            check_finite(init, &format!("{base}.initial"))?;
        }
        check_finite(r.regen_per_sec, &format!("{base}.regen_per_sec"))?;
        if r.regen_per_sec < 0.0 {
            return Err(err(
                format!("{base}.regen_per_sec"),
                "regen_per_sec 不得为负",
            ));
        }
    }
    let has_resource = |id: &str| spec.resources.iter().any(|r| r.id == id);

    if let Some(g) = &spec.guard {
        if !has_resource(&g.resource) {
            return Err(err("guard.resource", "必须引用已声明资源"));
        }
        check_finite(g.front_arc_deg, "guard.front_arc_deg")?;
        if g.front_arc_deg <= 0.0 || g.front_arc_deg > 180.0 {
            return Err(err("guard.front_arc_deg", "必须在 (0, 180]"));
        }
        check_finite(g.guard_break_stun, "guard.guard_break_stun")?;
        if g.guard_break_stun <= 0.0 || g.guard_break_stun > 60.0 {
            return Err(err("guard.guard_break_stun", "必须在 (0, 60]"));
        }
        check_range(g.regen_delay_sec, 0.0, 60.0, "guard.regen_delay_sec")?;
        check_range(
            g.guard_break_immunity_sec,
            0.0,
            60.0,
            "guard.guard_break_immunity_sec",
        )?;
    }

    if spec.fx_profiles.len() > 32 {
        return Err(err("fx_profiles", "表现档数不得超过 32"));
    }
    for (profile_id, profile) in &spec.fx_profiles {
        let base = format!("fx_profiles.{profile_id}");
        check_token(profile_id, 64, &format!("{base}.key"))?;
        if profile.vfx.is_none()
            && profile.sfx.is_none()
            && profile.camera_shake.is_none()
            && profile.rumble.is_none()
        {
            return Err(err(
                &base,
                "至少声明 vfx / sfx / camera_shake / rumble 之一",
            ));
        }
        if let Some(v) = &profile.vfx {
            let b = format!("{base}.vfx");
            let len = v.effect.chars().count();
            if v.effect.trim().is_empty() || len > 256 {
                return Err(err(format!("{b}.effect"), "不能为空且长度不超过 256"));
            }
            if v.effect.chars().any(|c| c.is_control()) {
                return Err(err(format!("{b}.effect"), "不能包含控制字符"));
            }
            if !matches!(v.backend.as_str(), "cpu" | "wgpu" | "mixed") {
                return Err(err(format!("{b}.backend"), "必须是 cpu / wgpu / mixed"));
            }
            check_range(v.ttl_sec, 0.02, 10.0, &format!("{b}.ttl_sec"))?;
            if v.max_active == 0 || v.max_active > 64 {
                return Err(err(format!("{b}.max_active"), "必须在 1..=64"));
            }
            check_range(v.scale, 0.05, 20.0, &format!("{b}.scale"))?;
            if let Some(tint) = v.tint {
                for (i, channel) in tint.iter().enumerate() {
                    check_range(*channel, 0.0, 2.0, &format!("{b}.tint[{i}]"))?;
                }
            }
        }
        if let Some(s) = &profile.sfx {
            let b = format!("{base}.sfx");
            let len = s.path.chars().count();
            if s.path.trim().is_empty() || len > 256 {
                return Err(err(format!("{b}.path"), "不能为空且长度不超过 256"));
            }
            if s.path.chars().any(|c| c.is_control()) {
                return Err(err(format!("{b}.path"), "不能包含控制字符"));
            }
            check_range(s.volume, 0.0, 2.0, &format!("{b}.volume"))?;
            check_range(s.min_dist, 0.01, 100.0, &format!("{b}.min_dist"))?;
            check_range(s.max_dist, 0.02, 500.0, &format!("{b}.max_dist"))?;
            if s.max_dist <= s.min_dist {
                return Err(err(format!("{b}.max_dist"), "必须大于 min_dist"));
            }
            if s.max_concurrent == 0 || s.max_concurrent > 32 {
                return Err(err(format!("{b}.max_concurrent"), "必须在 1..=32"));
            }
            check_range(s.cooldown_sec, 0.0, 30.0, &format!("{b}.cooldown_sec"))?;
        }
        if let Some(c) = &profile.camera_shake {
            let b = format!("{base}.camera_shake");
            check_range(c.trauma, 0.0, 1.0, &format!("{b}.trauma"))?;
            check_range(c.duration, 0.0, 5.0, &format!("{b}.duration"))?;
            check_range(c.frequency, 1.0, 120.0, &format!("{b}.frequency"))?;
            check_range(c.fov_punch, -20.0, 20.0, &format!("{b}.fov_punch"))?;
        }
        if let Some(r) = &profile.rumble {
            let b = format!("{base}.rumble");
            check_range(r.low, 0.0, 1.0, &format!("{b}.low"))?;
            check_range(r.high, 0.0, 1.0, &format!("{b}.high"))?;
            if r.low == 0.0 && r.high == 0.0 {
                return Err(err(&b, "low 与 high 不能同时为 0"));
            }
            if r.duration_ms == 0 || r.duration_ms > 5000 {
                return Err(err(format!("{b}.duration_ms"), "必须在 1..=5000"));
            }
        }
    }

    if spec.element_fx.len() > 32 {
        return Err(err("element_fx", "元素基础特效条目不得超过 32"));
    }
    for (element, fx) in &spec.element_fx {
        if element == "*" {
            return Err(err("element_fx.*", "元素表键不能是通配符 `*`"));
        }
        check_token(element, 32, &format!("element_fx.{element}.key"))?;
        if fx.hit_profile.is_none() && fx.hurt_profile.is_none() {
            return Err(err(
                format!("element_fx.{element}"),
                "hit_profile 与 hurt_profile 至少声明一个",
            ));
        }
        for (slot, profile_id) in [
            ("hit_profile", &fx.hit_profile),
            ("hurt_profile", &fx.hurt_profile),
        ] {
            if let Some(profile_id) = profile_id {
                if !spec.fx_profiles.contains_key(profile_id) {
                    return Err(err(
                        format!("element_fx.{element}.{slot}"),
                        format!("引用了未声明的 fx_profiles 条目 `{profile_id}`"),
                    ));
                }
            }
        }
    }
    if spec.fx_reactions.len() > 32 {
        return Err(err("fx_reactions", "元素反应规则不得超过 32 条"));
    }
    for (i, rule) in spec.fx_reactions.iter().enumerate() {
        let base = format!("fx_reactions[{i}]");
        if !rule.id.is_empty() {
            check_token(&rule.id, 64, &format!("{base}.id"))?;
            if spec.fx_reactions[..i]
                .iter()
                .any(|o| !o.id.is_empty() && o.id == rule.id)
            {
                return Err(err(format!("{base}.id"), "规则 id 重复"));
            }
        }
        for (slot, element) in [
            ("hit_element", &rule.hit_element),
            ("hurt_element", &rule.hurt_element),
        ] {
            if let Some(element) = element {
                check_token(element, 32, &format!("{base}.{slot}"))?;
            }
        }
        if !matches!(rule.trigger.as_str(), "hit" | "crit") {
            return Err(err(
                format!("{base}.trigger"),
                "必须是 hit 或 crit（block / guard_break 走 hitbox.fx）",
            ));
        }
        if !rule.relation.is_empty() {
            check_token(&rule.relation, 32, &format!("{base}.relation"))?;
        }
        for (slot, scale) in [
            ("hit_scale", rule.hit_scale),
            ("hurt_scale", rule.hurt_scale),
        ] {
            if let Some(scale) = scale {
                check_range(scale, 0.0, 8.0, &format!("{base}.{slot}"))?;
            }
        }
        check_range(
            rule.reaction_scale,
            0.0,
            8.0,
            &format!("{base}.reaction_scale"),
        )?;
        if rule.priority < -1000 || rule.priority > 1000 {
            return Err(err(format!("{base}.priority"), "必须在 -1000..=1000"));
        }
        for (slot, profile_id) in [
            ("hit_profile", &rule.hit_profile),
            ("hurt_profile", &rule.hurt_profile),
            ("reaction_profile", &rule.reaction_profile),
        ] {
            if let Some(profile_id) = profile_id {
                if !spec.fx_profiles.contains_key(profile_id) {
                    return Err(err(
                        format!("{base}.{slot}"),
                        format!("引用了未声明的 fx_profiles 条目 `{profile_id}`"),
                    ));
                }
            }
        }
        if rule.hit_scale.is_none()
            && rule.hurt_scale.is_none()
            && rule.hit_profile.is_none()
            && rule.hurt_profile.is_none()
            && rule.reaction_profile.is_none()
        {
            return Err(err(
                &base,
                "至少声明 hit_scale / hurt_scale / hit_profile / hurt_profile / reaction_profile 之一",
            ));
        }
    }

    if spec.hitboxes.len() > 32 {
        return Err(err("hitboxes", "hitbox 数不得超过 32"));
    }
    for (i, h) in spec.hitboxes.iter().enumerate() {
        let base = format!("hitboxes[{i}]");
        check_id(&h.id, &format!("{base}.id"))?;
        if spec.hitboxes[..i].iter().any(|o| o.id == h.id) {
            return Err(err(format!("{base}.id"), "hitbox id 重复"));
        }
        match (&h.action, &h.window) {
            (Some(_), Some([s, e])) => {
                check_finite(*s, &format!("{base}.window[0]"))?;
                check_finite(*e, &format!("{base}.window[1]"))?;
                if *s < 0.0 || *s >= *e {
                    return Err(err(format!("{base}.window"), "必须满足 0 <= start < end"));
                }
            }
            (Some(_), None) => {
                return Err(err(format!("{base}.window"), "绑定 action 时 window 必填"))
            }
            (None, Some(_)) => {
                return Err(err(
                    format!("{base}.window"),
                    "未绑定 action 时不得写 window",
                ))
            }
            (None, None) => {}
        }
        CombatShape::from(&h.shape)
            .validate()
            .map_err(|m| err(format!("{base}.shape"), m))?;
        check_offset(h.offset, &format!("{base}.offset"))?;
        check_rotation(h.rotation_deg, &format!("{base}.rotation_deg"))?;
        check_attach(&h.attach, &format!("{base}.attach"))?;
        check_finite(h.rehit_interval, &format!("{base}.rehit_interval"))?;
        if h.rehit_interval < 0.0 {
            return Err(err(format!("{base}.rehit_interval"), "不得为负"));
        }
        if let Some(ch) = &h.channels {
            check_channels(ch, &format!("{base}.channels"))?;
        }
        check_finite(h.base_damage, &format!("{base}.base_damage"))?;
        if h.base_damage <= 0.0 || h.base_damage > 1e6 {
            return Err(err(format!("{base}.base_damage"), "必须 > 0 且 <= 1e6"));
        }
        check_token(&h.damage_type, 32, &format!("{base}.damage_type"))?;
        if let Some(el) = &h.element {
            check_token(el, 32, &format!("{base}.element"))?;
        }
        for (res, amount) in &h.cost {
            if !has_resource(res) {
                return Err(err(format!("{base}.cost.{res}"), "必须引用已声明资源"));
            }
            check_finite(*amount, &format!("{base}.cost.{res}"))?;
            if *amount <= 0.0 {
                return Err(err(format!("{base}.cost.{res}"), "扣减量必须 > 0"));
            }
        }
        check_response_override(&h.response, &format!("{base}.response"))?;
        check_tags(&h.tags, &format!("{base}.tags"))?;
        if let Some(p) = &h.payload {
            if p.len() > 512 {
                return Err(err(format!("{base}.payload"), "payload 不得超过 512 B"));
            }
        }
        check_phase(&h.phase, &spec.phases, &format!("{base}.phase"))?;
        if h.fx.len() > 4 {
            return Err(err(format!("{base}.fx"), "触发类型最多 4 个"));
        }
        for (trigger, profile_id) in &h.fx {
            if !matches!(trigger.as_str(), "hit" | "block" | "guard_break" | "crit") {
                return Err(err(
                    format!("{base}.fx.{trigger}"),
                    "触发类型必须是 hit / block / guard_break / crit",
                ));
            }
            if !spec.fx_profiles.contains_key(profile_id) {
                return Err(err(
                    format!("{base}.fx.{trigger}"),
                    format!("引用了未声明的 fx_profiles 条目 `{profile_id}`"),
                ));
            }
        }
    }

    if spec.hurtboxes.len() > 16 {
        return Err(err("hurtboxes", "hurtbox 数不得超过 16"));
    }
    for (i, hb) in spec.hurtboxes.iter().enumerate() {
        let base = format!("hurtboxes[{i}]");
        check_id(&hb.id, &format!("{base}.id"))?;
        if spec.hurtboxes[..i].iter().any(|o| o.id == hb.id) {
            return Err(err(format!("{base}.id"), "hurtbox id 重复"));
        }
        CombatShape::from(&hb.shape)
            .validate()
            .map_err(|m| err(format!("{base}.shape"), m))?;
        check_offset(hb.offset, &format!("{base}.offset"))?;
        check_rotation(hb.rotation_deg, &format!("{base}.rotation_deg"))?;
        check_attach(&hb.attach, &format!("{base}.attach"))?;
        check_multiplier(hb.multiplier, &format!("{base}.multiplier"))?;
        if let Some(el) = &hb.element {
            check_token(el, 32, &format!("{base}.element"))?;
        }
        check_key_map(&hb.hitzones, 16, &format!("{base}.hitzones"))?;
        if let Some(a) = &hb.affinities {
            check_key_map(a, 32, &format!("{base}.affinities"))?;
        }
        if let Some(d) = &hb.durability {
            if !has_resource(&d.resource) {
                return Err(err(
                    format!("{base}.durability.resource"),
                    "必须引用已声明资源",
                ));
            }
            if d.mode != "absorb" && d.mode != "threshold" {
                return Err(err(
                    format!("{base}.durability.mode"),
                    "必须是 absorb 或 threshold",
                ));
            }
            if let Some(amount) = d.amount {
                check_finite(amount, &format!("{base}.durability.amount"))?;
                if amount <= 0.0 {
                    return Err(err(format!("{base}.durability.amount"), "必须 > 0"));
                }
            }
        }
        check_response_override(&hb.response, &format!("{base}.response"))?;
        check_range(hb.stun_resist, 0.0, 1.0, &format!("{base}.stun_resist"))?;
        check_range(
            hb.hitstop_resist,
            0.0,
            1.0,
            &format!("{base}.hitstop_resist"),
        )?;
        check_range(
            hb.guard_damage_taken_scale,
            0.0,
            16.0,
            &format!("{base}.guard_damage_taken_scale"),
        )?;
        check_tags(&hb.tags, &format!("{base}.tags"))?;
        if let Some(ch) = &hb.channels {
            check_channels(ch, &format!("{base}.channels"))?;
        }
        check_phase(&hb.phase, &spec.phases, &format!("{base}.phase"))?;
    }
    Ok(())
}
