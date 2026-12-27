//! C15：骨骼姿态端口 + 骨骼级接触。

mod common;

use std::cell::{Cell, RefCell};

use common::{cmd, named_channel, test_spec, BoxObj, FakeWorld};
use glam::{Mat4, Vec3};
use r3e_action_motion::{
    BoneContactSpec, MotionCommand, MotionEvent, MotionRuntime, MotionSpec,
    SkeletalContactResponse, SkeletonSpec,
};
use r3e_core::{BonePose, PoseSnapshot, PoseSource, SkeletonPosePort};

struct FakePose {
    snap: RefCell<Option<PoseSnapshot>>,
    calls: Cell<u32>,
}

impl FakePose {
    fn new(snap: PoseSnapshot) -> Self {
        Self {
            snap: RefCell::new(Some(snap)),
            calls: Cell::new(0),
        }
    }
    fn set(&self, snap: Option<PoseSnapshot>) {
        *self.snap.borrow_mut() = snap;
    }
    fn calls(&self) -> u32 {
        self.calls.get()
    }
}

impl SkeletonPosePort for FakePose {
    fn pose_snapshot(&self, actor: &str) -> Option<PoseSnapshot> {
        self.calls.set(self.calls.get() + 1);
        if actor != "hero" {
            return None;
        }
        self.snap.borrow().clone()
    }
}

fn snapshot_with_hand(source: PoseSource, hand_pos: Vec3) -> PoseSnapshot {
    let mut snap = PoseSnapshot::empty("hero", source);
    snap.root_world = Mat4::IDENTITY;
    snap.bones.push(BonePose {
        name: "root/arm_r/hand_r".to_string(),
        short_name: "hand_r".to_string(),
        world: Mat4::from_translation(hand_pos),
        parent: None,
    });
    snap
}

fn spec_with_contacts(response: SkeletalContactResponse, max_correction: f32) -> MotionSpec {
    let mut spec = test_spec();
    spec.skeleton = SkeletonSpec {
        contacts: r3e_action_motion::SkeletalContactSpec {
            enabled: true,
            response,
            max_correction,
            bones: vec![BoneContactSpec {
                bone: "hand_r".to_string(),
                radius: 0.2,
                offset: [0.0; 3],
                weight: 1.0,
                enabled: true,
            }],
        },
    };
    spec
}

fn side_wall() -> BoxObj {
    BoxObj::solid(Vec3::new(1.0, 0.2, -0.5), Vec3::new(2.0, 1.8, 0.5)).with_node(7)
}

#[test]
fn disabled_contacts_do_not_query_pose_port() {
    let mut spec = spec_with_contacts(SkeletalContactResponse::PushRoot, 0.5);
    spec.skeleton.contacts.enabled = false;
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    rt.set_character_identity("hero", Vec::new());
    let world = FakeWorld::default();
    let pose = FakePose::new(snapshot_with_hand(
        PoseSource::SceneNodes,
        Vec3::new(1.2, 1.0, 0.0),
    ));
    let out = rt.step_with_pose(&cmd(1.0 / 60.0), &world, Some(&pose));
    assert_eq!(pose.calls(), 0, "总开关关闭时不得触碰姿态端口");
    assert!(out.skeletal_contacts.is_empty());
    assert_eq!(out.skeletal_correction, Vec3::ZERO);
    assert_eq!(rt.stats().skeletal_contacts, 0);
}

#[test]
fn report_only_emits_enter_once_and_exit_without_moving() {
    let mut spec = spec_with_contacts(SkeletalContactResponse::ReportOnly, 0.5);
    spec.skeleton.contacts.enabled = true;
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    rt.set_character_identity("hero", Vec::new());
    let world = FakeWorld::default().with_boxes([side_wall()]);
    let pose = FakePose::new(snapshot_with_hand(
        PoseSource::SceneNodes,
        Vec3::new(1.2, 1.0, 0.0),
    ));

    let out1 = rt.step_with_pose(&cmd(1.0 / 60.0), &world, Some(&pose));
    assert_eq!(out1.skeletal_contacts.len(), 1);
    let c = &out1.skeletal_contacts[0];
    assert_eq!(c.bone, "hand_r");
    assert_eq!(c.node, 7);
    assert_eq!(c.body, 107);
    assert!(c.penetration > 0.0);
    assert_eq!(out1.skeletal_correction, Vec3::ZERO, "只报告不得推根");
    assert_eq!(out1.feet, Vec3::ZERO, "只报告不改变根位置");
    assert!(out1
        .events
        .iter()
        .any(|e| matches!(e, MotionEvent::BoneContact { bone, node: 7, .. } if bone == "hand_r")));
    assert_eq!(rt.stats().skeletal_contacts, 1);
    assert_eq!(rt.stats().skeletal_corrections, 0);

    // 第二帧同姿态：不重复发进入事件，接触集合仍然存在。
    let out2 = rt.step_with_pose(&cmd(1.0 / 60.0), &world, Some(&pose));
    assert_eq!(out2.skeletal_contacts.len(), 1);
    assert!(!out2
        .events
        .iter()
        .any(|e| matches!(e, MotionEvent::BoneContact { .. })));
    assert_eq!(rt.stats().skeletal_contacts, 1);

    // 骨骼移走：发退出事件并清空接触集合。
    pose.set(Some(snapshot_with_hand(
        PoseSource::SceneNodes,
        Vec3::new(-2.0, 1.0, 0.0),
    )));
    let out3 = rt.step_with_pose(&cmd(1.0 / 60.0), &world, Some(&pose));
    assert!(out3.skeletal_contacts.is_empty());
    assert!(out3.events.iter().any(|e| matches!(
        e,
        MotionEvent::BoneContactEnd { bone, node: 7, .. } if bone == "hand_r"
    )));
}

#[test]
fn push_root_applies_bounded_correction_through_solver() {
    let mut spec = spec_with_contacts(SkeletalContactResponse::PushRoot, 0.1);
    spec.skeleton.contacts.enabled = true;
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    rt.set_character_identity("hero", Vec::new());
    let world = FakeWorld::default().with_boxes([side_wall()]);
    let pose = FakePose::new(snapshot_with_hand(
        PoseSource::SceneNodes,
        Vec3::new(1.2, 1.0, 0.0),
    ));
    let out = rt.step_with_pose(&cmd(1.0 / 60.0), &world, Some(&pose));
    assert_eq!(out.skeletal_contacts.len(), 1);
    let corr = out.skeletal_correction;
    assert!(corr.x < 0.0, "墙面在 +X，探针根修正应向 -X：{corr:?}");
    assert!(
        (corr.length() - 0.1).abs() < 1e-4,
        "推根修正应被 max_correction 夹紧：{corr:?}"
    );
    assert!(
        out.feet.x < -0.05,
        "修正应经运动学求解落到脚底：feet={:?}",
        out.feet
    );
    assert_eq!(rt.stats().skeletal_corrections, 1);
    assert!((rt.state().skeletal_correction.x - corr.x).abs() < 1e-5);
}

#[test]
fn missing_bone_is_counted_and_never_panics() {
    let mut spec = spec_with_contacts(SkeletalContactResponse::PushRoot, 0.5);
    spec.skeleton.contacts.enabled = true;
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    rt.set_character_identity("hero", Vec::new());
    let world = FakeWorld::default().with_boxes([side_wall()]);
    // 快照存在但没有 hand_r。
    let pose = FakePose::new(PoseSnapshot::empty("hero", PoseSource::SceneNodes));
    let out = rt.step_with_pose(&cmd(1.0 / 60.0), &world, Some(&pose));
    assert!(out.skeletal_contacts.is_empty());
    assert_eq!(out.skeletal_correction, Vec3::ZERO);
    assert_eq!(rt.stats().skeletal_missing_bones, 1);
    assert_eq!(pose.calls(), 1);
}

#[test]
fn physics_backed_pose_reports_contacts_but_skips_root_push() {
    let mut spec = spec_with_contacts(SkeletalContactResponse::PushRoot, 0.5);
    spec.skeleton.contacts.enabled = true;
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    rt.set_character_identity("hero", Vec::new());
    let world = FakeWorld::default().with_boxes([side_wall()]);
    let pose = FakePose::new(snapshot_with_hand(
        PoseSource::Physics,
        Vec3::new(1.2, 1.0, 0.0),
    ));
    let out = rt.step_with_pose(&cmd(1.0 / 60.0), &world, Some(&pose));
    assert_eq!(out.skeletal_contacts.len(), 1, "物理姿态仍上报接触");
    assert_eq!(out.skeletal_correction, Vec3::ZERO, "物理姿态不推根");
    assert_eq!(out.feet, Vec3::ZERO);
    assert_eq!(rt.stats().skeletal_physics_skips, 1);
    assert_eq!(rt.stats().skeletal_corrections, 0);
}

#[test]
fn bone_contacts_respect_channel_filter() {
    let mut spec = spec_with_contacts(SkeletalContactResponse::ReportOnly, 0.5);
    spec.skeleton.contacts.enabled = true;
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    rt.set_character_identity("hero", Vec::new());
    let wall =
        BoxObj::channel(Vec3::new(1.0, 0.2, -0.5), Vec3::new(2.0, 1.8, 0.5), "blue").with_node(8);
    let world = FakeWorld::default().with_boxes([wall]);
    let pose = FakePose::new(snapshot_with_hand(
        PoseSource::SceneNodes,
        Vec3::new(1.2, 1.0, 0.0),
    ));
    // 默认频道（default）与 blue 无交集 → 不接触。
    let out = rt.step_with_pose(&cmd(1.0 / 60.0), &world, Some(&pose));
    assert!(out.skeletal_contacts.is_empty());
    // 切到 blue 频道 → 同频道接触。
    let blue_cmd = MotionCommand {
        channels: Some(named_channel("blue")),
        ..cmd(1.0 / 60.0)
    };
    let out = rt.step_with_pose(&blue_cmd, &world, Some(&pose));
    assert_eq!(out.skeletal_contacts.len(), 1);
    assert_eq!(out.skeletal_contacts[0].node, 8);
}

#[test]
fn json_parses_skeleton_contacts_and_defaults_disabled() {
    let base = r#"{
      "schema_version": 1,
      "id": "skel",
      "character": { "radius": 0.4, "height": 1.8 }
    }"#;
    let spec = MotionSpec::from_json_str(base).unwrap();
    assert!(!spec.skeleton.contacts.enabled);
    assert!(spec.skeleton.contacts.bones.is_empty());

    let with_contacts = r#"{
      "schema_version": 1,
      "id": "skel",
      "character": { "radius": 0.4, "height": 1.8 },
      "skeleton": {
        "contacts": {
          "enabled": true,
          "response": "push_root",
          "max_correction": 0.15,
          "bones": [
            { "bone": "hand_r", "radius": 0.08, "offset": [0.0, 0.02, 0.0], "weight": 0.5 }
          ]
        }
      }
    }"#;
    let spec = MotionSpec::from_json_str(with_contacts).unwrap();
    let c = &spec.skeleton.contacts;
    assert!(c.enabled);
    assert_eq!(c.response, SkeletalContactResponse::PushRoot);
    assert!((c.max_correction - 0.15).abs() < 1e-6);
    assert_eq!(c.bones.len(), 1);
    assert_eq!(c.bones[0].bone, "hand_r");
    assert!((c.bones[0].radius - 0.08).abs() < 1e-6);
    assert_eq!(c.bones[0].offset, [0.0, 0.02, 0.0]);
    assert!((c.bones[0].weight - 0.5).abs() < 1e-6);
}

#[test]
fn invalid_skeleton_contact_config_is_rejected() {
    let cases = [
        (
            r#""skeleton": { "contacts": { "enabled": true, "bones": [] } }"#,
            "enabled without bones",
        ),
        (
            r#""skeleton": { "contacts": { "enabled": true, "bones": [ { "bone": "", "radius": 0.1 } ] } }"#,
            "empty bone name",
        ),
        (
            r#""skeleton": { "contacts": { "enabled": true, "bones": [ { "bone": "hand", "radius": 0.0 } ] } }"#,
            "zero radius",
        ),
        (
            r#""skeleton": { "contacts": { "enabled": true, "bones": [ { "bone": "hand", "radius": 0.1, "weight": 1.5 } ] } }"#,
            "weight out of range",
        ),
        (
            r#""skeleton": { "contacts": { "enabled": true, "max_correction": -0.1, "bones": [ { "bone": "hand", "radius": 0.1 } ] } }"#,
            "negative max_correction",
        ),
        (
            r#""skeleton": { "contacts": { "enabled": true, "bones": [ { "bone": "hand", "radius": 0.1, "extra": 1 } ] } }"#,
            "unknown field",
        ),
    ];
    for (fragment, label) in cases {
        let src = format!(
            r#"{{ "schema_version": 1, "id": "bad", "character": {{ "radius": 0.4, "height": 1.8 }}, {fragment} }}"#
        );
        assert!(
            MotionSpec::from_json_str(&src).is_err(),
            "应拒绝非法配置：{label}"
        );
    }
}
