use crate::{ColorGradientAsset, CurveAsset, CurvePoint};
use serde::{Deserialize, Serialize};

/// Authoring and preview settings; the runtime does not simulate weapon trails.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WeaponTrail {
    pub enabled: bool,
    pub local_start: [f32; 3],
    pub local_end: [f32; 3],
    pub lifetime: f32,
    pub sample_interval: f32,
    pub min_distance: f32,
    pub max_samples: usize,
    pub width: CurveAsset,
    pub color: ColorGradientAsset,
    pub texture_path: Option<String>,
    pub uv_tiles: f32,
    pub uv_speed: f32,
    pub preview: TrailPreview,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum TrailMotion {
    Swing,
    Keyframes,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum TrailAxis {
    X,
    Y,
    Z,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TrailPreview {
    pub motion: TrailMotion,
    pub duration: f32,
    pub position: [f32; 3],
    pub axis: TrailAxis,
    pub start_degrees: f32,
    pub end_degrees: f32,
    pub keyframes: Vec<TrailKeyframe>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TrailKeyframe {
    pub time: f32,
    pub position: [f32; 3],
    pub rotation_degrees: [f32; 3],
}

impl Default for WeaponTrail {
    fn default() -> Self {
        Self {
            enabled: true,
            local_start: [0.0, 0.3, 0.0],
            local_end: [0.0, 2.5, 0.0],
            lifetime: 0.5,
            sample_interval: 0.02,
            min_distance: 0.01,
            max_samples: 128,
            width: CurveAsset {
                points: vec![CurvePoint::new(0.0, 1.0), CurvePoint::new(1.0, 0.0)],
            },
            color: ColorGradientAsset::from_start_color([0.3, 0.75, 1.0, 0.9]),
            texture_path: None,
            uv_tiles: 1.0,
            uv_speed: 0.0,
            preview: TrailPreview::default(),
        }
    }
}

impl Default for TrailPreview {
    fn default() -> Self {
        Self {
            motion: TrailMotion::Swing,
            duration: 0.7,
            position: [0.0, 2.0, 0.0],
            axis: TrailAxis::Z,
            start_degrees: -70.0,
            end_degrees: 70.0,
            keyframes: vec![
                TrailKeyframe {
                    time: 0.0,
                    position: [0.0, 2.0, 0.0],
                    rotation_degrees: [0.0, 0.0, -70.0],
                },
                TrailKeyframe {
                    time: 1.0,
                    position: [0.0, 2.0, 0.0],
                    rotation_degrees: [0.0, 0.0, 70.0],
                },
            ],
        }
    }
}

impl WeaponTrail {
    pub fn validate(&self) -> Result<(), &'static str> {
        let bounded = |v: f32, min: f32, max: f32| v.is_finite() && (min..=max).contains(&v);
        let vector = |v: &[f32; 3]| v.iter().all(|x| bounded(*x, -10000.0, 10000.0));
        if !vector(&self.local_start)
            || !vector(&self.local_end)
            || self.local_start == self.local_end
        {
            return Err("endpoints must be finite, distinct and within +/-10000");
        }
        if !bounded(self.lifetime, 0.01, 30.0)
            || !bounded(self.sample_interval, 0.005, 1.0)
            || !bounded(self.min_distance, 0.0, 10000.0)
            || !(2..=512).contains(&self.max_samples)
        {
            return Err("lifetime, sample interval, distance or capacity is out of range");
        }
        if !bounded(self.uv_tiles, 0.01, 32.0) || !bounded(self.uv_speed, -100.0, 100.0) {
            return Err("UV tiles must be 0.01..32 and speed must be -100..100");
        }
        let curve = |c: &CurveAsset, max: f32| {
            !c.points.is_empty()
                && c.points.len() <= 128
                && c.points
                    .iter()
                    .all(|p| bounded(p.time, 0.0, 1.0) && bounded(p.value, 0.0, max))
                && c.points.windows(2).all(|p| p[0].time < p[1].time)
        };
        if !curve(&self.width, 4.0) {
            return Err("width curve must have ordered points in [0,1] and values in [0,4]");
        }
        if [
            &self.color.red,
            &self.color.green,
            &self.color.blue,
            &self.color.alpha,
        ]
        .into_iter()
        .flatten()
        .any(|c| !curve(c, 1.0))
            || self.color.points.len() > 128
            || self.color.points.iter().any(|p| {
                !bounded(p.time, 0.0, 1.0) || p.color.iter().any(|value| !bounded(*value, 0.0, 1.0))
            })
            || self.color.points.windows(2).any(|p| p[0].time >= p[1].time)
        {
            return Err("color curves must have ordered points and values in [0,1]");
        }

        let p = &self.preview;
        if !bounded(p.duration, 0.01, 30.0)
            || !vector(&p.position)
            || !bounded(p.start_degrees, -36000.0, 36000.0)
            || !bounded(p.end_degrees, -36000.0, 36000.0)
        {
            return Err("preview duration, position or swing angles are out of range");
        }
        if p.keyframes.len() < 2
            || p.keyframes.len() > 128
            || p.keyframes.iter().any(|k| {
                !bounded(k.time, 0.0, 1.0) || !vector(&k.position) || !vector(&k.rotation_degrees)
            })
            || p.keyframes.windows(2).any(|k| k[0].time >= k[1].time)
        {
            return Err("keyframes require 2..128 ordered finite poses with times in [0,1]");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{validate_effect, EffectAsset};

    #[test]
    fn optional_trail_round_trips_and_rejects_bad_inputs() {
        let old = ron::to_string(&EffectAsset::default()).unwrap();
        assert!(ron::from_str::<EffectAsset>(&old)
            .unwrap()
            .weapon_trail
            .is_none());
        let mut effect = EffectAsset::default();
        effect.weapon_trail = Some(WeaponTrail::default());
        let text = ron::to_string(&effect).unwrap();
        let loaded: EffectAsset = ron::from_str(&text).unwrap();
        assert_eq!(loaded.weapon_trail, effect.weapon_trail);
        assert!(validate_effect(&loaded).is_ok());
        let trail = effect.weapon_trail.as_mut().unwrap();
        trail.sample_interval = 0.0;
        assert!(trail.validate().is_err());
        trail.sample_interval = 0.02;
        trail.preview.keyframes[1].time = 0.0;
        assert!(trail.validate().is_err());
        trail.preview.keyframes[1].time = 1.0;
        trail.color.red.as_mut().unwrap().points[1].time = 0.0;
        assert!(trail.validate().is_err());
    }
}
