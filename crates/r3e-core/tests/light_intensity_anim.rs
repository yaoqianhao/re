//! 灯强度动画在运行期的落点（`KHR_animation_pointer` → `lights/*/intensity`）。
//!
//! 这里守的是三条语义，都是「看得出画面不对但很难定位」的那类：
//!
//! 1. **标量曲线真的写进灯的 `intensity`**，单位与静态值同源（方向光 lux、局部光 candela）；
//! 2. **一条轨道驱动多盏灯**：一个灯定义可以被多个节点引用，场景里因此有多盏灯共享
//!    同一份关键帧 —— 漏掉一个就是「三盏灯只有一盏在闪」；
//! 3. **与可见性正确组合**：两条通道作用于同一盏灯时，结果是「可见 → 本帧曲线的值」，
//!    而**不是**「可见 → 装配时的静态基线」。用后者的话，每闪一次就把强度跳回原值，
//!    曲线等于被打断。
//!
//! 第 3 条是顺序问题：强度先算、可见性再乘，顺序反了就只能读到上一帧的值。

use std::sync::Arc;

use r3e_core::anim::{IntensityAnimInstance, VisibilityAnimInstance};
use r3e_core::intensity_anim::{IntensityKey, IntensityTrack};
use r3e_core::visibility_anim::{VisibilityKey, VisibilityTrack};
use r3e_core::{LocalLight, Scene};

const KEY_A: &str = "Lamp@0.000,0.000,0.000#A_Point";
const KEY_B: &str = "Lamp@0.000,0.000,0.000#B_Point";

fn intensity_track(values: &[(f32, f32)], step: bool) -> Arc<IntensityTrack> {
    Arc::new(IntensityTrack {
        light_index: 0,
        step,
        keys: values
            .iter()
            .map(|(time, intensity)| IntensityKey {
                time: *time,
                intensity: *intensity,
            })
            .collect(),
    })
}

fn instance(track: Arc<IntensityTrack>, keys: &[&str]) -> IntensityAnimInstance {
    IntensityAnimInstance {
        name: "Lamp/lights#0/intensity".to_string(),
        track,
        light_keys: keys.iter().map(|k| k.to_string()).collect(),
        time: 0.0,
        speed: 1.0,
        looping: true,
        playing: true,
    }
}

fn scene_with_two_lamps(base: f32) -> Scene {
    let mut scene = Scene::new();
    for key in [KEY_A, KEY_B] {
        scene.upsert_local_light(LocalLight {
            key: key.to_string(),
            intensity: base,
            ..LocalLight::default()
        });
    }
    scene
}

fn intensity_of(scene: &Scene, key: &str) -> f32 {
    scene
        .lights
        .iter()
        .find(|l| l.key == key)
        .expect("灯应在场景里")
        .intensity
}

#[test]
fn one_track_drives_every_lamp_that_shares_the_definition() {
    let mut scene = scene_with_two_lamps(1.0);
    scene.intensity_anims.push(instance(
        intensity_track(&[(0.0, 1.0), (1.0, 5.0)], false),
        &[KEY_A, KEY_B],
    ));

    scene.update_animations(0.5);
    // 线性：0.5s 处应为 3.0（不是端点值）
    for key in [KEY_A, KEY_B] {
        assert!(
            (intensity_of(&scene, key) - 3.0).abs() < 1e-5,
            "{key} 应被曲线驱动到 3.0，实际 {}",
            intensity_of(&scene, key)
        );
    }
}

#[test]
fn step_track_holds_until_the_next_key() {
    let mut scene = scene_with_two_lamps(1.0);
    let mut inst = instance(intensity_track(&[(0.0, 2.0), (0.5, 9.0)], true), &[KEY_A]);
    // 关掉循环：时长就是 0.5s，循环会让 0.5s 回卷到 0（那是 `advance` 的语义，
    // 不是采样语义）。这条判据要钉的是「边界这一刻已经跳」，所以别让回卷掺进来。
    inst.looping = false;
    scene.intensity_anims.push(inst);
    scene.update_animations(0.25);
    assert_eq!(intensity_of(&scene, KEY_A), 2.0, "STEP 应保持左侧值");
    scene.update_animations(0.25);
    assert_eq!(
        intensity_of(&scene, KEY_A),
        9.0,
        "0.5s 是边界，应已跳到新值"
    );
    // 未被这条轨道引用的灯不能被动到
    assert_eq!(intensity_of(&scene, KEY_B), 1.0, "另一盏灯不该被顺带改掉");
}

/// 强度曲线 + 可见性：可见时用**曲线值**，不可见时 0。
///
/// 这条是顺序判据 —— 若可见性先算，它读到的就是上一帧的曲线值（首帧甚至读到
/// 静态基线），闪烁一次就把曲线打断。
#[test]
fn visibility_multiplies_the_curve_not_the_static_baseline() {
    let mut scene = scene_with_two_lamps(25.0);
    scene.intensity_anims.push(instance(
        intensity_track(&[(0.0, 0.0), (1.0, 4.0)], false),
        &[KEY_A],
    ));
    let mut vis = VisibilityAnimInstance {
        name: "Lamp/node#0/visible".to_string(),
        track: Arc::new(VisibilityTrack {
            node_index: 0,
            keys: vec![
                VisibilityKey {
                    time: 0.0,
                    visible: true,
                },
                VisibilityKey {
                    time: 0.4,
                    visible: false,
                },
                VisibilityKey {
                    time: 0.8,
                    visible: true,
                },
            ],
        }),
        node: None,
        light_key: Some(KEY_A.to_string()),
        light_base: 25.0,
        time: 0.0,
        speed: 1.0,
        looping: true,
        playing: true,
    };
    vis.light_key = Some(KEY_A.to_string());
    scene.visibility_anims.push(vis);

    // 0.2s：可见，曲线 = 0.8（0 → 4 的 20%）
    scene.update_animations(0.2);
    let lit = intensity_of(&scene, KEY_A);
    assert!(
        (lit - 0.8).abs() < 1e-5,
        "可见时应取曲线值 0.8，实际 {lit}（读到 25 说明用的是静态基线）"
    );
    // 0.3s 后到 0.5s：不可见 → 0（曲线此刻是 2.0，但不可见要压成 0）
    scene.update_animations(0.3);
    assert_eq!(intensity_of(&scene, KEY_A), 0.0, "不可见 = 0");
    // 再 0.4s 到 0.9s：可见 → 曲线值 3.6，而**不是** 25.0
    scene.update_animations(0.4);
    let lit = intensity_of(&scene, KEY_A);
    assert!(
        (lit - 3.6).abs() < 1e-5,
        "恢复可见后必须回到曲线 3.6，实际 {lit}（读到 25 就是被打断回基线了）"
    );
}

#[test]
fn no_intensity_track_leaves_the_lamps_untouched() {
    // 零迁移：没有强度轨道时，`update_animations` 不该改任何灯的强度。
    let mut scene = scene_with_two_lamps(7.0);
    scene.update_animations(0.5);
    assert_eq!(intensity_of(&scene, KEY_A), 7.0);
    assert_eq!(intensity_of(&scene, KEY_B), 7.0);
}
