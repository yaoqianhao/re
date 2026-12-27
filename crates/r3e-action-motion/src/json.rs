//! 模板 JSON 解析：模板里的频道是名字数组，这里先收集名字构建注册表，
//! 再编译成运行时使用的 `ChannelMask`（`"*"` = `ALL`，空数组在规则覆盖里 = 清除）。

use std::collections::BTreeMap;

use glam::Vec3;
use r3e_core::{
    ChannelMask, ChannelRegistry, CharacterAttributes, CharacterSpec, ALL_CHANNEL_NAME,
};
use serde::Deserialize;

use crate::error::MotionSpecError;
use crate::spec::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSpec {
    schema_version: u32,
    id: String,
    character: CharacterSpec,
    #[serde(default = "default_cap")]
    move_speed_cap: f32,
    #[serde(default)]
    tiers: TierSpeeds,
    #[serde(default = "default_accel")]
    accel: f32,
    #[serde(default = "default_decel")]
    decel: f32,
    #[serde(default = "default_turn")]
    turn_rate_deg: f32,
    #[serde(default)]
    jump: JumpSpec,
    #[serde(default)]
    knockback: KnockbackSpec,
    #[serde(default)]
    actions: BTreeMap<String, RawProfile>,
    #[serde(default)]
    attributes: CharacterAttributes,
    #[serde(default)]
    attribute_model: AttributeModel,
    #[serde(default)]
    base_channels: Option<Vec<String>>,
    #[serde(default)]
    default_rule: RawRule,
    #[serde(default)]
    character_rules: Vec<RawOverride>,
    #[serde(default)]
    notify_cues: BTreeMap<NotifyKey, Vec<RawCue>>,
    #[serde(default)]
    rotation: RotationSpec,
    #[serde(default)]
    skeleton: SkeletonSpec,
}

fn default_cap() -> f32 {
    4.5
}
fn default_accel() -> f32 {
    20.0
}
fn default_decel() -> f32 {
    30.0
}
fn default_turn() -> f32 {
    720.0
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    #[serde(default)]
    filter: CollisionFilter,
    #[serde(default)]
    channels: Option<Vec<String>>,
    #[serde(default)]
    velocity_on_block: VelocityPolicy,
    #[serde(default = "one")]
    gravity_scale: f32,
    #[serde(default)]
    ignore_attributes: bool,
    #[serde(default)]
    keep_action_progress_on_block: bool,
    #[serde(default)]
    rotation: RotationPolicy,
    #[serde(default)]
    overlap_resolve: OverlapResolve,
}

impl Default for RawRule {
    fn default() -> Self {
        Self {
            filter: CollisionFilter::default(),
            channels: None,
            velocity_on_block: VelocityPolicy::default(),
            gravity_scale: 1.0,
            ignore_attributes: false,
            keep_action_progress_on_block: false,
            rotation: RotationPolicy::default(),
            overlap_resolve: OverlapResolve::default(),
        }
    }
}

fn one() -> f32 {
    1.0
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawOverride {
    #[serde(default)]
    id: String,
    #[serde(default)]
    apply_to: RuleSelector,
    #[serde(default)]
    filter: Option<CollisionFilter>,
    #[serde(default)]
    channels: Option<Vec<String>>,
    #[serde(default)]
    velocity_on_block: Option<VelocityPolicy>,
    #[serde(default)]
    gravity_scale: Option<f32>,
    #[serde(default)]
    ignore_attributes: Option<bool>,
    #[serde(default)]
    keep_action_progress_on_block: Option<bool>,
    #[serde(default)]
    rotation: Option<RotationPolicy>,
    #[serde(default)]
    overlap_resolve: Option<OverlapResolve>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProfile {
    #[serde(default)]
    drive: MotionDrive,
    #[serde(default)]
    base_speed: Option<f32>,
    #[serde(default)]
    lock_facing: bool,
    #[serde(default = "one")]
    gravity_scale: f32,
    #[serde(default)]
    cancel_policy: CancelPolicy,
    #[serde(default)]
    rule: Option<RawOverride>,
    #[serde(default)]
    attribute_scale: AttributePolicy,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCue {
    #[serde(default)]
    id: String,
    #[serde(default)]
    kind: CueKind,
    #[serde(default)]
    space: MotionSpace,
    #[serde(default)]
    vector: Vec3,
    #[serde(default)]
    angular: Vec3,
    #[serde(default = "one")]
    duration: f32,
    #[serde(default = "one")]
    scale: f32,
    #[serde(default = "default_true")]
    use_strength: bool,
    #[serde(default)]
    use_mass: bool,
    #[serde(default)]
    max_speed: Option<f32>,
    #[serde(default)]
    repeat: CueRepeat,
    #[serde(default)]
    rule: Option<RawOverride>,
    #[serde(default)]
    apply_point: Option<Vec3>,
}

fn default_true() -> bool {
    true
}

fn collect_names_from_channels(out: &mut Vec<String>, list: &[String]) {
    for raw in list {
        let n = raw.trim();
        if n.is_empty() || n == "default" || n == ALL_CHANNEL_NAME {
            continue;
        }
        if !out.iter().any(|x| x == n) {
            out.push(n.to_string());
        }
    }
}

fn collect_names_from_override(out: &mut Vec<String>, o: &RawOverride) {
    if let Some(list) = &o.channels {
        collect_names_from_channels(out, list);
    }
}

fn collect_names(raw: &RawSpec) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(base) = &raw.base_channels {
        collect_names_from_channels(&mut names, base);
    }
    if let Some(list) = &raw.default_rule.channels {
        collect_names_from_channels(&mut names, list);
    }
    for rule in &raw.character_rules {
        collect_names_from_override(&mut names, rule);
    }
    for profile in raw.actions.values() {
        if let Some(rule) = &profile.rule {
            collect_names_from_override(&mut names, rule);
        }
    }
    for cues in raw.notify_cues.values() {
        for cue in cues {
            if let Some(rule) = &cue.rule {
                collect_names_from_override(&mut names, rule);
            }
        }
    }
    names
}

fn compile_mask(
    field: &str,
    names: &[String],
    registry: &ChannelRegistry,
) -> Result<ChannelMask, MotionSpecError> {
    let normalized = r3e_core::resolve_node_channels(Some(names));
    ChannelMask::from_names(&normalized, registry)
        .map_err(|e| MotionSpecError::Validation(vec![format!("{field}: {e}")]))
}

fn compile_opt_channels(
    field: &str,
    names: &Option<Vec<String>>,
    registry: &ChannelRegistry,
) -> Result<Option<Option<ChannelMask>>, MotionSpecError> {
    match names {
        None => Ok(None),
        Some(list) if list.is_empty() => Ok(Some(None)),
        Some(list) => Ok(Some(Some(compile_mask(field, list, registry)?))),
    }
}

fn convert_rule(
    field: &str,
    raw: &RawRule,
    registry: &ChannelRegistry,
) -> Result<MotionRule, MotionSpecError> {
    let channels = match &raw.channels {
        None => None,
        Some(list) => Some(compile_mask(field, list, registry)?),
    };
    Ok(MotionRule {
        filter: raw.filter.normalized(),
        channels,
        velocity_on_block: raw.velocity_on_block,
        gravity_scale: raw.gravity_scale,
        ignore_attributes: raw.ignore_attributes,
        keep_action_progress_on_block: raw.keep_action_progress_on_block,
        rotation: raw.rotation,
        overlap_resolve: raw.overlap_resolve,
    })
}

fn convert_override(
    field: &str,
    raw: &RawOverride,
    registry: &ChannelRegistry,
) -> Result<RuleOverride, MotionSpecError> {
    Ok(RuleOverride {
        id: raw.id.clone(),
        apply_to: raw.apply_to.clone(),
        filter: raw.filter.as_ref().map(|f| f.normalized()),
        channels: compile_opt_channels(field, &raw.channels, registry)?,
        velocity_on_block: raw.velocity_on_block,
        gravity_scale: raw.gravity_scale,
        ignore_attributes: raw.ignore_attributes,
        keep_action_progress_on_block: raw.keep_action_progress_on_block,
        rotation: raw.rotation,
        overlap_resolve: raw.overlap_resolve,
    })
}

fn convert_profile(
    id: &str,
    raw: &RawProfile,
    registry: &ChannelRegistry,
) -> Result<MotionProfile, MotionSpecError> {
    let rule = match &raw.rule {
        Some(r) => Some(convert_override(
            &format!("actions[{id}].rule"),
            r,
            registry,
        )?),
        None => None,
    };
    Ok(MotionProfile {
        drive: raw.drive.clone(),
        base_speed: raw.base_speed,
        lock_facing: raw.lock_facing,
        gravity_scale: raw.gravity_scale,
        cancel_policy: raw.cancel_policy,
        rule,
        attribute_scale: raw.attribute_scale,
    })
}

fn convert_cue(
    field: &str,
    raw: &RawCue,
    registry: &ChannelRegistry,
) -> Result<NotifyCue, MotionSpecError> {
    Ok(NotifyCue {
        id: raw.id.clone(),
        kind: raw.kind,
        space: raw.space,
        vector: raw.vector,
        angular: raw.angular,
        duration: raw.duration,
        scale: raw.scale,
        use_strength: raw.use_strength,
        use_mass: raw.use_mass,
        max_speed: raw.max_speed,
        repeat: raw.repeat,
        rule: match &raw.rule {
            Some(r) => Some(convert_override(&format!("{field}.rule"), r, registry)?),
            None => None,
        },
        apply_point: raw.apply_point,
    })
}

pub(crate) fn parse_spec(
    src: &str,
    registry: Option<&ChannelRegistry>,
) -> Result<MotionSpec, MotionSpecError> {
    let raw: RawSpec =
        serde_json::from_str(src).map_err(|e| MotionSpecError::Json(e.to_string()))?;
    let collected_names = collect_names(&raw);
    let owned_registry;
    let reg = match registry {
        Some(r) => r,
        None => {
            owned_registry =
                ChannelRegistry::from_names(collected_names.iter().map(|s| s.as_str()))
                    .map_err(|e| MotionSpecError::Validation(vec![format!("channels: {e}")]))?;
            &owned_registry
        }
    };

    let base_channels = r3e_core::resolve_node_channels(raw.base_channels.as_deref());
    // 即使 base_channels 为空也显式编译一次，确保非法频道名被拒绝。
    let _ = compile_mask("base_channels", &base_channels, reg)?;

    let default_rule = convert_rule("default_rule", &raw.default_rule, reg)?;
    let mut character_rules = Vec::with_capacity(raw.character_rules.len());
    for (i, rule) in raw.character_rules.iter().enumerate() {
        character_rules.push(convert_override(
            &format!("character_rules[{i}]"),
            rule,
            reg,
        )?);
    }
    let mut actions = BTreeMap::new();
    for (id, p) in &raw.actions {
        actions.insert(id.clone(), convert_profile(id, p, reg)?);
    }
    let mut notify_cues = BTreeMap::new();
    for (key, cues) in &raw.notify_cues {
        let mut out = Vec::with_capacity(cues.len());
        for (i, cue) in cues.iter().enumerate() {
            out.push(convert_cue(&format!("notify_cues[{key}][{i}]"), cue, reg)?);
        }
        notify_cues.insert(key.clone(), out);
    }

    let spec = MotionSpec {
        schema_version: raw.schema_version,
        id: raw.id,
        character: raw.character,
        move_speed_cap: raw.move_speed_cap,
        tiers: raw.tiers,
        accel: raw.accel,
        decel: raw.decel,
        turn_rate_deg: raw.turn_rate_deg,
        jump: raw.jump,
        knockback: raw.knockback,
        actions,
        attributes: raw.attributes,
        attribute_model: raw.attribute_model,
        base_channels,
        channel_names: collected_names,
        default_rule,
        character_rules,
        notify_cues,
        rotation: raw.rotation,
        skeleton: raw.skeleton,
    };
    spec.validate()?;
    Ok(spec)
}
