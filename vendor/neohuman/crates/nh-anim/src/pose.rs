use crate::sequence::{AnimSequence, Interpolation};
use glam::{Quat, Vec3};
use nh_core::Transform;
use nh_skeleton::Skeleton;

/// 一帧完整姿态：骨骼局部变换 + morph 权重。
#[derive(Clone, Debug)]
pub struct Pose {
    /// 长度 = 骨骼数，与 `Skeleton::bones()` 一一对应。
    pub locals: Vec<Transform>,
    /// morph target 权重，长度由网格的 morph 数量决定。
    pub morph: Vec<f32>,
}

impl Pose {
    pub fn rest(skeleton: &Skeleton) -> Self {
        Self {
            locals: skeleton.bones().iter().map(|b| b.rest_local).collect(),
            morph: Vec::new(),
        }
    }

    pub fn rest_with_morphs(skeleton: &Skeleton, morph_count: usize) -> Self {
        Self {
            locals: skeleton.bones().iter().map(|b| b.rest_local).collect(),
            morph: vec![0.0; morph_count],
        }
    }

    pub fn from_sequence(sequence: &AnimSequence, skeleton: &Skeleton, time: f32) -> Self {
        sequence.sample(skeleton, time)
    }

    pub fn bone_count(&self) -> usize {
        self.locals.len()
    }

    pub fn globals(&self, skeleton: &Skeleton) -> Vec<Transform> {
        skeleton.compute_globals(&self.locals)
    }

    pub fn set_morph(&mut self, index: usize, value: f32) {
        if index >= self.morph.len() {
            self.morph.resize(index + 1, 0.0);
        }
        self.morph[index] = value;
    }

    pub fn morph_weight(&self, index: usize) -> f32 {
        self.morph.get(index).copied().unwrap_or(0.0)
    }

    /// 线性混合两个姿态（对应 UE `FAnimationRuntime::BlendTwoPosesTogether`）。
    pub fn blend(a: &Pose, b: &Pose, alpha: f32) -> Pose {
        let alpha = alpha.clamp(0.0, 1.0);
        let n = a.locals.len().max(b.locals.len());
        let mut locals = Vec::with_capacity(n);
        for i in 0..n {
            let ta = a.locals.get(i).copied().unwrap_or(Transform::IDENTITY);
            let tb = b.locals.get(i).copied().unwrap_or(Transform::IDENTITY);
            locals.push(Transform::lerp(&ta, &tb, alpha));
        }
        let m = a.morph.len().max(b.morph.len());
        let mut morph = Vec::with_capacity(m);
        for i in 0..m {
            let wa = a.morph.get(i).copied().unwrap_or(0.0);
            let wb = b.morph.get(i).copied().unwrap_or(0.0);
            morph.push(wa + (wb - wa) * alpha);
        }
        Pose { locals, morph }
    }

    pub fn blended_with(&self, other: &Pose, alpha: f32) -> Pose {
        Pose::blend(self, other, alpha)
    }

    /// 叠加（additive）姿态：旋转按增量四元数加权，位移按线性加权。
    /// 用于「呼吸 / 微表情 / 抖腿」这类叠加层。
    pub fn add_scaled(&self, additive: &Pose, weight: f32) -> Pose {
        if weight.abs() < 1e-6 {
            return self.clone();
        }
        let n = self.locals.len().max(additive.locals.len());
        let mut locals = Vec::with_capacity(n);
        for i in 0..n {
            let base = self.locals.get(i).copied().unwrap_or(Transform::IDENTITY);
            let delta = additive
                .locals
                .get(i)
                .copied()
                .unwrap_or(Transform::IDENTITY);
            let delta_rot = Quat::IDENTITY.slerp(delta.rotation, weight.clamp(0.0, 1.0));
            locals.push(Transform {
                translation: base.translation + delta.translation * weight,
                rotation: (base.rotation * delta_rot).normalize(),
                scale: base.scale * Vec3::ONE.lerp(delta.scale, weight.clamp(0.0, 1.0)),
            });
        }
        let m = self.morph.len().max(additive.morph.len());
        let mut morph = Vec::with_capacity(m);
        for i in 0..m {
            let b = self.morph.get(i).copied().unwrap_or(0.0);
            let d = additive.morph.get(i).copied().unwrap_or(0.0);
            morph.push(b + d * weight);
        }
        Pose { locals, morph }
    }

    /// 分层混合（UE Layered Blend Per Bone）：`mask[i]` 控制第 i 根骨骼
    /// 从 base 到 layer 的混合权重，mask 需沿骨骼链路继承后再传入。
    pub fn blend_layered(base: &Pose, layer: &Pose, mask: &[f32]) -> Pose {
        let n = base.locals.len().max(layer.locals.len());
        let mut locals = Vec::with_capacity(n);
        for i in 0..n {
            let b = base.locals.get(i).copied().unwrap_or(Transform::IDENTITY);
            let l = layer.locals.get(i).copied().unwrap_or(b);
            let w = mask.get(i).copied().unwrap_or(0.0);
            locals.push(Transform::lerp(&b, &l, w));
        }
        let m = base.morph.len().max(layer.morph.len());
        let mut morph = Vec::with_capacity(m);
        for i in 0..m {
            let b = base.morph.get(i).copied().unwrap_or(0.0);
            let l = layer.morph.get(i).copied().unwrap_or(b);
            let w = mask.get(i).copied().unwrap_or(0.0);
            morph.push(b + (l - b) * w);
        }
        Pose { locals, morph }
    }
}

/// 取 `keys` 中时间 t 处的插值位置（线性 / 阶跃）。
#[allow(dead_code)]
pub(crate) fn sample_keys_f32<F: Fn(usize) -> f32, G: Fn(usize) -> f32>(
    times: &[f32],
    at: f32,
    interp: Interpolation,
    va: F,
    vb: G,
) -> Option<f32> {
    let i = times.partition_point(|&t| t <= at);
    if i == 0 {
        return Some(va(0));
    }
    let i = i - 1;
    match interp {
        Interpolation::Step => Some(va(i)),
        Interpolation::Linear => {
            if i + 1 >= times.len() {
                return Some(va(i));
            }
            let t0 = times[i];
            let t1 = times[i + 1];
            let alpha = if (t1 - t0).abs() > 1e-8 {
                ((at - t0) / (t1 - t0)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            Some(va(i) + (vb(i) - va(i)) * alpha)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nh_core::Transform;

    fn skeleton() -> Skeleton {
        let mut s = Skeleton::new("s");
        s.add_bone("root", None, Transform::IDENTITY).unwrap();
        s.add_bone("child", Some(0), Transform::IDENTITY).unwrap();
        s
    }

    #[test]
    fn blend_is_linear_on_translation() {
        let skel = skeleton();
        let mut a = Pose::rest(&skel);
        a.locals[1].translation = Vec3::new(0.0, 0.0, 0.0);
        let mut b = Pose::rest(&skel);
        b.locals[1].translation = Vec3::new(10.0, 0.0, 0.0);
        let c = Pose::blend(&a, &b, 0.25);
        assert!((c.locals[1].translation.x - 2.5).abs() < 1e-5);
    }

    #[test]
    fn layered_mask_only_affects_masked_bones() {
        let skel = skeleton();
        let a = Pose::rest(&skel);
        let mut b = Pose::rest(&skel);
        b.locals[1].translation = Vec3::new(5.0, 0.0, 0.0);
        let c = Pose::blend_layered(&a, &b, &[0.0, 1.0]);
        assert!(c.locals[0].translation.x.abs() < 1e-6);
        assert!((c.locals[1].translation.x - 5.0).abs() < 1e-5);
    }
}
