//! `MorphChannel` 采样判据（方案 §6.1 的 5 条，P1）。
//!
//! 期望值全部按 glTF §3.11 的语义写死（与方案 §7.4 C-1 的表逐值对应），**不是**从
//! 实现反推：线性 / STEP 的期望值手算即可，Cubic 的 0.575 / 0.8 来自 Hermite 解析解
//! （`h00·p0 + h10·Δt·m0 + h01·p1 + h11·Δt·m1`，Δt 逐段取真实跨度）。
//!
//! 判别力：线性实现会在 `t=0.1` 给 0.5、`t=0.6` 给 0.5；「按均匀 Δt 假设」的实现把
//! 第二段当成 0.5~1.0，`t=0.6` 取 s=0.2 得 0.992。

use r3e_core::{MorphChannel, MorphClip, MorphInterp, NO_NODE};

/// 非均匀时间轴：Δt = 0.2 / 0.8。
fn times() -> Vec<f32> {
    vec![0.0, 0.2, 1.0]
}

fn linear_channel() -> MorphChannel {
    MorphChannel {
        node: 3,
        mesh: 0,
        times: times(),
        values: vec![vec![0.0, 1.0, 3.0], vec![1.0, 0.0, 1.0]],
        in_tangents: Vec::new(),
        out_tangents: Vec::new(),
        interp: MorphInterp::Linear,
    }
}

/// 线性：端点钳制 + 非均匀 Δt 下的分段线性。
#[test]
fn linear_samples_nonuniform_keys() {
    let channel = linear_channel();
    assert_eq!(channel.target_count(), 2);
    assert_eq!(channel.key_count(), 3);

    let samples: [(f32, f32, f32); 5] = [
        (-1.0, 0.0, 1.0), // 首键前：钳到首值
        (0.1, 0.5, 0.5),  // 第 1 段 s=0.5
        (0.2, 1.0, 0.0),  // 中间键
        (0.6, 2.0, 0.5),  // 第 2 段 s=0.5：1 + (3-1)×0.5 = 2
        (5.0, 3.0, 1.0),  // 末键后：钳到末值
    ];
    for (time, want0, want1) in samples {
        let got = channel.sample(time).expect("通道可采样");
        assert!(
            (got[0] - want0).abs() < 1e-6 && (got[1] - want1).abs() < 1e-6,
            "t={time} 期望 ({want0}, {want1}) 实得 ({}, {})",
            got[0],
            got[1]
        );
    }
}

/// STEP：区间内恒取前值（左闭右开），末键非 0/1 用来分辨「钳制」与「归零」。
#[test]
fn step_holds_previous_value() {
    let mut channel = linear_channel();
    channel.interp = MorphInterp::Step;
    channel.values = vec![vec![0.0, 1.0, 0.25], vec![1.0, 0.0, 0.75]];

    let samples: [(f32, f32, f32); 7] = [
        (0.0, 0.0, 1.0),
        (0.1, 0.0, 1.0),
        (0.1999, 0.0, 1.0),
        (0.2, 1.0, 0.0),
        (0.9999, 1.0, 0.0),
        (1.0, 0.25, 0.75),
        (5.0, 0.25, 0.75),
    ];
    for (time, want0, want1) in samples {
        let got = channel.sample(time).expect("通道可采样");
        assert!(
            (got[0] - want0).abs() < 1e-6 && (got[1] - want1).abs() < 1e-6,
            "t={time} 期望 ({want0}, {want1}) 实得 ({}, {})",
            got[0],
            got[1]
        );
    }
}

/// CUBICSPLINE：逐段精确 Hermite，切线非零且非对称（方案 §7.4 C-1 的数值）。
#[test]
fn cubic_matches_hermite_with_nonuniform_keys() {
    let channel = MorphChannel {
        node: 0,
        mesh: 0,
        times: times(),
        values: vec![vec![0.0, 1.0, 0.0], vec![1.0, 0.0, 1.0]],
        in_tangents: vec![vec![0.0, -1.0, -2.0], vec![0.0, 0.0, 0.0]],
        out_tangents: vec![vec![2.0, 1.0, 0.0], vec![0.0, 0.0, 0.0]],
        interp: MorphInterp::Cubic,
    };
    assert!(channel.is_consistent());

    let samples: [(f32, f32, f32); 5] = [
        (0.0, 0.0, 1.0),
        (0.1, 0.575, 0.5),
        (0.2, 1.0, 0.0),
        (0.6, 0.8, 0.5),
        (1.0, 0.0, 1.0),
    ];
    for (time, want0, want1) in samples {
        let got = channel.sample(time).expect("通道可采样");
        assert!(
            (got[0] - want0).abs() < 1e-6 && (got[1] - want1).abs() < 1e-6,
            "t={time} 期望 ({want0}, {want1}) 实得 ({}, {})",
            got[0],
            got[1]
        );
    }
}

/// 缺切线的 Cubic 是非法通道：整条跳过，不按线性糊过去（方案 §4.1 不变量）。
#[test]
fn cubic_without_tangents_is_skipped() {
    let channel = MorphChannel {
        interp: MorphInterp::Cubic,
        ..linear_channel()
    };
    assert!(!channel.is_consistent(), "缺切线必须判非法");
    assert!(
        channel.sample(0.1).is_none(),
        "非法通道必须返回 None，而不是给一组线性值"
    );

    // 行长度与时间轴不一致同理（旧 `MorphTrack::sample` 的口径）。
    let mut broken = linear_channel();
    broken.values[1] = vec![1.0, 0.0];
    assert!(broken.sample(0.1).is_none());
}

/// 片段级聚合：`sample_all` 逐通道展开成 `(mesh, target, weight)`，空片段零输出。
#[test]
fn clip_aggregates_channels_and_reports_counts() {
    let clip = MorphClip {
        name: "mix".to_string(),
        duration: 1.0,
        channels: vec![
            linear_channel(),
            MorphChannel {
                node: NO_NODE,
                mesh: 1,
                times: vec![0.0, 1.0],
                values: vec![vec![0.5, 0.5]],
                in_tangents: Vec::new(),
                out_tangents: Vec::new(),
                interp: MorphInterp::Linear,
            },
        ],
    };
    assert!(!clip.is_empty());
    assert_eq!(clip.track_count(), 3, "2 个目标 + 1 个目标");
    // 第一条通道：3 键 × 2 目标 = 6；第二条：2 键 × 1 目标 = 2。
    assert_eq!(clip.key_count(), 8, "Σ 时间轴长度 × 目标数");
    assert_eq!(clip.target_count(), 2, "覆盖的最大目标数");

    let sampled = clip.sample_all(0.6);
    assert_eq!(sampled.len(), 3);
    assert_eq!(sampled[0].0, 0, "第一条通道的 mesh");
    assert_eq!(sampled[0].1, 0, "target 0");
    assert!((sampled[0].2 - 2.0).abs() < 1e-6, "{sampled:?}");
    assert_eq!(sampled[1].1, 1, "target 1");
    assert!((sampled[1].2 - 0.5).abs() < 1e-6, "{sampled:?}");
    assert_eq!(sampled[2].0, 1, "第二条通道的 mesh");
    assert!((sampled[2].2 - 0.5).abs() < 1e-6, "{sampled:?}");

    let empty = MorphClip::default();
    assert!(empty.is_empty());
    assert!(empty.sample_all(0.0).is_empty());
    assert_eq!(empty.track_count(), 0);
    assert_eq!(empty.key_count(), 0);
}
