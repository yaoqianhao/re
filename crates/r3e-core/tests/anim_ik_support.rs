//! M2 F11：IK 地面查询覆盖地形与场景静态碰撞体两类支撑，取最高者。
//!
//! | 测试 | 判据 |
//! | --- | --- |
//! | `static_box_support_solves_ik_without_terrain` | 无地形、仅有 0.5m 高静态盒顶：IK 不跳过，脚踝贴盒顶 + 脚掌厚度 |
//! | `highest_support_wins_between_terrain_and_box` | 地形与盒顶并存时取最高者（盒高用地形垫底不抢、地形高不被低盒拉下） |
//! | `dynamic_box_is_not_static_support` | 动态物件不作为 IK 静态支撑，无地形时计 `NoTerrain` 跳过 |
//! | `box_above_foot_is_not_support` | 高于脚底的盒顶是障碍物不是支撑面，低盒/地形仍按最高可用面结算 |

#[path = "anim_ik_rig/mod.rs"]
mod rig;

use r3e_core::PhysicsDesc;
use rig::*;

/// 在场景里放一个轴对齐碰撞体节点（中心 + 世界半尺寸 + 刚体类型）。
fn spawn_box(rig: &mut Rig, center: Vec3, half: Vec3, body: &str) {
    rig.scene
        .spawn(ObjectDesc {
            name: format!("support_box_{}", body),
            position: Some([center.x, center.y, center.z]),
            physics: Some(PhysicsDesc {
                body: body.to_string(),
                half_extents: Some([half.x, half.y, half.z]),
                ..PhysicsDesc::default()
            }),
            ..ObjectDesc::default()
        })
        .expect("spawn support box");
}

fn settled_foot_y(
    root_y: f32,
    terrain: Vec<TerrainPatch>,
    boxes: &[(Vec3, Vec3, &str)],
) -> (Rig, Vec<f32>) {
    let mut rig = Rig::new(root_y, terrain, Some(both_legs()), vec![], None);
    for (center, half, body) in boxes {
        spawn_box(&mut rig, *center, *half, body);
    }
    rig.scene.update_world_transforms();
    for _ in 0..60 {
        rig.step();
    }
    let feet = vec![rig.foot_world(rig.left.2).y, rig.foot_world(rig.right.2).y];
    (rig, feet)
}

#[test]
fn static_box_support_solves_ik_without_terrain() {
    // 盒顶 0.5m，无地形；脚踝目标 = 0.5 + 脚掌厚度。
    let (rig, feet) = settled_foot_y(
        0.6,
        vec![],
        &[(
            Vec3::new(0.0, 0.25, 0.0),
            Vec3::new(1.0, 0.25, 1.0),
            "static",
        )],
    );
    assert_eq!(
        rig.ik().solved(),
        120,
        "静态盒顶应让两条腿 60 帧全部解出，实际 {}",
        rig.ik().solved()
    );
    assert_eq!(
        rig.ik().skipped_no_terrain(),
        0,
        "框顶支撑存在时不应计 NoTerrain 跳过"
    );
    for (side, y) in feet.iter().enumerate() {
        let want = 0.5 + rig.sole;
        assert!(
            (y - want).abs() < IK_FOOT_ERROR_LIMIT,
            "第 {side} 只脚踝应贴盒顶 + 厚度 {want}，实际 {y}"
        );
    }
}

#[test]
fn highest_support_wins_between_terrain_and_box() {
    // ① 地形 0m、盒顶 0.5m：盒顶主导。
    let (rig, feet) = settled_foot_y(
        0.6,
        vec![flat("ground", 0.0)],
        &[(
            Vec3::new(0.0, 0.25, 0.0),
            Vec3::new(1.0, 0.25, 1.0),
            "static",
        )],
    );
    assert_eq!(rig.ik().skipped_no_terrain(), 0);
    for y in &feet {
        let want = 0.5 + rig.sole;
        assert!(
            (y - want).abs() < IK_FOOT_ERROR_LIMIT,
            "盒顶（0.5m）高于地形（0m）时应主导，期望 {want}，实际 {y}"
        );
    }

    // ② 地形 0.7m、盒顶 0.5m：地形主导，低盒不得把脚拉低。
    let (rig, feet) = settled_foot_y(
        0.8,
        vec![flat("ground", 0.7)],
        &[(
            Vec3::new(0.0, 0.25, 0.0),
            Vec3::new(1.0, 0.25, 1.0),
            "static",
        )],
    );
    assert_eq!(rig.ik().skipped_no_terrain(), 0);
    for y in &feet {
        let want = 0.7 + rig.sole;
        assert!(
            (y - want).abs() < IK_FOOT_ERROR_LIMIT,
            "地形（0.7m）高于盒顶（0.5m）时应主导，期望 {want}，实际 {y}"
        );
    }
}

#[test]
fn dynamic_box_is_not_static_support() {
    let (rig, _) = settled_foot_y(
        0.6,
        vec![],
        &[(
            Vec3::new(0.0, 0.25, 0.0),
            Vec3::new(1.0, 0.25, 1.0),
            "dynamic",
        )],
    );
    assert_eq!(rig.ik().solved(), 0, "动态物件不能作为静态支撑面");
    assert_eq!(
        rig.ik().skipped_no_terrain(),
        120,
        "无地形且动态盒不算支撑时应逐腿计 NoTerrain"
    );
}

#[test]
fn box_above_foot_is_not_support() {
    // 低盒顶 0.2m 可踩；高盒顶 1.0m 高于脚底（初始踝高 0.21m），是障碍物不是支撑。
    let (rig, feet) = settled_foot_y(
        0.25,
        vec![],
        &[
            (Vec3::new(0.0, 0.1, 0.0), Vec3::new(1.0, 0.1, 1.0), "static"),
            (
                Vec3::new(0.0, 0.5, 0.0),
                Vec3::new(1.0, 0.5, 1.0),
                "kinematic",
            ),
        ],
    );
    assert_eq!(
        rig.ik().skipped_no_terrain(),
        0,
        "低盒支撑应被采到，不应全部跳过"
    );
    for y in &feet {
        let want = 0.2 + rig.sole;
        assert!(
            (y - want).abs() < IK_FOOT_ERROR_LIMIT,
            "高于脚底的盒顶应被忽略，脚踝应贴低盒顶 {want}，实际 {y}"
        );
    }
}
