//! Gizmo 拖拽的纯数学：世界轴 → 节点局部 TRS 的换算。
//!
//! 与 UI 解耦，方便用单测覆盖「拖动是否正确」。父级矩阵用 `node_worlds[parent]`
//! （没有父级时传单位阵），旋转/缩放都以**世界轴**描述，内部换算到节点局部轴。

use glam::{Mat4, Quat, Vec3};

use crate::eval::NodePose;

/// 沿世界轴平移 `delta`（世界单位），写回节点的局部平移。
#[must_use]
pub fn translate_along(
    base: NodePose,
    axis_world: Vec3,
    delta: f32,
    parent_world: Mat4,
) -> NodePose {
    let local = parent_world.inverse().transform_vector3(axis_world * delta);
    let mut pose = base;
    pose.translation = [
        base.translation[0] + local.x,
        base.translation[1] + local.y,
        base.translation[2] + local.z,
    ];
    pose
}

/// 绕世界轴 `axis_world` 旋转 `angle` 弧度，写回局部旋转（四元数归一化）。
#[must_use]
pub fn rotate_around(base: NodePose, axis_world: Vec3, angle: f32) -> NodePose {
    let base_rotation = quat(base.rotation);
    let local_axis = (base_rotation.inverse() * axis_world).normalize_or_zero();
    if local_axis.length_squared() <= 1.0e-8 {
        return base;
    }
    let mut pose = base;
    pose.rotation = (base_rotation * Quat::from_axis_angle(local_axis, angle))
        .normalize()
        .to_array();
    pose
}

/// 沿世界轴缩放：换算到节点局部后取主导分量乘系数。
#[must_use]
pub fn scale_along(base: NodePose, axis_world: Vec3, factor: f32) -> NodePose {
    let base_rotation = quat(base.rotation);
    let local_axis = (base_rotation.inverse() * axis_world).normalize_or_zero();
    let mut pose = base;
    let component = (0..3)
        .max_by(|a, b| local_axis[*a].abs().total_cmp(&local_axis[*b].abs()))
        .unwrap_or(0);
    pose.scale[component] = base.scale[component] * factor;
    pose
}

/// 屏幕比例自适应：让 gizmo 投影长度稳定在 `desired_px` 像素附近。
#[must_use]
pub fn screen_gizmo_length(
    camera_eye: Vec3,
    origin: Vec3,
    fov_y_deg: f32,
    viewport_height: f32,
    desired_px: f32,
) -> f32 {
    let distance = (camera_eye - origin).length().max(1.0e-3);
    let pixels_per_world =
        viewport_height / (2.0 * distance * (0.5 * fov_y_deg.to_radians()).tan());
    if !pixels_per_world.is_finite() || pixels_per_world <= 1.0e-6 {
        return 0.1;
    }
    (desired_px / pixels_per_world).max(1.0e-4)
}

/// 循环接缝报告（首帧 vs 末帧的局部 TRS 差）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeamReport {
    pub max_translation: f32,
    pub max_rotation_deg: f32,
    pub max_scale: f32,
}

/// 比较两帧姿态（逐节点）的最大平移 / 旋转 / 缩放差。
#[must_use]
pub fn seam_report(start: &crate::eval::PoseState, end: &crate::eval::PoseState) -> SeamReport {
    let mut report = SeamReport {
        max_translation: 0.0,
        max_rotation_deg: 0.0,
        max_scale: 0.0,
    };
    for (start, end) in start.nodes.iter().zip(end.nodes.iter()) {
        for axis in 0..3 {
            report.max_translation = report
                .max_translation
                .max((start.translation[axis] - end.translation[axis]).abs());
            report.max_scale = report
                .max_scale
                .max((start.scale[axis] - end.scale[axis]).abs());
        }
        let dot = (start.rotation[0] * end.rotation[0]
            + start.rotation[1] * end.rotation[1]
            + start.rotation[2] * end.rotation[2]
            + start.rotation[3] * end.rotation[3])
            .abs()
            .clamp(-1.0, 1.0);
        report.max_rotation_deg = report.max_rotation_deg.max(dot.acos().to_degrees() * 2.0);
    }
    report
}

/// 在根位移采样上按时间线性插值（翻译线性、yaw 走最短角差）。
#[must_use]
pub fn sample_root_motion(
    samples: &[crate::doc::RootMotionSample],
    time: f32,
) -> Option<([f32; 3], f32)> {
    let first = samples.first()?;
    if time <= first.time || samples.len() == 1 {
        return Some((first.translation, first.yaw));
    }
    let last = samples.last()?;
    if time >= last.time {
        return Some((last.translation, last.yaw));
    }
    let right = samples
        .partition_point(|sample| sample.time <= time)
        .min(samples.len() - 1);
    if right == 0 {
        return Some((first.translation, first.yaw));
    }
    let left = &samples[right - 1];
    let right = &samples[right];
    let span = right.time - left.time;
    if span <= 1.0e-6 {
        return Some((right.translation, right.yaw));
    }
    let alpha = ((time - left.time) / span).clamp(0.0, 1.0);
    let translation = [
        left.translation[0] + (right.translation[0] - left.translation[0]) * alpha,
        left.translation[1] + (right.translation[1] - left.translation[1]) * alpha,
        left.translation[2] + (right.translation[2] - left.translation[2]) * alpha,
    ];
    let mut delta = right.yaw - left.yaw;
    while delta > std::f32::consts::PI {
        delta -= std::f32::consts::TAU;
    }
    while delta < -std::f32::consts::PI {
        delta += std::f32::consts::TAU;
    }
    Some((translation, left.yaw + delta * alpha))
}

fn quat(values: [f32; 4]) -> Quat {
    let quat = Quat::from_xyzw(values[0], values[1], values[2], values[3]);
    if quat.length_squared() <= 1.0e-8 {
        Quat::IDENTITY
    } else {
        quat.normalize()
    }
}

#[cfg(test)]
mod tests {
    use super::{rotate_around, scale_along, screen_gizmo_length, translate_along};
    use crate::eval::NodePose;
    use glam::{Mat4, Quat, Vec3};

    #[test]
    fn translate_uses_parent_space() {
        let parent = Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let pose = translate_along(NodePose::identity(), Vec3::X, 2.0, parent);
        // 父级绕 Y 转 90°：世界 +X 在父空间里是 +Z。
        assert!((pose.translation[0]).abs() < 1e-5);
        assert!((pose.translation[2] - 2.0).abs() < 1e-5);
    }

    #[test]
    fn rotate_around_world_axis_matches_world_composition() {
        let base = NodePose {
            rotation: Quat::from_axis_angle(Vec3::X, 0.3).to_array(),
            ..NodePose::identity()
        };
        let rotated = rotate_around(base, Vec3::Y, 0.7);
        let expected = Quat::from_axis_angle(Vec3::Y, 0.7) * Quat::from_axis_angle(Vec3::X, 0.3);
        let actual = Quat::from_array(rotated.rotation);
        let dot = expected.dot(actual).abs();
        assert!((dot - 1.0).abs() < 1e-5);
    }

    #[test]
    fn scale_maps_world_axis_to_local_component() {
        let base = NodePose {
            rotation: Quat::from_axis_angle(Vec3::X, std::f32::consts::FRAC_PI_2).to_array(),
            ..NodePose::identity()
        };
        let scaled = scale_along(base, Vec3::Y, 2.0);
        // 绕 X 转 90° 后，世界 +Y 在局部是 +Z。
        assert!((scaled.scale[2] - 2.0).abs() < 1e-5);
        assert!((scaled.scale[1] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn seam_report_detects_mismatched_frames() {
        use crate::eval::PoseState;
        let mut start = PoseState::with_nodes(1);
        let mut end = PoseState::with_nodes(1);
        end.nodes[0].translation = [1.0, 0.0, 0.0];
        end.nodes[0].rotation = Quat::from_axis_angle(Vec3::Y, 0.5).to_array();
        let report = super::seam_report(&start, &end);
        assert!((report.max_translation - 1.0).abs() < 1e-5);
        assert!((report.max_rotation_deg - 0.5_f32.to_degrees()).abs() < 1e-3);
        start.nodes[0].translation = [1.0, 0.0, 0.0];
        start.nodes[0].rotation = end.nodes[0].rotation;
        let closed = super::seam_report(&start, &end);
        assert!(closed.max_translation < 1e-6);
        assert!(closed.max_rotation_deg < 1e-4);
    }

    #[test]
    fn root_motion_samples_interpolate() {
        use crate::doc::RootMotionSample;
        let samples = vec![
            RootMotionSample {
                time: 0.0,
                translation: [0.0; 3],
                yaw: 0.0,
            },
            RootMotionSample {
                time: 2.0,
                translation: [2.0, 0.0, 0.0],
                yaw: 1.0,
            },
        ];
        let mid = super::sample_root_motion(&samples, 1.0).expect("sample");
        assert_eq!(mid.0, [1.0, 0.0, 0.0]);
        assert!((mid.1 - 0.5).abs() < 1e-5);
        let before = super::sample_root_motion(&samples, -1.0).expect("clamp");
        assert_eq!(before.0, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn gizmo_length_shrinks_with_distance() {
        let near = screen_gizmo_length(Vec3::new(0.0, 0.0, 2.0), Vec3::ZERO, 45.0, 1000.0, 100.0);
        let far = screen_gizmo_length(Vec3::new(0.0, 0.0, 20.0), Vec3::ZERO, 45.0, 1000.0, 100.0);
        assert!(near < far);
        assert!((far / near - 10.0).abs() < 0.1);
    }
}
