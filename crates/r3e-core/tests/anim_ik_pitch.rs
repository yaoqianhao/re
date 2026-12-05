//! M2 F10：脚踝 pitch —— 坡上脚掌必须摆到地表法线上，而不是继续水平插进坡里。
//!
//! 与 `tests/anim_ik.rs`（通用判据）、`tests/anim_ik_sole.rs`（F09 脚底锚点）共用
//! `tests/anim_ik_rig/mod.rs` 夹具，本文件只钉「脚掌朝向」这一组。
//!
//! | 测试 | 判据 |
//! | --- | --- |
//! | `ground_normal_matches_analytic_slope` | 25° 坡的法线等于解析解，块外采样返回 `None` |
//! | `foot_align_rotation_maps_up_to_normal_and_clamps` | 法线内的最小旋转把 `+Y` 摆到法线上；超限按 40° 截断；脏法线返回 `IDENTITY` |
//! | `foot_sole_plane_follows_slope` | 25° 坡上脚掌「脚尖 / 脚跟」两点到地表的高差 < 1.5cm（脚掌平面真的贴上了坡面） |
//! | `foot_pitch_skipped_when_out_of_reach` | 脚踝够不到地表（摆动相）时不校正，脚掌保持动画朝向 |
//!
//! 场景级判据都靠挂在脚踝下的两个标记点（局部 `±x` 偏移）量：坡沿 `+x` 抬升，脚掌
//! 若仍水平，这两点到地表的高差就会差出 `2·0.12·sin(25°) ≈ 0.10m`。

#[path = "anim_ik_rig/mod.rs"]
mod rig;

use rig::*;

/// 标记点相对脚踝的横向半跨（米）。取 12cm 让 25° 坡上的失配足够显眼。
const MARKER_HALF_SPAN: f32 = 0.12;

/// 在脚踝下挂一个标记点，返回它的 id。
fn marker(scene: &mut Scene, foot: &str, x: f32) -> u64 {
    let name = format!("{foot}_mark_{x}");
    scene
        .spawn(ObjectDesc {
            name: name.clone(),
            parent: Some(foot.to_string()),
            position: Some([x, 0.0, 0.0]),
            ..ObjectDesc::default()
        })
        .expect("spawn marker");
    scene.find_id(&name).expect("marker 有 id")
}

/// 标记点高出脚下地表多少米（不做脚掌厚度扣除：脚尖与脚跟比较时它是公共项）。
fn marker_clearance(rig: &Rig, id: u64) -> f32 {
    let p = rig
        .scene
        .get(id)
        .expect("marker 在")
        .world
        .w_axis
        .truncate();
    p.y - ground_height(&rig.scene.terrain, p.x, p.z).expect("标记点脚下应该有地面")
}

/// 脚尖与脚跟两处的地表高差（米）：脚掌平面与坡面平行时应接近 0。
fn sole_plane_mismatch(rig: &Rig, toe: u64, heel: u64) -> f32 {
    (marker_clearance(rig, toe) - marker_clearance(rig, heel)).abs()
}

/// 给合成骨架补一条蒙皮绑定，提供 F10 校正所需的「绑定姿态」。
///
/// 生产环境这条绑定由资产导入生成；F10 按绑定姿态的鞋底朝向定基准，缺绑定时
/// 调用方只能保持动画朝向。不补绑定会让场景判据因为「没基准」而假绿。
fn bind_feet_at_rest(rig: &mut Rig) {
    rig.scene.update_world_transforms();
    let mut skin = SkinInstance::new("pitch_probe", rig.root);
    for (index, foot) in [rig.left.2, rig.right.2].into_iter().enumerate() {
        let world = rig.scene.get(foot).expect("脚踝在").world;
        skin.add_joint(
            foot,
            index as u32,
            if index == 0 { "foot_l" } else { "foot_r" },
            Mat4::from_translation(world.w_axis.truncate()),
            Mat4::IDENTITY,
        );
    }
    rig.scene.skins.push(skin);
}

// ---------------------------------------------------------------------------
// F10：脚踝 pitch 校正
// ---------------------------------------------------------------------------

/// F10 判据：坡面法线按解析解算出来。
///
/// 25° 坡沿 `+x` 抬升，法线应为 `(-sin25°, cos25°, 0)`；采样点落在块外时按中心高度
/// 兜底（该方向视为平坦），整块地表不覆盖该点时返回 `None`。
#[test]
fn ground_normal_matches_analytic_slope() {
    let terrain = vec![slope_terrain_deg(25.0)];
    let normal = ground_normal(&terrain, 0.0, 0.0).expect("25° 坡中心应能取到法线");
    let rad = 25.0f32.to_radians();
    assert!(
        (normal.y - rad.cos()).abs() < 2e-3,
        "法线竖直分量应为 cos25°，实际 {}",
        normal.y
    );
    assert!(
        (normal.x + rad.sin()).abs() < 2e-3,
        "坡沿 +x 抬升，法线水平分量应为 -sin25°，实际 {}",
        normal.x
    );
    assert!(
        (normal.length() - 1.0).abs() < 1e-5,
        "法线必须是单位向量，实际长度 {}",
        normal.length()
    );

    assert!(
        ground_normal(&[flat("ground", 0.0)], 0.0, 0.0)
            .expect("平地有法线")
            .y
            > 0.999,
        "平地法线应当就是 +Y"
    );
    assert!(
        ground_normal(&[far_terrain()], 0.0, 0.0).is_none(),
        "脚下没有任何地表时不得编出一个法线"
    );
}

/// F10 判据：对齐旋转把「脚掌朝上」摆到法线上，并对过陡的坡限幅。
///
/// 限幅不是精度问题：地形按块双线性采样，块边界上法线会跳变，不封顶就会把脚腕一次
/// 拧到 90°，看起来像翻脚；`> 40°` 一律按 40° 处理。
#[test]
fn foot_align_rotation_maps_up_to_normal_and_clamps() {
    let rad = 25.0f32.to_radians();
    let normal = Vec3::new(-rad.sin(), rad.cos(), 0.0);
    let rotation = foot_align_rotation(normal);
    let mapped = rotation * Vec3::Y;
    assert!(
        (mapped - normal).length() < 1e-4,
        "旋转该把 +Y 精确摆到法线上，实际 {mapped:?} vs {normal:?}"
    );

    let steep = 60.0f32.to_radians();
    let clamped = foot_align_rotation(Vec3::new(-steep.sin(), steep.cos(), 0.0));
    let (_, angle) = clamped.to_axis_angle();
    assert!(
        (angle - IK_MAX_FOOT_PITCH).abs() < 1e-4,
        "60° 坡必须按 {IK_MAX_FOOT_PITCH} rad 截断，实际 {angle}"
    );

    for dirty in [
        Vec3::new(f32::NAN, 1.0, 0.0),
        Vec3::new(0.0, -1.0, 0.0),
        Vec3::ZERO,
        Vec3::new(f32::INFINITY, 1.0, 0.0),
    ] {
        assert_eq!(
            Quat::IDENTITY,
            foot_align_rotation(dirty),
            "脏法线 {dirty:?} 必须原样不校正，绝不返回 NaN"
        );
    }
}

/// F10 判据：坡上脚掌平面贴住坡面。
///
/// 两只脚各挂一对标记点（脚踝局部 `±x`），跑 40 帧后比较两点到地表的高差：脚掌真的
/// 随坡转过去时这个差值接近 0；若维持水平，25° 坡上它会是约 `2·0.12·sin25° ≈ 0.10m`。
#[test]
fn foot_sole_plane_follows_slope() {
    let mut rig = Rig::new(
        0.0,
        vec![slope_terrain_deg(25.0)],
        Some(both_legs()),
        vec![],
        None,
    );
    let left_toe = marker(&mut rig.scene, "foot_l", MARKER_HALF_SPAN);
    let left_heel = marker(&mut rig.scene, "foot_l", -MARKER_HALF_SPAN);
    let right_toe = marker(&mut rig.scene, "foot_r", MARKER_HALF_SPAN);
    let right_heel = marker(&mut rig.scene, "foot_r", -MARKER_HALF_SPAN);
    bind_feet_at_rest(&mut rig);

    let mut worst: f32 = 0.0;
    for _ in 0..40 {
        rig.step();
        worst = worst
            .max(sole_plane_mismatch(&rig, left_toe, left_heel))
            .max(sole_plane_mismatch(&rig, right_toe, right_heel));
    }
    assert_eq!(80, rig.ik().solved(), "25° 坡上该解出 2 条链 × 40 帧");
    assert!(
        worst < 0.015,
        "坡上脚掌平面与坡面的高差最大 {worst} 超过 1.5cm（脚掌仍是水平的）"
    );
}

/// F10 卡面判据：5° / 15° / 30° / 40° 四档坡，脚掌平面与地面法线夹角 < 5°。
///
/// 标记点相对脚踝横向半跨为 `MARKER_HALF_SPAN`，夹角误差 `δ` 会让两点到地表的高差
/// 差出约 `2·MARKER_HALF_SPAN·sin(δ)`；故 5° 上限换算成高差阈值约 2.1 cm。
/// 逐档断言而不是只测一个坡：40° 正好压在 [`IK_MAX_FOOT_PITCH`] 限幅上，漏测它就
/// 发现不了「低坡贴面、陡坡翻脚」。
#[test]
fn foot_plane_within_five_degrees_on_all_graded_slopes() {
    let limit = 2.0 * MARKER_HALF_SPAN * 5.0f32.to_radians().sin() + 1e-3;
    for deg in [5.0f32, 15.0, 30.0, 40.0] {
        let mut rig = Rig::new(
            0.0,
            vec![slope_terrain_deg(deg)],
            Some(both_legs()),
            vec![],
            None,
        );
        let left_toe = marker(&mut rig.scene, "foot_l", MARKER_HALF_SPAN);
        let left_heel = marker(&mut rig.scene, "foot_l", -MARKER_HALF_SPAN);
        let right_toe = marker(&mut rig.scene, "foot_r", MARKER_HALF_SPAN);
        let right_heel = marker(&mut rig.scene, "foot_r", -MARKER_HALF_SPAN);
        bind_feet_at_rest(&mut rig);

        let mut worst: f32 = 0.0;
        for _ in 0..40 {
            rig.step();
            worst = worst
                .max(sole_plane_mismatch(&rig, left_toe, left_heel))
                .max(sole_plane_mismatch(&rig, right_toe, right_heel));
        }
        assert_eq!(80, rig.ik().solved(), "{deg}° 坡上该解出 2 条链 × 40 帧");
        assert!(
            worst < limit,
            "{deg}° 坡上脚掌平面高差 {worst:.4}m 超过 5° 对应上限 {limit:.4}m"
        );
    }
}

/// F10 判据：踝目标高度按 `sole / n.y` 抬高。
///
/// F09 的厚度是在绑定姿态（平地）量到的竖直距离；坡上最低鞋底顶点沿坡向上偏移，
/// 脚下的地表比踝处更高，所以只按 `sole·n.y` 折减会让脚尖扎进坡里。25° 坡上
/// 期望踝高出本地地表 `0.135 / cos25° ≈ 0.149m`，而不是折减后的 `0.122m`。
#[test]
fn ankle_height_compensates_slope_sole_offset() {
    let deg = 25.0;
    let mut rig = Rig::new(
        0.0,
        vec![slope_terrain_deg(deg)],
        Some(both_legs()),
        vec![],
        None,
    );
    bind_feet_at_rest(&mut rig);
    for _ in 0..20 {
        rig.step();
    }
    let normal = ground_normal(&rig.scene.terrain, 0.0, 0.0).expect("25° 坡中心有法线");
    let expected = rig.sole / normal.y;
    for foot in [rig.left.2, rig.right.2] {
        let ankle = rig.foot_world(foot);
        let ground = ground_height(&rig.scene.terrain, ankle.x, ankle.z).expect("脚下有地表");
        assert!(
            (ankle.y - ground - expected).abs() < IK_FOOT_ERROR_LIMIT,
            "踝高出地表该是 {expected:.4}m（厚度除以 n.y），实际 {:.4}m",
            ankle.y - ground
        );
    }
}

/// F10 判据：摆动相不校正。
///
/// 把角色整体抬到脚够不到地表的高度（`foot.y - target.y` 远超
/// [`IK_FOOT_AIRBORNE_EPS`]）：这时脚在半空，若还把脚掌扭到坡面法线上，走路会像踩
/// 空气。判据反过来用 —— 脚掌平面与坡面的失配**仍然很大**，证明校正没有生效。
#[test]
fn foot_pitch_skipped_when_out_of_reach() {
    let mut rig = Rig::new(
        2.5,
        vec![slope_terrain_deg(25.0)],
        Some(both_legs()),
        vec![],
        None,
    );
    let toe = marker(&mut rig.scene, "foot_l", MARKER_HALF_SPAN);
    let heel = marker(&mut rig.scene, "foot_l", -MARKER_HALF_SPAN);
    bind_feet_at_rest(&mut rig);

    for _ in 0..20 {
        rig.step();
    }
    let ankle = rig.foot_world(rig.left.2);
    let target = rig.ground_under(rig.left.2) + rig.sole;
    assert!(
        ankle.y - target > IK_FOOT_AIRBORNE_EPS,
        "场景没造对：脚踝 {ankle:?} 该明显高于目标 {target}"
    );
    let mismatch = sole_plane_mismatch(&rig, toe, heel);
    assert!(
        mismatch > 0.05,
        "离地时不该校正脚掌朝向，但失配只有 {mismatch}（像是被扭平了）"
    );
}
