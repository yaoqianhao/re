//! `r3e-action-motion` 冻结类型 ↔ `r3e-core::host` 扁平 DTO 的转换（P2）。
//!
//! 契约 §2.5：f32 转换只在 host 适配器做；DTO 只用 `f64` / 数组 / 字符串枚举。

use std::collections::BTreeMap;

use glam::{Quat, Vec3};
use r3e_action_motion::{
    ActionReport, CollisionFilter, ContactInfo, ContactKind, JumpPhase, JumpState, MotionCommand,
    MotionEvent, MotionNotify, MotionOutput, MotionRuntime, MotionState, MoveTier, OverlapResolve,
    RotationPolicy, RuleOverride, RuleSelector, SkeletalContactInfo, VelocityPolicy, WritebackMode,
};
use r3e_core::host::{
    ActionDto, AttributesEffDto, CharacterAttributesDto, CollisionFilterDto, ContactDto, JumpDto,
    MotionCollisionDto, MotionCommandDto, MotionEventDto, MotionOutputDto, MotionRuleDto,
    MotionStateDto, SkeletalContactDto, WritebackModeDto,
};
use r3e_core::{ChannelMask, ChannelRegistry, CharacterAttributes};

/// 掩码 → 频道名列表（注册表同 bit 空间）。
pub(crate) fn mask_names(mask: ChannelMask, registry: &ChannelRegistry) -> Vec<String> {
    if mask == ChannelMask::ALL {
        return vec!["*".to_string()];
    }
    let mut out = Vec::new();
    for (i, name) in registry.names().iter().enumerate() {
        if i < 64 && (mask.0 & (1u64 << i)) != 0 {
            out.push(name.clone());
        }
    }
    out
}

/// 频道名列表 → 掩码（空列表 = 缺省频道；非法名 / 超 64 返回错误）。
pub(crate) fn compile_channels(
    names: &[String],
    registry: &ChannelRegistry,
) -> Result<ChannelMask, String> {
    if names.iter().all(|s| s.trim().is_empty()) {
        return Ok(ChannelMask::DEFAULT);
    }
    ChannelMask::from_names(names, registry).map_err(|e| e.to_string())
}

pub(crate) fn writeback_to_dto(mode: WritebackMode) -> WritebackModeDto {
    match mode {
        WritebackMode::Script => WritebackModeDto::Script,
        WritebackMode::Host => WritebackModeDto::Host,
    }
}

pub(crate) fn writeback_from_dto(mode: WritebackModeDto) -> WritebackMode {
    match mode {
        WritebackModeDto::Script => WritebackMode::Script,
        WritebackModeDto::Host => WritebackMode::Host,
    }
}

fn vec3_to_dto(v: Vec3) -> [f64; 3] {
    [v.x as f64, v.y as f64, v.z as f64]
}

fn jump_phase_str(p: JumpPhase) -> &'static str {
    match p {
        JumpPhase::Grounded => "grounded",
        JumpPhase::Ascent => "ascent",
        JumpPhase::Apex => "apex",
        JumpPhase::Fall => "fall",
        JumpPhase::Land => "land",
    }
}

fn jump_to_dto(j: &JumpState) -> JumpDto {
    JumpDto {
        phase: jump_phase_str(j.phase).to_string(),
        configured_height: j.configured_height as f64,
        current_height: j.current_height as f64,
        max_height: j.max_height as f64,
        takeoff_y: j.takeoff_y as f64,
        air_time: j.air_time as f64,
        land_speed: j.land_speed.map(|v| v as f64),
    }
}

fn action_to_dto(a: &ActionReport) -> ActionDto {
    ActionDto {
        id: a.id.clone(),
        elapsed: a.elapsed as f64,
        duration: a.duration as f64,
        finished: a.finished,
        cancelled: a.cancelled,
    }
}

fn contact_kind_str(k: ContactKind) -> &'static str {
    match k {
        ContactKind::Ground => "ground",
        ContactKind::Wall => "wall",
        ContactKind::Ceiling => "ceiling",
        ContactKind::Obstacle => "obstacle",
        ContactKind::Slope => "slope",
    }
}

fn contact_to_dto(c: &ContactInfo) -> ContactDto {
    ContactDto {
        point: vec3_to_dto(c.point),
        normal: vec3_to_dto(c.normal),
        kind: contact_kind_str(c.kind).to_string(),
        body: c.body as i64,
        node: c.node as i64,
        penetration: c.penetration as f64,
    }
}

fn skeletal_contact_to_dto(c: &SkeletalContactInfo) -> SkeletalContactDto {
    SkeletalContactDto {
        bone: c.bone.clone(),
        point: vec3_to_dto(c.point),
        normal: vec3_to_dto(c.normal),
        penetration: c.penetration as f64,
        kind: contact_kind_str(c.kind).to_string(),
        body: c.body,
        node: c.node,
    }
}

fn filter_to_dto(f: &CollisionFilter) -> CollisionFilterDto {
    CollisionFilterDto {
        pass_all: f.pass_all,
        collide_tags: f.collide_tags.clone(),
        pass_tags: f.pass_tags.clone(),
        sense_tags: f.sense_tags.clone(),
        ignore_sensors: f.ignore_sensors,
    }
}

fn velocity_str(v: VelocityPolicy) -> &'static str {
    match v {
        VelocityPolicy::Clip => "clip",
        VelocityPolicy::Preserve => "preserve",
        VelocityPolicy::Zero => "zero",
    }
}

fn rotation_str(v: RotationPolicy) -> &'static str {
    match v {
        RotationPolicy::Off => "off",
        RotationPolicy::Resolve => "resolve",
        RotationPolicy::Preserve => "preserve",
    }
}

fn overlap_str(v: OverlapResolve) -> &'static str {
    match v {
        OverlapResolve::DepenetrateThenAllowExit => "depenetrate_then_allow_exit",
        OverlapResolve::DepenetrateOnly => "depenetrate_only",
        OverlapResolve::AllowExitOnly => "allow_exit_only",
    }
}

pub(crate) fn rule_to_dto(
    rule: &r3e_action_motion::MotionRule,
    registry: &ChannelRegistry,
) -> MotionRuleDto {
    MotionRuleDto {
        filter: Some(filter_to_dto(&rule.filter)),
        channels: rule.channels.map(|m| mask_names(m, registry)),
        velocity_on_block: Some(velocity_str(rule.velocity_on_block).to_string()),
        rotation: Some(rotation_str(rule.rotation).to_string()),
        ignore_attributes: Some(rule.ignore_attributes),
        gravity_scale: Some(rule.gravity_scale as f64),
        keep_action_progress_on_block: Some(rule.keep_action_progress_on_block),
        overlap_resolve: Some(overlap_str(rule.overlap_resolve).to_string()),
    }
}

pub(crate) fn attrs_to_dto(a: &CharacterAttributes) -> CharacterAttributesDto {
    CharacterAttributesDto {
        mass: a.mass as f64,
        strength: a.strength as f64,
        extra: a
            .extra
            .iter()
            .map(|(k, v)| (k.clone(), *v as f64))
            .collect(),
    }
}

fn event_to_dto(e: &MotionEvent) -> MotionEventDto {
    match e {
        MotionEvent::Takeoff => MotionEventDto::new("takeoff"),
        MotionEvent::Apex => MotionEventDto::new("apex"),
        MotionEvent::Land => MotionEventDto::new("land"),
        MotionEvent::Blocked => MotionEventDto::new("blocked"),
        MotionEvent::ActionStart => MotionEventDto::new("action_start"),
        MotionEvent::ActionEnd => MotionEventDto::new("action_end"),
        MotionEvent::ActionCancelled => MotionEventDto::new("action_cancelled"),
        MotionEvent::NotifyCue { cue_id } => MotionEventDto {
            cue_id: Some(cue_id.clone()),
            ..MotionEventDto::new("notify_cue")
        },
        MotionEvent::CueExpired { cue_id } => MotionEventDto {
            cue_id: Some(cue_id.clone()),
            ..MotionEventDto::new("cue_expired")
        },
        MotionEvent::SpinClamped => MotionEventDto::new("spin_clamped"),
        MotionEvent::SensorEnter { node, body } => MotionEventDto {
            node: Some(*node),
            body: Some(*body),
            ..MotionEventDto::new("sensor_enter")
        },
        MotionEvent::SensorExit { node, body } => MotionEventDto {
            node: Some(*node),
            body: Some(*body),
            ..MotionEventDto::new("sensor_exit")
        },
        MotionEvent::BoneContact { bone, node, body } => MotionEventDto {
            bone: Some(bone.clone()),
            node: Some(*node),
            body: Some(*body),
            ..MotionEventDto::new("bone_contact")
        },
        MotionEvent::BoneContactEnd { bone, node, body } => MotionEventDto {
            bone: Some(bone.clone()),
            node: Some(*node),
            body: Some(*body),
            ..MotionEventDto::new("bone_contact_end")
        },
        MotionEvent::Depenetrated { distance } => MotionEventDto {
            distance: Some(*distance as f64),
            ..MotionEventDto::new("depenetrated")
        },
        MotionEvent::OverlapStuck => MotionEventDto::new("overlap_stuck"),
    }
}

fn events_to_dto(out: &MotionOutput, registry: &ChannelRegistry) -> Vec<MotionEventDto> {
    let mut events: Vec<MotionEventDto> = out.events.iter().map(event_to_dto).collect();
    if out.channel_changed {
        events.push(MotionEventDto {
            channels: Some(mask_names(out.active_channels, registry)),
            ..MotionEventDto::new("channel_changed")
        });
    }
    events
}

/// `MotionOutput` → 输出 DTO。
pub(crate) fn output_to_dto(
    out: &MotionOutput,
    ok: bool,
    registry: &ChannelRegistry,
) -> MotionOutputDto {
    let c = &out.collision;
    MotionOutputDto {
        ok,
        writeback_mode: writeback_to_dto(out.writeback_mode),
        feet: vec3_to_dto(out.feet),
        facing_deg: out.facing_deg as f64,
        orientation: [
            out.orientation.x as f64,
            out.orientation.y as f64,
            out.orientation.z as f64,
            out.orientation.w as f64,
        ],
        velocity: [
            out.velocity_xz.x as f64,
            out.vertical_speed as f64,
            out.velocity_xz.z as f64,
        ],
        velocity_xz: vec3_to_dto(out.velocity_xz),
        speed: out.speed as f64,
        desired_speed: out.desired_speed as f64,
        vertical_speed: out.vertical_speed as f64,
        move_dir: vec3_to_dto(out.move_dir),
        wish_dir: vec3_to_dto(out.wish_dir),
        grounded: out.grounded,
        ground_normal: vec3_to_dto(out.ground_normal),
        jump: jump_to_dto(&out.jump),
        action: out.action.as_ref().map(action_to_dto),
        collision: MotionCollisionDto {
            requested_delta: vec3_to_dto(c.requested_delta),
            applied_delta: vec3_to_dto(c.applied_delta),
            residual: vec3_to_dto(c.residual),
            slide_delta: vec3_to_dto(c.slide_delta),
            external_clipped: vec3_to_dto(c.external_clipped),
            blocked: c.blocked,
            step_up: c.step_up as f64,
            contacts: c.contacts.iter().map(contact_to_dto).collect(),
            overlapped: c.overlapped,
            depenetrated: c.depenetrated,
        },
        rotation_delta: vec3_to_dto(out.rotation_delta),
        angular_velocity: vec3_to_dto(out.angular_velocity),
        sensors: out
            .sensors
            .iter()
            .map(|s| r3e_core::host::SensorDto {
                node: s.node,
                body: s.body,
            })
            .collect(),
        skeletal_contacts: out
            .skeletal_contacts
            .iter()
            .map(skeletal_contact_to_dto)
            .collect(),
        skeletal_correction: vec3_to_dto(out.skeletal_correction),
        channels: mask_names(out.active_channels, registry),
        view_channels: mask_names(out.view_channels, registry),
        channel_changed: out.channel_changed,
        rule: rule_to_dto(&out.rule, registry),
        attributes: attrs_to_dto(&out.state.attributes),
        attributes_eff: AttributesEffDto {
            accel_scale: out.attributes_eff.accel_scale as f64,
            knockback_scale: out.attributes_eff.knockback_scale as f64,
            outgoing_scale: out.attributes_eff.outgoing_scale as f64,
            jump_scale: out.attributes_eff.jump_scale as f64,
            anim_rate_scale: out.attributes_eff.anim_rate_scale as f64,
        },
        anim_rate_hint: out.anim_rate_hint as f64,
        events: events_to_dto(out, registry),
    }
}

fn state_output_dto(st: &MotionState, registry: &ChannelRegistry) -> MotionOutputDto {
    let c = &st.collision;
    let action = st.action.as_ref().map(|a| ActionDto {
        id: a.id.clone(),
        elapsed: a.elapsed as f64,
        duration: a.duration as f64,
        finished: a.done,
        cancelled: false,
    });
    MotionOutputDto {
        ok: true,
        writeback_mode: writeback_to_dto(st.writeback_mode),
        feet: vec3_to_dto(st.feet),
        facing_deg: st.facing_deg as f64,
        orientation: [
            st.orientation.x as f64,
            st.orientation.y as f64,
            st.orientation.z as f64,
            st.orientation.w as f64,
        ],
        velocity: [
            st.velocity_xz.x as f64,
            st.vertical_speed as f64,
            st.velocity_xz.z as f64,
        ],
        velocity_xz: vec3_to_dto(st.velocity_xz),
        speed: st.speed as f64,
        desired_speed: st.desired_speed as f64,
        vertical_speed: st.vertical_speed as f64,
        move_dir: vec3_to_dto(st.move_dir),
        wish_dir: vec3_to_dto(st.wish_dir),
        grounded: st.grounded,
        ground_normal: vec3_to_dto(st.ground_normal),
        jump: jump_to_dto(&st.jump),
        action,
        collision: MotionCollisionDto {
            requested_delta: vec3_to_dto(c.requested_delta),
            applied_delta: vec3_to_dto(c.applied_delta),
            residual: vec3_to_dto(c.residual),
            slide_delta: vec3_to_dto(c.slide_delta),
            external_clipped: vec3_to_dto(c.external_clipped),
            blocked: c.blocked,
            step_up: c.step_up as f64,
            contacts: c.contacts.iter().map(contact_to_dto).collect(),
            overlapped: c.overlapped,
            depenetrated: c.depenetrated,
        },
        rotation_delta: vec3_to_dto(st.rotation_delta),
        angular_velocity: vec3_to_dto(st.angular_velocity),
        sensors: st
            .sensors
            .iter()
            .map(|s| r3e_core::host::SensorDto {
                node: s.node,
                body: s.body,
            })
            .collect(),
        skeletal_contacts: st
            .skeletal_contacts
            .iter()
            .map(skeletal_contact_to_dto)
            .collect(),
        skeletal_correction: vec3_to_dto(st.skeletal_correction),
        channels: mask_names(st.active_channels, registry),
        view_channels: mask_names(st.view_channels, registry),
        channel_changed: false,
        rule: rule_to_dto(&st.rule, registry),
        attributes: attrs_to_dto(&st.attributes),
        attributes_eff: AttributesEffDto {
            accel_scale: st.attributes_eff.accel_scale as f64,
            knockback_scale: st.attributes_eff.knockback_scale as f64,
            outgoing_scale: st.attributes_eff.outgoing_scale as f64,
            jump_scale: st.attributes_eff.jump_scale as f64,
            anim_rate_scale: st.attributes_eff.anim_rate_scale as f64,
        },
        anim_rate_hint: st.anim_rate_hint as f64,
        events: Vec::new(),
    }
}

/// `MotionRuntime::state()` → 状态 DTO。
pub(crate) fn state_to_dto(rt: &MotionRuntime, registry: &ChannelRegistry) -> MotionStateDto {
    let st = rt.state();
    MotionStateDto {
        output: state_output_dto(st, registry),
        base_channels: mask_names(st.base_channels, registry),
        external_pending: vec3_to_dto(st.external_pending),
        knockback_velocity: vec3_to_dto(st.knockback_velocity),
        active_cues: st.active_cues.iter().map(|c| c.id.clone()).collect(),
    }
}

/// 命令 DTO → `MotionCommand`（返回编译期警告，非法字段降级为安全值）。
pub(crate) fn command_to_internal(
    cmd: &MotionCommandDto,
    registry: &ChannelRegistry,
) -> (MotionCommand, Vec<String>) {
    let mut warnings = Vec::new();
    let tier = match cmd.tier.trim().to_ascii_lowercase().as_str() {
        "walk" | "" => MoveTier::Walk,
        "run" => MoveTier::Run,
        "sprint" => MoveTier::Sprint,
        "none" => MoveTier::None,
        other => {
            warnings.push(format!("未知 tier `{other}`，按 walk 处理"));
            MoveTier::Walk
        }
    };
    let wish = Vec3::new(cmd.wish_dir[0] as f32, 0.0, cmd.wish_dir[2] as f32);
    let wish = if wish.is_finite() { wish } else { Vec3::ZERO };
    let tier_speed = match cmd.tier_speed {
        Some(v) if v.is_finite() && v >= 0.0 => Some(v as f32),
        Some(v) => {
            warnings.push(format!("tier_speed `{v}` 非法，已忽略"));
            None
        }
        None => None,
    };
    let action = cmd.action.as_ref().and_then(|id| {
        let id = id.trim();
        if id.is_empty() {
            return None;
        }
        let dir = Vec3::new(cmd.action_dir[0] as f32, 0.0, cmd.action_dir[1] as f32);
        some_action(
            id,
            if dir.is_finite() { dir } else { Vec3::ZERO },
            cmd.action_speed_scale,
        )
    });
    let external = Vec3::new(
        cmd.external_delta[0] as f32,
        cmd.external_delta[1] as f32,
        cmd.external_delta[2] as f32,
    );
    let external = if external.is_finite() {
        external
    } else {
        Vec3::ZERO
    };
    let clip_base_speed = match cmd.clip_base_speed {
        Some(v) if v.is_finite() && v > 0.0 => Some(v as f32),
        Some(v) => {
            warnings.push(format!("clip_base_speed `{v}` 非法，已忽略"));
            None
        }
        None => None,
    };
    let channels = match &cmd.channels {
        None => None,
        Some(names) => match compile_channels(names, registry) {
            Ok(m) => Some(m),
            Err(e) => {
                warnings.push(format!("命令频道非法，已忽略: {e}"));
                None
            }
        },
    };
    let dt = if cmd.dt.is_finite() && cmd.dt > 0.0 {
        cmd.dt.min(0.1) as f32
    } else {
        cmd.dt as f32
    };
    let notifies = cmd
        .notifies
        .iter()
        .map(|n| MotionNotify {
            clip: n.clip.clone(),
            frame: n.frame,
            name: n.name.clone(),
            payload: n.payload.clone(),
        })
        .collect();
    let internal = MotionCommand {
        wish_dir: wish,
        tier,
        tier_speed,
        jump: cmd.jump,
        action,
        cancel_action: cmd.cancel_action,
        face_target_deg: finite_f64(cmd.face_target_deg).map(|v| v as f32),
        face_target_x: finite_f64(cmd.face_target_x).map(|v| v as f32),
        face_target_z: finite_f64(cmd.face_target_z).map(|v| v as f32),
        external_delta: external,
        notifies,
        clip_base_speed,
        channels,
        dt,
    };
    (internal, warnings)
}

fn finite_f64(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite())
}

fn some_action(
    id: &str,
    dir_hint: Vec3,
    speed_scale: f64,
) -> Option<r3e_action_motion::ActionRequest> {
    Some(r3e_action_motion::ActionRequest {
        id: id.to_string(),
        dir_hint,
        speed_scale: speed_scale as f32,
    })
}

fn parse_velocity(s: &str) -> Result<VelocityPolicy, String> {
    match s {
        "clip" => Ok(VelocityPolicy::Clip),
        "preserve" => Ok(VelocityPolicy::Preserve),
        "zero" => Ok(VelocityPolicy::Zero),
        other => Err(format!("velocity_on_block `{other}` 非法")),
    }
}

fn parse_rotation(s: &str) -> Result<RotationPolicy, String> {
    match s {
        "off" => Ok(RotationPolicy::Off),
        "resolve" => Ok(RotationPolicy::Resolve),
        "preserve" => Ok(RotationPolicy::Preserve),
        other => Err(format!("rotation `{other}` 非法")),
    }
}

fn parse_overlap(s: &str) -> Result<OverlapResolve, String> {
    match s {
        "depenetrate_then_allow_exit" => Ok(OverlapResolve::DepenetrateThenAllowExit),
        "depenetrate_only" => Ok(OverlapResolve::DepenetrateOnly),
        "allow_exit_only" => Ok(OverlapResolve::AllowExitOnly),
        other => Err(format!("overlap_resolve `{other}` 非法")),
    }
}

/// 规则覆盖 DTO → `RuleOverride`（非法频道 / 取值返回错误，保持旧覆盖不变）。
pub(crate) fn rule_dto_to_internal(
    dto: Option<&MotionRuleDto>,
    registry: &ChannelRegistry,
) -> Result<Option<RuleOverride>, String> {
    let Some(d) = dto else {
        return Ok(None);
    };
    let filter = d.filter.as_ref().map(|f| CollisionFilter {
        pass_all: f.pass_all,
        collide_tags: f.collide_tags.clone(),
        pass_tags: f.pass_tags.clone(),
        sense_tags: f.sense_tags.clone(),
        ignore_sensors: f.ignore_sensors,
    });
    let channels = match &d.channels {
        None => None,
        Some(names) if names.is_empty() => Some(None),
        Some(names) => {
            let mask = compile_channels(names, registry)?;
            Some(Some(mask))
        }
    };
    let velocity_on_block = match &d.velocity_on_block {
        Some(s) => Some(parse_velocity(s)?),
        None => None,
    };
    let rotation = match &d.rotation {
        Some(s) => Some(parse_rotation(s)?),
        None => None,
    };
    let overlap_resolve = match &d.overlap_resolve {
        Some(s) => Some(parse_overlap(s)?),
        None => None,
    };
    let gravity_scale = match d.gravity_scale {
        Some(g) if g.is_finite() && g >= 0.0 => Some(g as f32),
        Some(g) => return Err(format!("gravity_scale `{g}` 需为有限且 >= 0")),
        None => None,
    };
    Ok(Some(RuleOverride {
        id: "motion_set_rule".to_string(),
        apply_to: RuleSelector::default(),
        filter,
        channels,
        velocity_on_block,
        gravity_scale,
        ignore_attributes: d.ignore_attributes,
        keep_action_progress_on_block: d.keep_action_progress_on_block,
        rotation,
        overlap_resolve,
    }))
}

/// 基础属性 DTO → `CharacterAttributes`（非法拒绝）。
pub(crate) fn attrs_dto_to_internal(
    dto: &CharacterAttributesDto,
) -> Result<CharacterAttributes, String> {
    let mass = dto.mass as f32;
    let strength = dto.strength as f32;
    if !dto.mass.is_finite() || dto.mass <= 0.0 || !mass.is_finite() || mass <= 0.0 {
        return Err("mass 需为有限正数".to_string());
    }
    if !dto.strength.is_finite() || dto.strength <= 0.0 || !strength.is_finite() || strength <= 0.0
    {
        return Err("strength 需为有限正数".to_string());
    }
    let mut extra = BTreeMap::new();
    for (k, v) in &dto.extra {
        if k.trim().is_empty() {
            return Err("扩展属性键不能为空".to_string());
        }
        let vf = *v as f32;
        if !v.is_finite() || !vf.is_finite() {
            return Err(format!("扩展属性 `{k}` 需为有限数值"));
        }
        extra.insert(k.clone(), vf);
    }
    let attrs = CharacterAttributes {
        mass,
        strength,
        extra,
    };
    attrs.validate().map_err(|e| e.to_string())?;
    Ok(attrs)
}

/// 朝向角（度）→ 仅 yaw 的旋转四元数（写回节点用）。
pub(crate) fn yaw_quat_deg(facing_deg: f32) -> Quat {
    Quat::from_rotation_y(facing_deg.to_radians())
}

/// 解码节点当前 yaw（度）：把本地 +Z 前向转到世界后取 atan2(x, z)。
pub(crate) fn node_yaw_deg(rotation: Quat) -> f64 {
    let f = rotation * Vec3::Z;
    if !f.is_finite() || (f.x.abs() < 1e-9 && f.z.abs() < 1e-9) {
        return 0.0;
    }
    (f.x.atan2(f.z) as f64).to_degrees()
}
