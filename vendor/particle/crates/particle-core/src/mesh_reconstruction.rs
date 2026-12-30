use serde::{Deserialize, Serialize};

pub const MAX_RECONSTRUCTION_PARTICLES: u32 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ReconstructionScatter {
    #[default]
    Sphere,
    MeshVolume,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MeshReconstruction {
    pub enabled: bool,
    pub target_mesh_path: Option<String>,
    pub target_position: [f32; 3],
    pub target_rotation_degrees: [f32; 3],
    pub target_scale: f32,
    pub particle_count: u32,
    pub duration: f32,
    pub scatter: ReconstructionScatter,
    pub scatter_position: [f32; 3],
    pub scatter_radius: f32,
    pub scatter_mesh_path: Option<String>,
    pub scatter_rotation_degrees: [f32; 3],
    pub scatter_scale: [f32; 3],
}

impl Default for MeshReconstruction {
    fn default() -> Self {
        Self {
            enabled: false,
            target_mesh_path: None,
            target_position: [0.0; 3],
            target_rotation_degrees: [0.0; 3],
            target_scale: 1.0,
            particle_count: 1000,
            duration: 2.0,
            scatter: ReconstructionScatter::Sphere,
            scatter_position: [0.0; 3],
            scatter_radius: 3.0,
            scatter_mesh_path: None,
            scatter_rotation_degrees: [0.0; 3],
            scatter_scale: [1.0; 3],
        }
    }
}

impl MeshReconstruction {
    pub fn validate_target(&self) -> Result<(), &'static str> {
        if !self.enabled {
            return Ok(());
        }

        if self.target_mesh_path.as_deref().is_none_or(str::is_empty) {
            return Err("target OBJ is required");
        }
        if !self.duration.is_finite() || self.duration <= 0.0 {
            return Err("duration must be positive and finite");
        }
        if !self.target_scale.is_finite()
            || self.target_scale <= 0.0
            || self
                .target_position
                .iter()
                .chain(&self.target_rotation_degrees)
                .any(|x| !x.is_finite())
        {
            return Err("target transform must be finite and target scale positive");
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        self.validate_target()?;
        if !self.enabled {
            return Ok(());
        }
        if self.particle_count == 0 || self.particle_count > MAX_RECONSTRUCTION_PARTICLES {
            return Err("particle count must be between 1 and 5000");
        }
        if self.scatter_position.iter().any(|x| !x.is_finite()) {
            return Err("scatter position must be finite");
        }
        match self.scatter {
            ReconstructionScatter::Sphere
                if !self.scatter_radius.is_finite() || self.scatter_radius <= 0.0 =>
            {
                Err("scatter radius must be positive and finite")
            }
            ReconstructionScatter::MeshVolume
                if self.scatter_mesh_path.as_deref().is_none_or(str::is_empty) =>
            {
                Err("scatter volume OBJ is required")
            }
            ReconstructionScatter::MeshVolume
                if self.scatter_rotation_degrees.iter().any(|x| !x.is_finite())
                    || self
                        .scatter_scale
                        .iter()
                        .any(|x| !x.is_finite() || x.abs() < 0.00001) =>
            {
                Err("scatter volume transform is invalid")
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{validate_effect, EffectAsset};

    #[test]
    fn reconstruction_round_trips_and_validates() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].mesh_reconstruction = Some(MeshReconstruction {
            enabled: true,
            target_mesh_path: Some("target.obj".into()),
            scatter: ReconstructionScatter::MeshVolume,
            scatter_mesh_path: Some("volume.obj".into()),
            ..Default::default()
        });
        let serialized = ron::to_string(&effect).unwrap();
        let decoded: EffectAsset = ron::from_str(&serialized).unwrap();
        assert_eq!(effect, decoded);
        assert!(validate_effect(&decoded).is_ok());
        effect.emitters[0].capacity = 10;
        assert!(validate_effect(&effect)
            .unwrap_err()
            .to_string()
            .contains("exceeds emitter capacity"));
        effect.emitters[0].capacity = 10_000;
        effect.emitters[0]
            .mesh_reconstruction
            .as_mut()
            .unwrap()
            .scatter_mesh_path = None;
        assert!(validate_effect(&effect)
            .unwrap_err()
            .to_string()
            .contains("scatter volume OBJ"));
    }
}
