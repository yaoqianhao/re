//! M2 F02 判据⑥：帧内事件快照是**只读视图**，不进 `state_hash`、读取不消费、不跨帧累积。
//!
//! 为什么这条必须落在 `r3e-doc`：`state_hash` 在 doc 层组装，core 的集成测试看不见它；
//! 而「快照会不会污染文档状态」恰恰只能从哈希侧证伪。
//!
//! 口径来源：`docs/未完成/M2_F_PLAN.md` §5 判据⑥ / ⑦（任务书合并为⑥）——快照是每帧求值
//! 产物，与 `animations` 播放进度同性质（见 `r3e-doc/src/state_hash.rs` 的混入表：
//! `animations` 不进哈希）。进哈希等于把「这一帧跑没跑」写成文档状态，回放与 undo 都会漂。

use std::sync::Arc;

use r3e_core::{AnimClip, AnimEventDecl, AnimInstance, Scene};
use r3e_doc::scene_hash;

/// 带事件声明、不带轨道的动画实例（姿态写回是空操作，哈希差异只可能来自快照本身）。
fn scene_with_events() -> Scene {
    let clip = Arc::new(AnimClip {
        name: "idle".to_string(),
        duration: 2.0,
        tracks: Vec::new(),
    });
    let mut instance = AnimInstance::new("hero/idle", clip);
    instance.events = vec![
        AnimEventDecl {
            clip: None,
            frame: 6,
            name: "footstep".to_string(),
            payload: Some("sfx/step.wav".to_string()),
            mode: None,
        },
        AnimEventDecl {
            clip: None,
            frame: 15,
            name: "breath".to_string(),
            payload: None,
            mode: None,
        },
    ];
    let mut scene = Scene::new();
    scene.add_anim_instance(instance);
    scene
}

/// 判据⑥：跑帧把快照填满之后，`state_hash` 与跑帧前**逐位相等**。
///
/// 若把队列混进哈希，这条立刻变红——所以它同时守「快照不进哈希」与「哈希口径没被顺手改」。
#[test]
fn firing_events_does_not_change_state_hash() {
    let mut scene = scene_with_events();
    let before = scene_hash(&scene);

    let mut fired_total = 0usize;
    for _ in 0..60 {
        scene.update_animations(1.0 / 30.0); // 2.0s：两条事件都会响
        fired_total += scene.anim_events().len();
    }

    assert!(
        fired_total >= 2,
        "跑完必须真有事件被触发过，否则这条守卫是空转（实际 {fired_total} 条）"
    );
    let after = scene_hash(&scene);
    assert_eq!(
        before, after,
        "帧内事件快照不得进 state_hash（快照是运行期产物）"
    );
    assert_eq!(after, scene_hash(&scene), "同一状态重复求哈希应稳定");
}

/// 判据⑥：同帧多次读取拿到同一份切片（读取不消费），下一帧开头被清空重填（不跨帧累积）。
#[test]
fn snapshot_read_is_pure_across_frames() {
    let mut scene = scene_with_events();

    scene.update_animations(0.2 + 1e-4); // 一步跨过第 6 帧（0.2s）
    let hash_with_snapshot = scene_hash(&scene);

    let first = scene.anim_events().to_vec();
    let second = scene.anim_events();
    assert_eq!(first.as_slice(), second, "同帧二次读取必须逐项相等");
    assert!(!first.is_empty(), "这一帧应当有第 6 帧事件");
    assert_eq!(6, first[0].frame);
    assert_eq!(
        hash_with_snapshot,
        scene_hash(&scene),
        "读取快照是纯函数：读过之后哈希不变"
    );

    // 下一帧开头清空：快照是「本帧视图」，不是累积日志
    scene.update_animations(1.0 / 30.0);
    assert!(
        scene.anim_events().is_empty(),
        "无新事件的帧应看到空快照，实际：{:?}",
        scene.anim_events()
    );
    assert_eq!(
        0,
        scene.anim_event_overflow(),
        "没触发就没丢弃，overflow 应为 0"
    );
    assert_eq!(
        hash_with_snapshot,
        scene_hash(&scene),
        "清空快照同样不改变哈希"
    );
}
