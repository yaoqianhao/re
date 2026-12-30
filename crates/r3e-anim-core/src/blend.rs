//! 动画层混合：crossfade（覆盖混合）与 additive（增量混合）。
//!
//! 只处理 `PoseState` 的节点 TRS 与 morph 权重；可见性按权重取多数。
//! additive 以 bind 姿态为零点：`layer - bind` 是增量，`weight` 缩放后加到 base。

use glam::Quat;

use crate::eval::{NodePose, PoseState};

/// 两段姿态按权重覆盖混合（`weight=0` 取 base，`1` 取 layer）。
#[must_use]
pub fn crossfade(base: &PoseState, layer: &PoseState, weight: f32) -> PoseState {
    let weight = weight.clamp(0.0, 1.0);
    let mut output = base.clone();
    for (index, node) in output.nodes.iter_mut().enumerate() {
        let Some(other) = layer.nodes.get(index) else {
            continue;
        };
        node.translation = lerp3(node.translation, other.translation, weight);
        node.rotation = slerp(node.rotation, other.rotation, weight);
        node.scale = lerp3(node.scale, other.scale, weight);
    }
    let morph_len = output.morph_weights.len().max(layer.morph_weights.len());
    output.morph_weights.resize(morph_len, 0.0);
    for (index, target) in output.morph_weights.iter_mut().enumerate() {
        let a = base.morph_weights.get(index).copied().unwrap_or(0.0);
        let b = layer.morph_weights.get(index).copied().unwrap_or(0.0);
        *target = a + (b - a) * weight;
    }
    for (index, visible) in output.node_visible.iter_mut().enumerate() {
        if let Some(other) = layer.node_visible.get(index) {
            if weight >= 0.5 {
                *visible = *other;
            }
        }
    }
    output
}

/// 增量混合：`base + weight * (layer - bind)`。
#[must_use]
pub fn additive(base: &PoseState, layer: &PoseState, bind: &[NodePose], weight: f32) -> PoseState {
    let weight = weight.clamp(0.0, 1.0);
    let mut output = base.clone();
    for (index, node) in output.nodes.iter_mut().enumerate() {
        let Some(other) = layer.nodes.get(index) else {
            continue;
        };
        let bind = bind.get(index).copied().unwrap_or_default();
        let translation = [
            node.translation[0] + (other.translation[0] - bind.translation[0]) * weight,
            node.translation[1] + (other.translation[1] - bind.translation[1]) * weight,
            node.translation[2] + (other.translation[2] - bind.translation[2]) * weight,
        ];
        let base_rotation = quat(node.rotation);
        let bind_rotation = quat(bind.rotation);
        let layer_rotation = quat(other.rotation);
        let delta = bind_rotation.inverse() * layer_rotation;
        let rotation = base_rotation * Quat::IDENTITY.slerp(delta, weight);
        let mut scale = node.scale;
        for axis in 0..3 {
            let ratio = if bind.scale[axis].abs() > 1.0e-6 {
                other.scale[axis] / bind.scale[axis]
            } else {
                1.0
            };
            scale[axis] *= 1.0 + (ratio - 1.0) * weight;
        }
        node.translation = translation;
        node.rotation = rotation.normalize().to_array();
        node.scale = scale;
    }
    let morph_len = output.morph_weights.len().max(layer.morph_weights.len());
    output.morph_weights.resize(morph_len, 0.0);
    for (index, target) in output.morph_weights.iter_mut().enumerate() {
        let value = layer.morph_weights.get(index).copied().unwrap_or(0.0);
        *target += value * weight;
    }
    output
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn quat(values: [f32; 4]) -> Quat {
    let quat = Quat::from_xyzw(values[0], values[1], values[2], values[3]);
    if quat.length_squared() <= 1.0e-8 {
        Quat::IDENTITY
    } else {
        quat.normalize()
    }
}

fn slerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    quat(a).slerp(quat(b), t).normalize().to_array()
}

#[cfg(test)]
mod tests {
    use super::{additive, crossfade};
    use crate::eval::{NodePose, PoseState};

    fn pose(translation: [f32; 3]) -> PoseState {
        let mut pose = PoseState::with_nodes(1);
        pose.nodes[0].translation = translation;
        pose
    }

    #[test]
    fn crossfade_midpoint_blends_translation() {
        let base = pose([0.0, 0.0, 0.0]);
        let layer = pose([2.0, 0.0, 0.0]);
        let blended = crossfade(&base, &layer, 0.5);
        assert_eq!(blended.nodes[0].translation, [1.0, 0.0, 0.0]);
        let zero = crossfade(&base, &layer, 0.0);
        assert_eq!(zero.nodes[0].translation, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn additive_uses_bind_as_zero() {
        let base = pose([1.0, 0.0, 0.0]);
        let layer = pose([3.0, 0.0, 0.0]);
        let bind = vec![NodePose {
            translation: [1.0, 0.0, 0.0],
            ..NodePose::identity()
        }];
        let blended = additive(&base, &layer, &bind, 0.5);
        assert_eq!(blended.nodes[0].translation, [2.0, 0.0, 0.0]);
        let zero = additive(&base, &layer, &bind, 0.0);
        assert_eq!(zero.nodes[0].translation, [1.0, 0.0, 0.0]);
    }

    #[test]
    fn additive_identity_when_layer_equals_bind() {
        let base = pose([1.0, 2.0, 3.0]);
        let bind = vec![NodePose::identity()];
        let blended = additive(&base, &pose([0.0, 0.0, 0.0]), &bind, 1.0);
        assert_eq!(blended.nodes[0].translation, [1.0, 2.0, 3.0]);
    }
}
