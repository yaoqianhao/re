//! 骨骼级接触解析（C15）。
//!
//! 输入：模板 `skeleton.contacts`、姿态快照（[`SkeletonPosePort`] 提供）、当前帧
//! 编译后的 `QueryFilter` 与物理查询端口。
//!
//! 输出：确定性的接触列表、推根修正向量（`PushRoot` 且姿态非物理来源时）、缺失骨骼统计。
//! 本模块不写场景、不推进姿态；修正只是「建议位移」，由调用方通过既有运动学求解器落地，
//! 因此仍受碰撞/频道/去穿约束，不构成第二条位置写入口。

use glam::Vec3;
use r3e_core::{PoseSnapshot, SkeletonPosePort};
use r3e_physics::port::{Capsule, PhysicsQueryPort, QueryFilter};

use crate::spec::{SkeletalContactResponse, SkeletalContactSpec};
use crate::types::{
    skeletal_contact_key, ContactKind, SkeletalContactInfo, MAX_REPORTED_SKELETAL_CONTACTS,
};

#[derive(Debug, Clone, Default)]
pub(crate) struct SkeletalResolution {
    pub contacts: Vec<SkeletalContactInfo>,
    pub correction: Vec3,
    pub missing_bones: u64,
    pub physics_skipped: bool,
}

fn classify(normal: Vec3, max_slope_cos: f32, started_inside: bool) -> ContactKind {
    if started_inside {
        return ContactKind::Obstacle;
    }
    let n = normal.normalize_or_zero();
    if n == Vec3::ZERO {
        return ContactKind::Wall;
    }
    if n.y >= max_slope_cos {
        ContactKind::Ground
    } else if n.y > 0.0 {
        ContactKind::Slope
    } else if n.y <= -0.3 {
        ContactKind::Ceiling
    } else {
        ContactKind::Wall
    }
}

/// 解析一帧骨骼接触（纯函数；相同输入逐位相同）。
pub(crate) fn resolve(
    spec: &SkeletalContactSpec,
    snapshot: Option<&PoseSnapshot>,
    qfilter: &QueryFilter,
    port: &dyn PhysicsQueryPort,
    max_slope_cos: f32,
) -> SkeletalResolution {
    let mut out = SkeletalResolution::default();
    if !spec.enabled {
        return out;
    }
    let physics_backed = snapshot.map(|s| s.is_physics_backed()).unwrap_or(false);
    let want_push = spec.response == SkeletalContactResponse::PushRoot;
    if want_push && physics_backed {
        out.physics_skipped = true;
    }
    let Some(snapshot) = snapshot else {
        out.missing_bones = spec.bones.iter().filter(|b| b.enabled).count() as u64;
        return out;
    };
    let caps = port.port_caps();
    let mut correction = Vec3::ZERO;
    for probe in spec.bones.iter().filter(|b| b.enabled) {
        let Some(world) = snapshot.bone_world(&probe.bone) else {
            out.missing_bones += 1;
            continue;
        };
        let offset = Vec3::new(probe.offset[0], probe.offset[1], probe.offset[2]);
        if !offset.is_finite() {
            out.missing_bones += 1;
            continue;
        }
        let center = world.transform_point3(offset);
        if !center.is_finite() {
            out.missing_bones += 1;
            continue;
        }
        let capsule = Capsule::new(center, 0.0, probe.radius);
        let overlaps = port.capsule_overlap_filtered(&capsule, qfilter);
        if overlaps.is_empty() {
            continue;
        }
        let pens = if caps.penetration {
            port.capsule_penetration(&capsule, qfilter)
        } else {
            Vec::new()
        };
        for hit in overlaps {
            let pen = pens
                .iter()
                .find(|p| p.node == hit.node && p.body == hit.body);
            let normal = pen
                .map(|p| p.normal)
                .unwrap_or(hit.normal)
                .normalize_or_zero();
            let penetration = pen.map(|p| p.depth.max(0.0)).unwrap_or(0.0);
            let started_inside = hit.started_inside || penetration > 0.0;
            let point = if normal != Vec3::ZERO {
                center - normal * probe.radius
            } else {
                hit.point
            };
            out.contacts.push(SkeletalContactInfo {
                bone: probe.bone.clone(),
                point,
                normal,
                penetration,
                kind: classify(normal, max_slope_cos, started_inside),
                body: hit.body,
                node: hit.node,
            });
            if want_push
                && !physics_backed
                && probe.weight > 0.0
                && penetration > 0.0
                && normal != Vec3::ZERO
            {
                correction += normal * (penetration * probe.weight);
            }
        }
    }
    out.contacts.sort_by(|a, b| {
        let ka = skeletal_contact_key(a);
        let kb = skeletal_contact_key(b);
        ka.cmp(&kb)
    });
    out.contacts
        .dedup_by(|a, b| skeletal_contact_key(a) == skeletal_contact_key(b));
    out.contacts.truncate(MAX_REPORTED_SKELETAL_CONTACTS);
    let max_c = spec.max_correction.max(0.0);
    if correction.is_finite() && correction.length() > max_c && max_c >= 0.0 {
        if max_c == 0.0 {
            correction = Vec3::ZERO;
        } else {
            correction = correction.normalize() * max_c;
        }
    }
    out.correction = if correction.is_finite() {
        correction
    } else {
        Vec3::ZERO
    };
    out
}

/// 从端口取一次姿态并解析（端口缺失时等同无姿态）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_with_port(
    spec: &SkeletalContactSpec,
    port: Option<&dyn SkeletonPosePort>,
    actor: &str,
    qfilter: &QueryFilter,
    physics: &dyn PhysicsQueryPort,
    max_slope_cos: f32,
) -> SkeletalResolution {
    if !spec.enabled {
        return SkeletalResolution::default();
    }
    let Some(port) = port else {
        return resolve(spec, None, qfilter, physics, max_slope_cos);
    };
    let snapshot = if actor.trim().is_empty() {
        None
    } else {
        port.pose_snapshot(actor)
    };
    resolve(spec, snapshot.as_ref(), qfilter, physics, max_slope_cos)
}
