use serde::{Deserialize, Serialize};

pub const MAX_SPLINE_POINTS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SplineInterpolation {
    Linear,
    #[default]
    Smooth,
    Bezier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SplineMotion {
    #[default]
    Strict,
    Field,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SplinePoint {
    pub position: [f32; 3],
    pub incoming: [f32; 3],
    pub outgoing: [f32; 3],
}

impl SplinePoint {
    pub fn new(position: [f32; 3]) -> Self {
        Self {
            position,
            incoming: [-0.5, 0.0, 0.0],
            outgoing: [0.5, 0.0, 0.0],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SplineConstraint {
    pub enabled: bool,
    pub interpolation: SplineInterpolation,
    pub motion: SplineMotion,
    pub points: Vec<SplinePoint>,
    pub speed: f32,
    pub field_radius: f32,
    pub attraction: f32,
    pub drive: f32,
    pub arrival_radius: f32,
}

impl Default for SplineConstraint {
    fn default() -> Self {
        Self {
            enabled: false,
            interpolation: SplineInterpolation::Smooth,
            motion: SplineMotion::Strict,
            points: vec![
                SplinePoint::new([-2.0, 0.0, 0.0]),
                SplinePoint::new([2.0, 0.0, 0.0]),
            ],
            speed: 2.0,
            field_radius: 2.0,
            attraction: 4.0,
            drive: 4.0,
            arrival_radius: 0.25,
        }
    }
}

impl SplineConstraint {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !self.enabled {
            return Ok(());
        }

        if !(2..=MAX_SPLINE_POINTS).contains(&self.points.len()) {
            return Err("spline must have between 2 and 128 points");
        }
        if self.points.iter().any(|point| {
            point
                .position
                .iter()
                .chain(&point.incoming)
                .chain(&point.outgoing)
                .any(|value| !value.is_finite())
        }) {
            return Err("spline points and handles must be finite");
        }
        if !self.speed.is_finite() || self.speed <= 0.0 {
            return Err("spline speed must be positive and finite");
        }
        if !self.field_radius.is_finite()
            || self.field_radius <= 0.0
            || !self.arrival_radius.is_finite()
            || self.arrival_radius <= 0.0
            || !self.attraction.is_finite()
            || self.attraction < 0.0
            || !self.drive.is_finite()
            || self.drive < 0.0
        {
            return Err("spline field radius and arrival radius must be positive, and strengths nonnegative");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{validate_effect, EffectAsset, MeshReconstruction, ReconstructionScatter};

    #[test]
    fn spline_roundtrip_and_combination_validates_only_target() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].capacity = 10;
        effect.emitters[0].spline = Some(SplineConstraint {
            enabled: true,
            ..Default::default()
        });
        effect.emitters[0].mesh_reconstruction = Some(MeshReconstruction {
            enabled: true,
            target_mesh_path: Some("target.obj".into()),
            scatter: ReconstructionScatter::MeshVolume,
            scatter_mesh_path: None,
            ..Default::default()
        });
        assert!(validate_effect(&effect).is_ok());
        let decoded: EffectAsset = ron::from_str(&ron::to_string(&effect).unwrap()).unwrap();
        assert_eq!(decoded, effect);
        effect.emitters[0].spline.as_mut().unwrap().enabled = false;
        assert!(validate_effect(&effect).is_err());
        effect.emitters[0].spline.as_mut().unwrap().enabled = true;
        effect.emitters[0].spline.as_mut().unwrap().speed = 0.0;
        assert!(validate_effect(&effect).is_err());
    }
}
