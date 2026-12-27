//! 基础属性 → 运动系数（契约 §7.1）。
//!
//! 默认 `attribute_model.enabled=false` 时所有系数恒 1.0；启用后一律夹紧到
//! `[min_scale.clamp(0.25,4.0), max_scale.clamp(min,4.0)]`。

use r3e_core::CharacterAttributes;

use crate::spec::AttributeModel;
use crate::types::AttributesEff;

/// 本帧属性缩放结果（含不对外暴露的 decel 系数；jump 系数见 `eff.jump_scale`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AttrScales {
    pub eff: AttributesEff,
    pub decel_scale: f32,
    pub enabled: bool,
}

impl AttrScales {
    pub fn one() -> Self {
        Self {
            eff: AttributesEff::one(),
            decel_scale: 1.0,
            enabled: false,
        }
    }
}

fn clamp_scale(model: &AttributeModel, v: f32) -> f32 {
    let (lo, hi) = model.bounds();
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        1.0
    }
}

fn powf(base: f32, exp: f32) -> f32 {
    if exp == 0.0 {
        1.0
    } else if base > 0.0 && base.is_finite() {
        base.powf(exp)
    } else {
        1.0
    }
}

/// 计算本帧属性系数。
///
/// `disabled_by_action`：当前动作 `attribute_scale=Ignore` 或规则 `ignore_attributes`，
/// 此时按 1.0 处理（不调用公式）。
pub fn compute(
    model: &AttributeModel,
    attributes: &CharacterAttributes,
    disabled_by_action: bool,
) -> AttrScales {
    if !model.enabled || disabled_by_action {
        return AttrScales::one();
    }
    let mass = attributes.mass.max(1e-6);
    let strength = attributes.strength.max(1e-6);
    let ratio = (strength / mass).max(1e-6);
    let accel_scale = clamp_scale(model, powf(ratio, model.accel_from_strength_mass));
    let knockback_scale = clamp_scale(model, powf(mass, -model.knockback_from_mass));
    let outgoing_scale = clamp_scale(model, powf(strength, model.outgoing_from_strength));
    let decel_scale = clamp_scale(model, powf(mass, model.decel_from_mass));
    let jump_scale = clamp_scale(
        model,
        powf(strength, model.jump_from_strength) * powf(mass, -model.jump_from_mass),
    );
    AttrScales {
        eff: AttributesEff {
            accel_scale,
            knockback_scale,
            outgoing_scale,
            jump_scale,
        },
        decel_scale,
        enabled: true,
    }
}

/// 主动 Force / Impulse 的属性系数：`outgoing_scale`（use_strength）× `1/mass`（use_mass）。
///
/// 不启用属性或 `ignore` 时按 1.0。
pub fn active_factor(
    model: &AttributeModel,
    attributes: &CharacterAttributes,
    eff: &AttributesEff,
    enabled: bool,
    use_strength: bool,
    use_mass: bool,
) -> f32 {
    if !enabled {
        return 1.0;
    }
    let mut f = if use_strength {
        eff.outgoing_scale
    } else {
        1.0
    };
    if use_mass {
        let mass = attributes.mass.max(1e-6);
        f *= (1.0 / mass).max(0.0);
        f = clamp_scale(model, f);
    }
    f
}
