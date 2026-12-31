//! 视口聚焦取景：把镜头预设换算成世界空间的目标点 / 取景跨度 / 机位角。
//!
//! 骨骼可用时优先使用真实关节位置（眼 / 唇 / 耳 / 手 / 四肢），
//! 缺失时按包围盒身高比例回退，保证任意模型都不会取空景。

use crate::viewport::ViewPreset;

/// 聚焦计算用到的场景包围盒与视口宽高比。
pub(crate) struct FocusScene {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub aspect: f32,
}

/// 聚焦会用到的骨骼短名（顺序与 [`FocusAnchors::from_positions`] 的下标一一对应）。
pub(crate) const ANCHOR_BONES: [&str; 34] = [
    "face_eye_l",
    "face_eye_r",
    "face_brow_l",
    "face_brow_r",
    "face_nose",
    "face_lip_upper_l",
    "face_lip_upper_r",
    "face_lip_lower_l",
    "face_lip_lower_r",
    "face_lip_corner_l",
    "face_lip_corner_r",
    "face_ear_l",
    "face_ear_r",
    "hand_l",
    "hand_r",
    "upperarm_l",
    "upperarm_r",
    "lowerarm_l",
    "lowerarm_r",
    "spine_03",
    "spine_02",
    "spine_01",
    "pelvis",
    "neck_01",
    "thigh_l",
    "thigh_r",
    "calf_l",
    "calf_r",
    "foot_l",
    "foot_r",
    "ball_l",
    "ball_r",
    "clavicle_l",
    "clavicle_r",
];

/// 一次聚焦换算出的镜头参数。
pub(crate) struct FocusFrame {
    pub target: [f32; 3],
    pub span: f32,
    pub azimuth: f32,
    pub elevation: f32,
}

/// 分组后的骨骼世界位置（缺失项为空）。
struct FocusAnchors {
    eyes: Vec<[f32; 3]>,
    brows: Vec<[f32; 3]>,
    nose: Option<[f32; 3]>,
    lips: Vec<[f32; 3]>,
    ears: Vec<[f32; 3]>,
    hands: Vec<[f32; 3]>,
    arms: Vec<[f32; 3]>,
    spine: Vec<[f32; 3]>,
    neck: Option<[f32; 3]>,
    legs: Vec<[f32; 3]>,
    feet: Vec<[f32; 3]>,
    shoulders: Vec<[f32; 3]>,
}

impl FocusAnchors {
    fn from_positions(pos: &[Option<[f32; 3]>]) -> Self {
        let at = |i: usize| pos.get(i).copied().flatten();
        let pair = |a: usize, b: usize| [at(a), at(b)].into_iter().flatten().collect::<Vec<_>>();
        Self {
            eyes: pair(0, 1),
            brows: pair(2, 3),
            nose: at(4),
            lips: [at(5), at(6), at(7), at(8), at(9), at(10)]
                .into_iter()
                .flatten()
                .collect(),
            ears: pair(11, 12),
            hands: pair(13, 14),
            arms: [at(15), at(16), at(17), at(18)]
                .into_iter()
                .flatten()
                .collect(),
            spine: [at(19), at(20), at(21), at(22)]
                .into_iter()
                .flatten()
                .collect(),
            neck: at(23),
            legs: [at(24), at(25), at(26), at(27)]
                .into_iter()
                .flatten()
                .collect(),
            feet: [at(28), at(29), at(30), at(31)]
                .into_iter()
                .flatten()
                .collect(),
            shoulders: pair(32, 33),
        }
    }
}

/// 按预设计算镜头取景参数。
pub(crate) fn frame_for(
    preset: ViewPreset,
    scene: &FocusScene,
    positions: &[Option<[f32; 3]>],
) -> FocusFrame {
    let anchors = FocusAnchors::from_positions(positions);
    let h = height(scene);
    let c = center(scene);
    let aspect = scene.aspect.max(0.01);
    match preset {
        ViewPreset::FullBody => {
            let size = [
                (scene.max[0] - scene.min[0]).max(1e-3),
                (scene.max[1] - scene.min[1]).max(1e-3),
                (scene.max[2] - scene.min[2]).max(1e-3),
            ];
            FocusFrame {
                target: c,
                span: size[1].max(size[0] / aspect) * 1.28,
                azimuth: 0.0,
                elevation: 4.0,
            }
        }
        ViewPreset::Head => {
            // 头顶下 12.5% 身高 ≈ 头部中心；视野纵向跨 30% 身高容纳头 + 颈肩。
            FocusFrame {
                target: [c[0], scene.max[1] - 0.125 * h, c[2]],
                span: 0.30 * h,
                azimuth: 0.0,
                elevation: 2.0,
            }
        }
        ViewPreset::UpperBody => upper_body(scene, &anchors),
        ViewPreset::Torso => {
            let ys: Vec<f32> = anchors.spine.iter().map(|p| p[1]).collect();
            if ys.len() >= 2 {
                let top = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max) + 0.06 * h;
                let bottom = ys.iter().copied().fold(f32::INFINITY, f32::min) - 0.06 * h;
                FocusFrame {
                    target: [c[0], (top + bottom) * 0.5, c[2]],
                    span: (top - bottom).max(0.26 * h),
                    azimuth: 0.0,
                    elevation: 4.0,
                }
            } else {
                FocusFrame {
                    target: [c[0], scene.max[1] - 0.36 * h, c[2]],
                    span: 0.30 * h,
                    azimuth: 0.0,
                    elevation: 4.0,
                }
            }
        }
        ViewPreset::Face => {
            let target = match centroid(&anchors.eyes) {
                Some(mid) => [mid[0], mid[1] - 0.008 * h, face_front_z(scene, mid[2])],
                None => [c[0], scene.max[1] - 0.075 * h, face_front_z(scene, c[2])],
            };
            FocusFrame {
                target,
                span: 0.125 * h,
                azimuth: 0.0,
                elevation: 2.0,
            }
        }
        ViewPreset::Eyes => {
            let (target, span) = match eye_center(&anchors) {
                Some(mid) => {
                    let sep = spread(&anchors.eyes);
                    (
                        [mid[0], mid[1], face_front_z(scene, mid[2])],
                        (sep * 2.3 / aspect).max(0.065 * h),
                    )
                }
                None => (
                    [c[0], scene.max[1] - 0.060 * h, face_front_z(scene, c[2])],
                    0.065 * h,
                ),
            };
            FocusFrame {
                target,
                span,
                azimuth: 0.0,
                elevation: 2.0,
            }
        }
        ViewPreset::Nose => {
            let target = match anchors.nose {
                Some(p) => [p[0], p[1], face_front_z(scene, p[2])],
                None => [c[0], scene.max[1] - 0.080 * h, face_front_z(scene, c[2])],
            };
            FocusFrame {
                target,
                span: 0.07 * h,
                azimuth: 0.0,
                elevation: 2.0,
            }
        }
        ViewPreset::Lips => {
            let (target, span) = match centroid(&anchors.lips) {
                Some(mid) => {
                    let width = spread(&anchors.lips);
                    (
                        [mid[0], mid[1], face_front_z(scene, mid[2])],
                        (width * 2.0 / aspect).max(0.06 * h),
                    )
                }
                None => (
                    [c[0], scene.max[1] - 0.100 * h, face_front_z(scene, c[2])],
                    0.06 * h,
                ),
            };
            FocusFrame {
                target,
                span,
                azimuth: 0.0,
                elevation: 2.0,
            }
        }
        ViewPreset::Ears => {
            let (target, span) = match centroid(&anchors.ears) {
                Some(mid) => {
                    let sep = spread(&anchors.ears);
                    (
                        [mid[0], mid[1], face_front_z(scene, mid[2])],
                        (sep * 1.6 / aspect).max(0.11 * h),
                    )
                }
                None => (
                    [c[0], scene.max[1] - 0.060 * h, face_front_z(scene, c[2])],
                    0.11 * h,
                ),
            };
            FocusFrame {
                target,
                span,
                azimuth: 20.0,
                elevation: 3.0,
            }
        }
        ViewPreset::Arms => {
            let mut points = anchors.arms.clone();
            points.extend_from_slice(&anchors.hands);
            match fit_points(&points, aspect, 1.28, 0.24 * h) {
                Some((target, span)) => FocusFrame {
                    target,
                    span,
                    azimuth: 0.0,
                    elevation: 4.0,
                },
                None => upper_body(scene, &anchors),
            }
        }
        ViewPreset::Hands => {
            // 指甲 / 手长都看单手特写（角色左手在画面右侧）。
            let (target, span) = match anchors.hands.first().copied() {
                Some(p) => ([p[0], p[1] - 0.045 * h, p[2]], 0.14 * h),
                None => (
                    [
                        c[0] + (scene.max[0] - c[0]) * 0.75,
                        scene.max[1] - 0.47 * h,
                        c[2],
                    ],
                    0.15 * h,
                ),
            };
            FocusFrame {
                target,
                span,
                azimuth: 0.0,
                elevation: 3.0,
            }
        }
        ViewPreset::Legs => {
            let mut points = anchors.legs.clone();
            points.extend_from_slice(&anchors.feet);
            match fit_points(&points, aspect, 1.16, 0.34 * h) {
                Some((target, span)) => FocusFrame {
                    target,
                    span,
                    azimuth: 0.0,
                    elevation: 4.0,
                },
                None => FocusFrame {
                    target: [c[0], scene.min[1] + 0.26 * h, c[2]],
                    span: 0.52 * h,
                    azimuth: 0.0,
                    elevation: 4.0,
                },
            }
        }
        ViewPreset::Feet => match fit_points(&anchors.feet, aspect, 1.5, 0.14 * h) {
            Some((target, span)) => FocusFrame {
                target,
                span,
                azimuth: 20.0,
                elevation: 10.0,
            },
            None => FocusFrame {
                target: [c[0], scene.min[1] + 0.04 * h, c[2]],
                span: 0.15 * h,
                azimuth: 20.0,
                elevation: 10.0,
            },
        },
    }
}

fn upper_body(scene: &FocusScene, anchors: &FocusAnchors) -> FocusFrame {
    let h = height(scene);
    let c = center(scene);
    let ys: Vec<f32> = anchors.spine.iter().map(|p| p[1]).collect();
    let (target, mut span) = if ys.len() >= 2 {
        let spine_top = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let top = spine_top.max(anchors.neck.map(|p| p[1]).unwrap_or(spine_top)) + 0.05 * h;
        let bottom = ys.iter().copied().fold(f32::INFINITY, f32::min) - 0.07 * h;
        (
            [c[0], (top + bottom) * 0.5, c[2]],
            (top - bottom).max(0.30 * h),
        )
    } else {
        ([c[0], scene.max[1] - 0.30 * h, c[2]], 0.44 * h)
    };
    let mut arm_pts: Vec<[f32; 3]> = Vec::new();
    arm_pts.extend_from_slice(&anchors.shoulders);
    arm_pts.extend_from_slice(&anchors.arms);
    if let Some(half) = arm_pts.iter().map(|p| (p[0] - c[0]).abs()).reduce(f32::max) {
        span = span.max(half * 2.0 / scene.aspect.max(0.01) * 1.05);
    }
    FocusFrame {
        target,
        span,
        azimuth: 0.0,
        elevation: 4.0,
    }
}

fn height(scene: &FocusScene) -> f32 {
    (scene.max[1] - scene.min[1]).max(1e-3)
}

/// 面部镜头的目标深度：骨骼在头内，把目标前移到脸皮附近，避免近裁平面切脸。
fn face_front_z(scene: &FocusScene, bone_z: f32) -> f32 {
    let h = height(scene);
    bone_z.max((scene.max[2] - 0.01 * h).min(bone_z + 0.05 * h))
}

fn center(scene: &FocusScene) -> [f32; 3] {
    [
        (scene.min[0] + scene.max[0]) * 0.5,
        (scene.min[1] + scene.max[1]) * 0.5,
        (scene.min[2] + scene.max[2]) * 0.5,
    ]
}

fn centroid(points: &[[f32; 3]]) -> Option<[f32; 3]> {
    if points.is_empty() {
        return None;
    }
    let mut sum = [0.0f32; 3];
    for p in points {
        for axis in 0..3 {
            sum[axis] += p[axis];
        }
    }
    let n = points.len() as f32;
    Some([sum[0] / n, sum[1] / n, sum[2] / n])
}

fn spread(points: &[[f32; 3]]) -> f32 {
    let min = points.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
    let max = points
        .iter()
        .map(|p| p[0])
        .fold(f32::NEG_INFINITY, f32::max);
    if min.is_finite() && max.is_finite() {
        (max - min).max(0.0)
    } else {
        0.0
    }
}

/// 两眼（与眉毛）中心；有眉骨时把目标上移一点，让眉眼同在画面里。
fn eye_center(anchors: &FocusAnchors) -> Option<[f32; 3]> {
    let eyes = centroid(&anchors.eyes)?;
    match centroid(&anchors.brows) {
        Some(brows) => Some([eyes[0], (eyes[1] + brows[1]) * 0.5, eyes[2]]),
        None => Some(eyes),
    }
}

/// 把一组关节点的包围盒收进画面：返回中心点与纵向取景跨度。
fn fit_points(
    points: &[[f32; 3]],
    aspect: f32,
    margin: f32,
    min_span: f32,
) -> Option<([f32; 3], f32)> {
    if points.len() < 2 {
        return None;
    }
    let mut lo = points[0];
    let mut hi = points[0];
    for p in points {
        for axis in 0..3 {
            lo[axis] = lo[axis].min(p[axis]);
            hi[axis] = hi[axis].max(p[axis]);
        }
    }
    let center = [
        (lo[0] + hi[0]) * 0.5,
        (lo[1] + hi[1]) * 0.5,
        (lo[2] + hi[2]) * 0.5,
    ];
    let ex = (hi[0] - lo[0]).max(0.0);
    let ey = (hi[1] - lo[1]).max(0.0);
    let span = (ey.max(ex / aspect.max(0.01)) * margin).max(min_span);
    Some((center, span))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene() -> FocusScene {
        FocusScene {
            min: [-0.45, 0.0, -0.35],
            max: [0.45, 1.75, 0.35],
            aspect: 4.0 / 3.0,
        }
    }

    fn skeleton() -> Vec<Option<[f32; 3]>> {
        let mut pos = vec![None; ANCHOR_BONES.len()];
        let mut set = |name: &str, point: [f32; 3]| {
            let index = ANCHOR_BONES
                .iter()
                .position(|bone| *bone == name)
                .expect("锚点表应包含该骨骼");
            pos[index] = Some(point);
        };
        set("face_eye_l", [0.032, 1.63, 0.08]);
        set("face_eye_r", [-0.032, 1.63, 0.08]);
        set("face_brow_l", [0.034, 1.66, 0.085]);
        set("face_brow_r", [-0.034, 1.66, 0.085]);
        set("face_nose", [0.0, 1.59, 0.10]);
        set("face_lip_upper_l", [0.015, 1.55, 0.09]);
        set("face_lip_upper_r", [-0.015, 1.55, 0.09]);
        set("face_lip_lower_l", [0.015, 1.53, 0.09]);
        set("face_lip_lower_r", [-0.015, 1.53, 0.09]);
        set("face_lip_corner_l", [0.028, 1.54, 0.085]);
        set("face_lip_corner_r", [-0.028, 1.54, 0.085]);
        set("face_ear_l", [0.075, 1.61, 0.0]);
        set("face_ear_r", [-0.075, 1.61, 0.0]);
        set("hand_l", [0.24, 0.85, 0.02]);
        set("hand_r", [-0.24, 0.85, 0.02]);
        set("upperarm_l", [0.19, 1.43, 0.0]);
        set("upperarm_r", [-0.19, 1.43, 0.0]);
        set("lowerarm_l", [0.22, 1.13, 0.0]);
        set("lowerarm_r", [-0.22, 1.13, 0.0]);
        set("spine_03", [0.0, 1.28, 0.0]);
        set("spine_02", [0.0, 1.15, 0.0]);
        set("spine_01", [0.0, 1.03, 0.0]);
        set("pelvis", [0.0, 0.93, 0.0]);
        set("neck_01", [0.0, 1.47, 0.0]);
        set("thigh_l", [0.09, 0.91, 0.0]);
        set("thigh_r", [-0.09, 0.91, 0.0]);
        set("calf_l", [0.09, 0.50, 0.0]);
        set("calf_r", [-0.09, 0.50, 0.0]);
        set("foot_l", [0.09, 0.09, 0.0]);
        set("foot_r", [-0.09, 0.09, 0.0]);
        set("ball_l", [0.09, 0.03, 0.08]);
        set("ball_r", [-0.09, 0.03, 0.08]);
        set("clavicle_l", [0.06, 1.44, 0.03]);
        set("clavicle_r", [-0.06, 1.44, 0.03]);
        pos
    }

    #[test]
    fn every_preset_frames_with_and_without_bones() {
        let s = scene();
        let bones = skeleton();
        let empty = vec![None; ANCHOR_BONES.len()];
        for preset in [
            ViewPreset::FullBody,
            ViewPreset::UpperBody,
            ViewPreset::Torso,
            ViewPreset::Head,
            ViewPreset::Face,
            ViewPreset::Eyes,
            ViewPreset::Nose,
            ViewPreset::Lips,
            ViewPreset::Ears,
            ViewPreset::Arms,
            ViewPreset::Hands,
            ViewPreset::Legs,
            ViewPreset::Feet,
        ] {
            for positions in [&bones, &empty] {
                let frame = frame_for(preset, &s, positions);
                assert!(
                    frame.span.is_finite() && frame.span > 0.0,
                    "{preset:?} 跨度非法"
                );
                assert!(
                    frame.target.iter().all(|v| v.is_finite()),
                    "{preset:?} 目标非法"
                );
                assert!(frame.azimuth.is_finite() && frame.elevation.is_finite());
            }
        }
    }

    #[test]
    fn facial_presets_follow_bones_and_nest_spans() {
        let s = scene();
        let bones = skeleton();
        let eyes = frame_for(ViewPreset::Eyes, &s, &bones);
        assert!((eyes.target[1] - 1.645).abs() < 0.01, "眼区应对准眉眼之间");
        let face = frame_for(ViewPreset::Face, &s, &bones);
        let head = frame_for(ViewPreset::Head, &s, &bones);
        assert!(eyes.target[1] > face.target[1], "眼区应在面部中心上方");
        assert!(
            eyes.span < face.span && face.span < head.span,
            "特写层级应递进"
        );
        let lips = frame_for(ViewPreset::Lips, &s, &bones);
        assert!((lips.target[1] - 1.54).abs() < 0.01, "唇区应对准唇骨");
        let ears = frame_for(ViewPreset::Ears, &s, &bones);
        assert!((ears.target[1] - 1.61).abs() < 0.01);
        let hand = frame_for(ViewPreset::Hands, &s, &bones);
        assert!((hand.target[0] - 0.24).abs() < 1e-4, "指甲特写应落在单手");
        assert!((hand.target[1] - 0.77125).abs() < 0.02);
    }

    #[test]
    fn fallback_spans_use_height_fractions() {
        let s = scene();
        let empty = vec![None; ANCHOR_BONES.len()];
        let h = 1.75;
        let eyes = frame_for(ViewPreset::Eyes, &s, &empty);
        assert!((eyes.span - 0.065 * h).abs() < 1e-4);
        let lips = frame_for(ViewPreset::Lips, &s, &empty);
        assert!((lips.span - 0.06 * h).abs() < 1e-4);
        let full = frame_for(ViewPreset::FullBody, &s, &empty);
        assert!(full.span > s.max[1] - s.min[1], "全身取景应留边距");
    }
}
