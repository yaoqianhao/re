//! notify → 运动 cue 的消费与效果（契约 §7.2）。
//!
//! 窗口类 cue（Accel/Force/SetGravityScale/AddRotation/Spin 且 `duration > 0`）进入
//! `active_cues` 并逐帧贡献；瞬发类（Impulse/AddDisplacement 或 `duration <= 0`）在
//! 触发帧一次性结算。全部确定性、无随机。

use std::collections::{BTreeMap, BTreeSet};

use glam::Vec3;
use r3e_core::CharacterAttributes;

use crate::attrs;
use crate::spec::{AttributeModel, CueKind, MotionSpace, MotionSpec, NotifyCue, RuleOverride};
use crate::types::{ActiveCue, AttributesEff, MotionEvent, MotionNotify, MotionStats};

/// 单帧最多消费的 notify 条数（超出计入 `cues_rejected`）。
pub const MAX_NOTIFIES_PER_STEP: usize = 64;
/// 同时激活的窗口 cue 上限。
pub const MAX_ACTIVE_CUES: usize = 32;
/// payload 覆盖参数上限（「超限拒绝」口径）。
const MAX_PAYLOAD_SCALE: f32 = 16.0;
const MAX_PAYLOAD_DURATION: f32 = 60.0;
const MAX_PAYLOAD_VECTOR: f32 = 1.0e3;

/// 一帧内 cue 累积出的效应（由 `runtime` 在规则合并、移动前统一结算）。
#[derive(Debug, Clone)]
pub struct CueAccum {
    pub accel_dv: Vec3,
    pub impulse_dv: Vec3,
    pub pending_impulses: Vec<(Vec3, Option<Vec3>)>,
    pub displacement: Vec3,
    pub angular_add: Vec3,
    pub instant_rotation: Vec3,
    pub gravity_scale: f32,
    pub max_speed: Option<f32>,
    pub spin_lock: bool,
    pub has_scripted_rotation: bool,
}

impl Default for CueAccum {
    fn default() -> Self {
        Self {
            accel_dv: Vec3::ZERO,
            impulse_dv: Vec3::ZERO,
            pending_impulses: Vec::new(),
            displacement: Vec3::ZERO,
            angular_add: Vec3::ZERO,
            instant_rotation: Vec3::ZERO,
            gravity_scale: 1.0,
            max_speed: None,
            spin_lock: false,
            has_scripted_rotation: false,
        }
    }
}

/// 消费 notify 的上下文（去重集合与属性/朝向输入）。
pub struct CueProcessCtx<'a> {
    pub spec: &'a MotionSpec,
    pub generation: u64,
    pub facing_deg: f32,
    pub dt: f32,
    pub model: &'a AttributeModel,
    pub attributes: &'a CharacterAttributes,
    pub eff: &'a AttributesEff,
    pub attrs_enabled: bool,
    pub once_seen: &'a mut BTreeSet<(String, u64)>,
    pub loop_last: &'a mut BTreeMap<(String, u64), u32>,
}

#[derive(Debug, Clone, Copy)]
struct PayloadOverride {
    scale: Option<f32>,
    duration: Option<f32>,
    vector: Option<Vec3>,
    angular: Option<Vec3>,
}

fn vec3_from_payload(v: &serde_json::Value) -> Option<Vec3> {
    let arr = v.as_array()?;
    if arr.len() != 3 {
        return None;
    }
    let x = arr[0].as_f64()? as f32;
    let y = arr[1].as_f64()? as f32;
    let z = arr[2].as_f64()? as f32;
    let out = Vec3::new(x, y, z);
    if out.is_finite() && out.length() <= MAX_PAYLOAD_VECTOR {
        Some(out)
    } else {
        None
    }
}

/// 解析并校验 `payload` 白名单：`scale / duration / vector / angular`。
///
/// 未知键忽略；JSON 非法、类型不符、非有限或超限 → `Err`（调用方计入 `cues_rejected`）。
fn parse_payload(payload: &Option<String>) -> Result<PayloadOverride, ()> {
    let Some(text) = payload else {
        return Ok(PayloadOverride {
            scale: None,
            duration: None,
            vector: None,
            angular: None,
        });
    };
    let value: serde_json::Value = serde_json::from_str(text).map_err(|_| ())?;
    let obj = value.as_object().ok_or(())?;
    let mut out = PayloadOverride {
        scale: None,
        duration: None,
        vector: None,
        angular: None,
    };
    for (key, val) in obj {
        match key.as_str() {
            "scale" => {
                let v = val.as_f64().ok_or(())? as f32;
                if !v.is_finite() || !(0.0..=MAX_PAYLOAD_SCALE).contains(&v) {
                    return Err(());
                }
                out.scale = Some(v);
            }
            "duration" => {
                let v = val.as_f64().ok_or(())? as f32;
                if !v.is_finite() || !(0.0..=MAX_PAYLOAD_DURATION).contains(&v) {
                    return Err(());
                }
                out.duration = Some(v);
            }
            "vector" => out.vector = Some(vec3_from_payload(val).ok_or(())?),
            "angular" => out.angular = Some(vec3_from_payload(val).ok_or(())?),
            _ => {} // 未知键忽略
        }
    }
    Ok(out)
}

/// 把 `space` 下的向量变换到世界空间（`EntityForward`/`RootLocal` 按当前 yaw）。
pub fn transform_space(space: MotionSpace, facing_deg: f32, v: Vec3) -> Vec3 {
    match space {
        MotionSpace::EntityWorld => v,
        MotionSpace::EntityForward | MotionSpace::RootLocal => {
            let r = facing_deg.to_radians();
            let (s, c) = (r.sin(), r.cos());
            Vec3::new(v.x * c + v.z * s, v.y, -v.x * s + v.z * c)
        }
    }
}

fn smooth_dt(remaining: f32, duration: f32) -> f32 {
    if duration <= 0.0 {
        0.0
    } else {
        ((duration - remaining) / duration).clamp(0.0, 1.0)
    }
}

/// 处理一条 notify 的全部 cue：去重、payload 校验、瞬发结算或加入窗口。
#[allow(clippy::too_many_arguments)]
fn apply_cue(
    ctx: &CueProcessCtx<'_>,
    cue: &NotifyCue,
    payload: &PayloadOverride,
    active_cues: &mut Vec<ActiveCue>,
    stats: &mut MotionStats,
    events: &mut Vec<MotionEvent>,
    accum: &mut CueAccum,
    instant_rules: &mut Vec<RuleOverride>,
) {
    let scale = payload.scale.unwrap_or(cue.scale);
    let duration = payload.duration.unwrap_or(cue.duration);
    let vector = payload.vector.unwrap_or(cue.vector);
    let angular = payload.angular.unwrap_or(cue.angular);
    let min_factor = attrs::active_factor(
        ctx.model,
        ctx.attributes,
        ctx.eff,
        ctx.attrs_enabled
            && !cue
                .rule
                .as_ref()
                .and_then(|r| r.ignore_attributes)
                .unwrap_or(false),
        cue.use_strength,
        cue.use_mass,
    );
    let world_vector = transform_space(cue.space, ctx.facing_deg, vector);
    let world_angular = transform_space(cue.space, ctx.facing_deg, angular);

    // 瞬发类：Impulse / AddDisplacement 无视 duration；其余 kind 在 duration <= 0 时瞬发。
    let instant =
        matches!(cue.kind, CueKind::Impulse | CueKind::AddDisplacement) || duration <= 0.0;
    events.push(MotionEvent::NotifyCue {
        cue_id: cue.id.clone(),
    });
    stats.cues_applied += 1;

    if instant {
        if let Some(r) = &cue.rule {
            instant_rules.push(r.clone());
        }
        match cue.kind {
            CueKind::Accel | CueKind::Force => {
                // 无窗口的加速度 cue 视为一次速度增量（a * dt）。
                accum.accel_dv += world_vector * scale * min_factor * ctx.dt;
                if let Some(ms) = cue.max_speed {
                    accum.max_speed = Some(accum.max_speed.map_or(ms, |m| m.min(ms)));
                }
            }
            CueKind::Impulse => {
                let dv = world_vector * scale * min_factor;
                accum.impulse_dv += dv;
                accum.pending_impulses.push((dv, cue.apply_point));
                if let Some(ms) = cue.max_speed {
                    accum.max_speed = Some(accum.max_speed.map_or(ms, |m| m.min(ms)));
                }
            }
            CueKind::AddDisplacement => {
                accum.displacement += world_vector * scale;
            }
            CueKind::SetGravityScale => {
                accum.gravity_scale *= scale.max(0.0);
            }
            CueKind::AddRotation | CueKind::Spin => {
                let r = world_angular * scale;
                accum.instant_rotation += r;
                if r.length_squared() > 0.0 {
                    accum.has_scripted_rotation = true;
                }
                if cue.kind == CueKind::Spin {
                    accum.spin_lock = true;
                }
            }
        }
        return;
    }

    // 窗口类：进入 active_cues，本帧稍后由 collect_window_effects 结算。
    if active_cues.len() >= MAX_ACTIVE_CUES {
        stats.cues_applied = stats.cues_applied.saturating_sub(1);
        events.pop();
        stats.cues_rejected += 1;
        return;
    }
    active_cues.push(ActiveCue {
        id: cue.id.clone(),
        kind: cue.kind,
        space: cue.space,
        vector,
        angular,
        remaining: duration,
        duration,
        scale,
        use_strength: cue.use_strength,
        use_mass: cue.use_mass,
        max_speed: cue.max_speed,
        rule: cue.rule.clone(),
        apply_point: cue.apply_point,
        action_generation: ctx.generation,
        ignore_attributes: cue
            .rule
            .as_ref()
            .and_then(|r| r.ignore_attributes)
            .unwrap_or(false),
    });
}

/// 消费本帧 `notifies`（同帧积分前）：按到达顺序处理，非法/未知/超限计入 `cues_rejected`。
#[allow(clippy::too_many_arguments)]
pub fn consume_notifies(
    ctx: &mut CueProcessCtx<'_>,
    notifies: &[MotionNotify],
    active_cues: &mut Vec<ActiveCue>,
    stats: &mut MotionStats,
    events: &mut Vec<MotionEvent>,
    accum: &mut CueAccum,
    instant_rules: &mut Vec<RuleOverride>,
) {
    for (idx, notify) in notifies.iter().enumerate() {
        if idx >= MAX_NOTIFIES_PER_STEP {
            stats.cues_rejected += 1;
            continue;
        }
        let key = notify.key();
        let Some(cues) = ctx.spec.notify_cues.get(&key) else {
            stats.cues_rejected += 1;
            continue;
        };
        if cues.is_empty() {
            stats.cues_rejected += 1;
            continue;
        }
        for cue in cues {
            // 去重：Once 按 (cue.id, generation) 仅一次；EveryLoop 按 (cue.id, generation, frame)
            // 同一帧只触发一次，允许每圈重复。
            let dedupe_key = (cue.id.clone(), ctx.generation);
            match cue.repeat {
                crate::spec::CueRepeat::Once => {
                    if ctx.once_seen.contains(&dedupe_key) {
                        continue;
                    }
                }
                crate::spec::CueRepeat::EveryLoop => {
                    if ctx.loop_last.get(&dedupe_key) == Some(&notify.frame) {
                        continue;
                    }
                }
            }
            let payload = match parse_payload(&notify.payload) {
                Ok(p) => p,
                Err(()) => {
                    stats.cues_rejected += 1;
                    continue;
                }
            };
            match cue.repeat {
                crate::spec::CueRepeat::Once => {
                    ctx.once_seen.insert(dedupe_key);
                }
                crate::spec::CueRepeat::EveryLoop => {
                    ctx.loop_last.insert(dedupe_key, notify.frame);
                }
            }
            apply_cue(
                ctx,
                cue,
                &payload,
                active_cues,
                stats,
                events,
                accum,
                instant_rules,
            );
        }
    }
}

/// 结算窗口 cue 本帧效果并递减计时；到期者产生 `CueExpired` 并移除。
#[allow(clippy::too_many_arguments)]
pub fn collect_window_effects(
    cues: &mut Vec<ActiveCue>,
    dt: f32,
    facing_deg: f32,
    model: &AttributeModel,
    attributes: &CharacterAttributes,
    eff: &AttributesEff,
    attrs_enabled: bool,
    accum: &mut CueAccum,
    events: &mut Vec<MotionEvent>,
) {
    let mut expired: Vec<String> = Vec::new();
    for cue in cues.iter_mut() {
        let active_attrs = attrs_enabled && !cue.ignore_attributes;
        match cue.kind {
            CueKind::Accel | CueKind::Force => {
                let factor = attrs::active_factor(
                    model,
                    attributes,
                    eff,
                    active_attrs,
                    cue.use_strength,
                    cue.use_mass,
                );
                let world = transform_space(cue.space, facing_deg, cue.vector);
                accum.accel_dv += world * cue.scale * factor * dt;
                if let Some(ms) = cue.max_speed {
                    accum.max_speed = Some(accum.max_speed.map_or(ms, |m| m.min(ms)));
                }
            }
            CueKind::SetGravityScale => {
                // 窗口内从 scale 线性回到 1。
                let frac = smooth_dt(cue.remaining, cue.duration);
                let factor = cue.scale + (1.0 - cue.scale) * frac;
                accum.gravity_scale *= factor.max(0.0);
            }
            CueKind::AddRotation | CueKind::Spin => {
                let world = transform_space(cue.space, facing_deg, cue.angular);
                let delta = world * cue.scale * dt;
                accum.angular_add += delta;
                if delta.length_squared() > 0.0 {
                    accum.has_scripted_rotation = true;
                }
                if cue.kind == CueKind::Spin {
                    accum.spin_lock = true;
                }
            }
            CueKind::Impulse | CueKind::AddDisplacement => {}
        }
        cue.remaining -= dt;
        if cue.remaining <= 1e-6 {
            expired.push(cue.id.clone());
        }
    }
    if !expired.is_empty() {
        cues.retain(|c| c.remaining > 1e-6);
        for id in expired {
            events.push(MotionEvent::CueExpired { cue_id: id });
        }
    }
}
