//! M2 F13：角色几何穿透检测编排。
//!
//! 只吃**世界空间关键点**（蒙皮顶点 / 骨骼端点）与几何实体（地形三角面、静态碰撞体
//! AABB），交给 `r3e_physics::port` 重导出的解析原语判相交；本文件只负责粗筛、
//! 逐点归并（一个关键点一帧最多记一次命中）与峰值统计。
//!
//! 与 §18.7 对齐断言的分工：对齐断言量「实体 vs 蒙皮 AABB 中心」的位移失配，属于
//! 上层装配错误；本检测器量「肉到底有没有扎进墙/地里」，是**唯一**穿模判据。
//! 检测器默认不接位移管线（被动调用）：运行时探针每帧喂采样点进来即可，关掉它
//! 不影响角色移动。

use glam::Vec3;
use r3e_core::Aabb;
use r3e_physics::port::{point_aabb_penetration, point_triangle_penetration};

/// 默认穿透容差（米）：超过它才计一次命中（与脚底判据 5 mm 同量级）。
pub const PENETRATION_TOLERANCE: f32 = 0.005;

/// 关键点类别：与 F09 / F10 的脚底锚点、骨骼世界位置同口径。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyPointKind {
    Sole,
    Toe,
    Knee,
    Elbow,
    Hand,
    WeaponTip,
    Other,
}

impl KeyPointKind {
    /// 日志 / HUD 用的稳定短名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Sole => "脚底",
            Self::Toe => "脚趾",
            Self::Knee => "膝",
            Self::Elbow => "肘",
            Self::Hand => "手",
            Self::WeaponTip => "武器端",
            Self::Other => "其他",
        }
    }
}

/// 一个待检测的蒙皮关键点（世界坐标）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyPoint {
    pub kind: KeyPointKind,
    pub world: Vec3,
}

impl KeyPoint {
    pub fn new(kind: KeyPointKind, world: Vec3) -> Self {
        Self { kind, world }
    }
}

/// 地形三角面（世界坐标）。法线按世界 +Y 朝上口径参与实体判定。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainTriangle {
    pub a: Vec3,
    pub b: Vec3,
    pub c: Vec3,
}

impl TerrainTriangle {
    pub fn new(a: Vec3, b: Vec3, c: Vec3) -> Self {
        Self { a, b, c }
    }

    /// 粗筛用轴对齐包围盒。
    fn bounds(&self) -> Aabb {
        Aabb::new(
            self.a.min(self.b).min(self.c),
            self.a.max(self.b).max(self.c),
        )
    }
}

/// 帧累计统计（HUD / 断言读取）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PenetrationStats {
    /// 调用 `tick` 的帧数。
    pub frames: u64,
    /// 累计命中的关键点数（同一关键点同帧多面命中只计一次）。
    pub hits: u64,
    /// 历史最大穿透深度（米）。
    pub max_depth: f32,
    /// 最近一帧的命中关键点数。
    pub last_hits: u32,
    /// 最近一帧最深命中的关键点类别（HUD 排查用）。
    pub last_kind: Option<KeyPointKind>,
}

/// 几何穿透检测器：被动采样，默认不影响位移管线。
#[derive(Debug, Clone, Default)]
pub struct PenetrationDetector {
    stats: PenetrationStats,
}

impl PenetrationDetector {
    pub fn new() -> Self {
        Self::default()
    }

    /// 统计快照。
    pub fn stats(&self) -> PenetrationStats {
        self.stats
    }

    pub fn hits(&self) -> u64 {
        self.stats.hits
    }

    pub fn max_depth(&self) -> f32 {
        self.stats.max_depth
    }

    /// 清空累计统计（换场景 / 重跑验收用）。
    pub fn reset(&mut self) {
        self.stats = PenetrationStats::default();
    }

    /// 采样一帧，返回本帧命中的关键点数（并累计进 [`Self::stats`]）。
    ///
    /// 地形三角面与静态盒都先做轴对齐粗筛，再做精确相交；每个关键点取它与
    /// 所有实体中的最大穿透深度，命中一次。
    pub fn sample(
        &mut self,
        points: &[KeyPoint],
        triangles: &[TerrainTriangle],
        boxes: &[Aabb],
        tolerance: f32,
    ) -> u32 {
        let tri_boxes: Vec<Aabb> = triangles.iter().map(TerrainTriangle::bounds).collect();
        let mut frame_hits = 0u32;
        let mut frame_deepest: Option<(KeyPointKind, f32)> = None;
        for point in points {
            if !point.world.is_finite() {
                continue;
            }
            let mut best: Option<f32> = None;
            for (tri, bounds) in triangles.iter().zip(tri_boxes.iter()) {
                // 粗筛：点的 xz 落在三角面包围盒外就不可能投影在三角形内；
                // 高于三角面最高点也不可能在其下方（容差一并让开）。
                if point.world.x < bounds.min.x
                    || point.world.x > bounds.max.x
                    || point.world.z < bounds.min.z
                    || point.world.z > bounds.max.z
                    || point.world.y > bounds.max.y + tolerance.max(0.0)
                {
                    continue;
                }
                if let Some(depth) =
                    point_triangle_penetration(point.world, tri.a, tri.b, tri.c, tolerance)
                {
                    best = Some(best.map_or(depth, |b| b.max(depth)));
                }
            }
            for b in boxes {
                if point.world.x < b.min.x
                    || point.world.x > b.max.x
                    || point.world.y < b.min.y
                    || point.world.y > b.max.y
                    || point.world.z < b.min.z
                    || point.world.z > b.max.z
                {
                    continue;
                }
                if let Some(depth) = point_aabb_penetration(point.world, b, tolerance) {
                    best = Some(best.map_or(depth, |cur| cur.max(depth)));
                }
            }
            if let Some(depth) = best {
                frame_hits += 1;
                self.stats.hits += 1;
                if frame_deepest.map_or(true, |(_, d)| depth > d) {
                    frame_deepest = Some((point.kind, depth));
                }
                if depth.is_finite() && depth > self.stats.max_depth {
                    self.stats.max_depth = depth;
                }
            }
        }
        self.stats.frames += 1;
        self.stats.last_hits = frame_hits;
        self.stats.last_kind = frame_deepest.map(|(k, _)| k);
        frame_hits
    }

    /// 用默认容差 [`PENETRATION_TOLERANCE`] 采样一帧。
    pub fn tick(
        &mut self,
        points: &[KeyPoint],
        triangles: &[TerrainTriangle],
        boxes: &[Aabb],
    ) -> u32 {
        self.sample(points, triangles, boxes, PENETRATION_TOLERANCE)
    }
}
