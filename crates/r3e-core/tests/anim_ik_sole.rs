//! M2 F09：脚部的唯一锚点是脚底（脚踝高度 = 地表 + 脚掌厚度 + `ground_offset`；
//! F10 起坡度上按 `脚掌厚度 / n.y` 抬高，抵消最低鞋底顶点的采样偏移）。
//!
//! 从 `tests/anim_ik.rs` 拆出（本文件与被拆文件共用 `tests/anim_ik_rig/mod.rs` 夹具）：
//! 前者钉 IK 的通用判据，本文件只钉「脚底口径」这一组，各自都留在 lint-size 阈值内。
//!
//! | 测试 | 判据 |
//! | --- | --- |
//! | `sole_is_the_anchor_across_slopes` | 5°/15°/30°/40° 坡上脚底贴面误差 < 2cm（锚点是脚底不是脚踝） |
//! | `sole_thickness_shifts_ankle_by_whole_thickness` | 脚掌厚度整份抬到脚踝上，脚底仍落在地表 |
//! | `sole_thickness_rejects_dirty_bind_pose` | 绑定姿态推导厚度的护栏（非有限 / 负 / 超上限一律拒绝） |
//! | `sole_is_derived_from_bind_pose_not_a_constant` | 缺省高度由绑定姿态推导（不是写死常量） |
//! | `measured_skin_sole_wins_over_bone_tip` | 蒙皮顶点实测厚度优先于骨骼末端启发式 |
//!
//! 夹具（双腿角色、坡面）在 `tests/anim_ik_rig/mod.rs`。

#[path = "anim_ik_rig/mod.rs"]
mod rig;

use rig::*;

// ---------------------------------------------------------------------------
// F09：脚部的唯一锚点是脚底（脚踝高度 = 地表 + 脚掌厚度 + 微调）
// ---------------------------------------------------------------------------

/// F09 判据：脚底才是锚点。5°/15°/30°/40° 四个坡度、双腿、60 帧，脚底相对地表
/// 误差全部 < 2cm；同时要求「真的解出来了」（`solved` 计数到位），否则误差为 0 可能
/// 只是根本没跑。
#[test]
fn sole_is_the_anchor_across_slopes() {
    for deg in [5.0f32, 15.0, 30.0, 40.0] {
        let mut rig = Rig::new(
            0.0,
            vec![slope_terrain_deg(deg)],
            Some(both_legs()),
            vec![],
            None,
        );
        rig.scene.update_world_transforms();
        let normal = ground_normal(&rig.scene.terrain, 0.0, 0.0).expect("坡中心有法线");
        let slope_lift = rig.sole / normal.y - rig.sole;
        let mut worst: f32 = 0.0;
        for _ in 0..60 {
            rig.step();
            for foot in [rig.left.2, rig.right.2] {
                worst = worst.max(rig.sole_error(foot, slope_lift));
            }
        }
        assert_eq!(120, rig.ik().solved(), "{deg}° 坡上该解出 2 条链 × 60 帧");
        assert!(
            worst < IK_FOOT_ERROR_LIMIT,
            "{deg}° 坡上脚底最大离地误差 {worst} 超过 {}",
            IK_FOOT_ERROR_LIMIT
        );
    }
}

/// F09 判据：脚掌厚度是「脚踝到脚底的整份抬升」，而声明里的 `ground_offset` 是在
/// 厚度**之上**的微调量 —— 它可以为负，用来抵消兜底厚度。
///
/// 三种声明跑同一片平地：默认（不偏移）→ 脚踝在 `地表 + 厚度`；`-厚度` → 脚踝落回
/// 地表（脚底陷入一整个厚度，这是显式覆盖，不是 bug）；`+0.05` → 脚踝再抬高 5cm。
#[test]
fn sole_thickness_shifts_ankle_by_whole_thickness() {
    let ankle = |offset: f32| {
        let decl = IkDecl::new(vec![
            IkChainDecl::new("hip_l", "knee_l", "foot_l").with_offset(offset),
            IkChainDecl::new("hip_r", "knee_r", "foot_r").with_offset(offset),
        ]);
        let mut rig = Rig::new(0.0, vec![flat("ground", 0.0)], Some(decl), vec![], None);
        rig.scene.update_world_transforms();
        for _ in 0..30 {
            rig.step();
        }
        rig.foot_world(rig.left.2).y
    };
    let ground = 0.0f32;
    let base = ankle(0.0);
    assert!(
        (base - (ground + rig::DEFAULT_IK_GROUND_OFFSET)).abs() < 1e-3,
        "缺省声明下脚踝该在「地表 + 兜底厚度」，实际 {base}"
    );
    let flat_foot = ankle(-rig::DEFAULT_IK_GROUND_OFFSET);
    assert!(
        (flat_foot - ground).abs() < 1e-3,
        "负偏移该把兜底厚度整份抵消掉，实际 {flat_foot}"
    );
    let lifted = ankle(0.05);
    assert!(
        (lifted - base - 0.05).abs() < 1e-3,
        "声明量是厚度之上的微调：{base} + 0.05 != {lifted}"
    );
}

/// F09 判据：绑定姿态推导厚度的护栏 —— 脏数据不得变成离谱的抬升。
///
/// 判据来源是「脚踝高度 - 脚底高度」，所以脚底比脚踝高（负厚度）、非有限、超过
/// [`IK_SOLE_THICKNESS_MAX`] 一律返回 `None`，由调用方退回兜底常量。
#[test]
fn sole_thickness_rejects_dirty_bind_pose() {
    assert!(
        sole_thickness(0.2, f32::NAN).is_none(),
        "非有限高度不能推出厚度"
    );
    assert!(
        sole_thickness(0.2, 0.2).is_none(),
        "脚底与脚踝同高 = 零厚度，没有可用信息"
    );
    assert!(
        sole_thickness(0.2, 0.3).is_none(),
        "脚底比脚踝还高说明绑定姿态是脏的，必须拒绝"
    );
    assert!(
        sole_thickness(0.2, 0.2 - IK_SOLE_THICKNESS_MAX - 0.1).is_none(),
        "厚度超过 {IK_SOLE_THICKNESS_MAX}m 上限必须拒绝"
    );
    let thickness = sole_thickness(0.2, 0.065).expect("正常绑定姿态可推出厚度");
    assert!(
        (thickness - 0.135).abs() < 1e-6,
        "厚度该等于脚踝减脚底，实际 {thickness}"
    );
}

/// F09 判据：`ground_offset` 的缺省高度**由绑定姿态推导**，不是写死的常量。
///
/// 骨架里给脚踝挂一个低 8cm 的 `toe_l`，并登记一条蒙皮绑定（`rest_world` 就是两者的
/// 静止姿态世界位置）。IK 每帧重建「脚踝 -> 脚底」的厚度表，解算成功后经
/// [`r3e_core::Scene::anim_ik_sole`] 报出真实厚度——`0.08` 而不是兜底 `0.135`。
///
/// 这条同时钉住运行期的对账口径：HUD / 回归判据读到的厚度来自解算，不是猜的。
#[test]
fn sole_is_derived_from_bind_pose_not_a_constant() {
    const TOE_DROP: f32 = 0.08;
    let mut rig = Rig::new(
        0.0,
        vec![flat("ground", 0.0)],
        Some(both_legs()),
        vec![],
        None,
    );
    let foot = rig.left.2;
    rig.scene
        .spawn(ObjectDesc {
            name: "toe_l".into(),
            parent: Some("foot_l".into()),
            position: Some([0.0, -TOE_DROP, 0.0]),
            ..ObjectDesc::default()
        })
        .expect("spawn toe_l");
    let toe = rig.scene.find_id("toe_l").expect("toe_l 有 id");
    rig.scene.update_world_transforms();

    let foot_y = rig.scene.get(foot).expect("脚踝在").world.w_axis.y;
    let toe_y = rig.scene.get(toe).expect("脚趾在").world.w_axis.y;
    let mut skin = SkinInstance::new("sole_probe", rig.root);
    skin.add_joint(
        foot,
        0,
        "foot_l",
        Mat4::from_translation(Vec3::new(0.0, foot_y, 0.0)),
        Mat4::IDENTITY,
    );
    skin.add_joint(
        toe,
        1,
        "toe_l",
        Mat4::from_translation(Vec3::new(0.0, toe_y, 0.0)),
        Mat4::IDENTITY,
    );
    rig.scene.skins.push(skin);

    rig.step();
    let derived = rig
        .scene
        .anim_ik_sole("stand", 0)
        .expect("解算过就该有厚度记录");
    assert!(
        (derived - TOE_DROP).abs() < 1e-3,
        "厚度应由绑定姿态推出 {TOE_DROP}，实际 {derived}（退回兜底常量 {DEFAULT_IK_GROUND_OFFSET} 说明推导没生效）"
    );
    let ankle = rig.foot_world(foot).y;
    let ground = rig.ground_under(foot);
    assert!(
        (ankle - (ground + TOE_DROP)).abs() < IK_FOOT_ERROR_LIMIT,
        "脚踝高度该是「地表 + 推导厚度」= {}，实际 {ankle}（厚度 {derived}）",
        ground + TOE_DROP
    );
}

/// F09 判据：**实测**厚度（蒙皮鞋底）优先于骨骼末端启发式。
///
/// 同一条腿，骨骼末端 `toe_l` 在踝下 8cm，而绑定蒙皮实测鞋底在踝下 13.5cm。脚底口径
/// 必须取实测值：骨骼末端停在跖骨处，比鞋底高一截，用它当脚底就是脚掌按进地表。
#[test]
fn measured_skin_sole_wins_over_bone_tip() {
    const TOE_DROP: f32 = 0.08;
    const MEASURED: f32 = 0.135;
    let mut rig = Rig::new(
        0.0,
        vec![flat("ground", 0.0)],
        Some(both_legs()),
        vec![],
        None,
    );
    let foot = rig.left.2;
    rig.scene
        .spawn(ObjectDesc {
            name: "toe_l".into(),
            parent: Some("foot_l".into()),
            position: Some([0.0, -TOE_DROP, 0.0]),
            ..ObjectDesc::default()
        })
        .expect("spawn toe_l");
    let toe = rig.scene.find_id("toe_l").expect("toe_l 有 id");
    rig.scene.update_world_transforms();

    let foot_y = rig.scene.get(foot).expect("脚踝在").world.w_axis.y;
    let toe_y = rig.scene.get(toe).expect("脚趾在").world.w_axis.y;
    let mut skin = SkinInstance::new("sole_probe", rig.root);
    skin.add_joint(
        foot,
        0,
        "foot_l",
        Mat4::from_translation(Vec3::new(0.0, foot_y, 0.0)),
        Mat4::IDENTITY,
    );
    skin.add_joint(
        toe,
        1,
        "toe_l",
        Mat4::from_translation(Vec3::new(0.0, toe_y, 0.0)),
        Mat4::IDENTITY,
    );
    // 绑定期按蒙皮顶点实测的鞋底厚度（0.135），骨骼启发式只能给 0.08
    skin.set_sole(foot, MEASURED);
    rig.scene.skins.push(skin);

    rig.step();
    let used = rig
        .scene
        .anim_ik_sole("stand", 0)
        .expect("解算过就该有厚度记录");
    assert!(
        (used - MEASURED).abs() < 1e-3,
        "脚底口径该用实测 {MEASURED}，实际 {used}（= {TOE_DROP} 说明回退到骨骼启发式了）"
    );
    let ankle = rig.foot_world(foot).y;
    let ground = rig.ground_under(foot);
    assert!(
        (ankle - (ground + MEASURED)).abs() < IK_FOOT_ERROR_LIMIT,
        "脚踝高度该是「地表 + 实测厚度」= {}，实际 {ankle}",
        ground + MEASURED
    );
}
