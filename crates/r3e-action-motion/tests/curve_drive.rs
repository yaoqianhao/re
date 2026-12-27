//! P4：`MotionDrive::Curve` 采样、空间变换、取消策略与 JSON 解析契约测试。

mod common;

use common::{cmd, test_spec, FakeWorld};
use glam::Vec3;
use r3e_action_motion::{
    ActionRequest, CancelPolicy, MotionCommand, MotionDrive, MotionEvent, MotionProfile,
    MotionRuntime, MotionSpace, MotionSpec,
};

const DT: f32 = 1.0 / 60.0;

fn approx(a: f32, b: f32, eps: f32) {
    assert!((a - b).abs() <= eps, "expected {b}, got {a} (eps {eps})");
}

fn profile(
    space: MotionSpace,
    duration: f32,
    samples: Vec<(f32, Vec3)>,
    cancel_policy: CancelPolicy,
) -> MotionProfile {
    MotionProfile {
        drive: MotionDrive::Curve {
            space,
            duration,
            samples,
        },
        cancel_policy,
        ..MotionProfile::default()
    }
}

fn spec_with(profile: MotionProfile) -> MotionSpec {
    let mut spec = test_spec();
    spec.actions.insert("dash".to_string(), profile);
    spec
}

fn settle(rt: &mut MotionRuntime, world: &FakeWorld) {
    for _ in 0..5 {
        rt.step(&cmd(DT), world);
    }
    assert!(rt.state().grounded);
}

fn action(id: &str, dir_hint: Vec3, speed_scale: f32, dt: f32) -> MotionCommand {
    MotionCommand {
        action: Some(ActionRequest {
            id: id.to_string(),
            dir_hint,
            speed_scale,
        }),
        dt,
        ..MotionCommand::default()
    }
}

#[test]
fn curve_samples_interpolate_and_finish_at_duration() {
    let world = FakeWorld::new();
    let spec = spec_with(profile(
        MotionSpace::EntityForward,
        0.5,
        vec![
            (0.0, Vec3::ZERO),
            (0.25, Vec3::new(0.0, 0.0, 2.0)),
            (0.5, Vec3::new(0.0, 0.0, 3.0)),
        ],
        CancelPolicy::Freeze,
    ));
    let mut rt = MotionRuntime::new(spec, Vec3::ZERO, 0.0).unwrap();
    settle(&mut rt, &world);

    // 第一个采样段 0→0.25s 位移 2m：0.1s 应为 0.8m。
    let out = rt.step(&action("dash", Vec3::ZERO, 1.0, 0.1), &world);
    approx(out.feet.z, 0.8, 1e-4);
    let act = out.action.as_ref().expect("动作应在进行中");
    assert_eq!(act.id, "dash");
    assert!(!act.finished);
    approx(act.elapsed, 0.1, 1e-4);
    approx(act.duration, 0.5, 1e-6);

    // t=0.1→0.2：+0.8m（不接受新请求，动作持续推进）。
    let out = rt.step(&cmd(0.1), &world);
    approx(out.feet.z, 1.6, 1e-4);

    // t=0.2→0.25 时正好到达中间采样点 2m。
    let out = rt.step(&cmd(0.05), &world);
    approx(out.feet.z, 2.0, 1e-4);

    // t=0.25→0.35：段内非等速（0.25→0.5 仅 1m）按线性插值采样 → +0.4m。
    let out = rt.step(&cmd(0.1), &world);
    approx(out.feet.z, 2.4, 1e-4);

    // t=0.35→0.45：+0.4m。
    let out = rt.step(&cmd(0.1), &world);
    approx(out.feet.z, 2.8, 1e-4);

    // t=0.45→0.5：收尾 0.2m，封顶到 duration，触发 ActionEnd。
    let out = rt.step(&cmd(0.1), &world);
    approx(out.feet.z, 3.0, 1e-4);
    assert!(out.events.contains(&MotionEvent::ActionEnd));
    let act = out.action.as_ref().expect("结束当帧仍带报告");
    assert!(act.finished);
    assert!(!act.cancelled);
    assert!(rt.state().action.is_none());

    // 结束后不再位移。
    let out = rt.step(&cmd(0.1), &world);
    approx(out.feet.z, 3.0, 1e-4);
}

#[test]
fn curve_space_and_speed_scale_transform() {
    let world = FakeWorld::new();
    // 角色朝 90°：前向 = +X。
    let samples = vec![(0.0, Vec3::ZERO), (0.5, Vec3::new(0.0, 0.0, 2.0))];

    let mut rt = MotionRuntime::new(
        spec_with(profile(
            MotionSpace::EntityForward,
            0.5,
            samples.clone(),
            CancelPolicy::Freeze,
        )),
        Vec3::ZERO,
        90.0,
    )
    .unwrap();
    settle(&mut rt, &world);
    rt.step(&action("dash", Vec3::ZERO, 1.0, 0.1), &world);
    for _ in 0..4 {
        rt.step(&cmd(0.1), &world);
    }
    let st = rt.state();
    approx(st.feet.x, 2.0, 1e-4);
    approx(st.feet.z, 0.0, 1e-4);

    // EntityWorld：不随朝向旋转，仍沿 +Z。
    let mut rt = MotionRuntime::new(
        spec_with(profile(
            MotionSpace::EntityWorld,
            0.5,
            samples.clone(),
            CancelPolicy::Freeze,
        )),
        Vec3::ZERO,
        90.0,
    )
    .unwrap();
    settle(&mut rt, &world);
    rt.step(&action("dash", Vec3::ZERO, 1.0, 0.1), &world);
    for _ in 0..4 {
        rt.step(&cmd(0.1), &world);
    }
    let st = rt.state();
    approx(st.feet.x, 0.0, 1e-4);
    approx(st.feet.z, 2.0, 1e-4);

    // RootLocal：与 EntityForward 同按动作朝向变换；speed_scale=0.5 位移减半。
    let mut rt = MotionRuntime::new(
        spec_with(profile(
            MotionSpace::RootLocal,
            0.5,
            samples,
            CancelPolicy::Freeze,
        )),
        Vec3::ZERO,
        90.0,
    )
    .unwrap();
    settle(&mut rt, &world);
    rt.step(&action("dash", Vec3::ZERO, 0.5, 0.1), &world);
    for _ in 0..4 {
        rt.step(&cmd(0.1), &world);
    }
    let st = rt.state();
    approx(st.feet.x, 1.0, 1e-4);
    approx(st.feet.z, 0.0, 1e-4);
}

#[test]
fn curve_cancel_policies_freeze_complete_decay() {
    let world = FakeWorld::new();
    let samples = vec![(0.0, Vec3::ZERO), (1.0, Vec3::new(0.0, 0.0, 4.0))];

    let run = |policy: CancelPolicy| -> (f32, Vec<MotionEvent>) {
        let mut rt = MotionRuntime::new(
            spec_with(profile(
                MotionSpace::EntityForward,
                1.0,
                samples.clone(),
                policy,
            )),
            Vec3::ZERO,
            0.0,
        )
        .unwrap();
        settle(&mut rt, &world);
        // 推进到 t=0.2s：线性曲线 4m/s → 已走 0.8m。
        rt.step(&action("dash", Vec3::ZERO, 1.0, DT), &world);
        for _ in 0..11 {
            rt.step(&cmd(DT), &world);
        }
        approx(rt.state().feet.z, 0.8, 1e-4);
        assert!(rt.state().action.is_some());

        let mut cancel = cmd(DT);
        cancel.cancel_action = true;
        let out = rt.step(&cancel, &world);
        assert!(out.events.contains(&MotionEvent::ActionCancelled));
        let rep = out.action.as_ref().expect("取消当帧回报动作");
        assert!(rep.cancelled);
        assert!(rep.finished);
        assert_eq!(rep.id, "dash");
        assert!(rt.state().action.is_none());
        approx(
            out.feet.z,
            match policy {
                CancelPolicy::Freeze => 0.8,
                CancelPolicy::Complete => 4.0,
                CancelPolicy::Decay => 0.8 + 1.6,
            },
            1e-3,
        );
        let after = out.feet.z;
        // 取消后继续推进不再位移。
        let later = rt.step(&cmd(DT), &world);
        approx(later.feet.z, after, 1e-4);
        assert!(rt.stats().action_cancels >= 1);
        (out.feet.z, out.events)
    };

    let _ = run(CancelPolicy::Freeze);
    let _ = run(CancelPolicy::Complete);
    let _ = run(CancelPolicy::Decay);
}

#[test]
fn curve_json_parse_and_validation() {
    let src = r#"{
        "schema_version": 1,
        "id": "curve_test",
        "character": {"radius": 0.35, "height": 1.8, "slope_limit_deg": 45.0, "step_height": 0.35, "snap_distance": 0.4},
        "actions": {
            "root_dash": {
                "drive": {
                    "kind": "curve",
                    "space": "root_local",
                    "duration": 0.6,
                    "samples": [[0.0, [0.0, 0.0, 0.0]], [0.3, [0.0, 0.0, 1.5]], [0.6, [0.5, 0.0, 2.0]]]
                },
                "cancel_policy": "complete"
            }
        }
    }"#;
    let spec = MotionSpec::from_json_str(src).expect("曲线模板 JSON 应解析成功");
    let prof = spec.actions.get("root_dash").expect("动作应注册");
    assert_eq!(prof.cancel_policy, CancelPolicy::Complete);
    match &prof.drive {
        MotionDrive::Curve {
            space,
            duration,
            samples,
        } => {
            assert_eq!(*space, MotionSpace::RootLocal);
            approx(*duration, 0.6, 1e-6);
            assert_eq!(samples.len(), 3);
            assert_eq!(samples[2].1, Vec3::new(0.5, 0.0, 2.0));
        }
        other => panic!("应为 Curve，实际 {other:?}"),
    }

    // 时间倒退 → 校验拒绝。
    let bad = src.replace(
        "[0.3, [0.0, 0.0, 1.5]], [0.6, [0.5, 0.0, 2.0]]",
        "[0.3, [0.0, 0.0, 1.5]], [0.2, [0.5, 0.0, 2.0]]",
    );
    let err = MotionSpec::from_json_str(&bad).expect_err("时间倒退必须拒绝");
    assert!(err.to_string().contains("samples"), "{err}");

    // duration <= 0 → 校验拒绝。
    let bad = src.replace("\"duration\": 0.6", "\"duration\": 0.0");
    assert!(MotionSpec::from_json_str(&bad).is_err());
}
