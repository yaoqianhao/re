use serde::{Deserialize, Serialize};

use crate::{AssetError, EmitterAsset, EmitterSourceKind, ModuleStage};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum BeamMode {
    Continuous,
    Pulse,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BeamEndpoint {
    pub position: [f32; 3],
    pub binding: Option<String>,
    pub offset: [f32; 3],
}

impl Default for BeamEndpoint {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            binding: None,
            offset: [0.0; 3],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BeamGroup {
    #[serde(default)]
    pub id: String,
    pub enabled: bool,
    pub mode: BeamMode,
    pub start: BeamEndpoint,
    pub end: BeamEndpoint,
    pub points: u32,
    pub duration: f32,
    pub jitter: f32,
    pub frequency: f32,
    pub animation_speed: f32,
    pub branch_min: u32,
    pub branch_max: u32,
    pub branch_points: u32,
    pub branch_length: f32,
    pub branch_width: f32,
}

impl Default for BeamGroup {
    fn default() -> Self {
        Self {
            id: crate::new_emitter_id(),
            enabled: true,
            mode: BeamMode::Continuous,
            start: BeamEndpoint {
                position: [-1.5, 0.0, 0.0],
                ..BeamEndpoint::default()
            },
            end: BeamEndpoint {
                position: [1.5, 0.0, 0.0],
                ..BeamEndpoint::default()
            },
            points: 17,
            duration: 0.5,
            jitter: 0.15,
            frequency: 3.0,
            animation_speed: 4.0,
            branch_min: 0,
            branch_max: 2,
            branch_points: 5,
            branch_length: 0.6,
            branch_width: 0.5,
        }
    }
}

pub fn validate_beam_groups(emitter: &EmitterAsset) -> Result<(), AssetError> {
    let invalid = |reason: &str| AssetError::InvalidBeam {
        emitter: emitter.name.clone(),
        reason: reason.to_owned(),
    };
    let mut ids = std::collections::HashSet::new();
    if emitter.beam_groups.len() > 64 {
        return Err(invalid("at most 64 Beam groups are supported per emitter"));
    }
    for group in &emitter.beam_groups {
        if group.id.is_empty() || !ids.insert(group.id.as_str()) {
            return Err(invalid("beam group IDs must be nonempty and unique"));
        }
        if !group.enabled {
            continue;
        }
        if !(2..=5000).contains(&group.points)
            || !(2..=5000).contains(&group.branch_points)
            || group.branch_min > group.branch_max
            || group.branch_max > 64
        {
            return Err(invalid("invalid beam or branch point/count limits"));
        }
        if !group.duration.is_finite()
            || group.duration <= 0.0
            || !group.jitter.is_finite()
            || group.jitter < 0.0
            || !group.frequency.is_finite()
            || group.frequency < 0.0
            || !group.animation_speed.is_finite()
            || !group.branch_length.is_finite()
            || group.branch_length < 0.0
            || (group.branch_max > 0 && group.branch_length == 0.0)
            || !group.branch_width.is_finite()
            || group.branch_width <= 0.0
        {
            return Err(invalid("invalid beam duration, shape, or branch parameter"));
        }
        for endpoint in [&group.start, &group.end] {
            if endpoint
                .position
                .iter()
                .chain(&endpoint.offset)
                .any(|x| !x.is_finite())
                || endpoint
                    .binding
                    .as_deref()
                    .is_some_and(|name| name.trim().is_empty())
            {
                return Err(invalid("invalid beam endpoint or binding"));
            }
        }
    }
    if !emitter.beam_groups.iter().any(|group| group.enabled) {
        return Ok(());
    }
    if emitter.capacity > 100_000
        || !emitter.initial_size.is_finite()
        || emitter.initial_size <= 0.0
        || emitter.initial_color.iter().any(|value| !value.is_finite())
    {
        return Err(invalid("invalid Beam capacity, size, or color"));
    }
    if emitter.source.kind != EmitterSourceKind::Point || emitter.source.is_mesh() {
        return Err(invalid("beam emitters require a point source"));
    }
    if emitter
        .renderers
        .iter()
        .filter(|renderer| renderer.enabled)
        .count()
        != 1
        || !emitter
            .renderers
            .iter()
            .any(|renderer| renderer.enabled && renderer.kind == "ribbon")
    {
        return Err(invalid(
            "beam emitters require exactly one enabled Ribbon renderer",
        ));
    }
    if emitter.modules.iter().any(|module| {
        module.enabled
            && !(module.id == "spawn_burst" && module.stage == ModuleStage::EmitterUpdate)
    }) || emitter.wormholes.iter().any(|pair| pair.enabled)
        || emitter.obstacles.iter().any(|obstacle| obstacle.enabled)
    {
        return Err(invalid(
            "beam emitters currently support only spawn_burst modules",
        ));
    }
    let burst_count = emitter
        .modules
        .iter()
        .filter(|module| module.enabled && module.id == "spawn_burst")
        .count();
    if emitter
        .beam_groups
        .iter()
        .any(|group| group.enabled && group.mode == BeamMode::Pulse)
        && burst_count != 1
    {
        return Err(invalid(
            "pulse beams require exactly one enabled spawn_burst",
        ));
    }
    if !emitter
        .beam_groups
        .iter()
        .any(|group| group.enabled && group.mode == BeamMode::Pulse)
        && burst_count != 0
    {
        return Err(invalid("continuous-only beams cannot use spawn_burst"));
    }
    Ok(())
}
