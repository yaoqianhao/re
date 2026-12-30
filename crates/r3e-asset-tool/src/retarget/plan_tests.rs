use super::*;
use crate::retarget::mapping::MapOverride;

fn skeleton(names: &[&str], parent: &[Option<usize>], rest: Vec<LocalTrs>) -> Skeleton {
    Skeleton {
        names: names.iter().map(|s| s.to_string()).collect(),
        parent: parent.to_vec(),
        rest,
    }
}

fn clip(names: &[&str], parent: &[Option<usize>], rest: Vec<LocalTrs>) -> Clip {
    let n = names.len();
    Clip {
        name: "t".into(),
        skeleton: skeleton(names, parent, rest.clone()),
        times: vec![0.0, 1.0],
        // 二维是 [骨][帧]：每根骨都要有 2 帧，否则 frame=1 就越界。
        frames: rest.iter().map(|s| vec![*s; 2]).collect(),
        animated: vec![true; n],
        kind: "test",
        joints: Vec::new(),
    }
}

/// 目标侧未映射骨必须刚性跟随父骨：它的局部旋转要回到 rest 局部值，
/// 不能因为父骨转了 30° 就把子骨一起再拧 30°。
#[test]
fn unmapped_child_keeps_rest_local_rotation() {
    let rig = Rig::new(&skeleton(
        &["a", "b"],
        &[None, Some(0)],
        vec![LocalTrs::IDENTITY, LocalTrs::IDENTITY],
    ));
    let src = clip(
        &["a"],
        &[None],
        vec![LocalTrs::new(
            DVec3::ZERO,
            DQuat::from_rotation_y(0.5),
            DVec3::ONE,
        )],
    );
    let pairs = vec![Pair {
        src: 0,
        dst: 0,
        from_map: false,
    }];
    let locals = pose_frame(
        &src,
        0,
        &pairs,
        &rig,
        &[],
        &[],
        MotionConfig::default(),
        1.0,
    );
    // 源动画 == 源 rest，增量应为单位：两根骨的局部旋转都等于 rest
    assert!(locals[0].r.angle_between(DQuat::IDENTITY) < 1e-12);
    assert!(locals[1].r.angle_between(DQuat::IDENTITY) < 1e-12);
}

/// 已映射骨必须拿到完整的世界增量：源骨转 90°，目标骨也转 90°（不管 rest 轴差多少）。
#[test]
fn mapped_bone_world_delta_is_preserved() {
    let rig = Rig::new(&skeleton(
        &["a", "b"],
        &[None, Some(0)],
        vec![
            LocalTrs::new(DVec3::ZERO, DQuat::IDENTITY, DVec3::ONE),
            LocalTrs::new(DVec3::ZERO, DQuat::from_rotation_x(0.3), DVec3::ONE),
        ],
    ));
    let rest = LocalTrs::new(DVec3::ZERO, DQuat::from_rotation_z(0.2), DVec3::ONE);
    let anim = LocalTrs::new(DVec3::ZERO, DQuat::from_rotation_z(0.2), DVec3::ONE);
    let mut c = clip(&["a"], &[None], vec![rest]);
    c.frames[0][0] = anim;
    let pairs = vec![Pair {
        src: 0,
        dst: 0,
        from_map: false,
    }];
    let locals = pose_frame(&c, 0, &pairs, &rig, &[], &[], MotionConfig::default(), 1.0);
    // delta = identity，因此根骨局部旋转 = 目标 rest 局部旋转
    assert!(locals[0].r.angle_between(DQuat::IDENTITY) < 1e-12);
    // 子骨是未映射的，局部旋转仍是自己的 rest
    assert!(locals[1].r.angle_between(DQuat::from_rotation_x(0.3)) < 1e-12);
}

/// 位移只走根链：子骨的局部平移永远等于目标 rest（否则会拉断骨架）。
#[test]
fn only_root_chain_translates() {
    let rig = Rig::new(&skeleton(
        &["root", "hip", "child"],
        &[None, Some(0), Some(1)],
        vec![
            LocalTrs::IDENTITY,
            LocalTrs::new(DVec3::new(0.0, 0.0, 0.5), DQuat::IDENTITY, DVec3::ONE),
            LocalTrs::new(DVec3::new(0.0, 0.3, 0.0), DQuat::IDENTITY, DVec3::ONE),
        ],
    ));
    let mut c = clip(
        &["root", "pelvis"],
        &[None, Some(0)],
        vec![
            LocalTrs::IDENTITY,
            LocalTrs::new(DVec3::ZERO, DQuat::IDENTITY, DVec3::ONE),
        ],
    );
    // 源跟骨前移 1.0
    c.frames[1][1].t = DVec3::new(1.0, 0.0, 0.0);
    let pairs = vec![
        Pair {
            src: 0,
            dst: 0,
            from_map: false,
        },
        Pair {
            src: 1,
            dst: 1,
            from_map: false,
        },
    ];
    let delta = c.frames[1][1].t - c.frames[0][1].t;
    let locals = pose_frame(
        &c,
        1,
        &pairs,
        &rig,
        &[0, 1],
        &[],
        MotionConfig { scale_motion: true },
        2.0,
    );
    // hip 的世界位移 = 源位移 × 腿长比 2.0
    let hip_world = locals[0].t + locals[1].t;
    assert!((hip_world - DVec3::new(delta.x * 2.0, 0.0, 0.5)).length() < 1e-9);
    // 子骨局部平移仍是 rest
    assert!((locals[2].t - DVec3::new(0.0, 0.3, 0.0)).length() < 1e-12);
}

/// 祖先节点带 0.01 缩放（UE 的 FBX 厘米→米习惯）时，世界位移必须换算到米，
/// 不能把 100cm 的位移当成 100m 直接搬给目标。
#[test]
fn root_motion_follows_ancestor_scale() {
    // 源：Armature(scale 0.01) → pelvis，pelvis 局部平移 0cm → 100cm
    let src_rest = vec![
        LocalTrs::new(DVec3::ZERO, DQuat::IDENTITY, DVec3::splat(0.01)),
        LocalTrs::new(DVec3::ZERO, DQuat::IDENTITY, DVec3::ONE),
    ];
    let mut c = Clip {
        name: "t".into(),
        skeleton: skeleton(&["Armature", "pelvis"], &[None, Some(0)], src_rest.clone()),
        times: vec![0.0, 1.0],
        frames: vec![vec![src_rest[0]; 2], vec![src_rest[1]; 2]],
        animated: vec![false, true],
        kind: "test",
        joints: Vec::new(),
    };
    c.frames[1][1] = LocalTrs::new(DVec3::new(100.0, 0.0, 0.0), DQuat::IDENTITY, DVec3::ONE);
    // 目标：单根 Root，位移承载骨就是它
    let rig = Rig::new(&skeleton(&["Root"], &[None], vec![LocalTrs::IDENTITY]));
    let pairs = vec![Pair {
        src: 1,
        dst: 0,
        from_map: false,
    }];
    let locals = pose_frame(&c, 1, &pairs, &rig, &[0], &[], MotionConfig::default(), 1.0);
    // 100cm × 0.01 = 1m
    assert!(
        (locals[0].t - DVec3::new(1.0, 0.0, 0.0)).length() < 1e-9,
        "期望 1m，实际 {:?}",
        locals[0].t
    );
}

#[test]
fn plan_reports_unmapped_with_reasons() {
    let src = clip(
        &["pelvis", "spine_01", "index_01_l", "ik_foot_root"],
        &[None, Some(0), Some(1), Some(0)],
        vec![LocalTrs::IDENTITY; 4],
    );
    let dst = skeleton(
        &["Hip", "Waist"],
        &[None, Some(0)],
        vec![LocalTrs::IDENTITY, LocalTrs::IDENTITY],
    );
    let plan = build_plan(&src, &dst, &BoneMap::new(&[], false));
    assert!(plan.pairs.len() >= 2);
    let finger = plan
        .unmapped_src
        .iter()
        .find(|u| u.name == "index_01_l")
        .expect("手指应在未映射清单里");
    assert!(finger.reason.contains("手指"));
    let ik = plan
        .unmapped_src
        .iter()
        .find(|u| u.name == "ik_foot_root")
        .expect("IK 应在未映射清单里");
    assert!(ik.reason.contains("IK"));
}

/// 两侧 rest 姿势差很多时（源 T-pose 手臂平举、目标 A-pose 手臂下垂），
/// 目标骨的**世界朝向**必须跟上源骨，而不是只跟上「相对 rest 的增量」。
#[test]
fn rest_pose_divergence_is_aligned_before_applying_delta() {
    // 目标：肩 → 上臂 → 前臂，整条手臂朝下（A-pose 下垂）
    let dst_parent = [None, Some(0), Some(1)];
    let dst = skeleton(
        &["Root", "Arm", "Hand"],
        &dst_parent,
        vec![
            LocalTrs::IDENTITY,
            LocalTrs::new(DVec3::new(0.0, -0.4, 0.0), DQuat::IDENTITY, DVec3::ONE),
            LocalTrs::new(DVec3::new(0.0, -0.4, 0.0), DQuat::IDENTITY, DVec3::ONE),
        ],
    );
    let rig = Rig::new(&dst);
    // 源：肩 → 上臂 → 前臂，整条手臂平举朝 +X（T-pose）
    let src_parent = [None, Some(0), Some(1)];
    let mut c = clip(
        &["root", "arm", "hand"],
        &src_parent,
        vec![
            LocalTrs::IDENTITY,
            LocalTrs::new(DVec3::new(0.4, 0.0, 0.0), DQuat::IDENTITY, DVec3::ONE),
            LocalTrs::new(DVec3::new(0.4, 0.0, 0.0), DQuat::IDENTITY, DVec3::ONE),
        ],
    );
    // 源动画：上臂绕 Z 转 90°，手臂从 +X 抬到 +Y
    c.frames[1][1].r = DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2);
    // 源当前手臂朝向（世界）
    let src_pos = world_positions(
        &src_parent,
        &[c.frames[0][0], c.frames[1][1], c.frames[2][1]],
    );
    let src_dir = (src_pos[2] - src_pos[1]).normalize();
    assert!(src_dir.angle_between(DVec3::new(0.0, 1.0, 0.0)) < 1e-9);

    let pairs = vec![
        Pair {
            src: 0,
            dst: 0,
            from_map: false,
        },
        Pair {
            src: 1,
            dst: 1,
            from_map: false,
        },
        Pair {
            src: 2,
            dst: 2,
            from_map: false,
        },
    ];
    // align：把目标「朝下」旋到源「朝 +X」
    let align = vec![
        DQuat::IDENTITY,
        shortest_arc(DVec3::new(0.0, -1.0, 0.0), DVec3::new(1.0, 0.0, 0.0)),
        DQuat::IDENTITY,
    ];
    let locals = pose_frame(
        &c,
        1,
        &pairs,
        &rig,
        &[],
        &align,
        MotionConfig::default(),
        1.0,
    );
    let dst_pos = world_positions(&dst_parent, &locals);
    let dst_dir = (dst_pos[2] - dst_pos[1]).normalize();
    assert!(
        dst_dir.angle_between(src_dir) < 1e-9,
        "对齐后目标手臂朝向应与源一致，实际 {dst_dir:?} vs {src_dir:?}"
    );

    // 对照：不传 align 时，下垂的手臂只能转到 -X，跟源的 +Y 差了 90° 以上
    let plain = pose_frame(&c, 1, &pairs, &rig, &[], &[], MotionConfig::default(), 1.0);
    let plain_pos = world_positions(&dst_parent, &plain);
    let plain_dir = (plain_pos[2] - plain_pos[1]).normalize();
    assert!(plain_dir.angle_between(src_dir) > 1.5);
}

/// 骨架父子链上的世界坐标（测试用，只看旋转与平移，不含缩放）。
fn world_positions(parent: &[Option<usize>], locals: &[LocalTrs]) -> Vec<DVec3> {
    let mut pos = vec![DVec3::ZERO; locals.len()];
    let mut rot = vec![DQuat::IDENTITY; locals.len()];
    for i in 0..locals.len() {
        match parent[i] {
            None => {
                pos[i] = locals[i].t;
                rot[i] = locals[i].r;
            }
            Some(p) => {
                pos[i] = pos[p] + rot[p] * locals[i].t;
                rot[i] = rot[p] * locals[i].r;
            }
        }
    }
    pos
}

/// `build_plan` 必须真的把 align 算出来（不是留着 identity 摆设）。
#[test]
fn build_plan_fills_align_for_limbs() {
    let src = clip(
        &["root", "arm"],
        &[None, Some(0)],
        vec![
            LocalTrs::IDENTITY,
            LocalTrs::new(DVec3::new(0.5, 0.0, 0.0), DQuat::IDENTITY, DVec3::ONE),
        ],
    );
    let dst = skeleton(
        &["Root", "Arm"],
        &[None, Some(0)],
        vec![
            LocalTrs::IDENTITY,
            LocalTrs::new(DVec3::new(0.0, -0.5, 0.0), DQuat::IDENTITY, DVec3::ONE),
        ],
    );
    let map = BoneMap::new(
        &[
            MapOverride {
                source: "root".into(),
                target: "Root".into(),
            },
            MapOverride {
                source: "arm".into(),
                target: "Arm".into(),
            },
        ],
        false,
    );
    let plan = build_plan(&src, &dst, &map);
    assert_eq!(plan.align.len(), dst.len());
    // Arm 的 rest 朝向差 90°，align 必须把 -Y 转到 +X
    let arm_align = plan.align[1];
    assert!((arm_align * DVec3::NEG_Y).angle_between(DVec3::X) < 1e-9);
}

/// 零长度 twist 子骨不能抢走骨朝向。
///
/// 回归：`rest_bone_dirs` 早期取「第一个子骨」，而 UE / Tripo 都会把 twist 辅助骨
/// 排在真子骨前面且局部平移为 0，于是骨朝向退化成父骨方向，align 旋错轴，
/// 重定向后四肢反折 180°（rebelsoldier 的 R_Thigh / L_Forearm 实测如此）。
#[test]
fn rest_bone_dirs_skips_zero_length_twist_child() {
    let parent = [None, Some(0), Some(1), Some(1)];
    // 0:Root  1:Arm  2:Twist(Arm 的零长度辅助骨)  3:Hand(Arm 的真子骨，+X 0.5)
    let locals = vec![
        LocalTrs::IDENTITY,
        LocalTrs::new(DVec3::ZERO, DQuat::IDENTITY, DVec3::ONE),
        LocalTrs::new(DVec3::ZERO, DQuat::IDENTITY, DVec3::ONE),
        LocalTrs::new(DVec3::new(0.5, 0.0, 0.0), DQuat::IDENTITY, DVec3::ONE),
    ];
    let world = world_positions(&parent, &locals);
    let dirs = rest_bone_dirs(&parent, &world);
    assert!(
        dirs[1].angle_between(DVec3::X) < 1e-9,
        "Arm 的朝向应指向真子骨 Hand(+X)，实际 {:?}",
        dirs[1]
    );
}

#[test]
fn plan_honours_map_overrides() {
    let src = clip(&["pelvis"], &[None], vec![LocalTrs::IDENTITY]);
    let dst = skeleton(
        &["Hip", "Pelvis"],
        &[None, Some(0)],
        vec![LocalTrs::IDENTITY, LocalTrs::IDENTITY],
    );
    let map = BoneMap::new(
        &[MapOverride {
            source: "pelvis".into(),
            target: "Pelvis".into(),
        }],
        false,
    );
    let plan = build_plan(&src, &dst, &map);
    assert_eq!(plan.pairs.len(), 1);
    assert_eq!(plan.pairs[0].dst, 1);
    assert!(plan.pairs[0].from_map);
}
