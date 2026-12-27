//! 合成物理查询端口：AABB 世界（地面 + 可配置门类/频道/标签的盒体），
//! 记录查询调用次数以验证预算。
#![allow(dead_code)]

use std::cell::Cell;

use glam::Vec3;
use r3e_action_motion::{MotionCommand, MotionOutput, MotionRuntime, MotionSpec};
use r3e_core::{ChannelMask, CollisionClass, NodeId};
use r3e_physics::port::{
    Capsule, CapsulePort, GroundPort, GroundSample, PenetrationHit, PhysicsQueryPort, PortCaps,
    PortHit, QueryFilter, RaycastPort,
};

#[derive(Clone)]
pub struct BoxObj {
    pub min: Vec3,
    pub max: Vec3,
    pub class: CollisionClass,
    pub channels: ChannelMask,
    pub tags: Vec<String>,
    pub node: NodeId,
    pub body: u64,
    pub surface_velocity: Vec3,
}

impl BoxObj {
    pub fn new(min: Vec3, max: Vec3, class: CollisionClass) -> Self {
        Self {
            min,
            max,
            class,
            channels: ChannelMask::DEFAULT,
            tags: Vec::new(),
            node: 1,
            body: 1,
            surface_velocity: Vec3::ZERO,
        }
    }

    pub fn solid(min: Vec3, max: Vec3) -> Self {
        Self::new(min, max, CollisionClass::Solid)
    }

    pub fn channel(min: Vec3, max: Vec3, channel: &str) -> Self {
        Self {
            channels: named_channel(channel),
            ..Self::new(min, max, CollisionClass::Channel)
        }
    }

    pub fn sensor(min: Vec3, max: Vec3, channel: &str) -> Self {
        Self {
            channels: named_channel(channel),
            ..Self::new(min, max, CollisionClass::Sensor)
        }
    }

    pub fn with_node(mut self, node: NodeId) -> Self {
        self.node = node;
        self.body = node + 100;
        self
    }

    pub fn with_tag(mut self, tag: &str) -> Self {
        self.tags.push(tag.to_string());
        self
    }

    pub fn with_velocity(mut self, v: Vec3) -> Self {
        self.surface_velocity = v;
        self
    }
}

pub struct FakeWorld {
    pub boxes: Vec<BoxObj>,
    pub caps: PortCaps,
    /// 地面（node==0 的盒体）法线；默认 +Y，可设为斜面法线测斜坡姿态。
    pub ground_normal: Vec3,
    pub overlap_calls: Cell<u64>,
    pub overlap_filtered_calls: Cell<u64>,
    pub sweep_calls: Cell<u64>,
    pub penetration_calls: Cell<u64>,
    pub sensor_calls: Cell<u64>,
    /// 模拟真实 diffs/穿透后端：重叠查询把「贴合」（如脚底贴地）算命中，穿透查询不算。
    pub touch_only_overlap: bool,
}

impl Default for FakeWorld {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeWorld {
    pub fn new() -> Self {
        let ground = BoxObj {
            min: Vec3::new(-1.0e4, -1.0e4, -1.0e4),
            max: Vec3::new(1.0e4, 0.0, 1.0e4),
            class: CollisionClass::Solid,
            channels: ChannelMask::ALL,
            tags: Vec::new(),
            node: 0,
            body: 0,
            surface_velocity: Vec3::ZERO,
        };
        Self {
            boxes: vec![ground],
            caps: PortCaps::FULL,
            ground_normal: Vec3::Y,
            overlap_calls: Cell::new(0),
            overlap_filtered_calls: Cell::new(0),
            sweep_calls: Cell::new(0),
            penetration_calls: Cell::new(0),
            sensor_calls: Cell::new(0),
            touch_only_overlap: false,
        }
    }

    /// 让重叠查询额外报一个「只贴合、无穿透深度」的地面命中（node=0）。
    pub fn with_touch_only_overlap(mut self, on: bool) -> Self {
        self.touch_only_overlap = on;
        self
    }

    pub fn with_boxes(mut self, boxes: impl IntoIterator<Item = BoxObj>) -> Self {
        self.boxes.extend(boxes);
        self
    }

    pub fn with_caps(mut self, caps: PortCaps) -> Self {
        self.caps = caps;
        self
    }

    pub fn with_ground_normal(mut self, normal: Vec3) -> Self {
        self.ground_normal = normal.normalize_or_zero();
        self
    }

    pub fn reset_counts(&self) {
        self.overlap_calls.set(0);
        self.overlap_filtered_calls.set(0);
        self.sweep_calls.set(0);
        self.penetration_calls.set(0);
        self.sensor_calls.set(0);
    }
}

fn aabb_intersects(a_min: Vec3, a_max: Vec3, b_min: Vec3, b_max: Vec3) -> bool {
    a_min.x < b_max.x
        && a_max.x > b_min.x
        && a_min.y < b_max.y
        && a_max.y > b_min.y
        && a_min.z < b_max.z
        && a_max.z > b_min.z
}

fn capsule_half(capsule: &Capsule) -> Vec3 {
    let r = capsule.radius.abs();
    Vec3::new(r, capsule.half_height.abs() + r, r)
}

fn inside_expanded(center: Vec3, half: Vec3, b_min: Vec3, b_max: Vec3) -> bool {
    let emin = b_min - half;
    let emax = b_max + half;
    center.x > emin.x
        && center.x < emax.x
        && center.y > emin.y
        && center.y < emax.y
        && center.z > emin.z
        && center.z < emax.z
}

fn outward_normal(center: Vec3, half: Vec3, b: &BoxObj) -> (Vec3, f32) {
    let emin = b.min - half;
    let emax = b.max + half;
    let mut axis = 0usize;
    let mut best = f32::INFINITY;
    let mut sign = 1.0f32;
    for i in 0..3 {
        let lo = center[i] - emin[i];
        let hi = emax[i] - center[i];
        if lo < best {
            best = lo;
            axis = i;
            sign = -1.0;
        }
        if hi < best {
            best = hi;
            axis = i;
            sign = 1.0;
        }
    }
    let mut n = Vec3::ZERO;
    n[axis] = sign;
    (n, best.max(0.0))
}

fn sweep_box(
    center: Vec3,
    half: Vec3,
    dir: Vec3,
    max_dist: f32,
    b: &BoxObj,
) -> Option<(f32, Vec3, bool)> {
    let emin = b.min - half;
    let emax = b.max + half;
    if inside_expanded(center, half, b.min, b.max) {
        let (n, _) = outward_normal(center, half, b);
        return Some((0.0, n, true));
    }
    let mut t_enter = 0.0f32;
    let mut t_exit = max_dist;
    let mut entry_axis: Option<usize> = None;
    for i in 0..3 {
        let d = dir[i];
        if d.abs() < 1e-8 {
            if center[i] < emin[i] || center[i] > emax[i] {
                return None;
            }
            continue;
        }
        let t1 = (emin[i] - center[i]) / d;
        let t2 = (emax[i] - center[i]) / d;
        let (tmin, tmax) = if t1 <= t2 { (t1, t2) } else { (t2, t1) };
        if tmin > t_enter || entry_axis.is_none() {
            t_enter = tmin;
            entry_axis = Some(i);
        }
        t_exit = t_exit.min(tmax);
        if t_enter > t_exit {
            return None;
        }
    }
    let axis = entry_axis?;
    if t_enter < 0.0 || t_enter > max_dist {
        return None;
    }
    let mut n = Vec3::ZERO;
    n[axis] = if dir[axis] > 0.0 { -1.0 } else { 1.0 };
    Some((t_enter, n, false))
}

impl RaycastPort for FakeWorld {}

impl CapsulePort for FakeWorld {
    fn capsule_overlap(&self, capsule: &Capsule) -> Vec<PortHit> {
        self.overlap_calls.set(self.overlap_calls.get() + 1);
        let filter = QueryFilter::default();
        self.capsule_overlap_filtered_impl(capsule, &filter)
    }

    fn capsule_sweep(&self, capsule: &Capsule, dir: Vec3, max_distance: f32) -> Option<PortHit> {
        let filter = QueryFilter::default();
        self.capsule_sweep_impl(capsule, dir, max_distance, &filter)
    }

    fn capsule_overlap_filtered(&self, capsule: &Capsule, filter: &QueryFilter) -> Vec<PortHit> {
        self.overlap_filtered_calls
            .set(self.overlap_filtered_calls.get() + 1);
        if capsule.is_degenerate() {
            return Vec::new();
        }
        self.capsule_overlap_filtered_impl(capsule, filter)
    }

    fn capsule_sweep_filtered(
        &self,
        capsule: &Capsule,
        dir: Vec3,
        max_distance: f32,
        filter: &QueryFilter,
    ) -> Option<PortHit> {
        self.sweep_calls.set(self.sweep_calls.get() + 1);
        if capsule.is_degenerate() {
            return None;
        }
        self.capsule_sweep_impl(capsule, dir, max_distance, filter)
    }

    fn capsule_penetration(&self, capsule: &Capsule, filter: &QueryFilter) -> Vec<PenetrationHit> {
        self.penetration_calls.set(self.penetration_calls.get() + 1);
        if !self.caps.is_empty() && !self.caps.penetration {
            return Vec::new();
        }
        let half = capsule_half(capsule);
        let mut out = Vec::new();
        for b in &self.boxes {
            if !filter.blocks(b.class, b.channels, &b.tags) {
                continue;
            }
            if !inside_expanded(capsule.center, half, b.min, b.max) {
                continue;
            }
            let (normal, depth) = outward_normal(capsule.center, half, b);
            out.push(PenetrationHit {
                body: b.body,
                node: b.node,
                normal,
                depth,
            });
        }
        out
    }

    fn sensor_overlap(&self, capsule: &Capsule, filter: &QueryFilter) -> Vec<PortHit> {
        self.sensor_calls.set(self.sensor_calls.get() + 1);
        if !self.caps.is_empty() && !self.caps.sensors {
            return Vec::new();
        }
        let half = capsule_half(capsule);
        let (amin, amax) = (capsule.center - half, capsule.center + half);
        let mut out = Vec::new();
        for b in &self.boxes {
            if !filter.senses(b.class, b.channels, &b.tags) {
                continue;
            }
            if !aabb_intersects(amin, amax, b.min, b.max) {
                continue;
            }
            out.push(PortHit {
                body: b.body,
                node: b.node,
                distance: 0.0,
                point: capsule.center,
                normal: Vec3::ZERO,
                started_inside: true,
            });
        }
        out
    }
}

impl FakeWorld {
    fn capsule_overlap_filtered_impl(
        &self,
        capsule: &Capsule,
        filter: &QueryFilter,
    ) -> Vec<PortHit> {
        let half = capsule_half(capsule);
        let mut out = Vec::new();
        for b in &self.boxes {
            if !filter.blocks(b.class, b.channels, &b.tags) {
                continue;
            }
            if !inside_expanded(capsule.center, half, b.min, b.max) {
                continue;
            }
            let (normal, _) = outward_normal(capsule.center, half, b);
            out.push(PortHit {
                body: b.body,
                node: b.node,
                distance: 0.0,
                point: capsule.center,
                normal,
                started_inside: true,
            });
        }
        if self.touch_only_overlap && !out.iter().any(|h| h.node == 0) {
            out.push(PortHit {
                body: 0,
                node: 0,
                distance: 0.0,
                point: capsule.center,
                normal: Vec3::Y,
                started_inside: false,
            });
        }
        out.sort_by_key(|h| h.node);
        out
    }

    fn capsule_sweep_impl(
        &self,
        capsule: &Capsule,
        dir: Vec3,
        max_distance: f32,
        filter: &QueryFilter,
    ) -> Option<PortHit> {
        let d = dir.normalize_or_zero();
        if d == Vec3::ZERO || !max_distance.is_finite() || max_distance <= 0.0 {
            return None;
        }
        let half = capsule_half(capsule);
        let mut hits: Vec<(u8, f32, NodeId, PortHit)> = Vec::new();
        for b in &self.boxes {
            if !filter.blocks(b.class, b.channels, &b.tags) {
                continue;
            }
            let Some((t, mut n, started_inside)) =
                sweep_box(capsule.center, half, d, max_distance, b)
            else {
                continue;
            };
            if b.node == 0 && n.y > 0.0 {
                n = self.ground_normal;
            }
            let hit = PortHit {
                body: b.body,
                node: b.node,
                distance: t,
                point: capsule.center + d * t,
                normal: n,
                started_inside,
            };
            let order = if started_inside { 0u8 } else { 1u8 };
            hits.push((order, t, b.node, hit));
        }
        // 起点重叠优先；否则取最近距离，同距离按 node 升序。
        hits.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        hits.into_iter().next().map(|(_, _, _, h)| h)
    }
}

impl GroundPort for FakeWorld {
    fn sample_ground(&self, x: f32, z: f32) -> Option<GroundSample> {
        self.sample_ground_filtered(x, z, &QueryFilter::default())
    }

    fn sample_ground_filtered(&self, x: f32, z: f32, filter: &QueryFilter) -> Option<GroundSample> {
        if !x.is_finite() || !z.is_finite() {
            return None;
        }
        let mut best = GroundSample::flat(0.0);
        best.normal = self.ground_normal;
        for b in &self.boxes {
            if b.node == 0 {
                continue;
            }
            if !filter.blocks(b.class, b.channels, &b.tags) {
                continue;
            }
            if x < b.min.x || x > b.max.x || z < b.min.z || z > b.max.z {
                continue;
            }
            if b.max.y > best.height {
                best = GroundSample {
                    height: b.max.y,
                    normal: Vec3::Y,
                    body: Some(b.body),
                    node: Some(b.node),
                    surface_velocity: b.surface_velocity,
                };
            }
        }
        Some(best)
    }
}

impl PhysicsQueryPort for FakeWorld {
    fn port_caps(&self) -> PortCaps {
        self.caps
    }

    fn surface_velocity(&self, body: u64) -> Vec3 {
        self.boxes
            .iter()
            .find(|b| b.body == body)
            .map(|b| b.surface_velocity)
            .unwrap_or(Vec3::ZERO)
    }
}

/// 测试用命名频道掩码（固定注册表 `["red", "blue"]`，保证盒体与运行期同 bit 空间）。
pub fn named_channel(name: &str) -> ChannelMask {
    let reg = r3e_core::ChannelRegistry::from_names(["red", "blue"]).unwrap();
    ChannelMask::from_names(&[name.to_string()], &reg).unwrap()
}

/// 最小可用测试模板（id 非空；固定半径 0.35 等几何便于断言）。
pub fn test_spec() -> MotionSpec {
    MotionSpec {
        id: "test".to_string(),
        character: r3e_core::CharacterSpec {
            radius: 0.35,
            height: 1.8,
            slope_limit_deg: 45.0,
            step_height: 0.35,
            snap_distance: 0.4,
            max_penetration: 0.02,
            ..r3e_core::CharacterSpec::default()
        },
        ..MotionSpec::default()
    }
}

pub fn cmd(dt: f32) -> MotionCommand {
    MotionCommand {
        dt,
        ..MotionCommand::default()
    }
}

pub fn step_n(
    rt: &mut MotionRuntime,
    world: &FakeWorld,
    command: &MotionCommand,
    n: usize,
) -> MotionOutput {
    let mut out = rt.step(command, world);
    for _ in 1..n {
        out = rt.step(command, world);
    }
    out
}
