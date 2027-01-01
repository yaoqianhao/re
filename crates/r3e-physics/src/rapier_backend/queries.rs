//! Rapier 后端的过滤查询实现（P0.5a 从 `rapier_backend.rs` 拆出，守住行数阈值）。

use super::*;

fn rec_blocks(rec: &Record, filter: &QueryFilter) -> bool {
    filter.blocks(rec.collision, rec.channels, &rec.tags)
}

fn rec_senses(rec: &Record, filter: &QueryFilter) -> bool {
    filter.senses(rec.collision, rec.channels, &rec.tags)
}

fn surface_velocity_of(backend: &RapierBackend, rec: &Record) -> Vec3 {
    if rec.collision == CollisionClass::Channel && rec.kind == BodyKind::Kinematic {
        backend
            .bodies
            .get(rec.body)
            .map(|b| to_glam(b.linvel()))
            .unwrap_or(Vec3::ZERO)
    } else {
        Vec3::ZERO
    }
}

pub(super) fn overlap_capsule_filtered(
    backend: &RapierBackend,
    capsule: Capsule,
    filter: &QueryFilter,
) -> Vec<PortHit> {
    if capsule.is_degenerate() {
        return Vec::new();
    }
    let probe = ParryCapsule::new_y(capsule.half_height.abs(), capsule.radius.abs());
    let pose = Pose3::translation(capsule.center.x, capsule.center.y, capsule.center.z);
    let mut hits: Vec<PortHit> = backend
        .records
        .iter()
        .filter(|(_, rec)| rec_blocks(rec, filter))
        .filter(|(_, rec)| {
            let Some(collider) = backend.colliders.get(rec.collider) else {
                return false;
            };
            intersection_test(&pose, &probe, collider.position(), collider.shape())
                .map(|r| r.intersecting)
                .unwrap_or(false)
        })
        .map(|(handle, rec)| PortHit {
            body: handle.0,
            node: rec.node,
            distance: 0.0,
            point: capsule.center,
            normal: Vec3::ZERO,
            started_inside: true,
        })
        .collect();
    hits.sort_by_key(|h| h.node);
    hits
}

pub(super) fn sensor_overlap(
    backend: &RapierBackend,
    capsule: Capsule,
    filter: &QueryFilter,
) -> Vec<PortHit> {
    if capsule.is_degenerate() {
        return Vec::new();
    }
    let probe = ParryCapsule::new_y(capsule.half_height.abs(), capsule.radius.abs());
    let pose = Pose3::translation(capsule.center.x, capsule.center.y, capsule.center.z);
    let mut hits: Vec<PortHit> = backend
        .records
        .iter()
        .filter(|(_, rec)| rec_senses(rec, filter))
        .filter(|(_, rec)| {
            let Some(collider) = backend.colliders.get(rec.collider) else {
                return false;
            };
            intersection_test(&pose, &probe, collider.position(), collider.shape())
                .map(|r| r.intersecting)
                .unwrap_or(false)
        })
        .map(|(handle, rec)| PortHit {
            body: handle.0,
            node: rec.node,
            distance: 0.0,
            point: capsule.center,
            normal: Vec3::ZERO,
            started_inside: true,
        })
        .collect();
    hits.sort_by_key(|h| h.node);
    hits
}

pub(super) fn capsule_penetration(
    backend: &RapierBackend,
    capsule: Capsule,
    filter: &QueryFilter,
) -> Vec<PenetrationHit> {
    if capsule.is_degenerate() {
        return Vec::new();
    }
    let probe = ParryCapsule::new_y(capsule.half_height.abs(), capsule.radius.abs());
    let pose = Pose3::translation(capsule.center.x, capsule.center.y, capsule.center.z);
    let mut hits = Vec::new();
    // 隐式地面平面（Solid + ALL）：胶囊底面沉到地面以下即穿透。
    let foot = capsule.half_height.abs() + capsule.radius.abs();
    let bottom = capsule.center.y - foot;
    if bottom < backend.ground {
        hits.push(PenetrationHit {
            body: TERRAIN_BODY,
            node: TERRAIN_NODE,
            normal: Vec3::Y,
            depth: backend.ground - bottom,
        });
    }
    for (handle, rec) in backend.records.iter() {
        if !rec_blocks(rec, filter) {
            continue;
        }
        let Some(collider) = backend.colliders.get(rec.collider) else {
            continue;
        };
        let Ok(Some(c)) = contact(&pose, &probe, collider.position(), collider.shape(), 0.0) else {
            continue;
        };
        if c.dist >= 0.0 {
            continue;
        }
        let normal = to_glam(c.normal2).normalize_or_zero();
        hits.push(PenetrationHit {
            body: handle.0,
            node: rec.node,
            normal: if normal.length_squared() > 0.5 {
                normal
            } else {
                Vec3::Y
            },
            depth: -c.dist,
        });
    }
    hits.sort_by(|a, b| {
        b.depth
            .partial_cmp(&a.depth)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.node.cmp(&b.node))
    });
    hits
}

pub(super) fn sweep_capsule_filtered(
    backend: &RapierBackend,
    capsule: Capsule,
    dir: Vec3,
    max_distance: f32,
    filter: &QueryFilter,
) -> Option<PortHit> {
    if capsule.is_degenerate() || max_distance <= 0.0 {
        return None;
    }
    let d = dir.normalize_or_zero();
    if d == Vec3::ZERO {
        return None;
    }
    let probe = ParryCapsule::new_y(capsule.half_height.abs(), capsule.radius.abs());
    let pose = Pose3::translation(capsule.center.x, capsule.center.y, capsule.center.z);
    let vel = to_rapier(d * max_distance);
    let options = ShapeCastOptions {
        max_time_of_impact: 1.0,
        target_distance: 0.0,
        stop_at_penetration: true,
        compute_impact_geometry_on_penetration: true,
    };
    let mut best: Option<PortHit> = None;
    for (handle, rec) in backend.records.iter() {
        if !rec_blocks(rec, filter) {
            continue;
        }
        let Some(collider) = backend.colliders.get(rec.collider) else {
            continue;
        };
        let Ok(Some(hit)) = cast_shapes(
            &pose,
            vel,
            &probe,
            collider.position(),
            Vector::new(0.0, 0.0, 0.0),
            collider.shape(),
            options,
        ) else {
            continue;
        };
        let started_inside = matches!(hit.status, ShapeCastStatus::PenetratingOrWithinTargetDist);
        let distance = if started_inside {
            0.0
        } else {
            (hit.time_of_impact * max_distance).max(0.0)
        };
        // 起点就重叠时**也要如实给出接触法线**：贴地站立时胶囊底面与地面
        // 零间隙，parry 的预测距离会把「站在地上」报成 penetrating。若这里
        // 一律把法线伪造成 `-dir`，那脚下这块支撑面就会被上层当成墙 ——
        // 角色一落地就再也迈不开腿（B03 在 Rapier 上抓到的缺陷：抬升永远
        // 不发生、水平移动第 5 帧起全 blocked）。只有拿不到几何时才退回 -dir。
        let g = to_glam(hit.normal2).normalize_or_zero();
        let normal = if g.length_squared() > 0.5 {
            g
        } else {
            d * -1.0
        };
        let cand = PortHit {
            body: handle.0,
            node: rec.node,
            distance,
            point: capsule.center + d * distance,
            normal,
            started_inside,
        };
        if port_hit_better(&cand, best.as_ref()) {
            best = Some(cand);
        }
    }
    best
}

pub(super) fn raycast_filtered(
    backend: &RapierBackend,
    ray: &crate::port::CastRay,
    filter: &QueryFilter,
) -> Option<PortHit> {
    if ray.is_degenerate() {
        return None;
    }
    let parry_ray = ParryRay::new(to_rapier(ray.origin), to_rapier(ray.dir));
    let mut best: Option<PortHit> = None;
    for (handle, rec) in backend.records.iter() {
        if !rec_blocks(rec, filter) {
            continue;
        }
        let Some(collider) = backend.colliders.get(rec.collider) else {
            continue;
        };
        let Some(hit) = collider.shape().cast_ray_and_get_normal(
            collider.position(),
            &parry_ray,
            ray.max_distance,
            true,
        ) else {
            continue;
        };
        let distance = hit.time_of_impact;
        let cand = PortHit {
            body: handle.0,
            node: rec.node,
            distance,
            point: ray.point_at(distance),
            normal: to_glam(hit.normal).normalize_or_zero(),
            started_inside: distance <= 0.0,
        };
        if port_hit_better(&cand, best.as_ref()) {
            best = Some(cand);
        }
    }
    best
}

pub(super) fn surface_velocity(backend: &RapierBackend, handle: BodyHandle) -> Vec3 {
    backend
        .records
        .get(&handle)
        .map(|rec| surface_velocity_of(backend, rec))
        .unwrap_or(Vec3::ZERO)
}

pub(super) fn body_linear_velocity(backend: &RapierBackend, handle: BodyHandle) -> Vec3 {
    backend
        .records
        .get(&handle)
        .and_then(|rec| backend.bodies.get(rec.body))
        .map(|b| to_glam(b.linvel()))
        .unwrap_or(Vec3::ZERO)
}

pub(super) fn body_position(backend: &RapierBackend, handle: BodyHandle) -> Vec3 {
    backend
        .records
        .get(&handle)
        .and_then(|rec| backend.bodies.get(rec.body))
        .map(|b| to_glam(b.translation()))
        .unwrap_or(Vec3::ZERO)
}

pub(super) fn body_kind(backend: &RapierBackend, handle: BodyHandle) -> Option<BodyKind> {
    backend.records.get(&handle).map(|rec| rec.kind)
}

pub(super) fn set_channel_registry(backend: &mut RapierBackend, registry: ChannelRegistry) {
    backend.registry = registry;
}

pub(super) fn sample_ground_filtered(
    backend: &RapierBackend,
    x: f32,
    z: f32,
    filter: &QueryFilter,
) -> Option<GroundSample> {
    if !x.is_finite() || !z.is_finite() {
        return None;
    }
    let mut top = backend.ground + 1.0;
    for rec in backend.records.values() {
        if !rec_blocks(rec, filter) {
            continue;
        }
        if let Some(collider) = backend.colliders.get(rec.collider) {
            top = top.max(collider.compute_aabb().maxs.y);
        }
    }
    let origin = Vec3::new(x, top + 1.0, z);
    let mut best = GroundSample::flat(backend.ground);
    for (handle, rec) in backend.records.iter() {
        if !rec_blocks(rec, filter) {
            continue;
        }
        let Some(collider) = backend.colliders.get(rec.collider) else {
            continue;
        };
        // 沿 -Y 逐段下探，**只认站得住的面**（说明见原实现/测试）。
        let mut from_y = origin.y;
        for _ in 0..GROUND_PROBE_STEPS {
            let probe_origin = Vec3::new(x, from_y, z);
            let parry_ray = ParryRay::new(to_rapier(probe_origin), to_rapier(Vec3::NEG_Y));
            let max_distance = (probe_origin.y - backend.ground) + 1.0;
            // `solid = false`：下探起点就贴着上一层表面，不能一出发就自撞。
            let Some(hit) = collider.shape().cast_ray_and_get_normal(
                collider.position(),
                &parry_ray,
                max_distance,
                false,
            ) else {
                break;
            };
            let height = probe_origin.y - hit.time_of_impact;
            let normal = to_glam(hit.normal).normalize_or_zero();
            if normal.y >= GROUND_STEEP_MIN {
                if height > best.height {
                    best = GroundSample {
                        height,
                        normal,
                        body: Some(handle.0),
                        node: Some(rec.node),
                        surface_velocity: surface_velocity_of(backend, rec),
                    };
                }
                break;
            }
            // 陡面：从它下方一点点接着探，别被同一个面反复挡住。
            from_y = height - 1e-3;
        }
    }
    Some(best)
}
