//! 动作运动模板运行时（P1，契约 v3）。
//!
//! 职责边界：
//! - 纯 Rust 确定性计算，不持有场景/渲染/脚本对象；
//! - 唯一物理入口是 `r3e_physics::port::PhysicsQueryPort`，唯一角色求解入口是
//!   `r3e_character::KinematicSolver::step`；
//! - 运动模板 = 速度/加速度/跳跃/转向/动作驱动/notify 运动 cue/频道过滤/有界去穿/旋转；
//! - 默认 `attribute_model.enabled=false`、`attribute_model.anim_rate_enabled=false`、`rotation.enabled=false`、`writeback_mode=Script`，
//!   保证 v1 行为可回归。

mod action;
mod attrs;
mod cues;
mod error;
mod json;
mod overlap;
mod rotation;
mod runtime;
mod runtime_finish;
mod runtime_pre;
mod runtime_step;
mod skeletal;
mod spec;
mod spec_skeleton;
mod types;
mod validate;

use glam::{Quat, Vec3};

pub use attrs::AttrScales;
pub use error::MotionSpecError;
pub use runtime::MotionRuntime;
pub use spec::{
    AttributeModel, AttributePolicy, BoneContactSpec, CancelPolicy, CollisionFilter, CueKind,
    CueRepeat, Ease, JumpSpec, KnockbackSpec, MotionDrive, MotionProfile, MotionRule, MotionSpace,
    MotionSpec, MotionVariant, MoveTier, NotifyCue, NotifyKey, OverlapResolve, RotationPolicy,
    RotationSpec, RuleOverride, RuleSelector, SkeletalContactResponse, SkeletalContactSpec,
    SkeletonSpec, TierSpeeds, VelocityPolicy, WritebackMode, MAX_SKELETAL_BONES,
};
pub use types::{
    ActionReport, ActionRequest, ActiveAction, ActiveCue, AttributesEff, CollisionReport,
    ContactInfo, ContactKind, JumpPhase, JumpState, MotionCommand, MotionEvent, MotionNotify,
    MotionOutput, MotionState, MotionStateSummary, MotionStats, SensorRef, SkeletalContactInfo,
    SpinSource, MAX_REPORTED_CONTACTS, MAX_REPORTED_SKELETAL_CONTACTS,
};

/// 角度归一化到 `(-180, 180]`。
pub fn wrap_deg(deg: f32) -> f32 {
    let mut d = deg % 360.0;
    if d <= -180.0 {
        d += 360.0;
    } else if d > 180.0 {
        d -= 360.0;
    }
    d
}

/// 从 `from` 转到 `to` 的最短有符号角差（度，`(-180, 180]`）。
pub fn delta_deg(from: f32, to: f32) -> f32 {
    wrap_deg(to - from)
}

/// 水平分量（y = 0）。
pub fn horizontal(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// 由朝向角（度）得到单位前向（+Z 为 0°，与脚本 `face_toward` 约定一致）。
pub fn forward_xz(facing_deg: f32) -> Vec3 {
    let r = facing_deg.to_radians();
    Vec3::new(r.sin(), 0.0, r.cos())
}

/// 朝向角（度）→ 绕 Y 旋转四元数（局部 +Z 映射到 [`forward_xz`]）。
pub fn yaw_quat(facing_deg: f32) -> Quat {
    Quat::from_rotation_y(facing_deg.to_radians())
}

/// 限长向量。
pub(crate) fn clamp_len(v: Vec3, max_len: f32) -> Vec3 {
    let len = v.length();
    if len > max_len && len > 0.0 {
        v * (max_len / len)
    } else {
        v
    }
}

pub(crate) fn finite_or_zero(v: Vec3) -> Vec3 {
    if v.is_finite() {
        v
    } else {
        Vec3::ZERO
    }
}
