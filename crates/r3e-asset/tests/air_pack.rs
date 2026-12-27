//! P1：AIR 动作包审计（方案 §6.2 / §8.1）。

mod air_test_doc;

use air_test_doc::{baked_root_doc, base_doc, parse, push_node, push_track};
use r3e_asset::air_normalize::NormalizeMode;
use r3e_asset::air_pack::{audit_doc, derived_motions_json};

/// 带完整骨架关键路径的最小干净包（+Y / 米，无单位错标）。
fn clean_pack_doc() -> serde_json::Value {
    let mut doc = base_doc(1.0, "+Y", Some(1.0), Some("+Y"));
    let paths = [
        (0u32, "root", "node0/root", None),
        (1, "pelvis", "node0/root/pelvis", Some(0)),
        (2, "thigh_l", "node0/root/pelvis/thigh_l", Some(1)),
        (3, "calf_l", "node0/root/pelvis/thigh_l/calf_l", Some(2)),
        (
            4,
            "foot_l",
            "node0/root/pelvis/thigh_l/calf_l/foot_l",
            Some(3),
        ),
        (
            5,
            "ball_l",
            "node0/root/pelvis/thigh_l/calf_l/foot_l/ball_l",
            Some(4),
        ),
        (6, "thigh_r", "node0/root/pelvis/thigh_r", Some(1)),
        (7, "calf_r", "node0/root/pelvis/thigh_r/calf_r", Some(6)),
        (
            8,
            "foot_r",
            "node0/root/pelvis/thigh_r/calf_r/foot_r",
            Some(7),
        ),
        (9, "hand_l", "node0/root/pelvis/hand_l", Some(1)),
        (10, "weapon_l", "node0/root/pelvis/hand_l/weapon_l", Some(9)),
        (11, "hand_r", "node0/root/pelvis/hand_r", Some(1)),
        (
            12,
            "weapon_r",
            "node0/root/pelvis/hand_r/weapon_r",
            Some(11),
        ),
    ];
    for (i, name, path, parent) in paths {
        push_node(
            &mut doc,
            i,
            name,
            path,
            parent,
            [i as f32 * 0.1, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
            [1.0; 3],
        );
    }
    doc
}

fn push_clip(doc: &mut serde_json::Value, name: &str, duration: f32) {
    doc["animations"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "name": name, "duration": duration, "tracks": []
        }));
}

fn issue_contains(report: &r3e_asset::air_pack::AirPackReport, needle: &str) -> bool {
    report.issues.iter().any(|s| s.contains(needle))
}

#[test]
fn audits_base_duplicates_root_motion_and_coverage() {
    let mut doc = clean_pack_doc();
    // 基础名原地
    push_clip(&mut doc, "GreatSword_Walk", 1.0);
    push_track(
        &mut doc,
        "GreatSword_Walk",
        0,
        "translation",
        vec![0.0, 1.0],
        vec![[0.0; 4], [0.0; 4]],
    );
    // ` (2)` 副本带水平根位移 2 m / 1 s
    push_clip(&mut doc, "GreatSword_Walk (2)", 1.0);
    push_track(
        &mut doc,
        "GreatSword_Walk (2)",
        0,
        "translation",
        vec![0.0, 1.0],
        vec![[0.0; 4], [0.0, 0.0, 2.0, 0.0]],
    );
    // Root 独占：基础名自带水平根位移 1 m
    push_clip(&mut doc, "GreatSword_Attack01", 1.0);
    push_track(
        &mut doc,
        "GreatSword_Attack01",
        0,
        "translation",
        vec![0.0, 1.0],
        vec![[0.0; 4], [1.0, 0.0, 0.0, 0.0]],
    );
    // Root 独占：根旋转 90°
    push_clip(&mut doc, "GreatSword_Turn_L90", 1.0);
    push_track(
        &mut doc,
        "GreatSword_Turn_L90",
        0,
        "translation",
        vec![0.0, 1.0],
        vec![[0.0; 4], [0.0; 4]],
    );
    push_track(
        &mut doc,
        "GreatSword_Turn_L90",
        0,
        "rotation",
        vec![0.0, 1.0],
        vec![
            [0.0, 0.0, 0.0, 1.0],
            [0.0, (1.0f32 / 2.0f32).sqrt(), 0.0, (1.0f32 / 2.0f32).sqrt()],
        ],
    );

    let air = parse(&doc);
    let expected = ["Walk", "Attack01", "Turn_L90", "Missing"];
    let rep = audit_doc(&air, &expected);

    assert_eq!(rep.clip_count, 4);
    assert_eq!(rep.base_count, 3);
    assert_eq!(rep.duplicate_count, 1);
    assert_eq!(rep.root_only_count, 2);
    assert_eq!(rep.base_with_root_motion, 1);
    assert_eq!(rep.duplicate_with_root_motion, 1);
    assert_eq!(rep.duplicate_static, 0);
    assert_eq!(rep.root_rotation_count, 1);
    assert!(rep.canonical_collisions.is_empty());
    assert!(
        rep.skeleton_missing.is_empty(),
        "关键路径齐全：{:?}",
        rep.skeleton_missing
    );

    let attack = rep
        .clips
        .iter()
        .find(|c| c.raw_name == "GreatSword_Attack01")
        .unwrap();
    assert_eq!(attack.canonical, "Attack01");
    assert!(attack.duplicate_index.is_none());
    assert!((attack.root_horizontal_m - 1.0).abs() < 1e-5);
    assert!((attack.root_peak_speed - 1.0).abs() < 1e-5);
    let dup = rep
        .clips
        .iter()
        .find(|c| c.raw_name == "GreatSword_Walk (2)")
        .unwrap();
    assert_eq!(dup.canonical, "Walk");
    assert_eq!(dup.duplicate_index, Some(2));
    assert!((dup.root_horizontal_m - 2.0).abs() < 1e-5);
    let turn = rep
        .clips
        .iter()
        .find(|c| c.raw_name == "GreatSword_Turn_L90")
        .unwrap();
    assert!(
        (turn.root_rotation_deg - 90.0).abs() < 0.05,
        "根旋转实测 {}",
        turn.root_rotation_deg
    );

    assert_eq!(rep.expected_total, 4);
    assert_eq!(rep.covered, 3);
    assert_eq!(rep.missing, vec!["Missing".to_string()]);
    assert!(rep.unexpected.is_empty());
    assert!(!rep.coverage_complete());
    assert!(issue_contains(&rep, "规范动作覆盖缺失 1 条"));
    assert!(issue_contains(&rep, "基础名自带水平根位移 1 条"));
    // 干净包不报单位问题
    assert!(!rep.normalize.unit_mismatch());
    assert!(rep.normalize.is_identity());
}

#[test]
fn reports_unit_mismatch_and_normalize_mode_in_audit() {
    let mut doc = baked_root_doc();
    // baked_root_doc 已有 GreatSword_Walk；补上膝下 / 手部路径以清空关键路径问题
    push_node(
        &mut doc,
        5,
        "thigh_l",
        "node0/root/pelvis/thigh_l",
        Some(2),
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        6,
        "calf_l",
        "node0/root/pelvis/thigh_l/calf_l",
        Some(5),
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        7,
        "foot_l",
        "node0/root/pelvis/thigh_l/calf_l/foot_l",
        Some(6),
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        8,
        "ball_l",
        "node0/root/pelvis/thigh_l/calf_l/foot_l/ball_l",
        Some(7),
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        9,
        "thigh_r",
        "node0/root/pelvis/thigh_r",
        Some(2),
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        10,
        "calf_r",
        "node0/root/pelvis/thigh_r/calf_r",
        Some(9),
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        11,
        "foot_r",
        "node0/root/pelvis/thigh_r/calf_r/foot_r",
        Some(10),
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        12,
        "weapon_l",
        "node0/root/pelvis/hand_l/weapon_l",
        Some(3),
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    push_node(
        &mut doc,
        13,
        "weapon_r",
        "node0/root/pelvis/hand_r/weapon_r",
        Some(4),
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    // 根节点（node 1 "root"）加一条 10 cm 水平位移轨（源单位）= 0.1 m
    push_track(
        &mut doc,
        "GreatSword_Walk",
        1,
        "translation",
        vec![0.0, 1.0],
        vec![[0.0; 4], [10.0, 0.0, 0.0, 0.0]],
    );

    let air = parse(&doc);
    let rep = audit_doc(&air, &["Walk"]);
    assert!(rep.normalize.metadata_mismatch);
    assert!(rep.normalize.unit_mismatch());
    assert_eq!(rep.normalize.mode, NormalizeMode::GeometryOnly);
    assert_eq!(rep.covered, 1);
    assert!(rep.missing.is_empty());
    assert!(
        rep.skeleton_missing.is_empty(),
        "关键路径齐全：{:?}",
        rep.skeleton_missing
    );
    assert!(issue_contains(&rep, "单位/轴向声明不可信"));
    // 基础名 Walk 根位移实测 0.1 m（10 cm，按 source.native_unit_meters=0.01 换米）
    let walk = rep
        .clips
        .iter()
        .find(|c| c.raw_name == "GreatSword_Walk")
        .unwrap();
    assert!(
        (walk.root_horizontal_m - 0.1).abs() < 1e-4,
        "实测 {}",
        walk.root_horizontal_m
    );
}

#[test]
fn detects_canonical_collisions_and_static_duplicates() {
    let mut doc = clean_pack_doc();
    // 两个不同动作集前缀 → 同一规范名 Walk
    push_clip(&mut doc, "A_Walk", 1.0);
    push_clip(&mut doc, "B_Walk", 1.0);
    // 基础名 + 完全静止的副本
    push_clip(&mut doc, "GreatSword_Idle", 1.0);
    push_clip(&mut doc, "GreatSword_Idle (2)", 1.0);
    push_track(
        &mut doc,
        "GreatSword_Idle (2)",
        0,
        "translation",
        vec![0.0, 1.0],
        vec![[0.0; 4], [0.0; 4]],
    );
    // 纯垂直根弧副本：不算水平根位移
    push_clip(&mut doc, "GreatSword_Jump_Start", 1.0);
    push_track(
        &mut doc,
        "GreatSword_Jump_Start",
        0,
        "translation",
        vec![0.0, 0.5, 1.0],
        vec![[0.0; 4], [0.0, 1.0, 0.0, 0.0], [0.0; 4]],
    );
    push_clip(&mut doc, "GreatSword_Jump_Start (2)", 1.0);
    push_track(
        &mut doc,
        "GreatSword_Jump_Start (2)",
        0,
        "translation",
        vec![0.0, 0.5, 1.0],
        vec![[0.0; 4], [0.0, 1.0, 0.0, 0.0], [0.0; 4]],
    );

    let air = parse(&doc);
    let rep = audit_doc(&air, &[]);
    assert_eq!(rep.base_count, 4);
    assert_eq!(rep.duplicate_count, 2);
    assert_eq!(
        rep.root_only_count, 1,
        "规范名 Walk 无副本（A_Walk / B_Walk 冲突），Idle / Jump_Start 均有副本"
    );
    assert_eq!(rep.canonical_collisions, vec!["Walk ×2".to_string()]);
    assert_eq!(rep.duplicate_static, 1, "Idle (2) 是静止副本");
    assert_eq!(rep.duplicate_with_root_motion, 0, "纯垂直弧不算水平根位移");
    assert_eq!(rep.base_with_root_motion, 0);
    assert!(issue_contains(&rep, "规范名冲突：Walk ×2"));
    assert_eq!(rep.expected_total, 0);
    assert!(!rep.coverage_complete());
    // 垂直弧片段的路径总长 ≈ 2 m（上 1 m + 下 1 m）
    let jump = rep
        .clips
        .iter()
        .find(|c| c.raw_name == "GreatSword_Jump_Start (2)")
        .unwrap();
    assert!(
        (jump.root_path_m - 2.0).abs() < 1e-4,
        "实测 {}",
        jump.root_path_m
    );
    assert!(!jump.has_horizontal_root_motion());
    assert!(jump.has_any_root_motion());
}

#[test]
fn derives_motions_example_from_root_duplicates_and_validates() {
    let mut doc = clean_pack_doc();
    push_clip(&mut doc, "GreatSword_Walk (2)", 1.0);
    push_track(
        &mut doc,
        "GreatSword_Walk (2)",
        0,
        "translation",
        vec![0.0, 0.5, 1.0],
        vec![[0.0; 4], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 2.0, 0.0]],
    );
    // 无根平移轨的副本跳过
    push_clip(&mut doc, "GreatSword_Run (2)", 0.5);
    // 基础名不进入 motions 候选
    push_clip(&mut doc, "GreatSword_Walk", 1.0);
    push_track(
        &mut doc,
        "GreatSword_Walk",
        0,
        "translation",
        vec![0.0, 1.0],
        vec![[0.0; 4], [3.0, 0.0, 0.0, 0.0]],
    );

    let air = parse(&doc);
    let rep = audit_doc(&air, &["Walk"]);
    assert_eq!(rep.derived_motions.len(), 1);
    let m = &rep.derived_motions[0];
    assert_eq!(m.clip, "GreatSword_Walk (2)");
    assert_eq!(m.space, "root_local");
    assert_eq!(m.unit, "meter");
    assert_eq!(m.cancel_policy, "freeze");
    assert!((m.duration - 1.0).abs() < 1e-6);
    assert!((m.total - 2.0).abs() < 1e-5);
    assert!((m.max_speed - 2.0).abs() < 1e-5);
    assert_eq!(m.samples.len(), 3);

    // 数据链路验证：写回 AIR motions[] 后重新解析并通过校验（不接运行时）。
    let mut with_motions = doc.clone();
    with_motions["motions"] = derived_motions_json(&rep.derived_motions);
    let air2 = parse(&with_motions);
    assert_eq!(air2.motions.len(), 1);
    assert!(
        r3e_asset::air_metadata::validate(&air2).is_ok(),
        "离线提取的 motions 示例应能通过 AIR 元数据校验"
    );
}
