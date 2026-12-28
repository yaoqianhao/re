//! 基础属性 → 运动系数（契约 §7.1）。
//!
//! 两个独立开关：`attribute_model.enabled` 控制运动模板系数（起步/击退/跳跃/发力等），
//! `attribute_model.anim_rate_enabled` 只控制动画速率系数 `anim_rate_scale`；未启用的一方
//! 恒为 1.0。启用后一律夹紧到 `[min_scale.clamp(0.25,4.0), max_scale.clamp(min,4.0)]`。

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
    if disabled_by_action || (!model.enabled && !model.anim_rate_enabled) {
        return AttrScales::one();
    }
    let mass = attributes.mass.max(1e-6);
    let strength = attributes.strength.max(1e-6);
    let (accel_scale, knockback_scale, outgoing_scale, jump_scale, decel_scale) = if model.enabled {
        let ratio = (strength / mass).max(1e-6);
        (
            clamp_scale(model, powf(ratio, model.accel_from_strength_mass)),
            clamp_scale(model, powf(mass, -model.knockback_from_mass)),
            clamp_scale(model, powf(strength, model.outgoing_from_strength)),
            clamp_scale(
                model,
                powf(strength, model.jump_from_strength) * powf(mass, -model.jump_from_mass),
            ),
            clamp_scale(model, powf(mass, model.decel_from_mass)),
        )
    } else {
        (1.0, 1.0, 1.0, 1.0, 1.0)
    };
    let anim_rate_scale = if model.anim_rate_enabled {
        clamp_scale(
            model,
            powf(strength, model.anim_rate_from_strength) * powf(mass, -model.anim_rate_from_mass),
        )
    } else {
        1.0
    };
    AttrScales {
        eff: AttributesEff {
            accel_scale,
            knockback_scale,
            outgoing_scale,
            jump_scale,
            anim_rate_scale,
        },
        decel_scale,
        enabled: model.enabled,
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
