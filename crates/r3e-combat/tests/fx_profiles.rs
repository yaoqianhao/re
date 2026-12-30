//! H4 命中表现档（`fx_profiles` / `hitbox.fx`）解析与校验测试。

mod common;

use common::{parse, spec};

fn valid_with_fx() -> String {
    r#"{
      "schema_version": 1,
      "id": "fx_valid",
      "fx_profiles": {
        "hit_default": {
          "vfx": { "effect": "assets/combat/fx/hit_spark.ron" },
          "sfx": { "path": "assets/audio/blip.wav" },
          "camera_shake": {},
          "rumble": { "low": 0.5, "high": 0.25, "duration_ms": 90 }
        }
      },
      "hitboxes": [
        {
          "id": "atk",
          "shape": { "kind": "sphere", "radius": 0.5 },
          "base_damage": 10.0,
          "fx": { "hit": "hit_default", "block": "hit_default", "guard_break": "hit_default", "crit": "hit_default" }
        }
      ]
    }"#
    .to_string()
}

#[test]
fn fx_profiles_parse_with_defaults_and_hitbox_refs() {
    let s = spec(&valid_with_fx());
    let p = s.fx_profiles.get("hit_default").expect("profile");
    let vfx = p.vfx.as_ref().expect("vfx");
    assert_eq!(vfx.backend, "cpu");
    assert_eq!(vfx.ttl_sec, 0.22);
    assert_eq!(vfx.max_active, 4);
    assert_eq!(vfx.scale, 1.0);
    assert_eq!(vfx.tint, None);
    let sfx = p.sfx.as_ref().expect("sfx");
    assert_eq!(sfx.volume, 1.0);
    assert_eq!(sfx.min_dist, 1.0);
    assert_eq!(sfx.max_dist, 30.0);
    assert_eq!(sfx.max_concurrent, 3);
    assert_eq!(sfx.cooldown_sec, 0.0);
    let shake = p.camera_shake.as_ref().expect("shake");
    assert_eq!(shake.trauma, 0.3);
    assert_eq!(shake.duration, 0.18);
    assert_eq!(shake.frequency, 28.0);
    assert!(!shake.directional);
    assert_eq!(shake.fov_punch, 0.0);
    let rumble = p.rumble.as_ref().expect("rumble");
    assert_eq!(rumble.low, 0.5);
    assert_eq!(rumble.high, 0.25);
    assert_eq!(rumble.duration_ms, 90);
    let fx = &s.hitboxes[0].fx;
    assert_eq!(fx.get("hit").map(String::as_str), Some("hit_default"));
    assert_eq!(fx.len(), 4);

    // vfx.tint 颜色参数入口：可指定 RGBA，越界/NaN 拒绝由下方案例覆盖。
    let tinted = valid_with_fx().replace(
        r#""effect": "assets/combat/fx/hit_spark.ron""#,
        r#""effect": "assets/combat/fx/hit_spark.ron", "tint": [0.12, 0.52, 1.0, 1.0]"#,
    );
    let s = spec(&tinted);
    let vfx = s.fx_profiles["hit_default"].vfx.as_ref().unwrap();
    assert_eq!(vfx.tint, Some([0.12, 0.52, 1.0, 1.0]));
}

#[test]
fn fx_profile_requires_at_least_one_channel() {
    let json = r#"{
      "schema_version": 1, "id": "empty_fx",
      "fx_profiles": { "empty": {} }
    }"#;
    let err = parse(json).expect_err("空表现档应被拒").to_string();
    assert!(err.contains("fx_profiles.empty"), "{err}");
    assert!(err.contains("至少声明"), "{err}");
}

#[test]
fn hitbox_fx_rejects_unknown_trigger_and_missing_profile() {
    let bad_trigger = r#"{
      "schema_version": 1, "id": "bad_trigger",
      "fx_profiles": { "p": { "rumble": { "low": 0.2 } } },
      "hitboxes": [ { "id": "atk", "fx": { "weak": "p" } } ]
    }"#;
    let err = parse(bad_trigger)
        .expect_err("未知触发类型应被拒")
        .to_string();
    assert!(err.contains("hit / block / guard_break / crit"), "{err}");

    let missing_ref = r#"{
      "schema_version": 1, "id": "missing_ref",
      "hitboxes": [ { "id": "atk", "fx": { "hit": "nope" } } ]
    }"#;
    let err = parse(missing_ref)
        .expect_err("引用未声明档应被拒")
        .to_string();
    assert!(err.contains("nope"), "{err}");
}

#[test]
fn fx_profile_ranges_and_tokens_are_validated() {
    let cases = [
        (r#""vfx": { "effect": "", "backend": "cpu" }"#, "effect"),
        (
            r#""vfx": { "effect": "a.ron", "backend": "metal" }"#,
            "backend",
        ),
        (
            r#""vfx": { "effect": "a.ron", "max_active": 0 }"#,
            "max_active",
        ),
        (
            r#""vfx": { "effect": "a.ron", "tint": [1.0, 0.2, 0.0, 3.0] }"#,
            "tint[3]",
        ),
        (
            r#""sfx": { "path": "a.wav", "min_dist": 10.0, "max_dist": 5.0 }"#,
            "max_dist",
        ),
        (r#""camera_shake": { "trauma": 1.5 }"#, "trauma"),
        (r#""camera_shake": { "frequency": 0.0 }"#, "frequency"),
        (r#""rumble": { "low": 0.0, "high": 0.0 }"#, "low 与 high"),
        (
            r#""rumble": { "low": 0.1, "high": 0.1, "duration_ms": 0 }"#,
            "duration_ms",
        ),
    ];
    for (body, needle) in cases {
        let json = format!(
            r#"{{ "schema_version": 1, "id": "bad_fx",
                  "fx_profiles": {{ "p": {{ {body} }} }} }}"#
        );
        let err = match parse(&json) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("body should be rejected: {body}"),
        };
        assert!(
            err.contains(needle),
            "body `{body}` 应报 `{needle}`，实际: {err}"
        );
    }

    // 超过 4 种触发类型。
    let too_many_triggers = r#"{
      "schema_version": 1, "id": "too_many",
      "fx_profiles": { "p": { "rumble": { "low": 0.1 } } },
      "hitboxes": [ { "id": "atk", "fx": { "hit": "p", "crit": "p", "block": "p", "guard_break": "p", "extra": "p" } } ]
    }"#;
    let err = match parse(too_many_triggers) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("超过 4 种触发应被拒"),
    };
    assert!(
        err.contains("触发类型") || err.contains("hitboxes"),
        "{err}"
    );
}
