//! AIR `motions[]` / `notifies[]` → 动作运动模板映射（P4 契约 §7.4）。
//!
//! 边界：模板本体（`r3e-action-motion`）不依赖资产层；本模块在装配层把 AIR 动作
//! 元数据翻译成模板可消费的 `MotionProfile` / `NotifyCue`，再由调用方写入
//! `MotionSpec`（或离线用于生成 `assets/motion/*.json`）。
//!
//! 映射口径：
//! * `AirMotion → MotionDrive::Curve`：`unit` 必须是 `meter`；`space` 三值直映
//!   （`entity_forward` / `entity_world` / `root_local`）；`clip` 作为 action id；
//!   `cancel_policy` 缺省 `freeze`；采样点要求 `t` 严格递增且 `t ∈ [0, duration]`。
//! * `AirNotify → notify_cues`：键为 `"<clip>|<name>"`；`payload` JSON 只认白名单
//!   `scale / duration / vector / angular`（未知键忽略，类型不符报错）。按载荷形态选
//!   cue 类型：`angular` 非零 → `AddRotation`，`vector` 非零 → `AddDisplacement`，
//!   否则 `Accel`（纯事件标记，零位移）；`duration` 缺省 `0`（瞬发）。

use glam::Vec3;
use r3e_action_motion::{
    CancelPolicy, CueKind, CueRepeat, MotionDrive, MotionProfile, MotionSpace, MotionSpec,
    NotifyCue, NotifyKey,
};
use r3e_asset::{AnimMotionClip, AnimNotifyClip};

const TIME_EPS: f32 = 1e-3;
const MAX_PAYLOAD_SCALE: f32 = 16.0;
const MAX_PAYLOAD_DURATION: f32 = 60.0;
const MAX_PAYLOAD_VECTOR: f32 = 1.0e3;

/// `apply_air_extensions` 的结果计数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AirMappingReport {
    /// 写入的动作条数。
    pub actions: usize,
    /// 写入的 notify cue 条数。
    pub notify_cues: usize,
}

/// AIR `space` 字符串 → `MotionSpace`。
pub fn space_from_air(space: &str) -> Result<MotionSpace, String> {
    match space {
        "entity_forward" => Ok(MotionSpace::EntityForward),
        "entity_world" => Ok(MotionSpace::EntityWorld),
        "root_local" => Ok(MotionSpace::RootLocal),
        other => Err(format!(
            "AIR motion space `{other}` 不受支持（只认 entity_forward / entity_world / root_local）"
        )),
    }
}

/// AIR `cancel_policy`（可空）→ `CancelPolicy`（缺省 `Freeze`）。
pub fn cancel_policy_from_air(policy: Option<&str>) -> Result<CancelPolicy, String> {
    match policy.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(CancelPolicy::Freeze),
        Some("freeze") => Ok(CancelPolicy::Freeze),
        Some("complete") => Ok(CancelPolicy::Complete),
        Some("decay") => Ok(CancelPolicy::Decay),
        Some(other) => Err(format!(
            "AIR cancel_policy `{other}` 不受支持（只认 freeze / complete / decay）"
        )),
    }
}

/// `AirMotion` 的采样点 → `MotionDrive::Curve`（做完整合法性校验）。
pub fn curve_from_air(motion: &AnimMotionClip) -> Result<MotionDrive, String> {
    if motion.unit != "meter" {
        return Err(format!(
            "AIR motion `{}` 的 unit=\"{}\" 不受支持（固定为 meter）",
            motion.clip, motion.unit
        ));
    }
    let space = space_from_air(&motion.space)?;
    if !motion.duration.is_finite() || motion.duration <= 0.0 {
        return Err(format!(
            "AIR motion `{}` 的 duration={} 必须为有限正数",
            motion.clip, motion.duration
        ));
    }
    if motion.samples.len() < 2 {
        return Err(format!(
            "AIR motion `{}` 的 samples 至少需要 2 个采样点（实际 {}）",
            motion.clip,
            motion.samples.len()
        ));
    }
    let mut samples = Vec::with_capacity(motion.samples.len());
    let mut prev_t = f32::NEG_INFINITY;
    for (i, s) in motion.samples.iter().enumerate() {
        if !s.t.is_finite() || s.t < 0.0 || s.t > motion.duration + TIME_EPS {
            return Err(format!(
                "AIR motion `{}` samples[{i}].t={} 越界（应在 0..={} 秒内）",
                motion.clip, s.t, motion.duration
            ));
        }
        if s.t <= prev_t {
            return Err(format!(
                "AIR motion `{}` samples[{i}].t={} 未严格递增（上一点 {prev_t}）",
                motion.clip, s.t
            ));
        }
        let d = Vec3::from_array(s.d);
        if !d.is_finite() {
            return Err(format!(
                "AIR motion `{}` samples[{i}].d 含 NaN / Inf",
                motion.clip
            ));
        }
        prev_t = s.t;
        samples.push((s.t, d));
    }
    Ok(MotionDrive::Curve {
        space,
        duration: motion.duration,
        samples,
    })
}

/// 单条 `AirMotion` → 模板动作配置（动作 id 取 `clip`）。
pub fn profile_from_air(motion: &AnimMotionClip) -> Result<MotionProfile, String> {
    if motion.clip.trim().is_empty() {
        return Err("AIR motion clip 不能为空".to_string());
    }
    Ok(MotionProfile {
        drive: curve_from_air(motion)?,
        cancel_policy: cancel_policy_from_air(motion.cancel_policy.as_deref())?,
        ..MotionProfile::default()
    })
}

/// 单条 `AirNotify` → notify 键（`"<clip>|<name>"`）。
pub fn notify_key_from_air(notify: &AnimNotifyClip) -> Result<NotifyKey, String> {
    if notify.clip.trim().is_empty() || notify.name.trim().is_empty() {
        return Err("AIR notify 的 clip / name 均不能为空".to_string());
    }
    Ok(NotifyKey::new(notify.clip.trim(), notify.name.trim()))
}

fn payload_vec3(v: &serde_json::Value, field: &str) -> Result<Vec3, String> {
    let arr = v
        .as_array()
        .ok_or_else(|| format!("notify payload `{field}` 需要 [x,y,z] 三元数组"))?;
    if arr.len() != 3 {
        return Err(format!("notify payload `{field}` 需要 [x,y,z] 三元数组"));
    }
    let mut out = [0.0f32; 3];
    for (i, slot) in out.iter_mut().enumerate() {
        let x = arr[i]
            .as_f64()
            .ok_or_else(|| format!("notify payload `{field}[{i}]` 需要数值"))?
            as f32;
        if !x.is_finite() {
            return Err(format!("notify payload `{field}[{i}]` 需为有限数值"));
        }
        *slot = x;
    }
    let v = Vec3::from_array(out);
    if v.length() > MAX_PAYLOAD_VECTOR {
        return Err(format!(
            "notify payload `{field}` 长度 {} 超过上限 {MAX_PAYLOAD_VECTOR}",
            v.length()
        ));
    }
    Ok(v)
}

/// 单条 `AirNotify` → `NotifyCue`（解析载荷白名单）。
pub fn cue_from_air(notify: &AnimNotifyClip) -> Result<NotifyCue, String> {
    let _ = notify_key_from_air(notify)?;
    let mut cue = NotifyCue {
        id: notify.name.trim().to_string(),
        kind: CueKind::Accel,
        space: MotionSpace::EntityForward,
        vector: Vec3::ZERO,
        angular: Vec3::ZERO,
        duration: 0.0,
        scale: 1.0,
        use_strength: false,
        use_mass: false,
        max_speed: None,
        repeat: CueRepeat::Once,
        rule: None,
        apply_point: None,
    };
    if let Some(text) = notify
        .payload
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|e| format!("notify payload JSON 非法: {e}"))?;
        let obj = value
            .as_object()
            .ok_or_else(|| "notify payload 需要 JSON 对象".to_string())?;
        for (key, val) in obj {
            match key.as_str() {
                "scale" => {
                    let v = val
                        .as_f64()
                        .ok_or_else(|| "notify payload `scale` 需要数值".to_string())?
                        as f32;
                    if !v.is_finite() || !(0.0..=MAX_PAYLOAD_SCALE).contains(&v) {
                        return Err(format!(
                            "notify payload `scale` 越界（应在 0..={MAX_PAYLOAD_SCALE}）"
                        ));
                    }
                    cue.scale = v;
                }
                "duration" => {
                    let v = val
                        .as_f64()
                        .ok_or_else(|| "notify payload `duration` 需要数值".to_string())?
                        as f32;
                    if !v.is_finite() || !(0.0..=MAX_PAYLOAD_DURATION).contains(&v) {
                        return Err(format!(
                            "notify payload `duration` 越界（应在 0..={MAX_PAYLOAD_DURATION}）"
                        ));
                    }
                    cue.duration = v;
                }
                "vector" => cue.vector = payload_vec3(val, "vector")?,
                "angular" => cue.angular = payload_vec3(val, "angular")?,
                _ => {} // 未知键忽略
            }
        }
    }
    cue.kind = if cue.angular.length_squared() > 0.0 {
        CueKind::AddRotation
    } else if cue.vector.length_squared() > 0.0 {
        CueKind::AddDisplacement
    } else {
        CueKind::Accel
    };
    Ok(cue)
}

/// 把一组 AIR `motions[]` 写入模板 `actions`（先全量校验，失败不改模板）。
pub fn apply_air_motions(
    spec: &mut MotionSpec,
    motions: &[AnimMotionClip],
) -> Result<usize, String> {
    let mut staged = Vec::with_capacity(motions.len());
    for m in motions {
        let id = m.clip.trim().to_string();
        staged.push((id, profile_from_air(m)?));
    }
    let count = staged.len();
    for (id, profile) in staged {
        spec.actions.insert(id, profile);
    }
    Ok(count)
}

/// 把一组 AIR `notifies[]` 写入模板 `notify_cues`（先全量校验，失败不改模板）。
pub fn apply_air_notifies(
    spec: &mut MotionSpec,
    notifies: &[AnimNotifyClip],
) -> Result<usize, String> {
    let mut staged = Vec::with_capacity(notifies.len());
    for n in notifies {
        staged.push((notify_key_from_air(n)?, cue_from_air(n)?));
    }
    let count = staged.len();
    for (key, cue) in staged {
        spec.notify_cues.entry(key).or_default().push(cue);
    }
    Ok(count)
}

/// 一次性映射 AIR `motions[]` + `notifies[]` 到模板（原子：任何一条非法都不写入）。
pub fn apply_air_extensions(
    spec: &mut MotionSpec,
    motions: &[AnimMotionClip],
    notifies: &[AnimNotifyClip],
) -> Result<AirMappingReport, String> {
    let mut staged_actions = Vec::with_capacity(motions.len());
    for m in motions {
        staged_actions.push((m.clip.trim().to_string(), profile_from_air(m)?));
    }
    let mut staged_cues = Vec::with_capacity(notifies.len());
    for n in notifies {
        staged_cues.push((notify_key_from_air(n)?, cue_from_air(n)?));
    }
    let actions = staged_actions.len();
    let notify_cues = staged_cues.len();
    for (id, profile) in staged_actions {
        spec.actions.insert(id, profile);
    }
    for (key, cue) in staged_cues {
        spec.notify_cues.entry(key).or_default().push(cue);
    }
    Ok(AirMappingReport {
        actions,
        notify_cues,
    })
}
