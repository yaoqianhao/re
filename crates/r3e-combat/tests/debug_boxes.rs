mod common;

use common::*;
use glam::Vec3;
use r3e_combat::*;

const PHASE_ATTACKER: &str = r#"{
  "schema_version": 1, "id": "boss_attacker",
  "phases": ["p1", "p2"],
  "hitboxes": [
    { "id": "p1_only", "phase": "p1", "shape": { "kind": "sphere", "radius": 0.5 },
      "offset": [0.0, 1.0, 0.8], "base_damage": 10.0, "damage_type": "slash" },
    { "id": "p2_only", "phase": "p2", "shape": { "kind": "box", "half_extents": [0.5, 0.2, 0.2] },
      "offset": [0.0, 1.2, 0.8], "base_damage": 20.0, "damage_type": "slash" },
    { "id": "always", "shape": { "kind": "sphere", "radius": 0.4 },
      "offset": [0.0, 1.0, 0.8], "base_damage": 5.0, "damage_type": "blunt" }
  ]
}"#;

const PHASE_TARGET: &str = r#"{
  "schema_version": 1, "id": "boss_target",
  "phases": ["p1", "p2"],
  "hurtboxes": [
    { "id": "body", "shape": { "kind": "capsule", "a": [0.0, 0.25, 0.0], "b": [0.0, 1.45, 0.0], "radius": 0.4 } },
    { "id": "core", "phase": "p1", "shape": { "kind": "sphere", "radius": 0.3 },
      "offset": [0.0, 1.0, 0.0] },
    { "id": "exposed", "phase": "p2", "shape": { "kind": "sphere", "radius": 0.3 },
      "offset": [0.0, 1.0, 0.0] }
  ]
}"#;

#[test]
fn debug_boxes_report_world_shapes_and_active_flags() {
    let mut w = CombatWorld::new();
    bind_two(&mut w, ATTACK_JSON, TARGET_JSON);
    assert!(w.activate("hero", "atk", None));
    let snaps = hero_and_dummy(0.0, 0.0, 1.0);
    w.resolve_frame(0.05, &snaps);

    let hero_boxes = w.debug_boxes(Some("hero"));
    assert_eq!(hero_boxes.len(), 1);
    let hb = &hero_boxes[0];
    assert_eq!(hb.kind, "hitbox");
    assert_eq!(hb.actor, "hero");
    assert_eq!(hb.id, "atk");
    assert!(hb.active);
    assert_eq!(hb.attach, "root");
    assert_eq!(hb.attach_source, "root");
    match hb.shape {
        WorldShape::Sphere { center, radius } => {
            assert!((center - Vec3::new(0.0, 1.0, 0.8)).length() < 1e-5);
            assert!((radius - 0.5).abs() < 1e-6);
        }
        other => panic!("expected sphere, got {other:?}"),
    }

    let all = w.debug_boxes(None);
    assert_eq!(all.len(), 2, "hero hitbox + dummy hurtbox");
    let db = all.iter().find(|v| v.actor == "dummy").expect("dummy box");
    assert_eq!(db.kind, "hurtbox");
    assert!(db.active);
    match db.shape {
        WorldShape::Sphere { center, radius } => {
            assert!((center - Vec3::new(0.0, 1.0, 1.0)).length() < 1e-5);
            assert!((radius - 0.5).abs() < 1e-6);
        }
        other => panic!("expected sphere, got {other:?}"),
    }

    // 关闭显式激活后体积仍在缓存里，只是 active=false。
    assert!(w.deactivate("hero", "atk"));
    w.resolve_frame(0.05, &snaps);
    let hero_boxes = w.debug_boxes(Some("hero"));
    assert_eq!(hero_boxes.len(), 1);
    assert!(!hero_boxes[0].active);

    assert!(w.debug_boxes(Some("ghost")).is_empty());
    w.clear();
    assert!(w.debug_boxes(None).is_empty());
}

#[test]
fn debug_boxes_track_boss_phases_hurtbox_enable_and_shapes() {
    let mut w = CombatWorld::new();
    bind_two(&mut w, PHASE_ATTACKER, PHASE_TARGET);
    assert!(w.set_phase("hero", Some("p1")));
    assert!(w.set_phase("dummy", Some("p1")));
    for id in ["p1_only", "p2_only", "always"] {
        assert!(w.activate("hero", id, None));
    }
    let snaps = hero_and_dummy(0.0, 0.0, 1.0);
    w.resolve_frame(0.05, &snaps);

    let hero_boxes = w.debug_boxes(Some("hero"));
    let active_of = |id: &str| {
        hero_boxes
            .iter()
            .find(|v| v.id == id)
            .unwrap_or_else(|| panic!("missing debug box {id}"))
    };
    assert!(active_of("p1_only").active);
    assert!(
        !active_of("p2_only").active,
        "phase p2 box is inactive in p1"
    );
    assert_eq!(active_of("p2_only").phase.as_deref(), Some("p2"));
    assert!(active_of("always").active);
    match active_of("p2_only").shape {
        WorldShape::Box {
            center,
            half_extents,
            ..
        } => {
            assert!((center - Vec3::new(0.0, 1.2, 0.8)).length() < 1e-5);
            assert!((half_extents - Vec3::new(0.5, 0.2, 0.2)).length() < 1e-6);
        }
        other => panic!("expected box, got {other:?}"),
    }

    let dummy_boxes = w.debug_boxes(Some("dummy"));
    let find = |id: &str| dummy_boxes.iter().find(|v| v.id == id).unwrap();
    assert!(find("body").active);
    assert!(find("core").active);
    assert!(!find("exposed").active);
    match find("body").shape {
        WorldShape::Capsule { a, b, radius } => {
            assert!((a - Vec3::new(0.0, 0.25, 1.0)).length() < 1e-5);
            assert!((b - Vec3::new(0.0, 1.45, 1.0)).length() < 1e-5);
            assert!((radius - 0.4).abs() < 1e-6);
        }
        other => panic!("expected capsule, got {other:?}"),
    }

    // 关闭某受击部位后变为 inactive；切阶段后对应阶段体积切换。
    assert!(w.set_hurtbox_enabled("dummy", "core", false));
    assert!(w.set_phase("dummy", Some("p2")));
    w.resolve_frame(0.05, &snaps);
    let dummy_boxes = w.debug_boxes(Some("dummy"));
    let find = |id: &str| dummy_boxes.iter().find(|v| v.id == id).unwrap();
    assert!(!find("core").active);
    assert!(find("exposed").active);
    assert!(find("body").active);

    // 整体按 actor 名升序（dummy 在 hero 前），actor 内 hitbox 按模板顺序排在 hurtbox 之前。
    let all = w.debug_boxes(None);
    let actor_order: Vec<&str> = {
        let mut seen: Vec<&str> = Vec::new();
        for v in &all {
            if seen.last().copied() != Some(v.actor.as_str()) {
                seen.push(v.actor.as_str());
            }
        }
        seen
    };
    assert_eq!(actor_order, vec!["dummy", "hero"]);
    let hero_order: Vec<&str> = all
        .iter()
        .filter(|v| v.actor == "hero")
        .map(|v| v.id.as_str())
        .collect();
    assert_eq!(hero_order, vec!["p1_only", "p2_only", "always"]);
    let dummy_kinds: Vec<&str> = all
        .iter()
        .filter(|v| v.actor == "dummy")
        .map(|v| v.kind.as_str())
        .collect();
    assert_eq!(dummy_kinds, vec!["hurtbox", "hurtbox", "hurtbox"]);
}
