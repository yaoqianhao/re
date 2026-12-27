//! P1b：AIR `notifies[]` / `motions[]` 校验与镜像（方案 §6.3，G4 / AIR-T01）。

mod air_test_doc;

use air_test_doc::{base_doc, parse, push_node};
use r3e_asset::air_import::{parse_json_doc, to_asset_entry};
use r3e_asset::air_pack::audit_doc;
use r3e_core::AssetId;
use serde_json::json;

fn doc_with_two_clips() -> serde_json::Value {
    let mut doc = base_doc(1.0, "+Y", Some(1.0), Some("+Y"));
    push_node(
        &mut doc,
        0,
        "root",
        "root",
        None,
        [0.0; 3],
        [0.0, 0.0, 0.0, 1.0],
        [1.0; 3],
    );
    doc["animations"] = json!([
        { "name": "GreatSword_Walk", "duration": 1.0, "tracks": [] },
        { "name": "GreatSword_Walk (2)", "duration": 1.0, "tracks": [] }
    ]);
    doc
}

fn parse_err(value: &serde_json::Value) -> String {
    let bytes = serde_json::to_vec(value).unwrap();
    parse_json_doc(&bytes).expect_err("应校验失败").to_string()
}

fn valid_motion() -> serde_json::Value {
    json!({
        "clip": "GreatSword_Walk",
        "space": "entity_forward",
        "unit": "meter",
        "duration": 0.95,
        "total": 2.2,
        "max_speed": 2.4,
        "loop_safe": false,
        "cancel_policy": "complete",
        "samples": [
            { "t": 0.0, "d": [0.0, 0.0, 0.0] },
            { "t": 0.5, "d": [0.0, 0.0, 1.1] },
            { "t": 0.95, "d": [0.0, 0.0, 2.2] }
        ]
    })
}

#[test]
fn notifies_and_motions_mirror_into_extensions_and_audit() {
    let mut doc = doc_with_two_clips();
    doc["notifies"] = json!([
        { "clip": "GreatSword_Walk", "time": 0.5, "name": "footstep" },
        { "clip": "Walk", "time": 0.98, "name": "stride_end", "payload": "heavy" }
    ]);
    doc["motions"] = json!([valid_motion()]);
    let air = parse(&doc);
    // 校验通过；canonical 片段名在 notifies 里解析到基础名（不选 `(2)`）
    assert_eq!(air.notifies.len(), 2);
    assert_eq!(air.motions.len(), 1);

    let entry = to_asset_entry(&air, AssetId::from_path("hero"), "hero.air.json", None);
    let notifies = &entry.extensions.anim_notifies;
    assert_eq!(notifies.len(), 2);
    assert_eq!(notifies[0].clip, "GreatSword_Walk");
    assert_eq!(notifies[0].name, "footstep");
    assert_eq!(notifies[0].payload, None);
    assert!((notifies[0].time - 0.5).abs() < 1e-6);
    assert_eq!(notifies[1].clip, "Walk");
    assert_eq!(notifies[1].payload.as_deref(), Some("heavy"));
    assert!(!entry.extensions.is_empty(), "扩展容器应识别到动画元数据");

    let motions = &entry.extensions.anim_motions;
    assert_eq!(motions.len(), 1);
    let m = &motions[0];
    assert_eq!(m.clip, "GreatSword_Walk");
    assert_eq!(m.space, "entity_forward");
    assert_eq!(m.unit, "meter");
    assert!((m.duration - 0.95).abs() < 1e-6);
    assert_eq!(m.total, Some(2.2));
    assert_eq!(m.max_speed, Some(2.4));
    assert!(!m.loop_safe);
    assert_eq!(m.cancel_policy.as_deref(), Some("complete"));
    assert_eq!(m.samples.len(), 3);
    assert!((m.samples[2].t - 0.95).abs() < 1e-6);
    assert_eq!(m.samples[2].d, [0.0, 0.0, 2.2]);

    let rep = audit_doc(&air, &[]);
    assert_eq!(rep.notify_count, 2);
    assert_eq!(rep.motion_count, 1);
}

#[test]
fn rejects_notify_with_unknown_clip_or_out_of_range_time() {
    let mut doc = doc_with_two_clips();
    doc["notifies"] = json!([{ "clip": "NoSuchClip", "time": 0.5, "name": "a" }]);
    let err = parse_err(&doc);
    assert!(
        err.contains("notifies[0]") && err.contains("不存在"),
        "{err}"
    );

    doc["notifies"] = json!([{ "clip": "GreatSword_Walk", "time": 1.5, "name": "a" }]);
    let err = parse_err(&doc);
    assert!(err.contains("notifies[0]") && err.contains("越界"), "{err}");

    doc["notifies"] = json!([{ "clip": "GreatSword_Walk", "time": -0.1, "name": "a" }]);
    let err = parse_err(&doc);
    assert!(err.contains("越界"), "{err}");
}

#[test]
fn rejects_notify_with_blank_name() {
    let mut doc = doc_with_two_clips();
    doc["notifies"] = json!([{ "clip": "GreatSword_Walk", "time": 0.0, "name": "   " }]);
    let err = parse_err(&doc);
    assert!(err.contains("name 不能为空"), "{err}");
}

#[test]
fn rejects_motion_with_bad_space_unit_duration_policy_or_total() {
    let cases = [
        ("space", json!("world"), "space"),
        ("unit", json!("cm"), "unit"),
        ("duration", json!(0.0), "duration"),
        ("total", json!(-1.0), "total"),
        ("max_speed", json!(-0.5), "max_speed"),
        ("cancel_policy", json!("cancel"), "cancel_policy"),
    ];
    for (key, bad, expect) in cases {
        let mut doc = doc_with_two_clips();
        let mut motion = valid_motion();
        motion[key] = bad;
        doc["motions"] = json!([motion]);
        let err = parse_err(&doc);
        assert!(
            err.contains("motions[0]") && err.contains(expect),
            "{key}: {err}"
        );
    }
    // clip 不存在
    let mut doc = doc_with_two_clips();
    let mut motion = valid_motion();
    motion["clip"] = json!("NoSuchClip");
    doc["motions"] = json!([motion]);
    let err = parse_err(&doc);
    assert!(
        err.contains("motions[0]") && err.contains("不存在"),
        "{err}"
    );
}

#[test]
fn rejects_motion_samples_too_few_non_increasing_or_out_of_range() {
    let mut doc = doc_with_two_clips();
    let mut motion = valid_motion();
    motion["samples"] = json!([{ "t": 0.0, "d": [0.0, 0.0, 0.0] }]);
    doc["motions"] = json!([motion]);
    let err = parse_err(&doc);
    assert!(err.contains("至少需要 2"), "{err}");

    let mut doc = doc_with_two_clips();
    let mut motion = valid_motion();
    motion["samples"] = json!([
        { "t": 0.5, "d": [0.0, 0.0, 1.0] },
        { "t": 0.5, "d": [0.0, 0.0, 1.0] }
    ]);
    doc["motions"] = json!([motion]);
    let err = parse_err(&doc);
    assert!(err.contains("严格递增"), "{err}");

    let mut doc = doc_with_two_clips();
    let mut motion = valid_motion();
    motion["samples"] = json!([
        { "t": 0.0, "d": [0.0, 0.0, 0.0] },
        { "t": 1.2, "d": [0.0, 0.0, 1.0] }
    ]);
    doc["motions"] = json!([motion]);
    let err = parse_err(&doc);
    assert!(err.contains("越界"), "{err}");
}
