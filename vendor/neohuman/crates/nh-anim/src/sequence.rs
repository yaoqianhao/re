use crate::pose::Pose;
use glam::{Quat, Vec3};
use nh_core::{BoneIndex, Transform};
use nh_skeleton::Skeleton;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Interpolation {
    #[default]
    Linear,
    Step,
}

#[derive(Clone, Copy, Debug)]
pub struct Vec3Key {
    pub time: f32,
    pub value: Vec3,
}

#[derive(Clone, Copy, Debug)]
pub struct QuatKey {
    pub time: f32,
    pub value: Quat,
}

#[derive(Clone, Copy, Debug)]
pub struct ScalarKey {
    pub time: f32,
    pub value: f32,
}

/// 单骨骼轨道（对应 UE `FRawAnimSequenceTrack`）。
#[derive(Clone, Debug, Default)]
pub struct BoneTrack {
    pub bone: BoneIndex,
    pub translations: Vec<Vec3Key>,
    pub rotations: Vec<QuatKey>,
    pub scales: Vec<Vec3Key>,
    pub interpolation: Interpolation,
}

impl BoneTrack {
    pub fn new(bone: BoneIndex, interpolation: Interpolation) -> Self {
        Self {
            bone,
            interpolation,
            ..Default::default()
        }
    }

    pub fn key_count(&self) -> usize {
        self.translations
            .len()
            .max(self.rotations.len())
            .max(self.scales.len())
    }

    pub fn sample(&self, time: f32, rest: &Transform) -> Transform {
        let mut out = *rest;
        if let Some(t) = sample_vec3(&self.translations, time, self.interpolation) {
            out.translation = t;
        }
        if let Some(r) = sample_quat(&self.rotations, time, self.interpolation) {
            out.rotation = r.normalize();
        }
        if let Some(s) = sample_vec3(&self.scales, time, self.interpolation) {
            out.scale = s;
        }
        out
    }
}

/// morph 曲线轨道（UE `UMovieSceneFloatTrack` / Morph Target curve 的等价物）。
#[derive(Clone, Debug, Default)]
pub struct MorphTrack {
    pub index: u16,
    pub keys: Vec<ScalarKey>,
}

impl MorphTrack {
    pub fn sample(&self, time: f32) -> Option<f32> {
        sample_scalar(&self.keys, time, Interpolation::Linear)
    }
}

/// UE `UAnimSequence` 等价物。
#[derive(Clone, Debug, Default)]
pub struct AnimSequence {
    pub name: String,
    /// 秒。
    pub duration: f32,
    pub tracks: Vec<BoneTrack>,
    pub morph_tracks: Vec<MorphTrack>,
    /// 是否包含根运动（UE Root Motion）。
    pub root_motion: bool,
}

impl AnimSequence {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Default::default()
        }
    }

    pub fn track(&self, bone: BoneIndex) -> Option<&BoneTrack> {
        self.tracks.iter().find(|t| t.bone == bone)
    }

    pub fn tracked_bones(&self) -> Vec<BoneIndex> {
        self.tracks.iter().map(|t| t.bone).collect()
    }

    pub fn key_count(&self) -> usize {
        self.tracks.iter().map(|t| t.key_count()).sum()
    }

    pub fn morph_capacity(&self) -> usize {
        self.morph_tracks
            .iter()
            .map(|m| m.index as usize + 1)
            .max()
            .unwrap_or(0)
    }

    /// 归一化时间（循环语义）。
    pub fn wrap_time(&self, time: f32) -> f32 {
        if self.duration <= 0.0 {
            return 0.0;
        }
        let mut t = time % self.duration;
        if t < 0.0 {
            t += self.duration;
        }
        t
    }

    /// 采样为完整姿态：以静止姿态为底，覆盖被轨道驱动的骨骼。
    pub fn sample(&self, skeleton: &Skeleton, time: f32) -> Pose {
        let mut pose = Pose::rest_with_morphs(skeleton, self.morph_capacity());
        self.sample_into(&mut pose, skeleton, time);
        pose
    }

    pub fn sample_into(&self, pose: &mut Pose, skeleton: &Skeleton, time: f32) {
        for track in &self.tracks {
            let i = track.bone as usize;
            if i >= pose.locals.len() {
                continue;
            }
            let rest = skeleton.bone(track.bone).rest_local;
            pose.locals[i] = track.sample(time, &rest);
        }
        for mt in &self.morph_tracks {
            if let Some(v) = mt.sample(time) {
                let idx = mt.index as usize;
                if idx >= pose.morph.len() {
                    pose.morph.resize(idx + 1, 0.0);
                }
                pose.morph[idx] = v;
            }
        }
    }
}

pub(crate) fn sample_vec3(keys: &[Vec3Key], time: f32, interp: Interpolation) -> Option<Vec3> {
    if keys.is_empty() {
        return None;
    }
    let i = keys.partition_point(|k| k.time <= time);
    if i == 0 {
        return Some(keys[0].value);
    }
    let i = i - 1;
    if i + 1 >= keys.len() {
        return Some(keys[i].value);
    }
    if interp == Interpolation::Step {
        return Some(keys[i].value);
    }
    let (a, b) = (&keys[i], &keys[i + 1]);
    let dt = b.time - a.time;
    let alpha = if dt.abs() > 1e-8 {
        ((time - a.time) / dt).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some(a.value.lerp(b.value, alpha))
}

pub(crate) fn sample_quat(keys: &[QuatKey], time: f32, interp: Interpolation) -> Option<Quat> {
    if keys.is_empty() {
        return None;
    }
    let i = keys.partition_point(|k| k.time <= time);
    if i == 0 {
        return Some(keys[0].value);
    }
    let i = i - 1;
    if i + 1 >= keys.len() {
        return Some(keys[i].value);
    }
    if interp == Interpolation::Step {
        return Some(keys[i].value);
    }
    let (a, b) = (&keys[i], &keys[i + 1]);
    let dt = b.time - a.time;
    let alpha = if dt.abs() > 1e-8 {
        ((time - a.time) / dt).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some(a.value.slerp(b.value, alpha).normalize())
}

pub(crate) fn sample_scalar(keys: &[ScalarKey], time: f32, interp: Interpolation) -> Option<f32> {
    if keys.is_empty() {
        return None;
    }
    let i = keys.partition_point(|k| k.time <= time);
    if i == 0 {
        return Some(keys[0].value);
    }
    let i = i - 1;
    if i + 1 >= keys.len() {
        return Some(keys[i].value);
    }
    if interp == Interpolation::Step {
        return Some(keys[i].value);
    }
    let (a, b) = (&keys[i], &keys[i + 1]);
    let dt = b.time - a.time;
    let alpha = if dt.abs() > 1e-8 {
        ((time - a.time) / dt).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some(a.value + (b.value - a.value) * alpha)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    fn seq() -> AnimSequence {
        let mut s = AnimSequence::new("wave");
        let mut t = BoneTrack::new(1, Interpolation::Linear);
        t.rotations = vec![
            QuatKey {
                time: 0.0,
                value: Quat::IDENTITY,
            },
            QuatKey {
                time: 1.0,
                value: Quat::from_rotation_z(FRAC_PI_2),
            },
        ];
        t.translations = vec![
            Vec3Key {
                time: 0.0,
                value: Vec3::ZERO,
            },
            Vec3Key {
                time: 1.0,
                value: Vec3::new(0.0, 0.0, 10.0),
            },
        ];
        s.tracks.push(t);
        s.duration = 1.0;
        s
    }

    #[test]
    fn samples_midpoint() {
        let s = seq();
        let rest = Transform::IDENTITY;
        let t = s.tracks[0].sample(0.5, &rest);
        assert!((t.translation.z - 5.0).abs() < 1e-5);
        let expected = Quat::from_rotation_z(FRAC_PI_2 * 0.5);
        assert!(t.rotation.dot(expected).abs() > 0.999);
    }

    #[test]
    fn wraps_time() {
        let s = seq();
        assert!((s.wrap_time(1.25) - 0.25).abs() < 1e-6);
        assert!((s.wrap_time(-0.25) - 0.75).abs() < 1e-6);
    }
}
