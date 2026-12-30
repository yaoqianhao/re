use crate::{AssetError, ModuleAsset};
use glam::Vec3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BurstLayoutKind {
    Line,
    Fan,
    Arc,
    Rays,
}

#[derive(Debug, Clone, Copy)]
pub struct BurstLayout {
    pub kind: BurstLayoutKind,
    pub origin: Vec3,
    pub direction: Vec3,
    pub normal: Vec3,
    pub radius: f32,
    pub inner_radius: f32,
    pub angle_degrees: f32,
    pub rays: u32,
    pub align_velocity: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct BurstLayoutPoint {
    pub position: Vec3,
    pub direction: Vec3,
    pub group: u32,
}

impl BurstLayout {
    pub fn from_module(module: &ModuleAsset, emitter: &str) -> Result<Option<Self>, AssetError> {
        let invalid = |reason: &str| AssetError::InvalidBurst {
            emitter: emitter.to_owned(),
            reason: reason.to_owned(),
        };
        let get = |key: &str, default| module.parameters.get(key).copied().unwrap_or(default);
        let kind = match get("layout_mode", 0.0) {
            0.0 => return Ok(None),
            1.0 => BurstLayoutKind::Line,
            2.0 => BurstLayoutKind::Fan,
            3.0 => BurstLayoutKind::Arc,
            4.0 => BurstLayoutKind::Rays,
            _ => return Err(invalid("layout mode must be an integer from 0 to 4")),
        };
        let vector = |prefix: &str, default: [f32; 3]| {
            Vec3::new(
                get(&format!("{prefix}_x"), default[0]),
                get(&format!("{prefix}_y"), default[1]),
                get(&format!("{prefix}_z"), default[2]),
            )
        };
        let origin = vector("layout_origin", [0.0, 0.0, 0.0]);
        let direction = vector("layout_direction", [0.0, 1.0, 0.0]);
        let normal = vector("layout_normal", [0.0, 0.0, 1.0]);
        let radius = get("layout_radius", 1.0);
        let inner_radius = get("layout_inner_radius", 0.0);
        let angle_degrees = get("layout_angle", 90.0);
        let rays = get("layout_rays", 8.0);
        let align = get("layout_align_velocity", 0.0);
        if !origin.is_finite()
            || origin.abs().max_element() > 10_000.0
            || !direction.is_finite()
            || !normal.is_finite()
            || direction.length_squared() <= 1.0e-8
            || normal.length_squared() <= 1.0e-8
            || !direction.length_squared().is_finite()
            || !normal.length_squared().is_finite()
        {
            return Err(invalid(
                "layout origin and axes must be finite and axes nonzero",
            ));
        }

        let direction = direction.normalize();
        let normal = normal.normalize();
        if direction.cross(normal).length_squared() <= 1.0e-8 {
            return Err(invalid("layout direction and normal must not be parallel"));
        }
        if !radius.is_finite()
            || !(0.001..=10_000.0).contains(&radius)
            || (kind != BurstLayoutKind::Line
                && (!angle_degrees.is_finite() || !(0.001..=360.0).contains(&angle_degrees)))
            || (matches!(kind, BurstLayoutKind::Fan | BurstLayoutKind::Rays)
                && (!inner_radius.is_finite()
                    || inner_radius < 0.0
                    || inner_radius >= radius
                    || !rays.is_finite()
                    || !(1.0..=5000.0).contains(&rays)
                    || rays.fract() != 0.0))
            || (align != 0.0 && align != 1.0)
        {
            return Err(invalid(
                "invalid layout radius, angle, ray count or velocity mode",
            ));
        }
        Ok(Some(Self {
            kind,
            origin,
            direction,
            normal: (normal - direction * direction.dot(normal)).normalize(),
            radius,
            inner_radius,
            angle_degrees,
            rays: rays as u32,
            align_velocity: align == 1.0,
        }))
    }

    /// Samples a particle index within a nonempty burst.
    pub fn sample(&self, index: u32, count: u32) -> BurstLayoutPoint {
        assert!(
            count > 0 && index < count,
            "invalid burst layout sample index"
        );
        let fraction = |index: u32, count: u32, closed: bool| {
            if count == 1 {
                0.5
            } else if closed {
                index as f32 / count as f32
            } else {
                index as f32 / (count - 1) as f32
            }
        };
        if self.kind == BurstLayoutKind::Line {
            return BurstLayoutPoint {
                position: self.origin
                    + self.direction * self.radius * fraction(index, count, false),
                direction: self.direction,
                group: 0,
            };
        }
        let closed = self.angle_degrees == 360.0 && self.kind != BurstLayoutKind::Arc;
        let (ray, within, ray_points, rays) =
            if matches!(self.kind, BurstLayoutKind::Fan | BurstLayoutKind::Rays) {
                let rays = self.rays.min(count);
                let base = count / rays;
                let remainder = count % rays;
                let larger = (base + 1) * remainder;
                if index < larger {
                    (index / (base + 1), index % (base + 1), base + 1, rays)
                } else {
                    let offset = index - larger;
                    (remainder + offset / base, offset % base, base, rays)
                }
            } else {
                (index, 0, 1, count)
            };
        let angle = (fraction(ray, rays, closed) - 0.5) * self.angle_degrees.to_radians();
        let radial = self.direction * angle.cos() + self.normal.cross(self.direction) * angle.sin();
        let distance = match self.kind {
            BurstLayoutKind::Arc => self.radius,
            BurstLayoutKind::Fan => {
                let t = (within as f32 + 0.5) / ray_points as f32;
                (self.inner_radius * self.inner_radius
                    + (self.radius * self.radius - self.inner_radius * self.inner_radius) * t)
                    .sqrt()
            }
            BurstLayoutKind::Rays => {
                self.inner_radius
                    + (self.radius - self.inner_radius) * fraction(within, ray_points, false)
            }
            BurstLayoutKind::Line => unreachable!(),
        };
        BurstLayoutPoint {
            position: self.origin + radial * distance,
            direction: radial,
            group: if self.kind == BurstLayoutKind::Arc {
                0
            } else {
                ray
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ModuleAsset, ModuleStage};

    fn module(mode: f32) -> ModuleAsset {
        ModuleAsset {
            id: "spawn_burst".into(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: [("layout_mode".into(), mode)].into(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        }
    }

    #[test]
    fn layouts_cover_line_arc_and_radial_groups() {
        let line = BurstLayout::from_module(&module(1.0), "test")
            .unwrap()
            .unwrap();
        assert_eq!(line.sample(0, 3).position, Vec3::ZERO);
        assert_eq!(line.sample(2, 3).position, Vec3::Y);
        assert_eq!(line.sample(0, 1).position, Vec3::Y * 0.5);
        let arc = BurstLayout::from_module(&module(3.0), "test")
            .unwrap()
            .unwrap();
        for index in 0..5 {
            let point = arc.sample(index, 5);
            assert!((point.position.length() - 1.0).abs() < 1e-6);
            assert!(point.position.z.abs() < 1e-6);
            assert_eq!(point.group, 0);
        }
        for mode in [2.0, 4.0] {
            let mut module = module(mode);
            module.parameters.insert("layout_rays".into(), 2.0);
            let layout = BurstLayout::from_module(&module, "test").unwrap().unwrap();
            let points: Vec<_> = (0..5).map(|i| layout.sample(i, 5)).collect();
            assert_eq!(
                points.iter().map(|p| p.group).collect::<Vec<_>>(),
                [0, 0, 0, 1, 1]
            );
            assert!(points.iter().all(|p| p.position.length() <= 1.0 + 1e-6));
            assert!(points[0].direction.abs_diff_eq(points[2].direction, 1e-6));
            assert!(!points[0].direction.abs_diff_eq(points[3].direction, 1e-3));
        }
        let mut full_circle = module(3.0);
        full_circle.parameters.insert("layout_angle".into(), 360.0);
        let circle = BurstLayout::from_module(&full_circle, "test")
            .unwrap()
            .unwrap();
        assert!(circle
            .sample(0, 4)
            .position
            .abs_diff_eq(circle.sample(3, 4).position, 1e-4));
        let serialized = ron::to_string(&full_circle).unwrap();
        let restored: ModuleAsset = ron::from_str(&serialized).unwrap();
        assert_eq!(restored, full_circle);
    }

    #[test]
    fn rejects_invalid_layout_parameters() {
        for (key, value) in [
            ("layout_mode", 1.5),
            ("layout_radius", 0.0),
            ("layout_inner_radius", 1.0),
            ("layout_angle", 361.0),
            ("layout_rays", 1.5),
            ("layout_align_velocity", 2.0),
        ] {
            let mut module = module(2.0);
            module.parameters.insert(key.into(), value);
            assert!(BurstLayout::from_module(&module, "test").is_err(), "{key}");
        }
        let mut parallel = module(2.0);
        parallel.parameters.insert("layout_normal_y".into(), 1.0);
        parallel.parameters.insert("layout_normal_z".into(), 0.0);
        assert!(BurstLayout::from_module(&parallel, "test").is_err());
        let mut line = module(1.0);
        line.parameters.insert("layout_inner_radius".into(), 10.0);
        assert!(BurstLayout::from_module(&line, "test").is_ok());
    }
}
