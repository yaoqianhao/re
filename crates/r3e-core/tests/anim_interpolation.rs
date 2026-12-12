//! `AnimTrack::sample` 的 STEP 语义（B5）。
//!
//! glTF `sampler.interpolation = "STEP"` 的意思是「保持左侧关键帧的值，直到下一个
//! 关键帧时刻」。它**不是**一个可以忽略的细节：`InterpolationTest` 的 Step 片段
//! 在 1.0 / 0.0 之间来回跳，按线性解释会变成连续缩放 —— 画面差一倍以上。
//!
//! 这里只钉运行时求值，导入侧的切线/加密在 `r3e-asset/tests/gltf_anim_interpolation_import.rs`。
//! 两个边界要一起钉住，否则「整体晚一帧才跳变」这种 bug 肉眼看不出来：
//!
//! * 区间内部（`t` 严格落在两个关键帧之间）→ 左端点；
//! * 关键帧时刻（`t` 正好等于某个 `key.time`）→ **该帧**，不是前一帧。

use glam::{Quat, Vec3};
use r3e_core::anim::{AnimKey, AnimTrack};

fn key(time: f32, x: f32) -> AnimKey {
    AnimKey {
        time,
        position: Vec3::new(x, 0.0, 0.0),
        rotation: Quat::from_rotation_z(x),
        scale: Vec3::splat(1.0 + x),
    }
}

/// 0 → 1 → 2 三帧，每帧间隔 0.5 秒。
fn three_keys(step: bool) -> AnimTrack {
    AnimTrack {
        node_path: "root".into(),
        node_index: 0,
        keys: vec![key(0.0, 0.0), key(0.5, 1.0), key(1.0, 2.0)],
        step,
    }
}

fn approx(a: f32, b: f32, what: &str) {
    assert!((a - b).abs() < 1e-5, "{what}: {a} != {b}");
}

#[test]
fn step_holds_the_left_key_inside_a_span() {
    let track = three_keys(true);
    for (t, want) in [(0.1, 0.0), (0.49, 0.0), (0.6, 1.0), (0.99, 1.0)] {
        let out = track.sample(t).expect("可采样");
        approx(out.position.x, want, &format!("t={t} 的位置"));
        approx(out.scale.x, 1.0 + want, &format!("t={t} 的缩放"));
        // 旋转同样不许插值：从 0 到 1 弧度的中点若被 slerp，角度会落在 ~0.5。
        approx(
            out.rotation.to_euler(glam::EulerRot::XYZ).2,
            want,
            &format!("t={t} 的旋转"),
        );
    }
}

#[test]
fn step_still_lands_exactly_on_its_own_key() {
    // 关键帧时刻必须取**该帧**。若区间判定写成闭区间，`sample(0.5)` 会命中
    // `[0.0, 0.5]` 并返回第 0 帧 —— 整条轨道因此整体晚一帧跳变。
    let track = three_keys(true);
    approx(track.sample(0.5).unwrap().position.x, 1.0, "t=0.5");
    approx(track.sample(1.0).unwrap().position.x, 2.0, "t=1.0");
    approx(track.sample(0.0).unwrap().position.x, 0.0, "t=0.0");
}

#[test]
fn linear_track_is_unaffected_by_the_step_field() {
    // 同一组关键帧、step = false：t=0.25 正好是 0 → 1 的中点。
    let track = three_keys(false);
    approx(track.sample(0.25).unwrap().position.x, 0.5, "线性中点");
    approx(track.sample(0.75).unwrap().position.x, 1.5, "线性中点");
    // 端点钳制与 STEP 轨道一致（循环由调用方按 duration 取模完成）。
    approx(track.sample(-1.0).unwrap().position.x, 0.0, "左钳制");
    approx(track.sample(9.0).unwrap().position.x, 2.0, "右钳制");
}

#[test]
fn step_clamps_at_both_ends_too() {
    let track = three_keys(true);
    approx(track.sample(-1.0).unwrap().position.x, 0.0, "左钳制");
    approx(track.sample(9.0).unwrap().position.x, 2.0, "右钳制");
}

#[test]
fn default_track_is_linear() {
    // 新字段必须在 `Default` 里是 false：否则 FBX / AIR 那条路径的轨道会
    // 突然全部变成跳变，零迁移当场破掉。
    assert!(!AnimTrack::default().step);
    assert!(!three_keys(false).step);
}
