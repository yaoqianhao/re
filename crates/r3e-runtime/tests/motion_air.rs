//! P4 契约 §7.4：AIR `motions[]` / `notifies[]` → 模板动作与 notify cue 映射测试。

use glam::Vec3;
use r3e_action_motion::{
    CancelPolicy, CueKind, MotionDrive, MotionRuntime, MotionSpace, MotionSpec,
};
use r3e_asset::{AnimMotionClip, AnimMotionSample, AnimNotifyClip};
use r3e_runtime::motion_air::{
    apply_air_extensions, apply_air_motions, apply_air_notifies, cancel_policy_from_air,
    cue_from_air, curve_from_air, notify_key_from_air, profile_from_air, space_from_air,
};

fn motion(clip: &str, space: &str) -> AnimMotionClip {
    AnimMotionClip {
        clip: clip.to_string(),
        space: space.to_string(),
        unit: "meter".to_string(),
        duration: 0.5,
        total: Some(2.0),
        max_speed: Some(4.0),
        loop_safe: false,
        cancel_policy: Some("complete".to_string()),
        samples: vec![
            AnimMotionSample {
                t: 0.0,
                d: [0.0, 0.0, 0.0],
            },
            AnimMotionSample {
                t: 0.25,
                d: [0.0, 0.0, 1.0],
            },
            AnimMotionSample {
                t: 0.5,
                d: [0.0, 0.0, 2.0],
            },
        ],
    }
}

fn notify(clip: &str, name: &str, payload: Option<&str>) -> AnimNotifyClip {
    AnimNotifyClip {
        clip: clip.to_string(),
        time: 0.4,
        name: name.to_string(),
        payload: payload.map(str::to_string),
    }
}

#[test]
fn air_motion_maps_to_curve_action() {
    let m = motion("Sprint_Start", "entity_forward");
    let drive = curve_from_air(&m).expect("合法 motion 应可映射");
    match &drive {
        MotionDrive::Curve {
            space,
            duration,
            samples,
        } => {
            assert_eq!(*space, MotionSpace::EntityForward);
            assert!((*duration - 0.5).abs() < 1e-6);
            assert_eq!(samples.len(), 3);
            assert_eq!(samples[1], (0.25, Vec3::new(0.0, 0.0, 1.0)));
        }
        other => panic!("应为 Curve，实际 {other:?}"),
    }
    let profile = profile_from_air(&m).unwrap();
    assert_eq!(profile.cancel_policy, CancelPolicy::Complete);
    assert_eq!(profile.drive, drive);

    // clip 作为 action id，写入后模板可校验、运行时可绑定。
    let mut spec = MotionSpec::default();
    assert_eq!(
        apply_air_motions(&mut spec, std::slice::from_ref(&m)).unwrap(),
        1
    );
    assert!(spec.actions.contains_key("Sprint_Start"));
    spec.validate().expect("映射后的模板应通过校验");
    let rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).expect("应能构造运行时");
    assert_eq!(rt.state().feet, Vec3::ZERO);
}

#[test]
fn air_motion_space_and_cancel_policy_mapping() {
    assert_eq!(
        space_from_air("entity_forward").unwrap(),
        MotionSpace::EntityForward
    );
    assert_eq!(
        space_from_air("entity_world").unwrap(),
        MotionSpace::EntityWorld
    );
    assert_eq!(
        space_from_air("root_local").unwrap(),
        MotionSpace::RootLocal
    );
    assert!(space_from_air("bone_local").is_err());

    assert_eq!(cancel_policy_from_air(None).unwrap(), CancelPolicy::Freeze);
    assert_eq!(
        cancel_policy_from_air(Some("")).unwrap(),
        CancelPolicy::Freeze
    );
    assert_eq!(
        cancel_policy_from_air(Some("complete")).unwrap(),
        CancelPolicy::Complete
    );
    assert_eq!(
        cancel_policy_from_air(Some("decay")).unwrap(),
        CancelPolicy::Decay
    );
    assert!(cancel_policy_from_air(Some("slide")).is_err());

    for (space, expect) in [
        ("entity_forward", MotionSpace::EntityForward),
        ("entity_world", MotionSpace::EntityWorld),
        ("root_local", MotionSpace::RootLocal),
    ] {
        let mut m = motion("A", space);
        m.cancel_policy = None;
        let p = profile_from_air(&m).unwrap();
        assert_eq!(p.cancel_policy, CancelPolicy::Freeze);
        match p.drive {
            MotionDrive::Curve { space: s, .. } => assert_eq!(s, expect),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn air_motion_rejects_invalid_metadata() {
    let mut bad = motion("A", "entity_forward");
    bad.unit = "centimeter".to_string();
    assert!(curve_from_air(&bad).unwrap_err().contains("meter"));

    let mut bad = motion("A", "bone_local");
    assert!(curve_from_air(&bad).unwrap_err().contains("space"));
    bad.space = "entity_forward".to_string();

    let mut bad_dur = bad.clone();
    bad_dur.duration = 0.0;
    assert!(curve_from_air(&bad_dur).is_err());

    let mut bad_samples = bad.clone();
    bad_samples.samples.truncate(1);
    assert!(curve_from_air(&bad_samples).is_err());

    let mut bad_order = bad.clone();
    bad_order.samples[1].t = 0.5;
    bad_order.samples[2].t = 0.25;
    assert!(curve_from_air(&bad_order).unwrap_err().contains("递增"));

    let mut bad_range = bad.clone();
    bad_range.samples[2].t = 0.9;
    assert!(curve_from_air(&bad_range).unwrap_err().contains("越界"));

    let mut bad_nan = bad;
    bad_nan.samples[1].d = [f32::NAN, 0.0, 0.0];
    assert!(curve_from_air(&bad_nan).unwrap_err().contains("NaN"));

    // 原子：一组里有一条非法时，模板不被部分写入。
    let mut spec = MotionSpec::default();
    let mut good = motion("Good", "entity_world");
    good.cancel_policy = None;
    let bad = motion("Bad", "bone_local");
    assert!(apply_air_motions(&mut spec, &[good, bad]).is_err());
    assert!(spec.actions.is_empty());
}

#[test]
fn air_notify_maps_to_notify_cues() {
    // 无载荷：纯事件标记（Accel，零向量，瞬发）。
    let plain = notify("Attack", "hit_window", None);
    assert_eq!(
        notify_key_from_air(&plain).unwrap().as_str(),
        "Attack|hit_window"
    );
    let cue = cue_from_air(&plain).unwrap();
    assert_eq!(cue.id, "hit_window");
    assert_eq!(cue.kind, CueKind::Accel);
    assert_eq!(cue.duration, 0.0);
    assert_eq!(cue.scale, 1.0);
    assert!(!cue.use_strength && !cue.use_mass);

    // payload.vector → AddDisplacement；白名单 scale/duration/vector 生效，未知键忽略。
    let vec_notify = notify(
        "Attack",
        "lunge",
        Some(r#"{"vector":[0.0,0.0,2.0],"scale":0.5,"duration":0.2,"unknown":1}"#),
    );
    let cue = cue_from_air(&vec_notify).unwrap();
    assert_eq!(cue.kind, CueKind::AddDisplacement);
    assert_eq!(cue.vector, Vec3::new(0.0, 0.0, 2.0));
    assert!((cue.scale - 0.5).abs() < 1e-6);
    assert!((cue.duration - 0.2).abs() < 1e-6);

    // payload.angular 优先 → AddRotation。
    let rot_notify = notify(
        "Attack",
        "turn",
        Some(r#"{"vector":[1.0,0.0,0.0],"angular":[0.0,1.5,0.0]}"#),
    );
    let cue = cue_from_air(&rot_notify).unwrap();
    assert_eq!(cue.kind, CueKind::AddRotation);
    assert_eq!(cue.angular, Vec3::new(0.0, 1.5, 0.0));

    // 模板写入：同键多条追加。
    let mut spec = MotionSpec::default();
    let extra = notify("Attack", "hit_window", Some(r#"{"scale":2.0}"#));
    assert_eq!(
        apply_air_notifies(&mut spec, &[plain.clone(), extra, vec_notify.clone()]).unwrap(),
        3
    );
    let key = r3e_action_motion::NotifyKey::new("Attack", "hit_window");
    assert_eq!(spec.notify_cues[&key].len(), 2);
    assert_eq!(spec.notify_cues[&key][1].scale, 2.0);
    let key2 = r3e_action_motion::NotifyKey::new("Attack", "lunge");
    assert_eq!(spec.notify_cues[&key2].len(), 1);

    // 载荷非法：整批拒绝，模板不变。
    let bad = notify("Attack", "bad", Some(r#"{"vector":[1,2]}"#));
    let mut spec2 = MotionSpec::default();
    assert!(apply_air_notifies(&mut spec2, &[plain, bad]).is_err());
    assert!(spec2.notify_cues.is_empty());
    assert!(cue_from_air(&notify("A", "b", Some("not json"))).is_err());
    assert!(cue_from_air(&notify("A", "b", Some(r#"{"scale":99}"#))).is_err());
    assert!(cue_from_air(&notify("", "b", None)).is_err());
    assert!(notify_key_from_air(&notify("A", "", None)).is_err());
}

#[test]
fn air_extensions_apply_atomically() {
    let mut spec = MotionSpec::default();
    let report = apply_air_extensions(
        &mut spec,
        &[
            motion("Dash", "root_local"),
            motion("Jump_Root", "entity_world"),
        ],
        &[
            notify("Dash", "start", None),
            notify("Dash", "end", Some(r#"{"vector":[0.0,1.0,0.0]}"#)),
        ],
    )
    .expect("合法组合应映射成功");
    assert_eq!(report.actions, 2);
    assert_eq!(report.notify_cues, 2);
    assert!(spec.actions.contains_key("Dash"));
    assert!(spec.actions.contains_key("Jump_Root"));
    assert_eq!(spec.notify_cues.len(), 2);
    spec.validate().expect("映射后模板应通过校验");

    // 任一非法 → 全量不写入。
    let mut untouched = MotionSpec::default();
    assert!(apply_air_extensions(
        &mut untouched,
        &[motion("Dash", "entity_world")],
        &[notify("Dash", "bad", Some(r#"{"angular":"oops"}"#))],
    )
    .is_err());
    assert!(untouched.actions.is_empty());
    assert!(untouched.notify_cues.is_empty());
}
