//! M2 F04：两骨骼 IK（大腿 -> 小腿 -> 脚踝）脚部贴地的可执行判据。
//!
//! 本文件不碰 GPU、不开窗口：只吃 `Scene` + `TerrainPatch`，逐帧跑
//! `update_animations`（IK 挂在它的尾部，D21 FP6 = A）再对账脚踝世界高度。
//!
//! | 测试 | 判据 |
//! | --- | --- |
//! | `step_terrain_keeps_both_feet_on_ground_for_600_frames` | (1) 台阶 0.15m，600 帧双脚踏面误差 < 2cm |
//! | `slope_terrain_keeps_both_feet_on_ground_for_600_frames` | (1) 25 度坡，600 帧双脚踏面误差 < 2cm |
//! | `ik_target_follows_root_motion_instead_of_standing_still` | (2) 根运动同开时目标随实体平移（不原地不动） |
//! | `overreach_clamps_to_max_reach_without_nan` | (3) 超伸夹紧在最大可达距离，输出无 NaN / Inf |
//! | `undeclared_ik_leaves_pose_bit_identical` | (4) 未声明 `ik` 时逐帧姿态与改动前逐位不变 |
//! | `zero_weight_chain_keeps_pose_but_still_solves` | (4) 权重 0 时解算照跑、姿态逐位不变 |
//! | `missing_terrain_and_outside_patch_are_counted_as_skips` | (5) 无地形 / 点不在地表内 -> 跳过并计数 |
//! | `nonuniform_scale_leg_is_skipped_not_approximated` | (6) 非等比缩放放弃 IK 并计数，不做近似 |
//! | `missing_joint_path_counts_and_never_panics` | (5)(6) 关节解析不到 / 层级不成立 -> 计数不 panic |
//! | `ground_offset_lifts_target_above_terrain` | (1) 延伸：`ground_offset` 精确抬高目标点 |
//! | `ik_decl_serializes_without_default_keys_and_roundtrips` | 落盘契约：缺省不输出键、往返相等 |
//! | `solve_two_bone_puts_foot_exactly_on_reachable_target` | 几何正确性：解出的旋转回代 FK 落点即目标 |
//! | `half_weight_blends_pose_between_rest_and_ground` | 权重 0.5 落在「原姿态」与「贴地姿态」之间 |
//! | `ik_is_idempotent_across_frames_without_anim_tracks` | 无轨道输入时第 2 帧起姿态逐位不动（写回不得回灌） |
//! | `quat_from_matrix_strips_uniform_scale` | 世界→局部：父链带等比缩放时提取的旋转与换算后的局部旋转都必须成立 |
//! | `ik_switch_off_skips_solve_and_restores_pre_ik_pose` | 总开关：关闭后不解算、姿态还原到 IK 前；重开恢复 |
//!
//! F09 的脚底口径判据（脚掌厚度 / 实测优先 / 脏绑定护栏）已拆到 `tests/anim_ik_sole.rs`，
//! 避免本文件越过 800 行 lint-size 阈值。
//!
//! 夹具（双腿角色、台阶 / 坡 / 远离角色的地表）在 `tests/anim_ik_rig/mod.rs`。

#[path = "anim_ik_rig/mod.rs"]
mod rig;

use rig::*;

// ---------------------------------------------------------------------------
// 判据①：台阶 / 25 度坡各 600 帧，双脚踏面误差最大值 < 2cm
// ---------------------------------------------------------------------------

/// 判据①（台阶 0.15m）：600 帧里两条腿每一帧的脚踝竖直误差都 < 2cm。
///
/// 同时守住「解算真的发生了」：`solved` 必须是 1200（2 条链 × 600 帧），否则
/// 「误差为 0」可能只是「根本没跑」。
#[test]
fn step_terrain_keeps_both_feet_on_ground_for_600_frames() {
    let step = step_terrain();
    // 台阶两侧的地面高度先记下来：断言里要说明「两只脚踩的不是同一个高度」
    let left_ground = step.sample_height(-HALF_STANCE, 0.0).expect("左脚在块内");
    let right_ground = step.sample_height(HALF_STANCE, 0.0).expect("右脚在块内");
    assert!(
        (right_ground - left_ground).abs() > 0.1,
        "两只脚必须分处台阶两侧（{:?} vs {:?}）",
        left_ground,
        right_ground
    );

    let mut rig = Rig::new(0.0, vec![step], Some(both_legs()), vec![], None);
    let mut worst = 0.0f32;
    for _ in 0..600 {
        rig.step();
        for foot in [rig.left.2, rig.right.2] {
            worst = worst.max(rig.foot_error(foot, 0.0));
        }
    }

    assert!(
        worst < IK_FOOT_ERROR_LIMIT,
        "台阶地形最大贴地误差 {worst} 超过 {} 米",
        IK_FOOT_ERROR_LIMIT
    );
    assert_eq!(600, rig.ik().frames(), "每帧都要算");
    assert_eq!(1200, rig.ik().solved(), "2 条链 × 600 帧都该解算");
    assert_eq!(0, rig.ik().clamped(), "0.15m 台阶不该把腿拉直");
    assert_eq!(0, rig.ik().skipped_no_terrain());
}

/// 判据①（25 度坡）：600 帧里两条腿的脚踝逐帧误差都 < 2cm，且左右脚高度差随坡
/// 保持「右脚高于左脚」（坡沿 +x 抬升）——证明按脚踝 `x` 各自采样，不是一刀切。
#[test]
fn slope_terrain_keeps_both_feet_on_ground_for_600_frames() {
    let mut rig = Rig::new(0.0, vec![slope_terrain()], Some(both_legs()), vec![], None);
    let mut worst = 0.0f32;
    for _ in 0..600 {
        rig.step();
        for foot in [rig.left.2, rig.right.2] {
            worst = worst.max(rig.foot_error(foot, 0.0));
        }
    }
    assert!(
        worst < IK_FOOT_ERROR_LIMIT,
        "坡地最大贴地误差 {worst} 超过 {} 米",
        IK_FOOT_ERROR_LIMIT
    );
    let left = rig.foot_world(rig.left.2).y;
    let right = rig.foot_world(rig.right.2).y;
    // 坡高差理论值：2 * HALF_STANCE * tan(25°)
    let want = 2.0 * HALF_STANCE * SLOPE_DEG.to_radians().tan();
    assert!(
        right - left > 0.0 && (right - left - want).abs() < IK_FOOT_ERROR_LIMIT,
        "左右脚高差 {} 与坡度理论值 {want} 不符",
        right - left
    );
    assert_eq!(1200, rig.ik().solved());
}

// ---------------------------------------------------------------------------
// 判据②：实体被推着走时 IK 目标随实体平移，不原地不动
// ---------------------------------------------------------------------------

/// 判据②：`1 m/s` 走 600 帧（10s，走 10m），脚踝世界 `x` 必须跟着实体一起走。
///
/// 两条断言分工：
/// * 「不原地不动」——末帧脚 `x` 相对首帧至少前进 5m（钉死「目标留在出生点」的实现）；
/// * 「同步平移」——脚 `x` 与实体 `x` 的差恒定在半个跨距内（允许一帧的先后，见下）。
///
/// 一帧的先后是采样与位移分层的形状：`update_animations` 只解决姿态，实体位置由位移
/// 执行层在采样之后写；IK 在 `update_animations` 末尾读到的位置比「本帧位移已落地」
/// 早一步，故容差取 `2 · dt · v`。
///
/// M2 起这个「推实体的人」不再是根运动累积器，而是测试自己扮演的位移执行层
/// （[`Rig::advance`]）——位置权威只剩实体，判据本身不变。
#[test]
fn ik_target_follows_entity_instead_of_standing_still() {
    let speed = Vec3::new(1.0, 0.0, 0.0);
    let mut rig = Rig::new(
        0.0,
        vec![wide_flat("ground", 0.0)],
        Some(both_legs()),
        vec![],
        Some(speed),
    );

    let first_root = rig.root_position().x;
    rig.step();
    let start_foot = rig.foot_world(rig.left.2).x;
    let start_root = rig.root_position().x;

    let mut worst_error = 0.0f32;
    for _ in 0..600 {
        // 与运行时同序：先 `update_animations`（含 IK），再由位移执行层推实体
        rig.step();
        worst_error = worst_error.max(rig.foot_error(rig.left.2, 0.0));
        worst_error = worst_error.max(rig.foot_error(rig.right.2, 0.0));
    }

    let root_moved = rig.root_position().x - first_root;
    let foot_moved = rig.foot_world(rig.left.2).x - start_foot;
    assert!(root_moved > 9.0, "实体该走约 10m，实际 {root_moved}");
    assert!(
        foot_moved > 5.0,
        "脚踝必须跟着实体走（判据②），实际只走了 {foot_moved}m"
    );
    assert!(
        (foot_moved - root_moved).abs() < 3.0 * DT * speed.x,
        "脚踝位移 {foot_moved} 与实体位移 {root_moved} 不同步"
    );
    let offset = rig.foot_world(rig.left.2).x - rig.root_position().x;
    assert!(
        (offset - (start_foot - start_root)).abs() < 3.0 * DT * speed.x,
        "脚踝相对实体的偏移该恒定，实际 {offset}"
    );
    assert!(
        worst_error < IK_FOOT_ERROR_LIMIT,
        "边走边贴地时最大误差 {worst_error} 超过 {}",
        IK_FOOT_ERROR_LIMIT
    );
}

// ---------------------------------------------------------------------------
// 判据③：超伸夹紧到最大可达距离，输出无 NaN / Inf
// ---------------------------------------------------------------------------

/// 判据③：把地面压到 `-1m`（髋到目标 1.86m ≫ 腿长 0.9m），腿必被拉直并夹紧。
///
/// 断言三件事：`clamped` 计数增长、实际可达距离不超过 `L1+L2`、全身变换仍是有限值
/// ——「绝不返回 NaN」是本卡的硬底线，不是「大概率不会」。
#[test]
fn overreach_clamps_to_max_reach_without_nan() {
    let mut rig = Rig::new(
        0.0,
        vec![flat("pit", -1.0)],
        Some(both_legs()),
        vec![],
        None,
    );

    for _ in 0..60 {
        rig.step();
        assert!(all_finite(&rig), "夹紧时不许出现 NaN / Inf");
    }

    let sole = rig.sole;
    let ik = rig.ik();
    assert_eq!(120, ik.solved(), "2 条链 × 60 帧都该「解出来」");
    assert!(ik.clamped() >= 120, "每条腿每帧都该被判为夹紧");
    assert!(
        ik.last_reach() <= LEG_MAX,
        "可达距离不能超过腿长，实际 {}",
        ik.last_reach()
    );
    let foot_y = rig.foot_world(rig.left.2).y;
    let want = HIP_Y - (LEG_MAX - IK_REACH_EPS);
    assert!(
        (foot_y - want).abs() < 1e-3,
        "夹紧后脚踝该在 {want}（髋高 - 可达距离），实际 {foot_y}"
    );
    // 误差被如实记下（1m 的坑是踩不到的）：`error` 是「想去的」与「能到的」之差。
    // F09 起目标点是脚底，脚踝目标高度 = 坑底 + 脚掌厚度，残差随之变化，按公式核。
    let want_error = (HIP_Y - (-1.0 + sole)).abs() - LEG_MAX;
    assert!(
        (ik.last_error() - want_error).abs() < 1e-3,
        "夹紧残差该约 {want_error}m，实际 {}",
        ik.last_error()
    );
}

// ---------------------------------------------------------------------------
// 判据④：未声明 `ik` 时逐帧姿态与改动前逐位不变
// ---------------------------------------------------------------------------

/// 判据④：没有实例声明 `ik` 时，`apply_foot_ik` 在扫一遍声明表后就返回。
///
/// 三重钉法：
/// 1. `frames() == 0`、所有计数为 0 —— IK 阶段根本没进去；
/// 2. 腿的 6 个节点位与 spawn 时逐位相同 —— 没人偷偷动过脚；
/// 3. 声明一个**空链**的 `ik`（`{}`）后，300 帧的姿态位序列与完全不声明时**逐帧相等**
///    —— 落盘里那个 `{}` 不算「开了 IK」，这一点是 F02/F03 零变化验收的延续。
#[test]
fn undeclared_ik_leaves_pose_bit_identical() {
    let speed = Vec3::new(2.0, 0.0, 0.0);
    let tracks = || vec![linear_track("hero", 10.0, speed)];

    let mut silent = Rig::new(0.0, vec![flat("ground", 0.0)], None, tracks(), None);
    let mut empty_decl = Rig::new(
        0.0,
        vec![flat("ground", 0.0)],
        Some(IkDecl::default()),
        tracks(),
        None,
    );

    let legs_spawn = pose_bits(&silent);
    for frame in 0..300 {
        silent.step();
        empty_decl.step();

        assert_eq!(
            pose_bits(&silent),
            pose_bits(&empty_decl),
            "第 {frame} 帧：空 ik 声明与不声明必须逐位相同"
        );
        // 腿的姿态一行都不该被 IK 改（`hero` 有轨道，位置归动画；腿没有轨道）
        let legs_now: Vec<_> = pose_bits(&silent)
            .into_iter()
            .skip(1) // 跳过 `hero`
            .collect();
        let legs_spawn: Vec<_> = legs_spawn.iter().copied().skip(1).collect();
        assert_eq!(legs_spawn, legs_now, "第 {frame} 帧：腿被 IK 动过了");
    }

    let ik = silent.ik();
    assert_eq!(0, ik.frames(), "未声明 ik 时不该有帧计数");
    assert_eq!(0, ik.solved());
    assert_eq!(0, ik.clamped());
    assert_eq!(0, ik.skipped_no_terrain());
    assert_eq!(0, ik.skipped_nonuniform_scale());
    assert_eq!(0, ik.skipped_missing_node());
    assert!(!ik.enabled());
    assert!(empty_decl.ik().frames() == 0, "空链声明同样不进入 IK 阶段");

    // 动画本身照常：`hero` 的轨道仍在，但根平移被清零，位置停在 spawn 基准位。
    // M1 起 `hero` 是骨架根：轨道上那 2 m/s 的位移在采样阶段就被清零，
    // 根节点只能停在 spawn 的基准位上。这条断言守的就是「根平移恒置零」。
    let want = Vec3::ZERO;
    let got = silent.root_position();
    assert_eq!(
        want.to_array().map(f32::to_bits),
        got.to_array().map(f32::to_bits),
        "根轨道不得写根位置（M1 恒置零），期望 {want:?} 实际 {got:?}"
    );
}

/// 判据④（权重 0）：`weight = 0` 的链仍要走完解算并计数，但**一个 bit 都不写**。
///
/// 这条和上一条分工：上一条守「没开」；这条守「开了但权重 0」——写回处必须原样保留
/// 旧旋转，否则淡出到 0 的瞬间姿态会跳。
#[test]
fn zero_weight_chain_keeps_pose_but_still_solves() {
    let decl = IkDecl::new(vec![
        IkChainDecl::new("hip_l", "knee_l", "foot_l").with_weight(0.0),
        IkChainDecl::new("hip_r", "knee_r", "foot_r").with_weight(0.0),
    ]);
    let mut rig = Rig::new(0.0, vec![flat("ground", 0.0)], Some(decl), vec![], None);
    let before = pose_bits(&rig);

    for _ in 0..120 {
        rig.step();
    }

    assert_eq!(120, rig.ik().frames(), "声明了就得按帧计数");
    assert_eq!(240, rig.ik().solved(), "权重 0 的链照常解算");
    assert_eq!(before, pose_bits(&rig), "权重 0 时姿态必须逐位不变");
}

// ---------------------------------------------------------------------------
// 判据⑤：无地形 / 点不落地表 → 跳过并计数
// ---------------------------------------------------------------------------

/// 判据⑤：`terrain` 为空、以及脚踝落在所有地表块之外，都要跳过并计入
/// `skipped_no_terrain`，**绝不**把脚硬拉到「地面 0」。
#[test]
fn missing_terrain_and_outside_patch_are_counted_as_skips() {
    // 1) 场景里根本没有地表
    let mut bare = Rig::new(0.0, vec![], Some(both_legs()), vec![], None);
    let before = pose_bits(&bare);
    assert!(
        ground_height(&bare.scene.terrain, 0.0, 0.0).is_none(),
        "空地表表必须取不到高度"
    );
    for _ in 0..60 {
        bare.step();
    }
    assert_eq!(120, bare.ik().skipped_no_terrain(), "2 条链 × 60 帧");
    assert_eq!(0, bare.ik().solved(), "没地面就不该有解");
    assert_eq!(before, pose_bits(&bare), "跳过的链不许改姿态");

    // 2) 地表存在，但离角色 100m 远 —— 脚踝 `(x, z)` 落不进任何块
    let mut far = Rig::new(0.0, vec![far_terrain()], Some(both_legs()), vec![], None);
    let before = pose_bits(&far);
    for _ in 0..30 {
        far.step();
    }
    assert_eq!(60, far.ik().skipped_no_terrain());
    assert_eq!(0, far.ik().solved());
    assert_eq!(before, pose_bits(&far));
    assert!(
        ground_height(&far.scene.terrain, 0.0, 0.0).is_none(),
        "块外必须返回 None，而不是 0"
    );
    assert_eq!(
        Some(0.0),
        ground_height(&far.scene.terrain, 101.0, 101.0),
        "块内平坦地表的采样值应是 0，与块外 None 可区分"
    );
}

// ---------------------------------------------------------------------------
// 判据⑥：非等比缩放 → 放弃并计数，不在这种矩阵上强算
// ---------------------------------------------------------------------------

/// 判据⑥：`hero` 被拉成 `(2, 1, 1)` 后，髋 / 膝的世界矩阵带非等比缩放，
/// 旋转换算不再成立 —— 一律跳过并计数，姿态逐位不变。
///
/// 判别力：若实现忽略缩放硬解，脚会被拉到地面上（误差 4cm）且计数为 0，本条即失败。
#[test]
fn nonuniform_scale_leg_is_skipped_not_approximated() {
    let mut rig = Rig::new(
        0.0,
        vec![flat("ground", 0.0)],
        Some(both_legs()),
        vec![],
        None,
    );
    if let Some(hero) = rig.scene.get_mut(rig.root) {
        hero.transform.scale = Vec3::new(2.0, 1.0, 1.0);
    }
    rig.scene.update_world_transforms();
    assert!(
        !is_uniform_scale(rig.scene.get(rig.left.0).expect("髋在").world),
        "夹具前提：髋的世界矩阵必须是非等比缩放"
    );
    let before = pose_bits(&rig);

    for _ in 0..30 {
        rig.step();
    }

    assert_eq!(60, rig.ik().skipped_nonuniform_scale(), "2 条链 × 30 帧");
    assert_eq!(0, rig.ik().solved(), "不做近似解");
    assert_eq!(before, pose_bits(&rig));
    // 脚踝仍停在出生位（比地面低 4cm），没有被硬拉到地面上
    let foot_y = rig.foot_world(rig.left.2).y;
    assert!(
        (foot_y - (HIP_Y - LEG_MAX)).abs() < 1e-4,
        "脚踝不该被挪动，实际 {foot_y}"
    );
}

// ---------------------------------------------------------------------------
// 判据⑤⑥ 的旁支：关节解析不到 / 层级不成立
// ---------------------------------------------------------------------------

/// 关节路径解析不到时按 `MissingNode` 计数并继续下一条链，**不 panic**；
/// 同时一条坏链不许拖累同实例里正常的链。
#[test]
fn missing_joint_path_counts_and_never_panics() {
    let decl = IkDecl::new(vec![
        IkChainDecl::new("hip_x", "knee_x", "foot_x"),
        IkChainDecl::new("hip_l", "knee_l", "foot_l"),
    ]);
    let mut rig = Rig::new(0.0, vec![flat("ground", 0.0)], Some(decl), vec![], None);

    for _ in 0..20 {
        rig.step();
        assert!(all_finite(&rig));
    }

    assert_eq!(20, rig.ik().skipped_missing_node(), "坏链每帧各记一次");
    assert_eq!(20, rig.ik().solved(), "同实例里正常的链照常解算");
    assert!(
        rig.foot_error(rig.left.2, 0.0) < IK_FOOT_ERROR_LIMIT,
        "正常那条链必须照常贴地"
    );
}

// ---------------------------------------------------------------------------
// 延伸：`ground_offset`、几何、落盘契约
// ---------------------------------------------------------------------------

/// 延伸判据①：`ground_offset = 0.1` 精确抬高目标点 10cm（不是「大概往上」）。
#[test]
fn ground_offset_lifts_target_above_terrain() {
    let decl = IkDecl::new(vec![
        IkChainDecl::new("hip_l", "knee_l", "foot_l").with_offset(0.1),
        IkChainDecl::new("hip_r", "knee_r", "foot_r").with_offset(0.1),
    ]);
    let mut rig = Rig::new(0.0, vec![flat("ground", 0.0)], Some(decl), vec![], None);

    for _ in 0..10 {
        rig.step();
    }

    // F09 起 `ground_offset` 是「脚底之外」的微调量：脚踝高度 = 地表 + 脚掌厚度 + 0.1
    let want = rig.sole + 0.1;
    for foot in [rig.left.2, rig.right.2] {
        let y = rig.foot_world(foot).y;
        assert!((y - want).abs() < 1e-3, "脚踝该抬高到 {want}，实际 {y}");
    }
    assert_eq!(0, rig.ik().clamped(), "0.7m 量级的目标远在可达范围内");
}

/// 幂等性：没有轨道驱动腿时，第 2 帧起姿态必须**逐位不动**。
///
/// 这条钉的是「IK 写回不得成为下一帧的输入」——写过一版没还原的实现在这里会一路
/// 往外飘（实测 600 帧漂 0.15m），而对账「脚贴地」的精度断言抓不到这种慢漂移。
#[test]
fn ik_is_idempotent_across_frames_without_anim_tracks() {
    let mut rig = Rig::new(
        0.0,
        vec![flat("ground", 0.0)],
        Some(both_legs()),
        vec![],
        None,
    );

    // 第一帧解算并写回；之后每帧输入都该是同一份「IK 之前」的姿态
    rig.step();
    let settled = pose_bits(&rig);
    for frame in 0..300 {
        rig.step();
        assert_eq!(
            settled,
            pose_bits(&rig),
            "第 {frame} 帧：无动画输入时 IK 必须幂等，姿态不许漂"
        );
    }
    assert!(rig.foot_error(rig.left.2, 0.0) < IK_FOOT_ERROR_LIMIT);
    assert!(rig.foot_error(rig.right.2, 0.0) < IK_FOOT_ERROR_LIMIT);
    assert_eq!(301, rig.ik().frames());
    assert_eq!(602, rig.ik().solved());
}

/// 权重语义：`weight = 0.5` 时只吃一半，脚踝落在「原位」与「贴地」之间。
///
/// 判据④守两端（0 不动、1 到底），这条守中间：淡化到一半的腿不许直接跳到地面上，
/// 也不许原地不动。
#[test]
fn half_weight_blends_pose_between_rest_and_ground() {
    let decl = IkDecl::new(vec![
        IkChainDecl::new("hip_l", "knee_l", "foot_l").with_weight(0.5),
        IkChainDecl::new("hip_r", "knee_r", "foot_r").with_weight(0.5),
    ]);
    let mut rig = Rig::new(0.0, vec![flat("ground", 0.0)], Some(decl), vec![], None);
    rig.scene.update_world_transforms(); // 与其它用例同口径：读世界位置前先刷矩阵
    let rest_y = rig.foot_world(rig.left.2).y;

    for _ in 0..8 {
        rig.step();
    }

    let y = rig.foot_world(rig.left.2).y;
    // 全权重时的目标高度：脚底贴地 → 脚踝在「地表 + 脚掌厚度」
    let target_y = rig.ground_under(rig.left.2) + rig.sole;
    assert!(
        (y - rest_y).abs() > 1e-3,
        "半权重不该原地不动：rest {rest_y} -> {y}"
    );
    assert!(
        y < target_y - 1e-3,
        "半权重不该一下贴到地面（那等于权重 1）：目标 {target_y}、实际 {y}"
    );
    assert!(
        y > rest_y - 1e-3,
        "半权重必须真正在中间：rest {rest_y}、贴地 {target_y}、实际 {y}"
    );
    assert_eq!(16, rig.ik().solved());
}

/// 几何正确性：把 `solve_two_bone` 解出的两个局部旋转回代 FK，落点必须就是目标点。
///
/// 这条不经过 `Scene`，只验几何本身 —— 「解出来的旋转」和「脚真的到那儿」之间的
/// 那一步换算（髋旋转乘膝旋转）在这里被单独钉住。
#[test]
fn solve_two_bone_puts_foot_exactly_on_reachable_target() {
    let hip = Vec3::new(0.0, HIP_Y, 0.0);
    let knee = Vec3::new(0.0, HIP_Y - UPPER, 0.0);
    let foot = Vec3::new(0.0, HIP_Y - LEG_MAX, 0.0);
    let pose = LegPose {
        hip,
        knee,
        foot,
        hip_rotation: Quat::IDENTITY,
        knee_rotation: Quat::IDENTITY,
        hip_parent_rotation: Quat::IDENTITY,
    };

    for target in [
        Vec3::new(0.25, 0.2, 0.1),
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, HIP_Y - LEG_MAX + 0.02, 0.0),
    ] {
        let sol = solve_two_bone(&pose, target).expect("可达目标必须解出来");
        assert!(!sol.clamped, "0.9m 以内的目标不该被夹紧：{target:?}");
        assert!(sol.reach <= LEG_MAX + 1e-4);
        assert!(
            sol.error < 1e-3,
            "可达目标的残差该接近 0，实际 {}",
            sol.error
        );

        // 回代 FK：膝世界 = 髋 + 髋旋转 · (膝 - 髋)；脚踝世界 = 膝世界 + (髋旋转·膝旋转) · (脚 - 膝)
        let knee_new = hip + sol.hip_local_rotation * (knee - hip);
        let foot_new =
            knee_new + (sol.hip_local_rotation * sol.knee_local_rotation) * (foot - knee);
        let miss = (foot_new - target).length();
        assert!(
            miss < 1e-3,
            "回代落点差 {miss} 米：{foot_new:?} vs {target:?}"
        );
    }
}

/// 落盘契约：缺省形态不输出多余键、非缺省值必须写进去、往返相等。
///
/// 判据④的落盘侧：`AnimDecl` 里的 `ik` 为 `None` 时不能凭空冒出一个 `"ik": {...}`，
/// 否则所有老场景文件重存一遍都会变脏。
#[test]
fn ik_decl_serializes_without_default_keys_and_roundtrips() {
    // 1) 空声明 = `{}`，不输出 `chains`
    assert_eq!(
        "{}",
        serde_json::to_string(&IkDecl::default()).expect("IkDecl 可序列化")
    );

    // 2) 链的 `ground_offset` / `weight` 取缺省值时不输出键
    let decl = IkDecl::new(vec![IkChainDecl::new("hip_l", "knee_l", "foot_l")]);
    let text = serde_json::to_string(&decl).expect("可序列化");
    assert!(!text.contains("ground_offset"), "缺省偏移不该落盘：{text}");
    assert!(!text.contains("weight"), "缺省权重不该落盘：{text}");
    assert!(text.contains("hip_l") && text.contains("knee_l") && text.contains("foot_l"));
    assert_eq!(
        decl,
        serde_json::from_str::<IkDecl>(&text).expect("可反序列化"),
        "往返必须相等"
    );

    // 3) 非缺省值要落盘，且往返后逐字段相等
    let lifted = IkDecl::new(vec![IkChainDecl::new("hip_l", "knee_l", "foot_l")
        .with_offset(DEFAULT_IK_GROUND_OFFSET + 0.08)
        .with_weight(DEFAULT_IK_WEIGHT - 0.5)]);
    let text = serde_json::to_string(&lifted).expect("可序列化");
    assert!(
        text.contains("ground_offset") && text.contains("weight"),
        "{text}"
    );
    assert_eq!(
        lifted,
        serde_json::from_str::<IkDecl>(&text).expect("可反序列化")
    );

    // 4) `AnimDecl` 没声明 ik 时整段不出现 `"ik"`
    let bare: AnimDecl = serde_json::from_str("{}").expect("空 AnimDecl 可反序列化");
    assert!(bare.ik.is_none(), "缺省该是 None");
    let text = serde_json::to_string(&bare).expect("可序列化");
    assert!(!text.contains("\"ik\""), "未声明 ik 不该写键：{text}");
}

// ---------------------------------------------------------------------------
// F09 返工：世界 -> 局部旋转必须先把等比缩放剥掉
// ---------------------------------------------------------------------------

/// 判据：`quat_from_matrix` 提取的是纯旋转，不是「旋转 + 缩放」的混合。
///
/// 返工前的写法直接 `Quat::from_mat4`，而它要求正交矩阵。本资产根节点带 0.1 缩放，
/// 父链乘上去后基轴被拉长，提出来的四元数整体失真：IK 用
/// `父级世界旋转.inverse() * 自身世界旋转` 得到的局部旋转是错的，写回后脚踝掉到地表
/// 以下，而 `last_error` 仍是 0 —— 求解对、落点错。这里把该行为钉死。
#[test]
fn quat_from_matrix_strips_uniform_scale() {
    let rot =
        Quat::from_rotation_z(0.7) * Quat::from_rotation_x(-0.4) * Quat::from_rotation_y(0.25);
    let base = Mat4::from_rotation_translation(rot, Vec3::new(1.5, -0.8, 3.2));

    // 1) 缩放只改基轴长度，提出来的旋转必须与真值一致（q 与 -q 同解，用 |dot| 判）
    for scale in [1.0f32, 0.1, 7.5] {
        let scaled = base * Mat4::from_scale(Vec3::splat(scale));
        let dot = quat_from_matrix(scaled).dot(rot.normalize()).abs();
        assert!(
            (dot - 1.0).abs() < 1e-5,
            "scale={scale} 时提取的旋转偏离真值：dot={dot}"
        );
    }

    // 2) IK 的换算路径：局部 = 父级世界旋转的逆 * 自身世界旋转，带缩放父链也要闭合
    let parent = base * Mat4::from_scale(Vec3::splat(0.1));
    let child_local = Quat::from_rotation_y(0.9);
    let child = parent * Mat4::from_quat(child_local);
    let want = quat_from_matrix(child);
    let got = quat_from_matrix(parent).inverse() * want;
    let dot = got.dot(child_local).abs();
    assert!(
        (dot - 1.0).abs() < 1e-5,
        "带缩放父链算出的局部旋转偏离声明值：dot={dot}"
    );
}

// ---------------------------------------------------------------------------
// IK 总开关：关掉后不解算、还原上一帧写回前的原样；重新打开恢复
// ---------------------------------------------------------------------------

/// 开关（`GSC-IK`）：`anim_ik_set_enabled(false)` 后不再解算 / 计帧，姿态逐位回到声明前；
/// 重新打开恢复贴地；未知实例读写按 `false` 处理。
#[test]
fn ik_switch_off_skips_solve_and_restores_pre_ik_pose() {
    let mut rig = Rig::new(
        0.0,
        vec![flat("ground", 0.0)],
        Some(both_legs()),
        vec![],
        None,
    );
    let before = pose_bits(&rig);
    for _ in 0..30 {
        rig.step();
    }
    assert_eq!(60, rig.ik().solved(), "开着时 2 条链 × 30 帧");
    assert_eq!(30, rig.ik().frames());
    assert_ne!(before, pose_bits(&rig), "IK 应已改动腿部姿态");

    assert!(
        rig.scene.anim_ik_set_enabled("stand", false),
        "实例存在时写开关返回 true"
    );
    assert!(!rig.scene.anim_ik_enabled("stand"));
    let solved_before = rig.ik().solved();
    for _ in 0..60 {
        rig.step();
    }
    assert_eq!(
        solved_before,
        rig.ik().solved(),
        "关闭后不得再解算任何一条腿"
    );
    assert_eq!(30, rig.ik().frames(), "关闭后不再计帧");
    assert_eq!(
        before,
        pose_bits(&rig),
        "关闭后姿态应逐位还原到 IK 之前的原样"
    );

    assert!(rig.scene.anim_ik_set_enabled("stand", true));
    for _ in 0..10 {
        rig.step();
    }
    assert!(
        rig.ik().solved() > solved_before,
        "重新打开后应恢复解算，实际 {}",
        rig.ik().solved()
    );
    assert_eq!(40, rig.ik().frames(), "重新打开后继续计帧");

    assert!(
        !rig.scene.anim_ik_enabled("ghost"),
        "未知实例读开关给 false"
    );
    assert!(
        !rig.scene.anim_ik_set_enabled("ghost", true),
        "未知实例写开关给 false"
    );
}
