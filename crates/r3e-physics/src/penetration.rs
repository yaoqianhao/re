//! F13 几何穿透原语：点-三角面（地形实体）与点-轴对齐盒（场景碰撞体）。
//!
//! 只做**几何相交**判定，不依赖渲染网格或 AABB 中心偏差：调用方把蒙皮关键点
//! （脚底、脚趾、膝、肘、手、武器端点）的世界坐标传进来，按「严格进入实体且
//! 超过容差」返回穿透深度（米）；在表面、贴近表面、或只是擦过都不算命中。
//!
//! 与 Rapier 的分工：角色位移仍走 Rapier 胶囊扫掠；本模块服务「不穿模」诊断，
//! 输入是渲染/动画算出的世界点，所以用纯解析原语，保证无物理后端时也能跑。

use glam::Vec3;
use r3e_core::Aabb;

/// 三角形内部判定用的重心容差（避免接缝/边界上的数值抖动）。
const EDGE_EPS: f32 = 1e-5;

/// 点到三角形所在平面的投影是否落在三角形内（含边界容差）。
fn projected_inside(q: Vec3, a: Vec3, b: Vec3, c: Vec3, n: Vec3) -> bool {
    // 用三角形平面内的二维重心坐标判内外；n 为单位法线，ex/ey 是平面内的正交基。
    let ex = (b - a).cross(n).normalize_or_zero();
    let ey = n.cross(ex);
    if ex.length_squared() <= 1e-12 || ey.length_squared() <= 1e-12 {
        return false;
    }
    let to2 = |p: Vec3| glam::Vec2::new(p.dot(ex), p.dot(ey));
    let (a2, b2, c2, q2) = (to2(a), to2(b), to2(c), to2(q));
    let v0 = b2 - a2;
    let v1 = c2 - a2;
    let v2 = q2 - a2;
    let d00 = v0.dot(v0);
    let d01 = v0.dot(v1);
    let d11 = v1.dot(v1);
    let d20 = v2.dot(v0);
    let d21 = v2.dot(v1);
    let denom = d00 * d11 - d01 * d01;
    if denom.abs() <= 1e-12 {
        return false;
    }
    let v = (d11 * d20 - d01 * d21) / denom;
    let w = (d00 * d21 - d01 * d20) / denom;
    let u = 1.0 - v - w;
    u >= -EDGE_EPS && v >= -EDGE_EPS && w >= -EDGE_EPS
}

/// 点相对三角形实体的穿透深度（米）。
///
/// 三角形法线**按世界 +Y 朝上**取（地形三角面口径）：点在三角形平面下方且其
/// 平面投影落在三角形投影内、低于表面超过 `tolerance` 时返回 `Some(depth)`。
/// 点在表面上方 / 刚好贴合 / 落在三角形外 / 数据退化或非有限 → `None`。
///
/// 地形接缝处三角形共享边：点正好在缝上时投影落在两个三角形的边界上，但只有
/// 低于表面超过容差才会命中；与表面贴合时两侧都返回 `None`，不会误报。
pub fn point_triangle_penetration(
    point: Vec3,
    a: Vec3,
    b: Vec3,
    c: Vec3,
    tolerance: f32,
) -> Option<f32> {
    if !point.is_finite() || !a.is_finite() || !b.is_finite() || !c.is_finite() {
        return None;
    }
    let tol = if tolerance.is_finite() {
        tolerance.max(0.0)
    } else {
        0.0
    };
    let mut n = (b - a).cross(c - a);
    let len = n.length();
    if !len.is_finite() || len <= 1e-10 {
        return None;
    }
    n /= len;
    if n.y < 0.0 {
        n = -n;
    }
    let signed = (point - a).dot(n);
    // signed > 0：在表面上方；abs <= tol：仍在容差带内，不算穿透。
    if signed >= -tol {
        return None;
    }
    let q = point - n * signed;
    if !projected_inside(q, a, b, c, n) {
        return None;
    }
    Some(-signed)
}

/// 点相对轴对齐盒实体的穿透深度（米）= 点到最近盒面的内向距离。
///
/// 点必须**严格位于盒内**且离每个面都超过 `tolerance`；返回六面中最小内距。
/// 盒为空 / 数据非有限 / 点在盒外或贴近表面 → `None`。
pub fn point_aabb_penetration(point: Vec3, aabb: &Aabb, tolerance: f32) -> Option<f32> {
    if !point.is_finite() || aabb.is_empty() || !aabb.min.is_finite() || !aabb.max.is_finite() {
        return None;
    }
    let tol = if tolerance.is_finite() {
        tolerance.max(0.0)
    } else {
        0.0
    };
    let d = (point - aabb.min).min(aabb.max - point);
    let depth = d.min_element();
    if depth.is_finite() && depth > tol {
        Some(depth)
    } else {
        None
    }
}
