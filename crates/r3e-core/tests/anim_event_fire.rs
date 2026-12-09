//! M2 F02 判据：**固定帧触发 + 帧内只读快照**的运行期守卫。
//!
//! F01（`tests/anim_event.rs`）守的是落盘契约与时间窗算法，本文件守的是「每一帧谁被
//! 触发、触发几次、多实例会不会串、超上限怎么办」——即 `anim_event_fire` 那一层的口径。
//!
//! 判据映射（`docs/未完成/M2_F_PLAN.md` §5，按任务书 ①–⑥ 归口）：
//!
//! | 测试 | 判据 |
//! | --- | --- |
//! | `replay_same_dt_120_frames_is_identical` / `replay_is_order_sensitive` | ① 同 dt 两次重放逐项相等（且比较有判别力） |
//! | `variable_dt_does_not_miss_events` / `single_step_fires_all_crossed_events_once` | ② 变 dt / 大跨步都不漏触发、不重复 |
//! | `loop_wrap_fires_once_per_lap` / `wrap_frame_holds_exactly_one_event` | ③ 回绕点同一事件只触发一次 |
//! | `instances_do_not_cross_talk` / `clip_and_play_state_gate_firing` | ④ 多实例互不串扰 |
//! | `frame_cap_truncates_and_counts_overflow` / `overflow_accumulates_without_panic` | ⑤ 单帧 256 上限截断 + overflow 计数 + 不 panic |
//!
//! 判据⑥（快照只读、不入 `state_hash`）落在 `r3e-doc/tests/anim_event_hash.rs`：
//! `state_hash` 在 doc 层，core 的集成测试看不到它。
//!
//! 夹具一律用**空轨道**片段：事件判定只依赖 `duration` 与推进时间，轨道缺失时
//! `update_animations` 的写回阶段是空操作，判据因此不受姿态插值干扰。

use std::sync::Arc;

use r3e_core::{AnimClip, AnimEventDecl, AnimInstance, FiredEvent, Scene, ANIM_EVENT_FRAME_CAP};

// ---------------------------------------------------------------------------
// 夹具
// ---------------------------------------------------------------------------

/// 只带时长、不带轨道的片段（事件判定不需要关键帧）。
fn clip(name: &str, duration: f32) -> Arc<AnimClip> {
    Arc::new(AnimClip {
        name: name.to_string(),
        duration,
        tracks: Vec::new(),
    })
}

/// 一条「跟随所在声明」的事件（`clip = None`）。
fn ev(frame: u32, name: &str) -> AnimEventDecl {
    AnimEventDecl {
        clip: None,
        frame,
        name: name.to_string(),
        payload: None,
        mode: None,
    }
}

/// 一条归属指定片段的事件。
fn ev_of(clip_name: &str, frame: u32, name: &str) -> AnimEventDecl {
    AnimEventDecl {
        clip: Some(clip_name.to_string()),
        ..ev(frame, name)
    }
}

/// 造一个动画实例（绑定表留空，事件表照传）。
fn inst(
    instance: &str,
    clip_name: &str,
    duration: f32,
    events: Vec<AnimEventDecl>,
) -> AnimInstance {
    let mut i = AnimInstance::new(instance, clip(clip_name, duration));
    i.events = events;
    i
}

fn scene_of(instances: Vec<AnimInstance>) -> Scene {
    let mut scene = Scene::new();
    for i in instances {
        scene.add_anim_instance(i);
    }
    scene
}

/// 跑固定帧数，逐帧取快照摊平成一条序列（跨帧先后即时间序）。
fn run(scene: &mut Scene, dt: f32, frames: usize) -> Vec<FiredEvent> {
    let mut out = Vec::new();
    for _ in 0..frames {
        scene.update_animations(dt);
        out.extend_from_slice(scene.anim_events());
    }
    out
}

/// 跑满 `total` 秒，帧长由 `dt_of` 逐步给出（用于变 dt 场景）。
fn run_until(scene: &mut Scene, total: f32, dt_of: impl Fn(usize) -> f32) -> Vec<u32> {
    let mut t = 0.0f32;
    let mut i = 0usize;
    let mut out = Vec::new();
    while t < total - 1e-6 {
        let dt = dt_of(i);
        scene.update_animations(dt);
        out.extend(scene.anim_events().iter().map(|e| e.frame));
        t += dt;
        i += 1;
    }
    out
}

fn frames_of(events: &[FiredEvent]) -> Vec<u32> {
    events.iter().map(|e| e.frame).collect()
}

// ---------------------------------------------------------------------------
// 判据①：两次重放逐项一致
// ---------------------------------------------------------------------------

/// 判据①：同一片段以 `dt = 1/60` 跑 120 帧，两次独立运行的 `(instance, clip, frame,
/// name, payload)` 序列逐项相等。
///
/// 片段时长 3.0s、只跑 2.0s，因此**不涉及回绕**：这条先把「纯正放」的确定性钉死，
/// 回绕的确定性由判据③那两条专管。
#[test]
fn replay_same_dt_120_frames_is_identical() {
    let build = || {
        scene_of(vec![inst(
            "hero/idle",
            "idle",
            3.0,
            vec![ev(5, "at5"), ev(30, "at30"), ev(45, "at45")],
        )])
    };
    let mut first_scene = build();
    let mut second_scene = build();

    let first = run(&mut first_scene, 1.0 / 60.0, 120);
    let second = run(&mut second_scene, 1.0 / 60.0, 120);

    assert!(
        !first.is_empty(),
        "120 帧跑完应有事件：空序列说明判定根本没接上，后面的相等断言会恒真"
    );
    assert_eq!(frames_of(&first), vec![5, 30, 45], "2.0s 内只该命中这三条");
    assert_eq!(first, second, "同 dt 两次重放必须逐项相等");
    assert_eq!(
        ("hero/idle".to_string(), "idle".to_string()),
        (first[0].instance.clone(), first[0].clip.clone()),
        "快照项要带出实例名与片段名，否则消费方分不清是谁响的"
    );
}

/// 判据①（判别力）：把同一帧上的声明顺序换掉后序列跟着换，说明上面那条「逐项相等」
/// 不是因为两边都空才成立——比较口径真的看得见顺序（F01 的「保声明序」在这一层也生效）。
///
/// 注意：**不同帧**的命中天然按时间序出队，声明序只在同一帧窗口内可见，所以这条把三条
/// 事件压在同一帧上。
#[test]
fn replay_is_order_sensitive() {
    let base = run(
        &mut scene_of(vec![inst(
            "hero/idle",
            "idle",
            3.0,
            vec![ev(30, "n1"), ev(30, "n2"), ev(30, "n3")],
        )]),
        1.0 / 60.0,
        120,
    );
    let reordered = run(
        &mut scene_of(vec![inst(
            "hero/idle",
            "idle",
            3.0,
            vec![ev(30, "n3"), ev(30, "n2"), ev(30, "n1")],
        )]),
        1.0 / 60.0,
        120,
    );

    let names =
        |events: &[FiredEvent]| -> Vec<String> { events.iter().map(|e| e.name.clone()).collect() };
    assert_eq!(vec![30, 30, 30], frames_of(&base));
    assert_eq!(
        vec!["n1".to_string(), "n2".to_string(), "n3".to_string()],
        names(&base),
        "同帧多条按声明序出队"
    );
    assert_eq!(
        vec!["n3".to_string(), "n2".to_string(), "n1".to_string()],
        names(&reordered),
        "声明序换了，出队序跟着换"
    );
    assert_ne!(base, reordered, "顺序不同必须被比较出来");
}

// ---------------------------------------------------------------------------
// 判据②：变 dt 不漏触发
// ---------------------------------------------------------------------------

/// 变步长发生器：按帧序号给本帧时长（用来拼出「固定帧率」与「抖动步长」两类序列）。
type DtFn = Box<dyn Fn(usize) -> f32>;

/// 判据②：同一段 2.0s 用 30fps / 10fps / 7fps / 0.01+0.02 交替四种步长推进，
/// 命中的帧号集合必须一致——帧长不该改变「哪些事件响过」。
///
/// 7fps 的帧长（0.1428s）比事件窗宽（1/30s）大 4 倍多，若判定写成「本帧采样时刻落在
/// 窗内」就会漏掉被整帧跨过的窗；本口径取推进区间 `(from, to]`，故全命中。
#[test]
fn variable_dt_does_not_miss_events() {
    let events = || vec![ev(5, "a"), ev(12, "b"), ev(25, "c")];
    let cases: Vec<(&str, DtFn)> = vec![
        ("30fps", Box::new(|_| 1.0 / 30.0)),
        ("10fps", Box::new(|_| 0.1)),
        ("7fps", Box::new(|_| 1.0 / 7.0)),
        (
            "0.01/0.02 交替",
            Box::new(|i| if i % 2 == 0 { 0.01 } else { 0.02 }),
        ),
    ];

    for (label, dt_of) in cases {
        let mut scene = scene_of(vec![inst("hero/idle", "idle", 3.0, events())]);
        let got = run_until(&mut scene, 2.0, dt_of);
        assert_eq!(
            vec![5, 12, 25],
            got,
            "{label} 帧率下事件序列应保持不变（不漏、不重）"
        );
    }
}

/// 判据②：一步跨过三条窗（`dt = 1.0s`）时三条全响，且下一步不再重复。
#[test]
fn single_step_fires_all_crossed_events_once() {
    let mut scene = scene_of(vec![inst(
        "hero/idle",
        "idle",
        3.0,
        vec![ev(5, "a"), ev(12, "b"), ev(25, "c")],
    )]);

    scene.update_animations(1.0); // (0.0, 1.0] 一次跨过 0.1667 / 0.4 / 0.8333 三个窗
    assert_eq!(
        vec![5, 12, 25],
        frames_of(scene.anim_events()),
        "跳帧不得丢事件"
    );

    scene.update_animations(1.0); // (1.0, 2.0] 已无声明事件
    assert!(
        scene.anim_events().is_empty(),
        "跨过的窗不得二次触发，实际：{:?}",
        frames_of(scene.anim_events())
    );
}

// ---------------------------------------------------------------------------
// 判据③：回绕点同一事件只触发一次
// ---------------------------------------------------------------------------

/// 判据③：0.7s 片段跑 2.6s（3.7 圈）时，第 0 帧事件恰好响 3 次——每圈一次，
/// 且任何一帧内都不会出现 2 条。
#[test]
fn loop_wrap_fires_once_per_lap() {
    let mut scene = scene_of(vec![inst("hero/loop", "loop", 0.7, vec![ev(0, "lap")])]);

    let mut per_frame = Vec::new();
    for _ in 0..20 {
        scene.update_animations(0.13); // 20 × 0.13 = 2.6s
        per_frame.push(scene.anim_events().len());
    }

    let total: usize = per_frame.iter().sum();
    assert_eq!(
        3, total,
        "2.6s / 0.7s = 3.71 圈，回绕 3 次就该响 3 次，实际逐帧：{per_frame:?}"
    );
    assert!(
        per_frame.iter().all(|n| *n <= 1),
        "同一帧内第 0 帧事件不得触发两次：{per_frame:?}"
    );
}

/// 判据③：把回绕压进**单独一帧**（0.8 → 1.2 跨过 1.0），那一帧的快照里有且只有
/// 一条第 0 帧事件；片段尾部与重新起步两段判定不会在同帧各响一次。
#[test]
fn wrap_frame_holds_exactly_one_event() {
    let mut scene = scene_of(vec![inst("hero/loop", "loop", 1.0, vec![ev(0, "lap")])]);

    scene.update_animations(0.4); // 0.0 → 0.4
    assert!(scene.anim_events().is_empty());
    scene.update_animations(0.4); // 0.4 → 0.8
    assert!(scene.anim_events().is_empty());

    scene.update_animations(0.4); // 0.8 → 1.2，回绕落在这一帧
    let snap = scene.anim_events().to_vec();
    assert_eq!(1, snap.len(), "回绕帧只能出一条：{snap:?}");
    assert_eq!(0, snap[0].frame);
    assert_eq!("lap", snap[0].name);

    scene.update_animations(0.4); // 1.2 → 1.6，本圈内
    assert!(
        scene.anim_events().is_empty(),
        "回绕之后不得补触发：{:?}",
        frames_of(scene.anim_events())
    );
}

// ---------------------------------------------------------------------------
// 判据④：多实例互不串扰
// ---------------------------------------------------------------------------

/// 判据④：两个实例各持自己的事件表，快照里每条都带**自己的**实例名，条数不增不减。
#[test]
fn instances_do_not_cross_talk() {
    let mut scene = scene_of(vec![
        inst("a/idle", "idle", 2.0, vec![ev(6, "a6"), ev(15, "a15")]),
        inst("b/walk", "walk", 2.0, vec![ev(3, "b3")]),
    ]);

    let fired = run(&mut scene, 1.0 / 30.0, 60); // 2.0s
    let pairs: Vec<(String, u32, String)> = fired
        .iter()
        .map(|e| (e.instance.clone(), e.frame, e.name.clone()))
        .collect();

    assert_eq!(
        vec![
            ("b/walk".to_string(), 3, "b3".to_string()),
            ("a/idle".to_string(), 6, "a6".to_string()),
            ("a/idle".to_string(), 15, "a15".to_string()),
        ],
        pairs,
        "实例之间的事件不得互相串（时间序：0.1s → 0.2s → 0.5s）"
    );
    assert!(
        fired
            .iter()
            .all(|e| e.instance == "a/idle" || e.instance == "b/walk"),
        "快照里不该出现第三个实例名"
    );
    assert_eq!(2, fired.iter().filter(|e| e.instance == "a/idle").count());
    assert_eq!(1, fired.iter().filter(|e| e.instance == "b/walk").count());
}

/// 判据④（另一半）：片段过滤与播放开关。
///
/// 1. 声明带 `clip` 的事件只在实例正播该片段时响；
/// 2. 不带 `clip` 的「跟随」事件随实例走，换片段后照旧；
/// 3. `playing = false` 的实例一帧都不响（推进量 0，`from == to` 直接短路）。
#[test]
fn clip_and_play_state_gate_firing() {
    let mut scene = scene_of(vec![inst(
        "hero/x",
        "idle",
        2.0,
        vec![ev(6, "shared"), ev_of("run", 12, "run_step")],
    )]);

    let idle_run = run(&mut scene, 1.0 / 30.0, 45); // 1.5s
    assert_eq!(
        vec!["shared".to_string()],
        idle_run.iter().map(|e| e.name.clone()).collect::<Vec<_>>(),
        "还在 idle：run 的事件不该响"
    );

    // 换到 run 片段（时间归零重播）
    scene
        .anim_instance_mut("hero/x")
        .expect("实例应存在")
        .set_clip(clip("run", 2.0));
    let run_fired = run(&mut scene, 1.0 / 30.0, 45);
    assert_eq!(
        vec!["shared".to_string(), "run_step".to_string()],
        run_fired.iter().map(|e| e.name.clone()).collect::<Vec<_>>(),
        "换到 run 后两条都该响（第 6 帧 → 第 12 帧，声明序）"
    );

    // 停播：推进量恒为 0，不再产生任何事件
    scene
        .anim_instance_mut("hero/x")
        .expect("实例应存在")
        .playing = false;
    let paused = run(&mut scene, 1.0 / 30.0, 90);
    assert!(paused.is_empty(), "playing=false 不得触发：{paused:?}");
}

// ---------------------------------------------------------------------------
// 判据⑤：单帧 256 上限
// ---------------------------------------------------------------------------

/// 判据⑤：单帧 300 条同时命中时按上限截断，留前 256 条（声明序），
/// 丢弃的 44 条计入 `overflow`，**不 panic**。
#[test]
fn frame_cap_truncates_and_counts_overflow() {
    let events: Vec<AnimEventDecl> = (0..300).map(|i| ev(1, &format!("e{i}"))).collect();
    let mut scene = scene_of(vec![inst("hero/a", "a", 2.0, events)]);

    scene.update_animations(1.0 / 30.0); // 第 1 帧窗起点 1/30 正好被这一帧跨过

    let snap = scene.anim_events();
    assert_eq!(256, ANIM_EVENT_FRAME_CAP, "上限是 D21 FP3=A 的硬契约");
    assert_eq!(ANIM_EVENT_FRAME_CAP, snap.len(), "超出部分应被截断");
    assert_eq!(44, scene.anim_event_overflow(), "丢弃数必须计数可见");
    assert_eq!("e0", snap[0].name, "截断保声明序：留头不留尾");
    assert_eq!("e255", snap[255].name);
}

/// 判据⑤：`overflow` 是**跨帧累计**的故障计数，不被帧首清空；每帧快照仍受 256 约束。
///
/// 两帧各 400 条命中：第一帧 400 → 256 入队 + 144 丢弃；第二帧同样 +144，
/// 累计 288。全程不 panic、不越界。
#[test]
fn overflow_accumulates_without_panic() {
    let mut events: Vec<AnimEventDecl> = Vec::new();
    for i in 0..200 {
        events.push(ev(3, &format!("first{i}")));
        events.push(ev(6, &format!("first_late{i}")));
        events.push(ev(18, &format!("second{i}")));
        events.push(ev(21, &format!("second_late{i}")));
    }
    let mut scene = scene_of(vec![inst("hero/big", "big", 3.0, events)]);

    scene.update_animations(0.5); // (0.0, 0.5] 命中第 3、6 帧共 400 条
    assert_eq!(256, scene.anim_events().len());
    assert_eq!(144, scene.anim_event_overflow());

    scene.update_animations(0.5); // (0.5, 1.0] 命中第 18、21 帧共 400 条
    assert_eq!(256, scene.anim_events().len(), "每帧都要重新受上限约束");
    assert_eq!(
        288,
        scene.anim_event_overflow(),
        "overflow 跨帧累加：144 + 144"
    );

    scene.update_animations(0.5); // (1.0, 1.5] 无声明事件
    assert!(scene.anim_events().is_empty());
    assert_eq!(
        288,
        scene.anim_event_overflow(),
        "空帧不改计数，也不因帧首清空而回退"
    );
}
