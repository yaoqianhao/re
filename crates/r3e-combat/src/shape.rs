//! 战斗体积几何：局部定义、世界变换、保守扫掠、AABB 与解析窄相。
//!
//! 全部纯函数、无随机、不依赖物理后端；同一输入必得同一结果。

use glam::{EulerRot, Mat4, Quat, Vec3};

use crate::schema::CombatShapeDef;

/// 局部/世界通用战斗体积形状；局部空间下由 offset + rotation 定位。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CombatShape {
    Sphere {
        radius: f32,
    },
    /// 任意方向线段胶囊：a/b 为局部空间两个端点，两端半径 radius。
    Capsule {
        a: Vec3,
        b: Vec3,
        radius: f32,
    },
    /// 有向盒：以 offset 为中心、rotation 旋转、half_extents 为三轴半长。
    Box {
        half_extents: Vec3,
    },
}

impl From<&CombatShapeDef> for CombatShape {
    fn from(def: &CombatShapeDef) -> Self {
        match def {
            CombatShapeDef::Sphere { radius } => Self::Sphere { radius: *radius },
            CombatShapeDef::Capsule { a, b, radius } => Self::Capsule {
                a: Vec3::from_array(*a),
                b: Vec3::from_array(*b),
                radius: *radius,
            },
            CombatShapeDef::Box { half_extents } => Self::Box {
                half_extents: Vec3::from_array(*half_extents),
            },
        }
    }
}

/// 轴向包围盒（世界空间）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn from_point(p: Vec3) -> Self {
        Self { min: p, max: p }
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    pub fn intersects(&self, other: &Self) -> bool {
        self.min.x <= other.max.x
            && self.max.x >= other.min.x
            && self.min.y <= other.max.y
            && self.max.y >= other.min.y
            && self.min.z <= other.max.z
            && self.max.z >= other.min.z
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    pub fn half_extents(&self) -> Vec3 {
        (self.max - self.min) * 0.5
    }
}

/// 世界空间体积（旋转/平移已烘焙）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WorldShape {
    Sphere {
        center: Vec3,
        radius: f32,
    },
    Capsule {
        a: Vec3,
        b: Vec3,
        radius: f32,
    },
    Box {
        center: Vec3,
        /// 正交归一化三轴（盒局部 x / y / z 在世界空间的方向）。
        axes: [Vec3; 3],
        half_extents: Vec3,
    },
}

/// Euler YXZ（yaw, pitch, roll，单位度，与运动模板朝向约定一致：+Z 为 0°）。
pub fn rotation_yxz(deg: [f32; 3]) -> Quat {
    Quat::from_euler(
        EulerRot::YXZ,
        deg[0].to_radians(),
        deg[1].to_radians(),
        deg[2].to_radians(),
    )
}

/// 由根/附着点基矩阵 + 局部偏移/旋转构造体积世界矩阵（忽略基矩阵缩放，只取旋转与平移）。
pub fn volume_world_matrix(base: Mat4, offset: [f32; 3], rotation_deg: [f32; 3]) -> Mat4 {
    let (_, rot, trans) = base.to_scale_rotation_translation();
    let t = trans + rot * Vec3::from_array(offset);
    Mat4::from_rotation_translation(rot * rotation_yxz(rotation_deg), t)
}

impl CombatShape {
    /// 局部体积变换到世界空间（只使用基矩阵的旋转平移分量，避免非均匀缩放使形状畸变）。
    pub fn to_world(&self, base: Mat4, offset: [f32; 3], rotation_deg: [f32; 3]) -> WorldShape {
        let m = volume_world_matrix(base, offset, rotation_deg);
        let (_, rot, trans) = m.to_scale_rotation_translation();
        match *self {
            Self::Sphere { radius } => WorldShape::Sphere {
                center: trans,
                radius,
            },
            Self::Capsule { a, b, radius } => WorldShape::Capsule {
                a: trans + rot * a,
                b: trans + rot * b,
                radius,
            },
            Self::Box { half_extents } => WorldShape::Box {
                center: trans,
                axes: [rot * Vec3::X, rot * Vec3::Y, rot * Vec3::Z],
                half_extents,
            },
        }
    }

    /// 局部参数合法性检查（返回错误说明）。
    pub fn validate(&self) -> Result<(), &'static str> {
        match *self {
            Self::Sphere { radius } => {
                if !radius.is_finite() || radius <= 0.0 {
                    return Err("sphere.radius 必须 > 0 且有限");
                }
                if radius > 10.0 {
                    return Err("sphere.radius 超过上限 10 m");
                }
                Ok(())
            }
            Self::Capsule { a, b, radius } => {
                if !radius.is_finite() || radius <= 0.0 {
                    return Err("capsule.radius 必须 > 0 且有限");
                }
                if radius > 10.0 {
                    return Err("capsule.radius 超过上限 10 m");
                }
                if !a.is_finite() || !b.is_finite() {
                    return Err("capsule.a/b 必须有限");
                }
                if a == b {
                    return Err("capsule 两端点不能重合");
                }
                if (b - a).length() * 0.5 > 10.0 || (a.length() > 20.0 || b.length() > 20.0) {
                    return Err("capsule 端点超出上限");
                }
                Ok(())
            }
            Self::Box { half_extents } => {
                if !half_extents.is_finite()
                    || half_extents.x <= 0.0
                    || half_extents.y <= 0.0
                    || half_extents.z <= 0.0
                {
                    return Err("box.half_extents 每轴必须 > 0 且有限");
                }
                if half_extents.x > 10.0 || half_extents.y > 10.0 || half_extents.z > 10.0 {
                    return Err("box.half_extents 每轴不得超过 10 m");
                }
                Ok(())
            }
        }
    }
}

impl WorldShape {
    pub fn center(&self) -> Vec3 {
        match *self {
            Self::Sphere { center, .. } => center,
            Self::Capsule { a, b, .. } => (a + b) * 0.5,
            Self::Box { center, .. } => center,
        }
    }

    pub fn aabb(&self) -> Aabb {
        match *self {
            Self::Sphere { center, radius } => Aabb {
                min: center - Vec3::splat(radius),
                max: center + Vec3::splat(radius),
            },
            Self::Capsule { a, b, radius } => {
                let r = Vec3::splat(radius);
                Aabb {
                    min: a.min(b) - r,
                    max: a.max(b) + r,
                }
            }
            Self::Box {
                center,
                axes,
                half_extents,
            } => {
                let ext = Vec3::new(
                    axes[0].x.abs() * half_extents.x
                        + axes[1].x.abs() * half_extents.y
                        + axes[2].x.abs() * half_extents.z,
                    axes[0].y.abs() * half_extents.x
                        + axes[1].y.abs() * half_extents.y
                        + axes[2].y.abs() * half_extents.z,
                    axes[0].z.abs() * half_extents.x
                        + axes[1].z.abs() * half_extents.y
                        + axes[2].z.abs() * half_extents.z,
                );
                Aabb {
                    min: center - ext,
                    max: center + ext,
                }
            }
        }
    }

    /// 保守扫掠体：包含上一帧与当前帧体积（球 → 胶囊；胶囊 → 加长胶囊；盒 → 双帧 AABB 并集盒）。
    pub fn swept(prev: &Self, curr: &Self) -> Self {
        match (prev, curr) {
            (
                Self::Sphere {
                    center: c0,
                    radius: r,
                },
                Self::Sphere { center: c1, .. },
            ) => Self::Capsule {
                a: *c0,
                b: *c1,
                radius: *r,
            },
            (
                Self::Capsule {
                    a: a0,
                    b: b0,
                    radius: r,
                },
                Self::Capsule { a: a1, b: b1, .. },
            ) => {
                let h0 = (*b0 - *a0).length() * 0.5;
                let h1 = (*b1 - *a1).length() * 0.5;
                Self::Capsule {
                    a: (*a0 + *b0) * 0.5,
                    b: (*a1 + *b1) * 0.5,
                    radius: *r + h0.max(h1),
                }
            }
            _ => {
                let u = prev.aabb().union(curr.aabb());
                Self::Box {
                    center: u.center(),
                    axes: [Vec3::X, Vec3::Y, Vec3::Z],
                    half_extents: u.half_extents(),
                }
            }
        }
    }

    /// 朝向 `toward` 的表面最近点（用于命中点）。
    pub fn surface_point_towards(&self, toward: Vec3) -> Vec3 {
        match *self {
            Self::Sphere { center, radius } => {
                let d = toward - center;
                if d.length_squared() > 1e-12 {
                    center + d.normalize() * radius
                } else {
                    center
                }
            }
            Self::Capsule { a, b, radius } => {
                let c = closest_point_on_segment(toward, a, b);
                let d = toward - c;
                if d.length_squared() > 1e-12 {
                    c + d.normalize() * radius
                } else {
                    c
                }
            }
            Self::Box {
                center,
                axes,
                half_extents,
            } => {
                let local = world_to_local(toward, center, &axes);
                let clamped = Vec3::new(
                    local.x.clamp(-half_extents.x, half_extents.x),
                    local.y.clamp(-half_extents.y, half_extents.y),
                    local.z.clamp(-half_extents.z, half_extents.z),
                );
                center + axes[0] * clamped.x + axes[1] * clamped.y + axes[2] * clamped.z
            }
        }
    }

    /// 窄相交检测；相交返回近似穿透深度（>= 0），不相交返回 `None`。
    pub fn overlap(&self, other: &Self) -> Option<f32> {
        use WorldShape::*;
        match (self, other) {
            (
                Sphere {
                    center: c1,
                    radius: r1,
                },
                Sphere {
                    center: c2,
                    radius: r2,
                },
            ) => {
                let d = (*c1 - *c2).length();
                let rsum = *r1 + *r2;
                (d <= rsum).then_some(rsum - d)
            }
            (Sphere { center, radius }, Capsule { a, b, radius: cr })
            | (Capsule { a, b, radius: cr }, Sphere { center, radius }) => {
                let d = (*center - closest_point_on_segment(*center, *a, *b)).length();
                let rsum = *radius + *cr;
                (d <= rsum).then_some(rsum - d)
            }
            (
                Capsule {
                    a: a1,
                    b: b1,
                    radius: r1,
                },
                Capsule {
                    a: a2,
                    b: b2,
                    radius: r2,
                },
            ) => {
                let d = segment_segment_distance(*a1, *b1, *a2, *b2);
                let rsum = *r1 + *r2;
                (d <= rsum).then_some(rsum - d)
            }
            (
                Box {
                    center,
                    axes,
                    half_extents,
                },
                Sphere { center: sc, radius },
            )
            | (
                Sphere { center: sc, radius },
                Box {
                    center,
                    axes,
                    half_extents,
                },
            ) => {
                let local = world_to_local(*sc, *center, axes);
                let clamped = Vec3::new(
                    local.x.clamp(-half_extents.x, half_extents.x),
                    local.y.clamp(-half_extents.y, half_extents.y),
                    local.z.clamp(-half_extents.z, half_extents.z),
                );
                let d = (local - clamped).length();
                (d <= *radius).then_some(radius - d)
            }
            (
                Box {
                    center,
                    axes,
                    half_extents,
                },
                Capsule { a, b, radius },
            )
            | (
                Capsule { a, b, radius },
                Box {
                    center,
                    axes,
                    half_extents,
                },
            ) => {
                // 保守近似：线段采样点 + 盒 8 角点分别做球/盒测试，取最大穿透深度。
                let mut best: Option<f32> = None;
                let sample_box = |p: Vec3| -> Option<f32> {
                    let local = world_to_local(p, *center, axes);
                    let clamped = Vec3::new(
                        local.x.clamp(-half_extents.x, half_extents.x),
                        local.y.clamp(-half_extents.y, half_extents.y),
                        local.z.clamp(-half_extents.z, half_extents.z),
                    );
                    let d = (local - clamped).length();
                    (d <= *radius).then_some(radius - d)
                };
                for i in 0..=8 {
                    let t = i as f32 / 8.0;
                    if let Some(depth) = sample_box(a.lerp(*b, t)) {
                        best = Some(best.map_or(depth, |m: f32| m.max(depth)));
                    }
                }
                for ix in [-1.0f32, 1.0] {
                    for iy in [-1.0f32, 1.0] {
                        for iz in [-1.0f32, 1.0] {
                            let p = *center
                                + axes[0] * (half_extents.x * ix)
                                + axes[1] * (half_extents.y * iy)
                                + axes[2] * (half_extents.z * iz);
                            let d = distance_point_segment(p, *a, *b);
                            if d <= *radius {
                                let depth = radius - d;
                                best = Some(best.map_or(depth, |m: f32| m.max(depth)));
                            }
                        }
                    }
                }
                best
            }
            (
                Box {
                    center: c1,
                    axes: ax1,
                    half_extents: h1,
                },
                Box {
                    center: c2,
                    axes: ax2,
                    half_extents: h2,
                },
            ) => sat_box_box(*c1, *ax1, *h1, *c2, *ax2, *h2),
        }
    }
}

fn world_to_local(p: Vec3, center: Vec3, axes: &[Vec3; 3]) -> Vec3 {
    let d = p - center;
    Vec3::new(d.dot(axes[0]), d.dot(axes[1]), d.dot(axes[2]))
}

pub fn closest_point_on_segment(p: Vec3, a: Vec3, b: Vec3) -> Vec3 {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 <= 1e-12 {
        return a;
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    a + ab * t
}

fn distance_point_segment(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    (p - closest_point_on_segment(p, a, b)).length()
}

/// 线段-线段最近距离（Ericson, Real-Time Collision Detection）。
pub fn segment_segment_distance(p1: Vec3, q1: Vec3, p2: Vec3, q2: Vec3) -> f32 {
    const EPS: f32 = 1e-8;
    let d1 = q1 - p1;
    let d2 = q2 - p2;
    let r = p1 - p2;
    let a = d1.dot(d1);
    let e = d2.dot(d2);
    let f = d2.dot(r);
    let (s, t);
    if a <= EPS && e <= EPS {
        return r.length();
    }
    if a <= EPS {
        s = 0.0;
        t = (f / e).clamp(0.0, 1.0);
    } else {
        let c = d1.dot(r);
        if e <= EPS {
            t = 0.0;
            s = (-c / a).clamp(0.0, 1.0);
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let mut s_ = if denom > EPS {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut t_ = (b * s_ + f) / e;
            if t_ < 0.0 {
                t_ = 0.0;
                s_ = (-c / a).clamp(0.0, 1.0);
            } else if t_ > 1.0 {
                t_ = 1.0;
                s_ = ((b - c) / a).clamp(0.0, 1.0);
            }
            s = s_;
            t = t_;
        }
    }
    let c1 = p1 + d1 * s;
    let c2 = p2 + d2 * t;
    (c1 - c2).length()
}

/// 15 轴 SAT：OBB × OBB；相交返回最小重叠量，分离返回 `None`。
fn sat_box_box(
    c1: Vec3,
    ax1: [Vec3; 3],
    h1: Vec3,
    c2: Vec3,
    ax2: [Vec3; 3],
    h2: Vec3,
) -> Option<f32> {
    let h1 = h1.to_array();
    let h2 = h2.to_array();
    let d = c2 - c1;
    let mut axes: Vec<Vec3> = Vec::with_capacity(15);
    axes.extend_from_slice(&ax1);
    axes.extend_from_slice(&ax2);
    for a in &ax1 {
        for b in &ax2 {
            let c = a.cross(*b);
            if c.length_squared() > 1e-6 {
                axes.push(c.normalize());
            }
        }
    }
    let mut min_overlap = f32::INFINITY;
    for axis in axes {
        let r1 = h1[0] * ax1[0].dot(axis).abs()
            + h1[1] * ax1[1].dot(axis).abs()
            + h1[2] * ax1[2].dot(axis).abs();
        let r2 = h2[0] * ax2[0].dot(axis).abs()
            + h2[1] * ax2[1].dot(axis).abs()
            + h2[2] * ax2[2].dot(axis).abs();
        let dist = d.dot(axis).abs();
        if dist > r1 + r2 {
            return None;
        }
        let overlap = r1 + r2 - dist;
        if overlap < min_overlap {
            min_overlap = overlap;
        }
    }
    Some(min_overlap.max(0.0))
}
