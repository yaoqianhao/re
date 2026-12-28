//! AIR 动作元数据（`notifies[]` / `motions[]`）的校验与镜像（P1b，方案 §6.3，G4 / AIR-T01）。
//!
//! `notifies` 已在实际使用：asset3d / anim-editor 写在 `animations[].notifies[]` 的通知
//! （可在 `E:\anim-editor` 的 Notify 轨道可视化编辑并导出 `.air.bin`）在解析期先由
//! `AirDoc::absorb_animation_notifies()` 并入顶层 `notifies[]`，再统一校验、镜像进
//! [`crate::AssetExtensions`]，并由 `r3e-runtime` 自动转进场景事件表（见 `asset_air_events.rs`）。
//! `motions[]` 仍为预留通道（插件目前不写，旧包省略即空）。
//!
//! # 校验口径
//!
//! * `notifies[]`：`clip` 必须能解析到本包某个片段（原始名精确 / canonical，多义不猜）；
//!   `time ∈ [0, 片段时长]`；`name` 非空；`payload` 可选。
//! * `motions[]`：`clip` 同上；`space ∈ {entity_forward, entity_world, root_local}`；
//!   `unit == "meter"`；`duration > 0`；`total` / `max_speed` 若给出须有限且非负；
//!   `cancel_policy` 若给出须 ∈ `{freeze, complete, decay}`；`samples` 至少 2 点、
//!   `t` 严格递增且 ≤ `duration`、`d` 三分量有限。

use r3e_core::anim_canonical::pick_clip_index;

use crate::air_import::{AirDoc, AirLoadError};
use crate::anim_ext_types::{AnimMotionClip, AnimMotionSample, AnimNotifyClip};
use crate::asset_types::AssetExtensions;

/// 时间比较容差（秒）：浮点导出误差内视为合法。
const TIME_EPS: f32 = 1e-3;

fn resolve_clip(doc: &AirDoc, clip: &str) -> Option<usize> {
    let names: Vec<&str> = doc.animations.iter().map(|a| a.name.as_str()).collect();
    pick_clip_index(&names, clip)
}

/// 校验 `notifies` / `motions`；旧包省略字段时直接通过。
pub fn validate(doc: &AirDoc) -> Result<(), AirLoadError> {
    for (i, notify) in doc.notifies.iter().enumerate() {
        let clip = resolve_clip(doc, &notify.clip).ok_or_else(|| {
            AirLoadError::Invalid(format!(
                "notifies[{i}] 引用片段 `{}` 不存在或匹配不唯一",
                notify.clip
            ))
        })?;
        let anim = &doc.animations[clip];
        if !notify.time.is_finite() || notify.time < 0.0 || notify.time > anim.duration + TIME_EPS {
            return Err(AirLoadError::Invalid(format!(
                "notifies[{i}] `{}` 的 time={} 越界（应在 0..={} 秒内）",
                notify.name, notify.time, anim.duration
            )));
        }
        if notify.name.trim().is_empty() {
            return Err(AirLoadError::Invalid(format!(
                "notifies[{i}]（片段 `{}`）的 name 不能为空",
                anim.name
            )));
        }
    }

    for (i, motion) in doc.motions.iter().enumerate() {
        let clip = resolve_clip(doc, &motion.clip).ok_or_else(|| {
            AirLoadError::Invalid(format!(
                "motions[{i}] 引用片段 `{}` 不存在或匹配不唯一",
                motion.clip
            ))
        })?;
        let anim = &doc.animations[clip];
        if !matches!(
            motion.space.as_str(),
            "entity_forward" | "entity_world" | "root_local"
        ) {
            return Err(AirLoadError::Invalid(format!(
                "motions[{i}]（片段 `{}`）的 space=\"{}\" 不受支持（只认 entity_forward / entity_world / root_local）",
                anim.name, motion.space
            )));
        }
        if motion.unit != "meter" {
            return Err(AirLoadError::Invalid(format!(
                "motions[{i}]（片段 `{}`）的 unit=\"{}\" 不受支持（固定为 meter）",
                anim.name, motion.unit
            )));
        }
        if !motion.duration.is_finite() || motion.duration <= 0.0 {
            return Err(AirLoadError::Invalid(format!(
                "motions[{i}]（片段 `{}`）的 duration={} 必须为有限正数",
                anim.name, motion.duration
            )));
        }
        if let Some(total) = motion.total {
            if !total.is_finite() || total < 0.0 {
                return Err(AirLoadError::Invalid(format!(
                    "motions[{i}]（片段 `{}`）的 total={total} 必须为有限非负数",
                    anim.name
                )));
            }
        }
        if let Some(max_speed) = motion.max_speed {
            if !max_speed.is_finite() || max_speed < 0.0 {
                return Err(AirLoadError::Invalid(format!(
                    "motions[{i}]（片段 `{}`）的 max_speed={max_speed} 必须为有限非负数",
                    anim.name
                )));
            }
        }
        if let Some(policy) = &motion.cancel_policy {
            if !matches!(policy.as_str(), "freeze" | "complete" | "decay") {
                return Err(AirLoadError::Invalid(format!(
                    "motions[{i}]（片段 `{}`）的 cancel_policy=\"{policy}\" 不受支持（只认 freeze / complete / decay）",
                    anim.name
                )));
            }
        }
        if motion.samples.len() < 2 {
            return Err(AirLoadError::Invalid(format!(
                "motions[{i}]（片段 `{}`）的 samples 至少需要 2 个采样点（实际 {}）",
                anim.name,
                motion.samples.len()
            )));
        }
        let mut prev_t = f32::NEG_INFINITY;
        for (si, sample) in motion.samples.iter().enumerate() {
            if !sample.t.is_finite() || sample.t < 0.0 || sample.t > motion.duration + TIME_EPS {
                return Err(AirLoadError::Invalid(format!(
                    "motions[{i}]（片段 `{}`）samples[{si}].t={} 越界（应在 0..={} 秒内）",
                    anim.name, sample.t, motion.duration
                )));
            }
            if sample.t <= prev_t {
                return Err(AirLoadError::Invalid(format!(
                    "motions[{i}]（片段 `{}`）samples[{si}].t={} 未严格递增（上一点 {prev_t}）",
                    anim.name, sample.t
                )));
            }
            if !sample.d.iter().all(|v| v.is_finite()) {
                return Err(AirLoadError::Invalid(format!(
                    "motions[{i}]（片段 `{}`）samples[{si}].d 含 NaN / Inf",
                    anim.name
                )));
            }
            prev_t = sample.t;
        }
    }
    Ok(())
}

/// 把 `notifies` / `motions` 镜像进 `AssetExtensions`；其余扩展字段保持默认。
pub fn extensions(doc: &AirDoc) -> AssetExtensions {
    AssetExtensions {
        anim_notifies: doc
            .notifies
            .iter()
            .map(|n| AnimNotifyClip {
                clip: n.clip.clone(),
                time: n.time,
                name: n.name.clone(),
                payload: n.payload.clone(),
            })
            .collect(),
        anim_motions: doc
            .motions
            .iter()
            .map(|m| AnimMotionClip {
                clip: m.clip.clone(),
                space: m.space.clone(),
                unit: m.unit.clone(),
                duration: m.duration,
                total: m.total,
                max_speed: m.max_speed,
                loop_safe: m.loop_safe,
                cancel_policy: m.cancel_policy.clone(),
                samples: m
                    .samples
                    .iter()
                    .map(|s| AnimMotionSample { t: s.t, d: s.d })
                    .collect(),
            })
            .collect(),
        ..AssetExtensions::default()
    }
}
