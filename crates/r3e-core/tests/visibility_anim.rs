//! `KHR_node_visibility` 动画在运行期的落点（B6）。
//!
//! 导入侧只负责把 `/nodes/N/…/visible` 变成 [`VisibilityTrack`]；真正让画面动起来的是
//! `Scene::update_animations` 里的写回，它有两个语义容易漏：
//!
//! 1. **网格物件**：写 `Node::visible`。这条通道之外还有拾取（`pick.rs`）、统计
//!    （`query.rs`）与渲染（`instancing.rs`）三处消费者，翻错方向就等于「东西还在，
//!    但点不到 / 数错 / 照样画」三选一；
//! 2. **灯**：`LightVisibility` 的 `AnimatedVisibility` 节点挂的是灯不是网格。
//!    场景灯没有独立的可见性字段，这里用强度 0 / 基线表达 —— 所以基线必须取
//!    **装配后**的值，否则隐藏再恢复会把灯从夹过的强度跳回资产原值。

use std::sync::Arc;

use r3e_core::anim::VisibilityAnimInstance;
use r3e_core::visibility_anim::{VisibilityKey, VisibilityTrack};
use r3e_core::{LocalLight, ObjectDesc, Scene};

fn track(values: &[(f32, bool)]) -> Arc<VisibilityTrack> {
    Arc::new(VisibilityTrack {
        node_index: 0,
        keys: values
            .iter()
            .map(|(time, visible)| VisibilityKey {
                time: *time,
                visible: *visible,
            })
            .collect(),
    })
}

fn instance(track: Arc<VisibilityTrack>) -> VisibilityAnimInstance {
    VisibilityAnimInstance {
        name: "CubeVisibility/node#0/visible".to_string(),
        track,
        node: None,
        light_key: None,
        light_base: 0.0,
        time: 0.0,
        speed: 1.0,
        looping: true,
        playing: true,
    }
}

#[test]
fn node_flips_visibility_with_step_semantics() {
    let mut scene = Scene::new();
    let id = scene
        .spawn(ObjectDesc {
            name: "AnimatedVisibility".to_string(),
            ..ObjectDesc::default()
        })
        .expect("spawn");

    let mut inst = instance(track(&[(0.0, true), (0.5, false), (1.0, true)]));
    inst.node = Some(id);
    scene.visibility_anims.push(inst);

    // 0.25s 落在 [0, 0.5) 区间内 ⇒ 仍可见（STEP 取左侧值）。
    scene.update_animations(0.25);
    assert!(scene.get(id).expect("节点").visible);
    // 再走 0.25s 到达 0.5 ⇒ 翻成不可见；此刻恰好是边界，必须已经翻。
    scene.update_animations(0.25);
    assert!(
        !scene.get(id).expect("节点").visible,
        "0.5s 是边界，STEP 必须在边界这一刻就翻转"
    );
    // 继续到 1.0 翻回来。
    scene.update_animations(0.5);
    assert!(scene.get(id).expect("节点").visible);

    // 循环回卷：此刻 time = 6.5s，模 1.0s 的时长后落在 0.5 —— 正好是「不可见」那段，
    // 说明回卷走的是实例的 `rem_euclid`，不是把时间钳在末帧。
    scene.update_animations(5.5);
    assert!(
        !scene.get(id).expect("节点").visible,
        "6.5s 回卷到 0.5s，应处于不可见区间"
    );
}

#[test]
fn hidden_light_drops_to_zero_intensity_and_comes_back() {
    let mut scene = Scene::new();
    let key = "LightVisibility@0.000,0.000,0.000#A_Point";
    let base = 25.0;
    scene.upsert_local_light(LocalLight {
        key: key.to_string(),
        intensity: base,
        ..LocalLight::default()
    });
    let mut inst = instance(track(&[(0.0, true), (0.5, false), (1.0, true)]));
    inst.light_key = Some(key.to_string());
    inst.light_base = base;
    scene.visibility_anims.push(inst);

    scene.update_animations(0.5);
    let lit = |s: &Scene| {
        s.lights
            .iter()
            .find(|l| l.key == key)
            .expect("灯")
            .intensity
    };
    assert_eq!(lit(&scene), 0.0, "不可见 = 强度 0");

    scene.update_animations(0.5);
    assert_eq!(lit(&scene), base, "恢复时必须回到基线，不能停在 0");
}

#[test]
fn empty_track_table_does_not_touch_the_scene() {
    // 零迁移：没有可见性轨道时，`update_animations` 一遍都不该改 `visible`。
    let mut scene = Scene::new();
    let id = scene
        .spawn(ObjectDesc {
            name: "Static".to_string(),
            visible: Some(true),
            ..ObjectDesc::default()
        })
        .expect("spawn");
    scene.update_animations(0.5);
    assert!(scene.get(id).expect("节点").visible);
}
