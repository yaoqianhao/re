mod common;

use common::{parse, spec};

#[test]
fn parses_full_v3_spec_and_defaults() {
    let s = spec(
        r#"{
      "schema_version": 1,
      "id": "boss",
      "phases": ["p1", "p2"],
      "combo_window_sec": 2.0,
      "combo_scaling": {
        "damage_scales": [1.0, 0.9, 0.8],
        "hitstun_scales": [1.0, 0.95],
        "blockstun_scales": [1.0],
        "guard_damage_scales": [1.0, 0.8]
      },
      "affinities": { "fire": 1.5 },
      "response": { "hitstun": 0.35, "blockstun": 0.2, "hitstop": 0.06, "block_hitstop": 0.04,
                    "knockback_speed": 3.0, "guard_damage": 12.0, "chip_ratio": 0.15,
                    "blockable": true, "hitstop_scope": "both" },
      "guard": { "resource": "guard_bar", "front_only": true, "front_arc_deg": 60.0,
                 "guard_break_stun": 1.2, "reset_guard_on_break": true,
                 "regen_delay_sec": 1.0, "guard_break_immunity_sec": 0.5 },
      "resources": [
        { "id": "shield", "max": 60.0, "initial": 60.0, "min": 0.0 },
        { "id": "guard_bar", "max": 100.0, "min": 0.0, "regen_per_sec": 25.0 }
      ],
      "hurtboxes": [
        { "id": "body", "shape": { "kind": "capsule", "a": [0.0, 0.25, 0.0], "b": [0.0, 1.45, 0.0], "radius": 0.42 },
          "stun_resist": 0.1, "hitstop_resist": 0.0, "guard_damage_taken_scale": 1.0,
          "durability": { "resource": "shield", "mode": "absorb", "disable_on_depleted": true },
          "phase": "p1" }
      ],
      "hitboxes": [
        { "id": "heavy", "shape": { "kind": "capsule", "a": [0.0, 1.1, 0.2], "b": [0.0, 1.1, 1.9], "radius": 0.45 },
          "base_damage": 30.0, "response": { "hitstun": 0.5, "hitstop": 0.10, "guard_damage": 30.0 },
          "phase": "p2", "payload": "unused" }
      ]
    }"#,
    );
    assert_eq!(s.id, "boss");
    assert_eq!(s.phases, vec!["p1", "p2"]);
    assert_eq!(s.guard.as_ref().unwrap().resource, "guard_bar");
    assert_eq!(s.hitboxes[0].phase.as_deref(), Some("p2"));
    assert_eq!(s.hurtboxes[0].phase.as_deref(), Some("p1"));
    assert_eq!(s.combo_scaling.damage_scales, vec![1.0, 0.9, 0.8]);
    let resp = s.resolve_response(&s.hitboxes[0], &s.hurtboxes[0]);
    // hitbox 覆盖 hurtbox 覆盖 spec
    assert_eq!(resp.hitstun, 0.5);
    assert_eq!(resp.hitstop, 0.10);
    assert_eq!(resp.guard_damage, 30.0);
    assert_eq!(resp.blockstun, 0.2);
    assert_eq!(resp.hitstop_scope, "both");
}

#[test]
fn minimal_spec_defaults_are_compatible() {
    let s = spec(r#"{ "schema_version": 1, "id": "bare" }"#);
    assert!(s.hitboxes.is_empty() && s.hurtboxes.is_empty() && s.resources.is_empty());
    assert!(s.guard.is_none());
    assert!(s.phases.is_empty());
    assert_eq!(s.response.hitstun, 0.0);
    assert_eq!(s.response.hitstop, 0.0);
    assert_eq!(s.response.chip_ratio, 0.0);
    assert!(s.response.blockable);
    assert_eq!(s.response.hitstop_scope, "target");
    assert_eq!(s.combo_scaling.damage_scales, vec![1.0]);
    assert_eq!(s.combo_scaling.hitstun_scales, vec![1.0]);
    assert_eq!(s.combo_scaling.blockstun_scales, vec![1.0]);
    assert_eq!(s.combo_scaling.guard_damage_scales, vec![1.0]);
    assert_eq!(s.combo_window_sec, 0.0);

    // 缺省 shape = 球 0.5，attach = root，sweep = true，max_hits = 1，倍率 1.0
    let s = spec(
        r#"{ "schema_version": 1, "id": "d",
      "hitboxes": [{ "id": "h", "base_damage": 1.0 }],
      "hurtboxes": [{ "id": "b" }], "resources": [{ "id": "r", "max": 10.0 }] }"#,
    );
    assert_eq!(s.hitboxes[0].attach, "root");
    assert!(s.hitboxes[0].sweep);
    assert_eq!(s.hitboxes[0].max_hits_per_target, 1);
    assert_eq!(s.hitboxes[0].damage_type, "default");
    assert_eq!(s.hurtboxes[0].multiplier, 1.0);
    assert!(s.hurtboxes[0].enabled);
    assert_eq!(s.resources[0].min, 0.0);
    assert_eq!(s.resources[0].initial, None);
}

#[test]
fn unknown_fields_are_rejected_everywhere() {
    for json in [
        r#"{ "schema_version": 1, "id": "x", "bogus": 1 }"#,
        r#"{ "schema_version": 1, "id": "x", "hitboxes": [{ "id": "h", "base_damage": 1.0, "extra": 1 }] }"#,
        r#"{ "schema_version": 1, "id": "x", "hurtboxes": [{ "id": "b", "extra": 1 }] }"#,
        r#"{ "schema_version": 1, "id": "x", "response": { "bogus": 1.0 } }"#,
        r#"{ "schema_version": 1, "id": "x", "response": { "hitstop_scope": "all" } }"#,
        r#"{ "schema_version": 1, "id": "x", "guard": { "resource": "r", "bogus": 1 }, "resources": [{ "id": "r", "max": 1.0 }] }"#,
        r#"{ "schema_version": 1, "id": "x", "hitboxes": [{ "id": "h", "base_damage": 1.0, "shape": { "kind": "sphere", "radius": 0.5, "x": 1 } }] }"#,
        r#"{ "schema_version": 1, "id": "x", "hitboxes": [{ "id": "h", "base_damage": 1.0, "shape": { "kind": "cone", "radius": 0.5 } }] }"#,
    ] {
        assert!(parse(json).is_err(), "应拒绝：{json}");
    }
}

#[test]
fn schema_version_and_ids_are_checked() {
    assert!(parse(r#"{ "schema_version": 2, "id": "x" }"#).is_err());
    assert!(parse(r#"{ "schema_version": 1, "id": "" }"#).is_err());
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hitboxes": [{ "id": "dup", "base_damage": 1.0 }, { "id": "dup", "base_damage": 1.0 }] }"#
    )
    .is_err());
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hurtboxes": [{ "id": "dup" }, { "id": "dup" }] }"#
    )
    .is_err());
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "resources": [{ "id": "dup", "max": 1.0 }, { "id": "dup", "max": 1.0 }] }"#
    )
    .is_err());
}

#[test]
fn action_and_window_rules() {
    let ok = parse(
        r#"{ "schema_version": 1, "id": "x",
        "hitboxes": [{ "id": "h", "base_damage": 1.0, "action": "slash", "window": [0.1, 0.2] }] }"#,
    );
    assert!(ok.is_ok());
    // 绑定 action 缺 window
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hitboxes": [{ "id": "h", "base_damage": 1.0, "action": "slash" }] }"#
    )
    .is_err());
    // 无 action 只写 window
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hitboxes": [{ "id": "h", "base_damage": 1.0, "window": [0.1, 0.2] }] }"#
    )
    .is_err());
    // 0 <= start < end
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hitboxes": [{ "id": "h", "base_damage": 1.0, "action": "a", "window": [0.2, 0.2] }] }"#
    )
    .is_err());
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hitboxes": [{ "id": "h", "base_damage": 1.0, "action": "a", "window": [-0.1, 0.2] }] }"#
    )
    .is_err());
}

#[test]
fn attach_and_shape_rules() {
    for attach in ["root", "bone:hand_r", "socket:weapon_tip"] {
        let json = format!(
            r#"{{ "schema_version": 1, "id": "x", "hitboxes": [{{ "id": "h", "base_damage": 1.0, "attach": "{attach}" }}] }}"#
        );
        assert!(parse(&json).is_ok(), "应接受 attach={attach}");
    }
    for attach in ["", "hand", "bone:", "socket:", "bone:a b", "other:x"] {
        let json = format!(
            r#"{{ "schema_version": 1, "id": "x", "hitboxes": [{{ "id": "h", "base_damage": 1.0, "attach": "{attach}" }}] }}"#
        );
        assert!(parse(&json).is_err(), "应拒绝 attach={attach}");
    }
    for shape in [
        r#"{"kind":"sphere","radius":0.0}"#,
        r#"{"kind":"sphere","radius":11.0}"#,
        r#"{"kind":"capsule","a":[0,0,0],"b":[0,0,0],"radius":0.2}"#,
        r#"{"kind":"capsule","a":[0,0,0],"b":[0,0,1],"radius":0.0}"#,
        r#"{"kind":"box","half_extents":[0.1,0.0,0.1]}"#,
    ] {
        let json = format!(
            r#"{{ "schema_version": 1, "id": "x", "hurtboxes": [{{ "id": "b", "shape": {shape} }}] }}"#
        );
        assert!(parse(&json).is_err(), "应拒绝 shape={shape}");
    }
    // 局部偏移 <= 20
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hurtboxes": [{ "id": "b", "offset": [0.0, 21.0, 0.0] }] }"#
    )
    .is_err());
}

#[test]
fn resource_references_and_ranges() {
    // cost / durability / guard.resource 必须引用已声明资源
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hitboxes": [{ "id": "h", "base_damage": 1.0, "cost": { "missing": 1.0 } }] }"#
    )
    .is_err());
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hurtboxes": [{ "id": "b", "durability": { "resource": "missing" } }] }"#
    )
    .is_err());
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "guard": { "resource": "missing" }, "resources": [{ "id": "r", "max": 1.0 }] }"#
    )
    .is_err());
    // resource 范围
    for res in [
        r#"{"id":"r","max":0.0}"#,
        r#"{"id":"r","max":10.0,"min":10.0}"#,
        r#"{"id":"r","max":10.0,"regen_per_sec":-1.0}"#,
    ] {
        let json = format!(r#"{{ "schema_version": 1, "id": "x", "resources": [{res}] }}"#);
        assert!(parse(&json).is_err(), "应拒绝 resource={res}");
    }
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "resources": [{ "id": "r", "max": 10.0 }],
        "hurtboxes": [{ "id": "b", "durability": { "resource": "r", "mode": "weird" } }] }"#
    )
    .is_err());
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "resources": [{ "id": "r", "max": 10.0 }],
        "hurtboxes": [{ "id": "b", "durability": { "resource": "r", "amount": 0.0 } }] }"#
    )
    .is_err());
}

#[test]
fn response_guard_and_combo_scaling_ranges() {
    // 响应字段范围
    for (field, value) in [
        ("hitstun", "61.0"),
        ("blockstun", "-0.1"),
        ("hitstop", "2.5"),
        ("block_hitstop", "3.0"),
        ("knockback_speed", "101.0"),
        ("guard_damage", "-1.0"),
        ("chip_ratio", "1.5"),
    ] {
        let json = format!(
            r#"{{ "schema_version": 1, "id": "x", "response": {{ "{field}": {value} }} }}"#
        );
        assert!(parse(&json).is_err(), "应拒绝 {field}={value}");
    }
    // 覆盖字段同样校验
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hitboxes": [{ "id": "h", "base_damage": 1.0, "response": { "hitstop": 9.0 } }] }"#
    )
    .is_err());
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hitboxes": [{ "id": "h", "base_damage": 1.0, "response": { "hitstop_scope": "party" } }] }"#
    )
    .is_err());
    // guard 范围
    for guard in [
        r#"{"resource":"r","front_arc_deg":0.0}"#,
        r#"{"resource":"r","front_arc_deg":181.0}"#,
        r#"{"resource":"r","guard_break_stun":0.0}"#,
        r#"{"resource":"r","guard_break_stun":61.0}"#,
        r#"{"resource":"r","regen_delay_sec":-1.0}"#,
        r#"{"resource":"r","guard_break_immunity_sec":61.0}"#,
    ] {
        let json = format!(
            r#"{{ "schema_version": 1, "id": "x", "guard": {guard}, "resources": [{{ "id": "r", "max": 10.0 }}] }}"#
        );
        assert!(parse(&json).is_err(), "应拒绝 guard={guard}");
    }
    // 连段修正表：空表/超长/越界
    for table in ["[]", "[1.0, 2.1]", "[-0.1]"] {
        let json = format!(
            r#"{{ "schema_version": 1, "id": "x", "combo_scaling": {{ "damage_scales": {table} }} }}"#
        );
        assert!(parse(&json).is_err(), "应拒绝 table={table}");
    }
    let too_long = format!(
        r#"{{ "schema_version": 1, "id": "x", "combo_scaling": {{ "damage_scales": [{}] }} }}"#,
        vec!["1.0"; 65].join(",")
    );
    assert!(parse(&too_long).is_err());
    // hurtbox 抗性范围
    for (field, value) in [
        ("stun_resist", "1.5"),
        ("hitstop_resist", "-0.1"),
        ("guard_damage_taken_scale", "17.0"),
    ] {
        let json = format!(
            r#"{{ "schema_version": 1, "id": "x", "hurtboxes": [{{ "id": "b", "{field}": {value} }}] }}"#
        );
        assert!(parse(&json).is_err(), "应拒绝 {field}={value}");
    }
}

#[test]
fn field_limits_and_token_rules() {
    // hitzones / affinities 键与倍率校验
    assert!(parse(r#"{ "schema_version": 1, "id": "x", "affinities": { "fire": 8.1 } }"#).is_err());
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hurtboxes": [{ "id": "b", "hitzones": { "slash": -0.1 } }] }"#
    )
    .is_err());
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hurtboxes": [{ "id": "b", "hitzones": { "has space": 1.0 } }] }"#
    )
    .is_err());
    // payload 512B 上限
    let big = "x".repeat(513);
    let json = format!(
        r#"{{ "schema_version": 1, "id": "x", "hitboxes": [{{ "id": "h", "base_damage": 1.0, "payload": "{big}" }}] }}"#
    );
    assert!(parse(&json).is_err());
    // tags 去重/上限
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x", "hitboxes": [{ "id": "h", "base_damage": 1.0, "tags": ["a", "a"] }] }"#
    )
    .is_err());
    // base_damage 必须 > 0 且有限
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x", "hitboxes": [{ "id": "h", "base_damage": 0.0 }] }"#
    )
    .is_err());
    // 数量上限
    let many = (0..33)
        .map(|i| format!(r#"{{"id":"h{i}","base_damage":1.0}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let json = format!(r#"{{ "schema_version": 1, "id": "x", "hitboxes": [{many}] }}"#);
    assert!(parse(&json).is_err());
    // 非法频道名
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x", "hitboxes": [{ "id": "h", "base_damage": 1.0, "channels": ["bad name"] }] }"#
    )
    .is_err());
}

#[test]
fn phase_declarations_and_references() {
    // 声明 phases 时引用必须已声明
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "phases": ["p1", "p2"],
        "hitboxes": [{ "id": "h", "base_damage": 1.0, "phase": "p3" }] }"#
    )
    .is_err());
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "phases": ["p1"],
        "hurtboxes": [{ "id": "b", "phase": "p2" }] }"#
    )
    .is_err());
    // 声明重复 / 空 / 过长
    assert!(parse(r#"{ "schema_version": 1, "id": "x", "phases": ["p1", "p1"] }"#).is_err());
    assert!(parse(r#"{ "schema_version": 1, "id": "x", "phases": [""] }"#).is_err());
    let long = "p".repeat(33);
    assert!(parse(&format!(
        r#"{{ "schema_version": 1, "id": "x", "phases": ["{long}"] }}"#
    ))
    .is_err());
    // 未声明 phases 时 phase 可自由命名（非空、<=32、无空白）
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hitboxes": [{ "id": "h", "base_damage": 1.0, "phase": "enrage" }] }"#
    )
    .is_ok());
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hitboxes": [{ "id": "h", "base_damage": 1.0, "phase": "en rage" }] }"#
    )
    .is_err());
    assert!(parse(
        r#"{ "schema_version": 1, "id": "x",
        "hitboxes": [{ "id": "h", "base_damage": 1.0, "phase": "" }] }"#
    )
    .is_err());
}
