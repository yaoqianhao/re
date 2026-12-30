use crate::channel::{FaceChannel, FACE_CHANNEL_COUNT};
use crate::preset::ExpressionPreset;
use glam::Vec3;

/// 一帧面部状态：52 条曲线 + 额外 morph 权重。
#[derive(Clone, Debug)]
pub struct FaceState {
    pub curves: [f32; FACE_CHANNEL_COUNT],
    /// (morph target 名, 权重)。由使用方按网格实际 morph 名称解析。
    pub morphs: Vec<(String, f32)>,
}

impl Default for FaceState {
    fn default() -> Self {
        Self::neutral()
    }
}

impl FaceState {
    pub fn neutral() -> Self {
        Self {
            curves: [0.0; FACE_CHANNEL_COUNT],
            morphs: Vec::new(),
        }
    }

    pub fn from_arkit(values: &[f32; FACE_CHANNEL_COUNT]) -> Self {
        Self {
            curves: *values,
            morphs: Vec::new(),
        }
    }

    pub fn get(&self, ch: FaceChannel) -> f32 {
        self.curves[ch.index()]
    }

    pub fn set(&mut self, ch: FaceChannel, value: f32) {
        self.curves[ch.index()] = value.clamp(0.0, 1.0);
    }

    pub fn add(&mut self, ch: FaceChannel, delta: f32) {
        let i = ch.index();
        self.curves[i] = (self.curves[i] + delta).clamp(0.0, 1.0);
    }

    pub fn set_morph(&mut self, name: &str, value: f32) {
        if let Some(slot) = self.morphs.iter_mut().find(|(n, _)| n == name) {
            slot.1 = value;
        } else {
            self.morphs.push((name.to_string(), value));
        }
    }

    pub fn morph(&self, name: &str) -> f32 {
        self.morphs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| *v)
            .unwrap_or(0.0)
    }

    /// 按权重叠加一个表情预设（additive），权重 1.0 表示完全应用。
    pub fn apply_preset(&mut self, preset: &ExpressionPreset, weight: f32) {
        if weight.abs() < 1e-6 {
            return;
        }
        for (ch, v) in &preset.curves {
            self.add(*ch, v * weight);
        }
        for (name, v) in &preset.morphs {
            let cur = self.morph(name);
            self.set_morph(name, cur + v * weight);
        }
    }

    /// 覆盖式应用一条曲线集合（用于面捕直驱）。
    pub fn override_with(&mut self, preset: &ExpressionPreset) {
        for (ch, v) in &preset.curves {
            self.set(*ch, *v);
        }
    }

    pub fn blend(&self, other: &FaceState, t: f32) -> FaceState {
        let t = t.clamp(0.0, 1.0);
        let mut curves = [0.0f32; FACE_CHANNEL_COUNT];
        for ((slot, &a), &b) in curves
            .iter_mut()
            .zip(self.curves.iter())
            .zip(other.curves.iter())
        {
            *slot = a + (b - a) * t;
        }
        let mut morphs = self.morphs.clone();
        for (name, v) in &other.morphs {
            let cur = morphs
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, x)| *x)
                .unwrap_or(0.0);
            let blended = cur + (v - cur) * t;
            if let Some(slot) = morphs.iter_mut().find(|(n, _)| n == name) {
                slot.1 = blended;
            } else {
                morphs.push((name.clone(), blended));
            }
        }
        FaceState { curves, morphs }
    }

    /// 多预设加权叠加后 clamp，适合「笑容 0.6 + 眨眼 0.3」这类组合。
    pub fn mix(presets: &[(&ExpressionPreset, f32)]) -> FaceState {
        let mut state = FaceState::neutral();
        for (preset, w) in presets {
            state.apply_preset(preset, *w);
        }
        state
    }

    /// 指数平滑，避免面捕抖动直接打到骨骼上。
    pub fn smooth_towards(&mut self, target: &FaceState, dt: f32, half_life: f32) {
        if half_life <= 1e-6 {
            *self = target.clone();
            return;
        }
        let alpha = 1.0 - 0.5f32.powf(dt / half_life);
        *self = self.blend(target, alpha);
    }

    pub fn clamp_all(&mut self) {
        for v in self.curves.iter_mut() {
            *v = v.clamp(0.0, 1.0);
        }
        for (_, v) in self.morphs.iter_mut() {
            *v = v.clamp(0.0, 1.0);
        }
    }

    /// 面部重心（调试/统计用）。
    pub fn energy(&self) -> f32 {
        self.curves.iter().sum::<f32>() / FACE_CHANNEL_COUNT as f32
    }
}

/// 表情层混合器：每个 layer 持有一个预设与淡入权重，最终加权合成。
#[derive(Clone, Debug, Default)]
pub struct ExpressionMixer {
    layers: Vec<(String, ExpressionPreset, f32)>,
    /// 逐 layer 的目标权重（用于缓动）。
    targets: Vec<f32>,
}

impl ExpressionMixer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, preset: ExpressionPreset, weight: f32) {
        self.targets.push(weight);
        self.layers.push((preset.name.clone(), preset, 0.0));
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.layers.iter().position(|(n, _, _)| n == name)
    }

    /// 设置目标权重（实际权重在 `tick` 中缓动过去）。
    pub fn set_target(&mut self, name: &str, weight: f32) {
        if let Some(i) = self.find(name) {
            self.targets[i] = weight.clamp(0.0, 1.0);
        }
    }

    pub fn remove(&mut self, name: &str) {
        if let Some(i) = self.find(name) {
            self.layers.remove(i);
            self.targets.remove(i);
        }
    }

    pub fn tick(&mut self, dt: f32, half_life: f32) {
        let alpha = if half_life <= 1e-6 {
            1.0
        } else {
            1.0 - 0.5f32.powf(dt / half_life)
        };
        for (i, (_, _, w)) in self.layers.iter_mut().enumerate() {
            let target = self.targets[i];
            *w += (target - *w) * alpha;
        }
    }

    pub fn evaluate(&self) -> FaceState {
        let mut state = FaceState::neutral();
        for (_, preset, w) in &self.layers {
            state.apply_preset(preset, *w);
        }
        state
    }

    pub fn layer_weights(&self) -> Vec<(String, f32)> {
        self.layers
            .iter()
            .map(|(n, _, w)| (n.clone(), *w))
            .collect()
    }
}

/// 修正规则：满足条件时叠加额外通道，用于补足线性混合的失真
/// （对应 UE 的 Corrective Morph / 组合修正）。
#[derive(Clone, Debug)]
pub struct CorrectiveRule {
    /// (通道, 阈值)，所有通道同时超过阈值才触发。
    pub conditions: Vec<(FaceChannel, f32)>,
    /// 触发后按 (1 - 最大条件值) 的强度叠加的通道增量。
    pub addition: Vec<(FaceChannel, f32)>,
}

impl CorrectiveRule {
    pub fn new(conditions: Vec<(FaceChannel, f32)>, addition: Vec<(FaceChannel, f32)>) -> Self {
        Self {
            conditions,
            addition,
        }
    }

    fn trigger(&self, state: &FaceState) -> Option<f32> {
        let mut max_seen = 0.0f32;
        for (ch, threshold) in &self.conditions {
            let v = state.get(*ch);
            if v < *threshold {
                return None;
            }
            max_seen = max_seen.max(v);
        }
        Some(1.0 - max_seen)
    }
}

pub fn apply_correctives(state: &mut FaceState, rules: &[CorrectiveRule]) {
    let snapshot = state.clone();
    for rule in rules {
        if let Some(intensity) = rule.trigger(&snapshot) {
            if intensity <= 0.0 {
                continue;
            }
            for (ch, v) in &rule.addition {
                state.add(*ch, v * intensity);
            }
        }
    }
}

/// 面部骨骼的一个绑定：通道 → 骨骼，按「轴 + 最大角度」映射。
#[derive(Clone, Debug)]
pub struct FaceChannelBinding {
    pub channel: FaceChannel,
    pub bone: u16,
    pub axis: Vec3,
    pub max_angle_rad: f32,
    pub invert: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset::ExpressionPreset;

    #[test]
    fn presets_accumulate_and_clamp() {
        let smile = ExpressionPreset::new("smile").curve("mouthSmileLeft", 0.8);
        let mut s = FaceState::neutral();
        s.apply_preset(&smile, 1.0);
        s.apply_preset(&smile, 0.5);
        assert!((s.get(FaceChannel::from_name("mouthSmileLeft").unwrap()) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn corrective_only_fires_above_threshold() {
        let a = FaceChannel::from_name("jawOpen").unwrap();
        let rule = CorrectiveRule::new(vec![(a, 0.5)], vec![(a, 1.0)]);
        let mut state = FaceState::neutral();
        state.set(a, 0.2);
        apply_correctives(&mut state, std::slice::from_ref(&rule));
        assert!((state.get(a) - 0.2).abs() < 1e-6);

        state.set(a, 0.9);
        apply_correctives(&mut state, &[rule]);
        assert!(state.get(a) > 0.9);
    }
}
