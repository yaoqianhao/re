//! 动画插值语义的**导入侧**契约（B5）。
//!
//! `InterpolationTest` 是唯一一份把三种插值语义各做一遍的官方样例：9 个片段 =
//! {STEP, LINEAR, CUBICSPLINE} × {Translation, Rotation, Scale}，**每条通道 5 个
//! 关键帧、时间轴完全相同**（0 / 0.5 / 1.0 / 1.5 / 2.0）。时间轴一样是关键：
//! 差异只可能来自插值语义本身，不可能是「重采样抽到了不同时刻」。
//!
//! 三条要钉住的语义：
//!
//! 1. **STEP 必须保持左侧值到下一帧**。样例的 Scale 在前两帧是 1.0 → 0.0，
//!    在 `t = 0.25` 处 STEP 应给 **1.0**、LINEAR 给 **0.5**。同一时刻两个值，
//!    是「有没有真的按 STEP 解释」最干净的判据；
//! 2. **CUBICSPLINE 的切线不能丢**。样例的切线全 0，曲线因此退化成 smoothstep：
//!    在归一化参数 `s = 0.25` 处应给 **0.84375**（`h00(0.25)`），而线性给 0.25。
//!    切线一旦被当普通关键帧丢掉，这个点会精确退回 0.25；
//! 3. **曲线只能在原始区间内部加密**。`AnimKey` 装不下切线，所以导入期把每个
//!    区间再插 3 个点 → 5 帧的片段变成 5 + 4×3 = **17 帧**。少于 17 说明没加密，
//!    多于 17 说明把别的东西也塞进了时间轴。
//!
//! 另外钉住「不该变的没变」：`Box` 没有动画、`InterpolationTest` 的 LINEAR 片段
//! 仍走原来那条路径（帧数 5、值在中点正好是中点）。

use std::path::PathBuf;

use r3e_asset::{import_gltf, AssetEntry};
use r3e_core::anim::AnimClip;

fn sample(model: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(model)
        .join("glTF")
        .join(format!("{model}.gltf"));
    path.is_file().then_some(path)
}

fn load(model: &str) -> Option<AssetEntry> {
    let path = sample(model)?;
    Some(import_gltf(&path).unwrap_or_else(|e| panic!("{model} 导入失败: {e}")))
}

fn clip<'a>(entry: &'a AssetEntry, name: &str) -> &'a AnimClip {
    entry
        .animations
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| {
            let names: Vec<&str> = entry.animations.iter().map(|c| c.name.as_str()).collect();
            panic!("没有片段 {name}，实际：{names:?}")
        })
}

/// 单通道片段的唯一轨道。
fn only_track(clip: &AnimClip) -> &r3e_core::anim::AnimTrack {
    assert_eq!(clip.tracks.len(), 1, "{} 应有 1 条轨道", clip.name);
    &clip.tracks[0]
}

fn approx(a: f32, b: f32, what: &str) {
    assert!((a - b).abs() < 1e-4, "{what}: {a} != {b}");
}

#[test]
fn all_nine_interpolation_clips_are_imported() {
    let Some(entry) = load("InterpolationTest") else {
        eprintln!("跳过：缺 InterpolationTest 样例");
        return;
    };
    let mut names: Vec<&str> = entry.animations.iter().map(|c| c.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec![
            "CubicSpline Rotation",
            "CubicSpline Scale",
            "CubicSpline Translation",
            "Linear Rotation",
            "Linear Scale",
            "Linear Translation",
            "Step Rotation",
            "Step Scale",
            "Step Translation",
        ],
        "9 个片段一个都不能少（少一个说明 sampler 被当成不支持的通道丢了）"
    );
}

#[test]
fn step_holds_the_left_key_instead_of_interpolating() {
    let Some(entry) = load("InterpolationTest") else {
        eprintln!("跳过：缺 InterpolationTest 样例");
        return;
    };

    let step = clip(&entry, "Step Scale");
    let step_track = only_track(step);
    assert!(step_track.step, "Step Scale 的轨道必须标 step");
    assert_eq!(step_track.keys.len(), 5, "STEP 不需要加密，仍是 5 帧");
    // t = 0.25 在第一段（0 → 0.5）内：保持 1.0。
    approx(
        step_track.sample(0.25).expect("可采样").scale.x,
        1.0,
        "STEP 在区间内必须保持左端点",
    );
    // t = 0.75 在第二段（0.5 → 1.0）内：保持第二帧的 0.0。
    approx(
        step_track.sample(0.75).expect("可采样").scale.x,
        0.0,
        "STEP 跨过 0.5 之后取第二帧的值",
    );

    // 同一时刻的 LINEAR：1.0 → 0.0 的中点 0.5。两个值必须不同 ——
    // 若 STEP 也返回 0.5，说明它只是「碰巧没插值」而不是真的按语义走。
    let linear = clip(&entry, "Linear Scale");
    let linear_track = only_track(linear);
    assert!(!linear_track.step, "Linear Scale 不该标 step");
    approx(
        linear_track.sample(0.25).expect("可采样").scale.x,
        0.5,
        "LINEAR 在区间中点应是 0.5",
    );
}

#[test]
fn cubic_spline_keeps_tangents_via_subdivided_keys() {
    let Some(entry) = load("InterpolationTest") else {
        eprintln!("跳过：缺 InterpolationTest 样例");
        return;
    };

    let cubic = clip(&entry, "CubicSpline Scale");
    let track = only_track(cubic);
    assert!(!track.step);
    assert_eq!(
        track.keys.len(),
        17,
        "5 帧 × 4 段 × 3 个内插点 = 17；不等于 17 说明切线被当成普通关键帧丢了"
    );

    // 样例的切线全 0 → 曲线退化成 smoothstep。归一化参数 s = 0.25 处
    // h00 = 2s³ − 3s² + 1 = 0.84375；线性插值只给 0.25。
    let at_quarter = track.sample(0.125).expect("可采样").scale.x;
    approx(
        at_quarter,
        0.84375,
        "CUBICSPLINE 在 s = 0.25 处应是 0.84375",
    );
    assert!(
        (at_quarter - 0.25).abs() > 0.5,
        "与线性插值差得太少（{at_quarter}）—— 曲线没生效"
    );

    // 平移通道同理：y 从 6.8 → 10.8。零切线下的 Hermite 退化成 smoothstep，
    // s = 0.25 处是 `3s² − 2s³ = 0.15625`（注意不是 0.84375 —— 曲线从 p0 起步很慢），
    // 所以 y = 6.8 + 4.0 × 0.15625 = 7.425，而线性只给 7.8。
    let cubic_t = clip(&entry, "CubicSpline Translation");
    let track_t = only_track(cubic_t);
    assert_eq!(track_t.keys.len(), 17);
    approx(
        track_t.sample(0.125).expect("可采样").position.y,
        6.8 + 4.0 * 0.15625,
        "CUBICSPLINE 平移的 y 应按 Hermite 曲线走",
    );
    // 线性版本在同一点只到 7.8。
    let linear_t = clip(&entry, "Linear Translation");
    approx(
        only_track(linear_t)
            .sample(0.125)
            .expect("可采样")
            .position
            .y,
        7.8,
        "LINEAR 平移在 s = 0.25 处应是 7.8",
    );
}

#[test]
fn cubic_spline_rotation_is_renormalized() {
    let Some(entry) = load("InterpolationTest") else {
        eprintln!("跳过：缺 InterpolationTest 样例");
        return;
    };
    let track = only_track(clip(&entry, "CubicSpline Rotation"));
    assert_eq!(track.keys.len(), 17);
    for (i, key) in track.keys.iter().enumerate() {
        let len = key.rotation.length();
        assert!(
            (len - 1.0).abs() < 1e-4,
            "第 {i} 帧四元数长度 {len}：逐分量 Hermite 之后必须归一化"
        );
    }
    // 端点不能被曲线带偏。
    approx(track.keys.first().unwrap().rotation.w.abs(), 1.0, "首帧");
}

#[test]
fn neutral_assets_have_no_step_tracks() {
    let Some(entry) = load("Box") else {
        eprintln!("跳过：缺 Box 样例");
        return;
    };
    for c in &entry.animations {
        for t in &c.tracks {
            assert!(!t.step, "{} 不该出现 step 轨道", c.name);
        }
    }
}
