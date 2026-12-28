//! 动作运动模板脚本输出 Map 构造（从 `motion.rs` 拆出，形状与契约 §5.2 对齐）。

use super::*;
use r3e_core::host::{
    ActionDto, AttributesEffDto, CharacterAttributesDto, CollisionFilterDto, ContactDto, JumpDto,
    MotionCollisionDto, MotionEventDto, MotionOutputDto, MotionRuleDto, MotionStateDto,
    MotionStatsDto, SensorDto, SkeletalContactDto,
};

// ───────────────────────── 输出 Map ─────────────────────────

fn f64_quad(v: [f64; 4]) -> Array {
    vec![
        Dynamic::from(v[0]),
        Dynamic::from(v[1]),
        Dynamic::from(v[2]),
        Dynamic::from(v[3]),
    ]
}

fn strings_array(items: &[String]) -> Array {
    items
        .iter()
        .map(|s| Dynamic::from(s.clone()))
        .collect::<Array>()
}

fn filter_map(f: &CollisionFilterDto) -> Map {
    let mut m = Map::new();
    m.insert("pass_all".into(), Dynamic::from(f.pass_all));
    m.insert(
        "collide_tags".into(),
        Dynamic::from(strings_array(&f.collide_tags)),
    );
    m.insert(
        "pass_tags".into(),
        Dynamic::from(strings_array(&f.pass_tags)),
    );
    m.insert(
        "sense_tags".into(),
        Dynamic::from(strings_array(&f.sense_tags)),
    );
    m.insert("ignore_sensors".into(), Dynamic::from(f.ignore_sensors));
    m
}

fn rule_map(r: &MotionRuleDto) -> Map {
    let mut m = Map::new();
    m.insert(
        "filter".into(),
        Dynamic::from(filter_map(&r.filter.clone().unwrap_or_default())),
    );
    if let Some(ch) = &r.channels {
        m.insert("channels".into(), Dynamic::from(strings_array(ch)));
    }
    m.insert(
        "velocity_on_block".into(),
        Dynamic::from(
            r.velocity_on_block
                .clone()
                .unwrap_or_else(|| "clip".to_string()),
        ),
    );
    m.insert(
        "rotation".into(),
        Dynamic::from(r.rotation.clone().unwrap_or_else(|| "off".to_string())),
    );
    m.insert(
        "ignore_attributes".into(),
        Dynamic::from(r.ignore_attributes.unwrap_or(false)),
    );
    m.insert(
        "gravity_scale".into(),
        Dynamic::from(r.gravity_scale.unwrap_or(1.0)),
    );
    m.insert(
        "keep_action_progress_on_block".into(),
        Dynamic::from(r.keep_action_progress_on_block.unwrap_or(false)),
    );
    m.insert(
        "overlap_resolve".into(),
        Dynamic::from(
            r.overlap_resolve
                .clone()
                .unwrap_or_else(|| "depenetrate_then_allow_exit".to_string()),
        ),
    );
    m
}

fn attributes_map(a: &CharacterAttributesDto) -> Map {
    let mut m = Map::new();
    m.insert("mass".into(), Dynamic::from(a.mass));
    m.insert("strength".into(), Dynamic::from(a.strength));
    let mut extra = Map::new();
    for (k, v) in &a.extra {
        extra.insert(k.clone().into(), Dynamic::from(*v));
    }
    m.insert("extra".into(), Dynamic::from(extra));
    m
}

fn attributes_eff_map(a: &AttributesEffDto) -> Map {
    let mut m = Map::new();
    m.insert("accel_scale".into(), Dynamic::from(a.accel_scale));
    m.insert("knockback_scale".into(), Dynamic::from(a.knockback_scale));
    m.insert("outgoing_scale".into(), Dynamic::from(a.outgoing_scale));
    m.insert("jump_scale".into(), Dynamic::from(a.jump_scale));
    m.insert("anim_rate_scale".into(), Dynamic::from(a.anim_rate_scale));
    m
}

fn jump_map(j: &JumpDto) -> Map {
    let mut m = Map::new();
    m.insert("phase".into(), Dynamic::from(j.phase.clone()));
    m.insert(
        "configured_height".into(),
        Dynamic::from(j.configured_height),
    );
    m.insert("current_height".into(), Dynamic::from(j.current_height));
    m.insert("max_height".into(), Dynamic::from(j.max_height));
    m.insert("takeoff_y".into(), Dynamic::from(j.takeoff_y));
    m.insert("air_time".into(), Dynamic::from(j.air_time));
    if let Some(ls) = j.land_speed {
        m.insert("land_speed".into(), Dynamic::from(ls));
    }
    m
}

fn action_map(a: &ActionDto) -> Map {
    let mut m = Map::new();
    m.insert("id".into(), Dynamic::from(a.id.clone()));
    m.insert("elapsed".into(), Dynamic::from(a.elapsed));
    m.insert("duration".into(), Dynamic::from(a.duration));
    m.insert("finished".into(), Dynamic::from(a.finished));
    m.insert("cancelled".into(), Dynamic::from(a.cancelled));
    m
}

fn contact_map(c: &ContactDto) -> Map {
    let mut m = Map::new();
    m.insert("point".into(), Dynamic::from(f64_array(&c.point)));
    m.insert("normal".into(), Dynamic::from(f64_array(&c.normal)));
    m.insert("kind".into(), Dynamic::from(c.kind.clone()));
    m.insert("body".into(), Dynamic::from(c.body));
    m.insert("node".into(), Dynamic::from(c.node));
    m.insert("penetration".into(), Dynamic::from(c.penetration));
    m
}

fn sensor_map(s: &SensorDto) -> Map {
    let mut m = Map::new();
    m.insert("node".into(), Dynamic::from(s.node as i64));
    m.insert("body".into(), Dynamic::from(s.body as i64));
    m
}

fn skeletal_contact_map(c: &SkeletalContactDto) -> Map {
    let mut m = Map::new();
    m.insert("bone".into(), Dynamic::from(c.bone.clone()));
    m.insert("point".into(), Dynamic::from(f64_array(&c.point)));
    m.insert("normal".into(), Dynamic::from(f64_array(&c.normal)));
    m.insert("penetration".into(), Dynamic::from(c.penetration));
    m.insert("kind".into(), Dynamic::from(c.kind.clone()));
    m.insert("body".into(), Dynamic::from(c.body as i64));
    m.insert("node".into(), Dynamic::from(c.node as i64));
    m
}

fn event_map(e: &MotionEventDto) -> Map {
    let mut m = Map::new();
    m.insert("kind".into(), Dynamic::from(e.kind.clone()));
    if let Some(cid) = &e.cue_id {
        m.insert("cue_id".into(), Dynamic::from(cid.clone()));
    }
    if let Some(node) = e.node {
        m.insert("node".into(), Dynamic::from(node as i64));
    }
    if let Some(body) = e.body {
        m.insert("body".into(), Dynamic::from(body as i64));
    }
    if let Some(d) = e.distance {
        m.insert("distance".into(), Dynamic::from(d));
    }
    if let Some(ch) = &e.channels {
        m.insert("channels".into(), Dynamic::from(strings_array(ch)));
    }
    if let Some(bone) = &e.bone {
        m.insert("bone".into(), Dynamic::from(bone.clone()));
    }
    m
}

/// `MotionOutputDto` → 脚本输出 Map（契约 §5.2，与 `motion_state` 同构）。
pub(super) fn output_map(o: &MotionOutputDto) -> Map {
    let mut m = Map::new();
    m.insert("ok".into(), Dynamic::from(o.ok));
    m.insert(
        "writeback_mode".into(),
        Dynamic::from(o.writeback_mode.as_str().to_string()),
    );
    m.insert("feet".into(), Dynamic::from(f64_array(&o.feet)));
    m.insert("facing_deg".into(), Dynamic::from(o.facing_deg));
    m.insert("orientation".into(), Dynamic::from(f64_quad(o.orientation)));
    m.insert("velocity".into(), Dynamic::from(f64_array(&o.velocity)));
    m.insert(
        "velocity_xz".into(),
        Dynamic::from(f64_array(&o.velocity_xz)),
    );
    m.insert("speed".into(), Dynamic::from(o.speed));
    m.insert("desired_speed".into(), Dynamic::from(o.desired_speed));
    m.insert("vertical_speed".into(), Dynamic::from(o.vertical_speed));
    m.insert("move_dir".into(), Dynamic::from(f64_array(&o.move_dir)));
    m.insert("wish_dir".into(), Dynamic::from(f64_array(&o.wish_dir)));
    m.insert("grounded".into(), Dynamic::from(o.grounded));
    m.insert(
        "ground_normal".into(),
        Dynamic::from(f64_array(&o.ground_normal)),
    );
    m.insert("jump".into(), Dynamic::from(jump_map(&o.jump)));
    m.insert(
        "action".into(),
        match &o.action {
            Some(a) => Dynamic::from(action_map(a)),
            None => Dynamic::UNIT,
        },
    );
    let c: &MotionCollisionDto = &o.collision;
    m.insert(
        "requested_delta".into(),
        Dynamic::from(f64_array(&c.requested_delta)),
    );
    m.insert(
        "applied_delta".into(),
        Dynamic::from(f64_array(&c.applied_delta)),
    );
    m.insert("residual".into(), Dynamic::from(f64_array(&c.residual)));
    m.insert(
        "slide_delta".into(),
        Dynamic::from(f64_array(&c.slide_delta)),
    );
    m.insert(
        "external_clipped".into(),
        Dynamic::from(f64_array(&c.external_clipped)),
    );
    m.insert("blocked".into(), Dynamic::from(c.blocked));
    m.insert("step_up".into(), Dynamic::from(c.step_up));
    let contacts: Array = c
        .contacts
        .iter()
        .map(|x| Dynamic::from(contact_map(x)))
        .collect();
    m.insert("contacts".into(), Dynamic::from(contacts));
    m.insert("overlapped".into(), Dynamic::from(c.overlapped));
    m.insert("depenetrated".into(), Dynamic::from(c.depenetrated));
    m.insert(
        "rotation_delta".into(),
        Dynamic::from(f64_array(&o.rotation_delta)),
    );
    m.insert(
        "angular_velocity".into(),
        Dynamic::from(f64_array(&o.angular_velocity)),
    );
    let sensors: Array = o
        .sensors
        .iter()
        .map(|x| Dynamic::from(sensor_map(x)))
        .collect();
    m.insert("sensors".into(), Dynamic::from(sensors));
    let skel: Array = o
        .skeletal_contacts
        .iter()
        .map(|x| Dynamic::from(skeletal_contact_map(x)))
        .collect();
    m.insert("skeletal_contacts".into(), Dynamic::from(skel));
    m.insert(
        "skeletal_correction".into(),
        Dynamic::from(f64_array(&o.skeletal_correction)),
    );
    m.insert("channels".into(), Dynamic::from(strings_array(&o.channels)));
    m.insert(
        "view_channels".into(),
        Dynamic::from(strings_array(&o.view_channels)),
    );
    m.insert("channel_changed".into(), Dynamic::from(o.channel_changed));
    m.insert("rule".into(), Dynamic::from(rule_map(&o.rule)));
    m.insert(
        "attributes".into(),
        Dynamic::from(attributes_map(&o.attributes)),
    );
    m.insert(
        "attributes_eff".into(),
        Dynamic::from(attributes_eff_map(&o.attributes_eff)),
    );
    m.insert("anim_rate_hint".into(), Dynamic::from(o.anim_rate_hint));
    let events: Array = o
        .events
        .iter()
        .map(|e| Dynamic::from(event_map(e)))
        .collect();
    m.insert("events".into(), Dynamic::from(events));
    m
}

pub(super) fn state_map(s: &MotionStateDto) -> Map {
    let mut m = output_map(&s.output);
    m.insert(
        "base_channels".into(),
        Dynamic::from(strings_array(&s.base_channels)),
    );
    m.insert(
        "external_pending".into(),
        Dynamic::from(f64_array(&s.external_pending)),
    );
    m.insert(
        "knockback_velocity".into(),
        Dynamic::from(f64_array(&s.knockback_velocity)),
    );
    m.insert(
        "active_cues".into(),
        Dynamic::from(strings_array(&s.active_cues)),
    );
    m
}

pub(super) fn stats_map(st: &MotionStatsDto, mode: &str) -> Map {
    let mut m = Map::new();
    m.insert("steps".into(), Dynamic::from(st.steps as i64));
    m.insert("blocked".into(), Dynamic::from(st.blocked as i64));
    m.insert("step_ups".into(), Dynamic::from(st.step_ups as i64));
    m.insert("jumps".into(), Dynamic::from(st.jumps as i64));
    m.insert(
        "action_cancels".into(),
        Dynamic::from(st.action_cancels as i64),
    );
    m.insert("cues_applied".into(), Dynamic::from(st.cues_applied as i64));
    m.insert(
        "cues_rejected".into(),
        Dynamic::from(st.cues_rejected as i64),
    );
    m.insert("spin_events".into(), Dynamic::from(st.spin_events as i64));
    m.insert(
        "depenetrations".into(),
        Dynamic::from(st.depenetrations as i64),
    );
    m.insert(
        "overlap_stuck_frames".into(),
        Dynamic::from(st.overlap_stuck_frames as i64),
    );
    m.insert(
        "filter_fallbacks".into(),
        Dynamic::from(st.filter_fallbacks as i64),
    );
    m.insert(
        "channel_switches".into(),
        Dynamic::from(st.channel_switches as i64),
    );
    m.insert(
        "skeletal_contacts".into(),
        Dynamic::from(st.skeletal_contacts as i64),
    );
    m.insert(
        "skeletal_corrections".into(),
        Dynamic::from(st.skeletal_corrections as i64),
    );
    m.insert(
        "skeletal_missing_bones".into(),
        Dynamic::from(st.skeletal_missing_bones as i64),
    );
    m.insert(
        "skeletal_physics_skips".into(),
        Dynamic::from(st.skeletal_physics_skips as i64),
    );
    m.insert("writeback_mode".into(), Dynamic::from(mode.to_string()));
    m
}
