use crate::{AssetError, EmitterAsset};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// A spatial source for a screen-space distortion layer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum DistortionSource {
    Region { center: [f32; 3] },
    Particles { emitter_id: String },
}

/// Layers are composited in array order. Particles within one layer contribute
/// to the same displacement field before that layer samples its input image.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DistortionLayer {
    pub id: String,
    pub enabled: bool,
    pub source: DistortionSource,
    /// Radius in effect-space units.
    pub radius: f32,
    /// Signed maximum displacement in logical screen pixels.
    pub strength: f32,
    pub falloff: f32,
    /// Linear RGB edge color and opacity.
    pub edge_color: [f32; 4],
    /// Edge thickness as a fraction of the field radius.
    pub edge_width: f32,
    /// Seconds after effect start; `None` means no automatic end.
    pub duration: Option<f32>,
    pub fade_in: f32,
    pub fade_out: f32,
}

impl Default for DistortionLayer {
    fn default() -> Self {
        Self {
            id: crate::new_emitter_id(),
            enabled: true,
            source: DistortionSource::Region {
                center: [0.0, 1.0, 0.0],
            },
            radius: 1.0,
            strength: 12.0,
            falloff: 2.0,
            edge_color: [0.4, 0.7, 1.0, 0.0],
            edge_width: 0.1,
            duration: None,
            fade_in: 0.0,
            fade_out: 0.0,
        }
    }
}

impl DistortionLayer {
    fn valid_timing(&self) -> bool {
        !self
            .duration
            .is_some_and(|value| !value.is_finite() || value <= 0.0)
            && self.fade_in.is_finite()
            && self.fade_in >= 0.0
            && self.fade_out.is_finite()
            && self.fade_out >= 0.0
            && !(self.duration.is_none() && self.fade_out > 0.0)
            && !self
                .duration
                .is_some_and(|duration| self.fade_in > duration || self.fade_out > duration)
    }

    /// Returns the time envelope, or an error for an invalid elapsed time.
    pub fn envelope(&self, elapsed: f32) -> Result<f32, &'static str> {
        if !elapsed.is_finite() || elapsed < 0.0 {
            return Err("distortion elapsed time must be finite and nonnegative");
        }
        if !self.valid_timing() {
            return Err("invalid distortion duration or fade interval");
        }
        if !self.enabled || self.duration.is_some_and(|duration| elapsed >= duration) {
            return Ok(0.0);
        }
        let fade_in = if self.fade_in > 0.0 {
            (elapsed / self.fade_in).min(1.0)
        } else {
            1.0
        };
        let fade_out = match self.duration {
            Some(duration) if self.fade_out > 0.0 => {
                ((duration - elapsed) / self.fade_out).clamp(0.0, 1.0)
            }
            _ => 1.0,
        };
        Ok(fade_in.min(fade_out))
    }
}

pub fn validate_distortion_layers(
    layers: &[DistortionLayer],
    emitters: &[EmitterAsset],
) -> Result<(), AssetError> {
    let mut ids = HashSet::new();
    for layer in layers {
        let invalid = |reason: &str| AssetError::InvalidDistortion {
            id: layer.id.clone(),
            reason: reason.to_owned(),
        };
        if layer.id.trim().is_empty() || !ids.insert(layer.id.as_str()) {
            return Err(invalid("layer IDs must be nonempty and unique"));
        }
        if !layer.enabled {
            continue;
        }
        match &layer.source {
            DistortionSource::Region { center } => {
                if center.iter().any(|value| !value.is_finite()) {
                    return Err(invalid("region center must be finite"));
                }
            }
            DistortionSource::Particles { emitter_id } => {
                if !emitters.iter().any(|emitter| emitter.id == *emitter_id) {
                    return Err(invalid("particle source emitter does not exist"));
                }
            }
        }
        if !layer.radius.is_finite() || layer.radius <= 0.0 {
            return Err(invalid("radius must be finite and positive"));
        }
        if !layer.strength.is_finite()
            || !layer.falloff.is_finite()
            || layer.falloff <= 0.0
            || !layer.edge_width.is_finite()
            || !(0.0..=1.0).contains(&layer.edge_width)
            || layer
                .edge_color
                .iter()
                .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
        {
            return Err(invalid(
                "invalid strength, falloff, edge width, or edge color",
            ));
        }
        if !layer.valid_timing() {
            return Err(invalid("invalid duration or fade interval"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_round_trip_and_reference_an_existing_emitter() {
        let emitter = EmitterAsset::default();
        let region = DistortionLayer::default();
        let particles = DistortionLayer {
            id: "particles".into(),
            source: DistortionSource::Particles {
                emitter_id: emitter.id.clone(),
            },
            ..DistortionLayer::default()
        };
        let layers = vec![region, particles];
        let text = ron::to_string(&layers).unwrap();
        let decoded: Vec<DistortionLayer> = ron::from_str(&text).unwrap();
        assert_eq!(decoded, layers);
        validate_distortion_layers(&decoded, &[emitter]).unwrap();
        assert!(validate_distortion_layers(&decoded, &[]).is_err());
    }

    #[test]
    fn invalid_sources_parameters_and_ids_are_rejected() {
        let mut layer = DistortionLayer::default();
        layer.radius = 0.0;
        assert!(validate_distortion_layers(&[layer.clone()], &[]).is_err());
        layer.radius = 1.0;
        layer.falloff = f32::NAN;
        assert!(validate_distortion_layers(&[layer.clone()], &[]).is_err());
        layer.falloff = 2.0;
        layer.fade_out = 1.0;
        assert!(validate_distortion_layers(&[layer.clone()], &[]).is_err());
        layer.duration = Some(2.0);
        assert!(validate_distortion_layers(&[layer.clone(), layer], &[]).is_err());
    }

    #[test]
    fn finite_lifetime_and_fades_produce_an_explicit_envelope() {
        let layer = DistortionLayer {
            duration: Some(4.0),
            fade_in: 1.0,
            fade_out: 2.0,
            ..DistortionLayer::default()
        };
        validate_distortion_layers(&[layer.clone()], &[]).unwrap();
        assert_eq!(layer.envelope(0.0).unwrap(), 0.0);
        assert_eq!(layer.envelope(0.5).unwrap(), 0.5);
        assert_eq!(layer.envelope(2.0).unwrap(), 1.0);
        assert_eq!(layer.envelope(3.0).unwrap(), 0.5);
        assert_eq!(layer.envelope(4.0).unwrap(), 0.0);
        assert!(layer.envelope(f32::NAN).is_err());
    }
}
