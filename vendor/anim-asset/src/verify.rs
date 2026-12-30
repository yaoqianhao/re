//! 回读校验：把编译出的 AIR 与原 AIR 在采样点上逐轨比较。

use std::collections::HashMap;

use asset3d_core::air::{AirDoc, AirMorphTrack, AirPointerTrack, AirTrack, INTERPOLATION_STEP};

/// 一次比较的结果。
#[derive(Debug, Clone, Default)]
pub struct VerifyReport {
    pub trs_tracks: usize,
    pub morph_tracks: usize,
    pub pointer_tracks: usize,
    pub samples: usize,
    pub max_abs_error: f32,
    pub max_angle_deg: f32,
    pub missing: Vec<String>,
    pub extra: Vec<String>,
}

impl VerifyReport {
    /// 是否满足 M1 的误差门限。
    #[must_use]
    pub fn is_ok(&self, abs_tolerance: f32, angle_tolerance_deg: f32) -> bool {
        self.missing.is_empty()
            && self.extra.is_empty()
            && self.max_abs_error <= abs_tolerance
            && self.max_angle_deg <= angle_tolerance_deg
    }
}

type TrsKey = (String, u32, String);
type MorphKey = (String, u32, u32);
type PointerKey = (String, String);

/// 比较两份 AIR；`samples` 是每条轨道的采样点数。
#[must_use]
pub fn compare(original: &AirDoc, compiled: &AirDoc, samples: usize) -> VerifyReport {
    let mut report = VerifyReport {
        samples,
        ..VerifyReport::default()
    };

    let mut left_trs: HashMap<TrsKey, &AirTrack> = HashMap::new();
    for animation in &original.animations {
        for track in &animation.tracks {
            left_trs.insert(
                (animation.name.clone(), track.node, track.property.clone()),
                track,
            );
        }
    }
    let mut right_trs: HashMap<TrsKey, &AirTrack> = HashMap::new();
    for animation in &compiled.animations {
        for track in &animation.tracks {
            right_trs.insert(
                (animation.name.clone(), track.node, track.property.clone()),
                track,
            );
        }
    }
    for key in left_trs.keys() {
        if !right_trs.contains_key(key) {
            report
                .missing
                .push(format!("trs {}/{}/{}", key.0, key.1, key.2));
        }
    }
    for key in right_trs.keys() {
        if !left_trs.contains_key(key) {
            report
                .extra
                .push(format!("trs {}/{}/{}", key.0, key.1, key.2));
        }
    }
    for (key, left) in &left_trs {
        let Some(right) = right_trs.get(key) else {
            continue;
        };
        report.trs_tracks += 1;
        let rotation = key.2 == "rotation";
        for time in sample_times(left.end_time(), samples) {
            let a = left.sample_at(time).unwrap_or([0.0; 4]);
            let b = right.sample_at(time).unwrap_or([0.0; 4]);
            if rotation {
                report.max_angle_deg = report.max_angle_deg.max(quat_angle_deg(a, b));
            } else {
                report.max_abs_error = report.max_abs_error.max(max_abs(a, b));
            }
        }
    }

    let mut left_morph: HashMap<MorphKey, &AirMorphTrack> = HashMap::new();
    for animation in &original.morph_animations {
        for track in &animation.tracks {
            left_morph.insert((animation.name.clone(), track.mesh, track.target), track);
        }
    }
    let mut right_morph: HashMap<MorphKey, &AirMorphTrack> = HashMap::new();
    for animation in &compiled.morph_animations {
        for track in &animation.tracks {
            right_morph.insert((animation.name.clone(), track.mesh, track.target), track);
        }
    }
    for key in left_morph.keys() {
        if !right_morph.contains_key(key) {
            report
                .missing
                .push(format!("morph {}/{}/{}", key.0, key.1, key.2));
        }
    }
    for key in right_morph.keys() {
        if !left_morph.contains_key(key) {
            report
                .extra
                .push(format!("morph {}/{}/{}", key.0, key.1, key.2));
        }
    }
    for (key, left) in &left_morph {
        let Some(right) = right_morph.get(key) else {
            continue;
        };
        report.morph_tracks += 1;
        let end = left.times.last().copied().unwrap_or(0.0);
        for time in sample_times(end, samples) {
            let a = sample_scalar(
                &left.times,
                &left.weights,
                left.interpolation == INTERPOLATION_STEP,
                time,
            );
            let b = sample_scalar(
                &right.times,
                &right.weights,
                right.interpolation == INTERPOLATION_STEP,
                time,
            );
            report.max_abs_error = report.max_abs_error.max((a - b).abs());
        }
    }

    let mut left_pointer: HashMap<PointerKey, &AirPointerTrack> = HashMap::new();
    for animation in &original.pointer_animations {
        for track in &animation.tracks {
            left_pointer.insert((animation.name.clone(), track.pointer.clone()), track);
        }
    }
    let mut right_pointer: HashMap<PointerKey, &AirPointerTrack> = HashMap::new();
    for animation in &compiled.pointer_animations {
        for track in &animation.tracks {
            right_pointer.insert((animation.name.clone(), track.pointer.clone()), track);
        }
    }
    for key in left_pointer.keys() {
        if !right_pointer.contains_key(key) {
            report.missing.push(format!("pointer {}/{}", key.0, key.1));
        }
    }
    for key in right_pointer.keys() {
        if !left_pointer.contains_key(key) {
            report.extra.push(format!("pointer {}/{}", key.0, key.1));
        }
    }
    for (key, left) in &left_pointer {
        let Some(right) = right_pointer.get(key) else {
            continue;
        };
        report.pointer_tracks += 1;
        let end = left.times.last().copied().unwrap_or(0.0);
        for time in sample_times(end, samples) {
            let a = sample_vec4(
                &left.times,
                &left.values,
                left.interpolation == INTERPOLATION_STEP,
                time,
            );
            let b = sample_vec4(
                &right.times,
                &right.values,
                right.interpolation == INTERPOLATION_STEP,
                time,
            );
            report.max_abs_error = report.max_abs_error.max(max_abs(a, b));
        }
    }

    report
}

fn sample_times(end: f32, samples: usize) -> Vec<f32> {
    let samples = samples.max(2);
    if end <= 0.0 {
        return vec![0.0];
    }
    let mut times = Vec::with_capacity(samples + 2);
    times.push(0.0);
    let mut state: u32 = 0x1234_5678;
    for _ in 0..samples {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let unit = f64::from(state >> 8) / f64::from(1u32 << 24);
        times.push((unit as f32) * end);
    }
    times.push(end);
    times
}

fn max_abs(a: [f32; 4], b: [f32; 4]) -> f32 {
    let mut worst = 0.0f32;
    for index in 0..4 {
        worst = worst.max((a[index] - b[index]).abs());
    }
    worst
}

fn quat_angle_deg(a: [f32; 4], b: [f32; 4]) -> f32 {
    let norm_a = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2] + a[3] * a[3]).sqrt();
    let norm_b = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2] + b[3] * b[3]).sqrt();
    if norm_a < 1.0e-8 || norm_b < 1.0e-8 {
        return 0.0;
    }
    let dot = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]) / (norm_a * norm_b);
    let dot = dot.abs().clamp(0.0, 1.0);
    2.0 * dot.acos().to_degrees()
}

fn sample_scalar(times: &[f32], values: &[f32], step: bool, time: f32) -> f32 {
    let count = times.len().min(values.len());
    if count == 0 {
        return 0.0;
    }
    if count == 1 || time <= times[0] {
        return values[0];
    }
    if time >= times[count - 1] {
        return values[count - 1];
    }
    let left = times[..count]
        .partition_point(|sample| *sample <= time)
        .saturating_sub(1)
        .min(count - 2);
    let (t0, t1) = (times[left], times[left + 1]);
    if step || t1 <= t0 {
        return values[left];
    }
    let alpha = ((time - t0) / (t1 - t0)).clamp(0.0, 1.0);
    values[left] + (values[left + 1] - values[left]) * alpha
}

fn sample_vec4(times: &[f32], values: &[[f32; 4]], step: bool, time: f32) -> [f32; 4] {
    let count = times.len().min(values.len());
    if count == 0 {
        return [0.0; 4];
    }
    if count == 1 || time <= times[0] {
        return values[0];
    }
    if time >= times[count - 1] {
        return values[count - 1];
    }
    let left = times[..count]
        .partition_point(|sample| *sample <= time)
        .saturating_sub(1)
        .min(count - 2);
    let (t0, t1) = (times[left], times[left + 1]);
    if step || t1 <= t0 {
        return values[left];
    }
    let alpha = ((time - t0) / (t1 - t0)).clamp(0.0, 1.0);
    let mut out = [0.0; 4];
    for index in 0..4 {
        out[index] = values[left][index] + (values[left + 1][index] - values[left][index]) * alpha;
    }
    out
}
