//! 过滤收紧 / 频道切换后的重叠处理（契约 §6.4）。
//!
//! 触发：生效查询条件（filter 或频道）相对上一帧变化。流程：新条件
//! `capsule_overlap_filtered` → 非空则有界去穿（≤4 轮、总位移 ≤ radius×2）→
//! 成功记 `Depenetrated`；失败不瞬移，标 `overlapped` 并只允许脱出。

use glam::Vec3;
use r3e_character::CharacterConfig;
use r3e_physics::port::{PhysicsQueryPort, QueryFilter};

use crate::spec::OverlapResolve;
use crate::types::{CollisionReport, MotionEvent, MotionStats};

const MAX_DEPEN_ITERATIONS: usize = 4;
const DEPEN_MARGIN: f32 = 0.01;
const FALLBACK_PROBE_STEP: f32 = 0.05;

/// 8 个水平探测方向（固定顺序：0°,45°,…,315° 绕 +Y）+ 向上。
fn fallback_dirs() -> [Vec3; 9] {
    let mut out = [Vec3::ZERO; 9];
    for (i, slot) in out.iter_mut().take(8).enumerate() {
        let a = (i as f32) * (std::f32::consts::PI / 4.0);
        *slot = Vec3::new(a.sin(), 0.0, a.cos());
    }
    out[8] = Vec3::Y;
    out
}

fn capsule_at(config: &CharacterConfig, feet: Vec3) -> r3e_physics::port::Capsule {
    config.capsule(config.center(feet))
}

/// 真正「嵌在障碍内部」的判据：支持穿透查询的后端以穿透深度 > 0 为准，
/// 纯贴合（如站立时脚底贴地、贴着墙面）不算重叠——否则频道/过滤切换会把
/// 站在地面上的角色误判为卡死（overlap_stuck）并锁住移动。
fn has_overlap(
    feet: Vec3,
    config: &CharacterConfig,
    filter: &QueryFilter,
    port: &dyn PhysicsQueryPort,
) -> bool {
    let capsule = capsule_at(config, feet);
    if port.port_caps().penetration {
        port.capsule_penetration(&capsule, filter)
            .iter()
            .any(|p| p.depth > 1e-5)
    } else {
        !port.capsule_overlap_filtered(&capsule, filter).is_empty()
    }
}

fn dominant_escape_dir(
    feet: Vec3,
    config: &CharacterConfig,
    filter: &QueryFilter,
    port: &dyn PhysicsQueryPort,
) -> (Vec3, f32) {
    let capsule = capsule_at(config, feet);
    let mut hits = port.capsule_penetration(&capsule, filter);
    if hits.is_empty() {
        return (Vec3::ZERO, 0.0);
    }
    sort_penetration(&mut hits);
    let n = hits[0].normal.normalize_or_zero();
    (n, hits[0].depth.max(0.0))
}

fn sort_penetration(hits: &mut [r3e_physics::port::PenetrationHit]) {
    hits.sort_by(|a, b| b.depth.total_cmp(&a.depth).then(a.node.cmp(&b.node)));
}

/// 过滤/频道变化时的重叠检测与有界去穿。
///
/// 成功去穿会直接移动 `feet` 并写入 `collision.depenetrated / events / stats`；
/// 返回 `(overlapped, escape_dir)`。
#[allow(clippy::too_many_arguments)]
pub fn resolve_on_filter_change(
    feet: &mut Vec3,
    config: &CharacterConfig,
    filter: &QueryFilter,
    port: &dyn PhysicsQueryPort,
    resolve: OverlapResolve,
    stats: &mut MotionStats,
    events: &mut Vec<MotionEvent>,
    collision: &mut CollisionReport,
) -> (bool, Vec3) {
    if !has_overlap(*feet, config, filter, port) {
        return (false, Vec3::ZERO);
    }
    let caps = port.port_caps();
    let max_dep = config.radius * 2.0;

    if resolve == OverlapResolve::AllowExitOnly {
        let escape = if caps.penetration {
            dominant_escape_dir(*feet, config, filter, port).0
        } else {
            Vec3::ZERO
        };
        mark_stuck(collision, stats, events);
        return (true, escape);
    }

    if caps.penetration {
        let start = *feet;
        let mut total_dist = 0.0f32;
        let mut budget = max_dep;
        let mut last_dir = Vec3::ZERO;
        for _ in 0..MAX_DEPEN_ITERATIONS {
            let (n, depth) = dominant_escape_dir(*feet, config, filter, port);
            if n == Vec3::ZERO {
                break;
            }
            last_dir = n;
            let want = (depth + DEPEN_MARGIN).max(DEPEN_MARGIN);
            let allow = want.min(budget);
            if allow <= 1e-6 {
                break;
            }
            *feet += n * allow;
            total_dist += allow;
            budget -= allow;
            if !has_overlap(*feet, config, filter, port) {
                collision.depenetrated = true;
                collision.overlapped = false;
                stats.depenetrations += 1;
                events.push(MotionEvent::Depenetrated {
                    distance: total_dist,
                });
                return (false, Vec3::ZERO);
            }
        }
        // 失败不瞬移：退回原位并标 overlapped（只允许脱出）。
        *feet = start;
        mark_stuck(collision, stats, events);
        return (true, last_dir);
    }

    // 后端不支持 penetration：capsule_overlap_filtered + 8 水平 + 向上，固定顺序找最近空位。
    stats.filter_fallbacks += 1;
    let dirs = fallback_dirs();
    let mut step = FALLBACK_PROBE_STEP;
    while step <= max_dep + 1e-6 {
        for dir in dirs {
            let candidate = *feet + dir * step;
            if !has_overlap(candidate, config, filter, port) {
                *feet = candidate;
                collision.depenetrated = true;
                collision.overlapped = false;
                stats.depenetrations += 1;
                events.push(MotionEvent::Depenetrated { distance: step });
                return (false, Vec3::ZERO);
            }
        }
        step += FALLBACK_PROBE_STEP;
    }
    mark_stuck(collision, stats, events);
    (true, Vec3::ZERO)
}

fn mark_stuck(
    collision: &mut CollisionReport,
    stats: &mut MotionStats,
    events: &mut Vec<MotionEvent>,
) {
    collision.overlapped = true;
    stats.overlap_stuck_frames += 1;
    events.push(MotionEvent::OverlapStuck);
}

/// 已处于 `overlapped` 时只允许「脱出」：去掉朝障碍内侧的分量；方向未知时一并不动。
pub fn restrict_escape(delta: Vec3, escape_dir: Vec3) -> Vec3 {
    let n = escape_dir.normalize_or_zero();
    if n == Vec3::ZERO {
        return Vec3::ZERO;
    }
    let inward = delta.dot(n);
    if inward < 0.0 {
        delta - n * inward
    } else {
        delta
    }
}

/// 移动后复查重叠是否已解除。
pub fn still_overlapped(
    feet: Vec3,
    config: &CharacterConfig,
    filter: &QueryFilter,
    port: &dyn PhysicsQueryPort,
) -> bool {
    has_overlap(feet, config, filter, port)
}
