//! `MotionSpec` 语义校验（契约 §7.3）：所有问题一次报全。

use r3e_core::{is_valid_channel_name, ALL_CHANNEL_NAME};

use crate::error::MotionSpecError;
use crate::spec::*;

impl MotionSpec {
    /// 语义校验；通过才允许创建运行时。
    pub fn validate(&self) -> Result<(), MotionSpecError> {
        self.character
            .validate()
            .map_err(|e| MotionSpecError::Character(e.to_string()))?;
        self.attributes
            .validate()
            .map_err(|e| MotionSpecError::Validation(vec![format!("attributes: {e}")]))?;

        let mut errs: Vec<String> = Vec::new();
        if self.schema_version != 1 {
            errs.push(format!(
                "schema_version must be 1 (got {})",
                self.schema_version
            ));
        }
        if self.id.trim().is_empty() {
            errs.push("id must be non-empty".to_string());
        }
        if !self.move_speed_cap.is_finite() || self.move_speed_cap <= 0.0 {
            errs.push("move_speed_cap must be finite and > 0".to_string());
        }
        for (name, v) in [
            ("tiers.walk", self.tiers.walk),
            ("tiers.run", self.tiers.run),
            ("tiers.sprint", self.tiers.sprint),
            ("accel", self.accel),
            ("decel", self.decel),
            ("turn_rate_deg", self.turn_rate_deg),
            ("knockback.decay", self.knockback.decay),
        ] {
            if !v.is_finite() || v < 0.0 {
                errs.push(format!("{name} must be finite and >= 0"));
            }
        }
        if !self.knockback.max_speed.is_finite() || self.knockback.max_speed <= 0.0 {
            errs.push("knockback.max_speed must be finite and > 0".to_string());
        }
        if !self.jump.height.is_finite() || self.jump.height <= 0.0 {
            errs.push("jump.height must be finite and > 0".to_string());
        }
        if !self.jump.gravity.is_finite() || self.jump.gravity >= 0.0 {
            errs.push("jump.gravity must be finite and < 0".to_string());
        }
        if !self.jump.air_control.is_finite() || !(0.0..=1.0).contains(&self.jump.air_control) {
            errs.push("jump.air_control must be in 0..=1".to_string());
        }
        if !self.jump.terminal_speed.is_finite() || self.jump.terminal_speed >= 0.0 {
            errs.push("jump.terminal_speed must be finite and < 0".to_string());
        }

        validate_channels("base_channels", &self.base_channels, &mut errs);
        validate_rule("default_rule", &self.default_rule, &mut errs);
        for (i, rule) in self.character_rules.iter().enumerate() {
            validate_override(&format!("character_rules[{i}]"), rule, &mut errs);
        }
        validate_model(&self.attribute_model, &mut errs);
        for (id, prof) in &self.actions {
            if id.trim().is_empty() {
                errs.push("action id must be non-empty".to_string());
            }
            validate_profile(id, prof, &mut errs);
        }
        for (key, cues) in &self.notify_cues {
            if key.parts().is_none() {
                errs.push(format!("notify_cues key '{key}' must be '<clip>|<name>'"));
            }
            for (i, cue) in cues.iter().enumerate() {
                validate_cue(&format!("notify_cues[{key}][{i}]"), cue, &mut errs);
            }
        }
        validate_rotation(&self.rotation, &mut errs);
        validate_skeleton(&self.skeleton, &mut errs);
        if errs.is_empty() {
            Ok(())
        } else {
            Err(MotionSpecError::Validation(errs))
        }
    }
}

fn validate_channels(field: &str, channels: &[String], errs: &mut Vec<String>) {
    if channels.is_empty() {
        errs.push(format!("{field} must not be empty (use [\"default\"])"));
        return;
    }
    for raw in channels {
        let name = raw.trim();
        if name == ALL_CHANNEL_NAME {
            continue;
        }
        if !is_valid_channel_name(name) {
            errs.push(format!("{field} has invalid channel name '{raw}'"));
        }
    }
}

fn validate_filter(field: &str, filter: &CollisionFilter, errs: &mut Vec<String>) {
    for (name, list) in [
        ("collide_tags", &filter.collide_tags),
        ("pass_tags", &filter.pass_tags),
        ("sense_tags", &filter.sense_tags),
    ] {
        let norm = normalize_tags(list);
        if norm.len() > 32 {
            errs.push(format!("{field}.{name} exceeds 32 tags"));
        }
        if list.iter().any(|t| t.trim().is_empty()) {
            errs.push(format!("{field}.{name} contains empty tag"));
        }
    }
}

fn validate_override(field: &str, o: &RuleOverride, errs: &mut Vec<String>) {
    if o.id.trim().is_empty() {
        errs.push(format!("{field}.id must be non-empty"));
    }
    match &o.apply_to {
        RuleSelector::CharacterId(s) | RuleSelector::Tag(s) | RuleSelector::ActionId(s) => {
            if s.trim().is_empty() {
                errs.push(format!("{field}.apply_to must be non-empty"));
            }
        }
    }
    if let Some(f) = &o.filter {
        validate_filter(field, f, errs);
    }
    if let Some(g) = o.gravity_scale {
        if !g.is_finite() || g < 0.0 {
            errs.push(format!("{field}.gravity_scale must be finite and >= 0"));
        }
    }
}

fn validate_rule(field: &str, rule: &MotionRule, errs: &mut Vec<String>) {
    validate_filter(&format!("{field}.filter"), &rule.filter, errs);
    if !rule.gravity_scale.is_finite() || rule.gravity_scale < 0.0 {
        errs.push(format!("{field}.gravity_scale must be finite and >= 0"));
    }
}

fn validate_model(m: &AttributeModel, errs: &mut Vec<String>) {
    for (name, v) in [
        ("accel_from_strength_mass", m.accel_from_strength_mass),
        ("decel_from_mass", m.decel_from_mass),
        ("jump_from_strength", m.jump_from_strength),
        ("jump_from_mass", m.jump_from_mass),
        ("knockback_from_mass", m.knockback_from_mass),
        ("outgoing_from_strength", m.outgoing_from_strength),
        ("anim_rate_from_strength", m.anim_rate_from_strength),
        ("anim_rate_from_mass", m.anim_rate_from_mass),
    ] {
        if !v.is_finite() || v < 0.0 {
            errs.push(format!("attribute_model.{name} must be finite and >= 0"));
        }
    }
    if !m.min_scale.is_finite() || m.min_scale <= 0.0 {
        errs.push("attribute_model.min_scale must be finite and > 0".to_string());
    }
    if !m.max_scale.is_finite() || m.max_scale <= 0.0 || m.max_scale < m.min_scale {
        errs.push("attribute_model.max_scale must be finite and >= min_scale".to_string());
    }
}

fn validate_drive(id: &str, drive: &MotionDrive, errs: &mut Vec<String>) {
    match drive {
        MotionDrive::None => {}
        MotionDrive::Velocity { speed, ramp } => {
            if !speed.is_finite() || *speed < 0.0 {
                errs.push(format!("actions[{id}].drive.speed must be finite and >= 0"));
            }
            if !ramp.is_finite() || *ramp < 0.0 {
                errs.push(format!("actions[{id}].drive.ramp must be finite and >= 0"));
            }
        }
        MotionDrive::Curve {
            space: _,
            duration,
            samples,
        } => {
            if !duration.is_finite() || *duration <= 0.0 {
                errs.push(format!(
                    "actions[{id}].drive.duration must be finite and > 0"
                ));
            }
            if samples.is_empty() {
                errs.push(format!("actions[{id}].drive.samples must not be empty"));
            }
            let mut prev = f32::NEG_INFINITY;
            for (t, p) in samples {
                if !t.is_finite() || !p.is_finite() {
                    errs.push(format!("actions[{id}].drive.samples must be finite"));
                    break;
                }
                if *t < prev {
                    errs.push(format!(
                        "actions[{id}].drive.samples time must be non-decreasing"
                    ));
                    break;
                }
                prev = *t;
            }
        }
        MotionDrive::Distance {
            total,
            duration,
            ease: _,
        } => {
            if !total.is_finite() {
                errs.push(format!("actions[{id}].drive.total must be finite"));
            }
            if !duration.is_finite() || *duration <= 0.0 {
                errs.push(format!(
                    "actions[{id}].drive.duration must be finite and > 0"
                ));
            }
        }
        MotionDrive::Impulse { delta } => {
            if !delta.is_finite() {
                errs.push(format!("actions[{id}].drive.delta must be finite"));
            }
        }
    }
}

fn validate_profile(id: &str, p: &MotionProfile, errs: &mut Vec<String>) {
    validate_drive(id, &p.drive, errs);
    if let Some(v) = p.base_speed {
        if !v.is_finite() || v <= 0.0 {
            errs.push(format!("actions[{id}].base_speed must be finite and > 0"));
        }
    }
    if !p.gravity_scale.is_finite() || p.gravity_scale < 0.0 {
        errs.push(format!(
            "actions[{id}].gravity_scale must be finite and >= 0"
        ));
    }
    if let Some(rule) = &p.rule {
        validate_override(&format!("actions[{id}].rule"), rule, errs);
    }
}

fn validate_cue(field: &str, cue: &NotifyCue, errs: &mut Vec<String>) {
    if cue.id.trim().is_empty() {
        errs.push(format!("{field}.id must be non-empty"));
    }
    for (name, v) in [("vector", cue.vector), ("angular", cue.angular)] {
        if !v.is_finite() {
            errs.push(format!("{field}.{name} must be finite"));
        }
    }
    if !cue.duration.is_finite() || cue.duration < 0.0 {
        errs.push(format!("{field}.duration must be finite and >= 0"));
    }
    if !cue.scale.is_finite() || cue.scale < 0.0 {
        errs.push(format!("{field}.scale must be finite and >= 0"));
    }
    if let Some(m) = cue.max_speed {
        if !m.is_finite() || m < 0.0 {
            errs.push(format!("{field}.max_speed must be finite and >= 0"));
        }
    }
    if let Some(p) = cue.apply_point {
        if !p.is_finite() {
            errs.push(format!("{field}.apply_point must be finite"));
        }
    }
    if let Some(rule) = &cue.rule {
        validate_override(&format!("{field}.rule"), rule, errs);
    }
}

fn validate_rotation(r: &RotationSpec, errs: &mut Vec<String>) {
    for (name, v) in [
        ("contact_lever_gain", r.contact_lever_gain),
        ("yaw_glance_factor", r.yaw_glance_factor),
        ("offcenter_spin_gain", r.offcenter_spin_gain),
        ("upright_restore_rate", r.upright_restore_rate),
        ("angular_damping", r.angular_damping),
    ] {
        if !v.is_finite() || v < 0.0 {
            errs.push(format!("rotation.{name} must be finite and >= 0"));
        }
    }
    if !r.slope_tilt_align.is_finite() || !(0.0..=1.0).contains(&r.slope_tilt_align) {
        errs.push("rotation.slope_tilt_align must be in 0..=1".to_string());
    }
    if !r.inertia_scale.is_finite() || r.inertia_scale <= 0.0 {
        errs.push("rotation.inertia_scale must be finite and > 0".to_string());
    }
    if !r.max_angular_speed.is_finite() || r.max_angular_speed <= 0.0 {
        errs.push("rotation.max_angular_speed must be finite and > 0".to_string());
    }
    if !r.max_tilt_deg.is_finite() || !(0.0..=89.0).contains(&r.max_tilt_deg) {
        errs.push("rotation.max_tilt_deg must be in 0..=89".to_string());
    }
    if r.max_contacts > 4 {
        errs.push("rotation.max_contacts must be <= 4".to_string());
    }
}

fn validate_skeleton(s: &SkeletonSpec, errs: &mut Vec<String>) {
    let c = &s.contacts;
    if !c.max_correction.is_finite() || c.max_correction < 0.0 || c.max_correction > 2.0 {
        errs.push("skeleton.contacts.max_correction must be finite and in 0..=2".to_string());
    }
    if c.bones.len() > MAX_SKELETAL_BONES {
        errs.push(format!(
            "skeleton.contacts.bones must not exceed {MAX_SKELETAL_BONES}"
        ));
    }
    if c.enabled && c.bones.is_empty() {
        errs.push("skeleton.contacts.enabled requires at least one bone".to_string());
    }
    for (i, b) in c.bones.iter().enumerate() {
        let field = format!("skeleton.contacts.bones[{i}]");
        let name = b.bone.trim();
        if name.is_empty() || name != b.bone || name.chars().count() > 128 {
            errs.push(format!(
                "{field}.bone must be non-empty, <= 128 chars and have no surrounding whitespace"
            ));
        } else if name.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
            errs.push(format!(
                "{field}.bone must not contain whitespace or control chars"
            ));
        }
        if !b.radius.is_finite() || b.radius <= 0.0 || b.radius > 2.0 {
            errs.push(format!("{field}.radius must be finite and in (0, 2]"));
        }
        if b.offset.iter().any(|v| !v.is_finite() || v.abs() > 10.0) {
            errs.push(format!("{field}.offset must be finite and in [-10, 10]"));
        }
        if !b.weight.is_finite() || !(0.0..=1.0).contains(&b.weight) {
            errs.push(format!("{field}.weight must be finite and in 0..=1"));
        }
    }
}
